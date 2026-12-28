/*
 * tetron-ladybird: a web browser for the terminal on the Ladybird engine.
 *
 * Start-up order matters:
 * 1. Keep the terminal (a duplicate of stdout) for the UI, then send stdout
 *    and stderr to a log file. Ladybird's helper processes inherit them, so
 *    nothing they print can draw over the page.
 * 2. Start the terminal UI (Rust) with that fd and a wake pipe.
 * 3. Create the Ladybird application, then one view (tab), and watch the
 *    wake pipe on the event loop to carry UI messages to the view.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <AK/LexicalPath.h>
#include <LibCore/EventLoop.h>
#include <LibCore/File.h>
#include <LibCore/Notifier.h>
#include <LibCore/StandardPaths.h>
#include <LibCore/System.h>
#include <LibFileSystem/FileSystem.h>
#include <LibGfx/SystemTheme.h>
#include <LibMain/Main.h>
#include <LibUnicode/TimeZone.h>
#include <LibWebView/Profile.h>
#include <LibWebView/Settings.h>
#include <LibWebView/URL.h>
#include <LibWebView/Utilities.h>

#include <fcntl.h>
#include <sys/stat.h>
#include <stdlib.h>
#include <unistd.h>

#include "Browser.h"
#include "Dump.h"
#include "GpuSetting.h"
#include "History.h"
#include "SearchEngine.h"
#include "Suggest.h"
#include "TetronApplication.h"
#include "TetronView.h"

// mkdir -p: creates the missing parents too (a fresh account may have no
// ~/.local yet) and accepts directories that are already there.
static ErrorOr<void> make_directory(ByteString const& path)
{
    for (size_t i = 1; i <= path.length(); ++i) {
        if (i < path.length() && path[i] != '/')
            continue;
        auto result = Core::System::mkdir(path.substring_view(0, i), 0700);
        if (result.is_error() && result.error().code() != EEXIST)
            return result.release_error();
    }
    return {};
}

// Ladybird puts its sockets in $XDG_RUNTIME_DIR, or /run/user/<uid> when that
// is unset, and stops when neither exists (containers, su, some ssh or console
// logins without a login manager). Then use a private folder in /tmp instead.
static ErrorOr<void> ensure_runtime_directory()
{
    if (auto const* dir = getenv("XDG_RUNTIME_DIR"); dir && *dir && access(dir, W_OK) == 0)
        return {};
    auto run_user = ByteString::formatted("/run/user/{}", getuid());
    if (access(run_user.characters(), W_OK) == 0)
        return {};
    auto fallback = ByteString::formatted("/tmp/tetron-ladybird-{}", getuid());
    TRY(make_directory(fallback));
    // Refuse a folder someone else made, which could read our sockets.
    auto st = TRY(Core::System::lstat(fallback));
    if (!S_ISDIR(st.st_mode) || st.st_uid != getuid())
        return Error::from_string_literal("runtime folder in /tmp is not ours");
    TRY(Core::System::chmod(fallback, 0700));
    setenv("XDG_RUNTIME_DIR", fallback.characters(), 1);
    return {};
}

// $XDG_STATE_HOME/tetron-ladybird/log (default ~/.local/state/...): where
// stdout and stderr of this process and every helper process go.
static ErrorOr<ByteString> log_path()
{
    ByteString base;
    if (auto const* state = getenv("XDG_STATE_HOME"); state && *state)
        base = state;
    else if (auto const* home = getenv("HOME"); home && *home)
        base = ByteString::formatted("{}/.local/state", home);
    else
        base = "/tmp";
    auto dir = ByteString::formatted("{}/tetron-ladybird", base);
    TRY(make_directory(base));
    TRY(make_directory(dir));
    return ByteString::formatted("{}/log", dir);
}

// The engine's profile (settings, cookies, history, cache) is tetron-ladybird's
// own, under Ladybird/Profiles/tetron-ladybird in the config, data and cache
// directories, so a desktop Ladybird on the same account never shares it.
// --profile NAME uses tetron-ladybird-NAME, --private a temporary profile
// (the UI decides, see ui/src/profile.rs).
static constexpr auto engine_profile = "tetron-ladybird"sv;

static ByteString profile_dir(ByteString const& root, StringView name)
{
    return LexicalPath::join(root, "Ladybird"sv, "Profiles"sv, name).string();
}

// A site whose certificate fails (self-signed, expired, another name) gets a
// page that says why and asks, instead of an error with no way on: routers and
// server management pages are often like that. Ladybird has both settings off
// and writes every setting to Settings.json, so an "off" there is no sign of a
// choice. They are turned on once per profile, which a file records; turned off
// in about:settings after that, they stay off.
static void offer_to_trust_certificates()
{
    auto path = LexicalPath::join(WebView::Application::profile().paths().config, "tetron-certificate-offers"sv).string();
    if (FileSystem::exists(path))
        return;
    // No record, no change: otherwise each start would undo the user's choice.
    auto file = Core::File::open(path, Core::File::OpenMode::Write);
    if (file.is_error() || file.value()->write_until_depleted("on by default, set once\n"sv.bytes()).is_error())
        return;
    auto& settings = WebView::Application::settings();
    settings.set_config_variable(WebView::ConfigVariableID::OfferToTrustSelfSignedCertificates, true);
    settings.set_config_variable(WebView::ConfigVariableID::OfferToTrustInvalidCertificates, true);
}

// Up to 0.15.7 the engine used Ladybird's default profile. On the first start
// with our own profile, its cookies, logins, history and settings are copied
// (never moved: the old profile stays as it was). A file the new profile has
// already is never overwritten. Returns what was copied, for a notice.
static size_t copy_old_profile()
{
    struct Item {
        ByteString root;
        StringView name;
    };
    auto config = Core::StandardPaths::config_directory();
    auto data = Core::StandardPaths::user_data_directory();
    // The databases go with their write-ahead logs, or recent changes are lost.
    Item const items[] = {
        { data, "Ladybird.db"sv }, { data, "Ladybird.db-wal"sv }, { data, "Ladybird.db-shm"sv },
        { data, "History.db"sv }, { data, "History.db-wal"sv }, { data, "History.db-shm"sv },
        { config, "Settings.json"sv }, { config, "Permissions.json"sv },
    };
    // Only into a profile that has no cookie database yet: a first start.
    if (FileSystem::exists(LexicalPath::join(profile_dir(data, engine_profile), "Ladybird.db"sv).string()))
        return 0;
    size_t copied = 0;
    for (auto const& item : items) {
        auto from = LexicalPath::join(profile_dir(item.root, WebView::DEFAULT_PROFILE_NAME), item.name).string();
        auto to_dir = profile_dir(item.root, engine_profile);
        auto to = LexicalPath::join(to_dir, item.name).string();
        if (!FileSystem::exists(from) || FileSystem::exists(to))
            continue;
        auto result = [&]() -> ErrorOr<void> {
            TRY(make_directory(to_dir));
            auto bytes = TRY(TRY(Core::File::open(from, Core::File::OpenMode::Read))->read_until_eof());
            auto file = TRY(Core::File::open(to, Core::File::OpenMode::Write | Core::File::OpenMode::MustBeNew, 0600));
            return file->write_until_depleted(bytes);
        }();
        if (result.is_error()) {
            warnln("tetron-ladybird: cannot copy {} to {}: {}", from, to, result.error());
            continue;
        }
        warnln("tetron-ladybird: copied {} to {}", from, to);
        ++copied;
    }
    return copied;
}

ErrorOr<int> ladybird_main(Main::Arguments arguments)
{
    if (auto status = tetron_ui_cli(arguments.argc, arguments.argv); status >= 0)
        return status;

    // --dump prints a page as text, --search results: no terminal, no UI.
    tetron_dump dump {};
    if (auto status = tetron_ui_dump_options(arguments.argc, arguments.argv, &dump); status >= 0) {
        if (status != 0)
            return status;
        TRY(ensure_runtime_directory());
        return Tetron::dump_page(arguments, dump);
    }

    if (!isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO)) {
        warnln("tetron-ladybird runs in a terminal");
        return 1;
    }

    TRY(ensure_runtime_directory());

    // 1. Terminal for the UI, log file for everything printed.
    int terminal_fd = TRY(Core::System::dup(STDOUT_FILENO));
    TRY(Core::System::fcntl(terminal_fd, F_SETFD, FD_CLOEXEC));
    auto log = TRY(log_path());
    int log_fd = TRY(Core::System::open(log, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644));
    if (::dup2(log_fd, STDOUT_FILENO) < 0 || ::dup2(log_fd, STDERR_FILENO) < 0)
        return Error::from_syscall("dup2"sv, errno);
    TRY(Core::System::close(log_fd));

    // 2. The UI and its wake pipe (non-blocking: the UI never waits on us).
    // Core::System::pipe2 also covers macOS, which has no pipe2(2) before 27.
    auto wake = TRY(Core::System::pipe2(O_CLOEXEC | O_NONBLOCK));
    auto* ui = tetron_ui_start(terminal_fd, wake[1].fd(), arguments.argc, arguments.argv);
    if (!ui)
        return Error::from_string_literal("cannot start the terminal UI");

    // 3. Ladybird. Its option parser sees only the program name and the
    // options we choose: the user's options belong to the UI.
    // --force-cpu-painting: the UI samples page pixels, so frames must be in
    // CPU memory, and a page of 2 x 4 pixels per cell is cheap to paint there.
    // With GPU painting on, frames are copied back (see send_frame).
    // --profile NAME or --temporary-profile: see engine_profile.
    auto const* profile = tetron_ui_engine_profile(ui);
    auto profile_name = ByteString { profile ? profile : "" };
    size_t copied = profile_name == engine_profile ? copy_old_profile() : 0;
    char force_cpu[] = "--force-cpu-painting";
    char profile_option[] = "--profile";
    char temporary_option[] = "--temporary-profile";
    Vector<char*> engine_argv { arguments.argv[0] };
    Vector<StringView> engine_strings { arguments.strings[0] };
    // GPU painting only when the user asks for it (see GpuSetting).
    if (!Tetron::GpuSetting::start()) {
        engine_argv.append(force_cpu);
        engine_strings.append("--force-cpu-painting"sv);
    }
    if (profile) {
        engine_argv.append(profile_option);
        engine_argv.append(const_cast<char*>(profile_name.characters()));
        engine_strings.append("--profile"sv);
        engine_strings.append(profile_name.view());
    } else {
        engine_argv.append(temporary_option);
        engine_strings.append("--temporary-profile"sv);
    }
    auto engine_argc = static_cast<int>(engine_argv.size());
    engine_argv.append(nullptr);
    Main::Arguments engine_arguments { .argc = engine_argc, .argv = engine_argv.data(), .strings = engine_strings.span() };
    auto app = TRY(Tetron::TetronApplication::create(engine_arguments));
    app->set_ui(ui);
    if (copied > 0)
        tetron_ui_notice(ui, ByteString::formatted("Cookies, history and settings copied from Ladybird's {} profile to tetron-ladybird's own (the old one is unchanged)", WebView::DEFAULT_PROFILE_NAME).characters());
    Tetron::History::start();
    Tetron::Suggest::start(ui);
    Tetron::SearchEngine::start(ui);
    offer_to_trust_certificates();

    auto theme_path = LexicalPath::join(WebView::s_ladybird_resource_root, "themes"sv, "Default.ini"sv);
    auto theme = TRY(Gfx::load_system_theme(theme_path.string()));
    Tetron::Browser browser(move(theme), ui);
    app->set_browser(&browser);

    // ICU without its data (a damaged or incomplete installation): pages still
    // show, but dates are in UTC and lines break by simple rules. Said once
    // here, since no page tells why.
    if (!Unicode::time_zone_offset(u"Europe/London"sv, UnixDateTime::now(), Unicode::TimeZoneTime::UTC).has_value()) {
        warnln("The language and time zone data (libicudata) is missing or damaged: reinstall tetron-ladybird");
        tetron_ui_notice(ui, "Damaged installation (libicudata): please reinstall. Times are in UTC.");
    }

    // UI messages: drain the pipe, then every queued message.
    auto notifier = Core::Notifier::construct(wake[0].fd(), Core::Notifier::Type::Read);
    notifier->on_activation = [&] {
        char buffer[256];
        while (read(wake[0].fd(), buffer, sizeof(buffer)) > 0) { }
        tetron_msg msg {};
        while (tetron_ui_poll(ui, &msg)) {
            if (msg.kind == TETRON_MSG_QUIT) {
                Core::EventLoop::current().quit(0);
                return;
            }
            browser.handle_message(msg);
        }
    };

    // The first tab: the URL from the command line, or a blank one.
    auto start = StringView { tetron_ui_start_url(ui), strlen(tetron_ui_start_url(ui)) };
    browser.create_tab(WebView::sanitize_url(start), true);

    auto status = app->execute();
    tetron_ui_stop(ui);
    return status;
}
