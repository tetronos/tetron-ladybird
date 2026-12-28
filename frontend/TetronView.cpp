/*
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */

#include <AK/HashFunctions.h>
#include <AK/StringHash.h>
#include <AK/StringBuilder.h>
#include <AK/Utf8View.h>
#include <LibCore/EventLoop.h>
#include <LibGfx/Color.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/SharedImageBuffer.h>
#include <LibCore/File.h>
#include <LibWebCommon/Fetch/Infrastructure/DataURL.h>
#include <LibWebCommon/Page/InputEvent.h>
#include <LibWebView/HistoryStore.h>
#include <LibWebView/Utilities.h>
#include <LibWebCommon/HTML/FileFilter.h>
#include <LibWebCommon/HTML/SelectedFile.h>
#include <LibWebView/Application.h>
#include <LibWebView/PageBackingStores.h>
#include <LibURL/Parser.h>
#include <LibWebView/ContextMenuRequest.h>
#include <LibWebView/ExternalURLHandler.h>
#include <LibWebView/URL.h>

#include <math.h>
#include <sys/stat.h>

#include "Browser.h"
#include "GpuSetting.h"
#include "History.h"
#include "ScreenShare.h"
#include "TetronView.h"

#include <time.h>

// TETRON_TRACE=1: timing of input, frames and text, to the log.
static void trace(StringView what)
{
    static bool on = getenv("TETRON_TRACE");
    if (!on)
        return;
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    warnln("trace {}.{:03} {}", ts.tv_sec % 1000, ts.tv_nsec / 1000000, what);
}

namespace Tetron {

using Web::UIEvents::KeyCode;
using Web::UIEvents::KeyModifier;
using Web::UIEvents::MouseButton;

// The viewport the UI asks for: page size in device pixels and the ratio.
static Web::DevicePixelSize ui_viewport(tetron_ui* ui, double& ratio)
{
    u32 width = 0, height = 0;
    tetron_ui_viewport(ui, &width, &height, &ratio);
    return { max(width, 1u), max(height, 1u) };
}

NonnullOwnPtr<TetronView> TetronView::create(Core::AnonymousBuffer theme, Browser& browser, u32 id, Optional<WebView::CanonicalTraversable&> traversable)
{
    double ratio = 1.0;
    auto size = ui_viewport(browser.ui(), ratio);
    auto view = adopt_own(*new TetronView(move(theme), size, browser, id));
    view->m_device_pixel_ratio = ratio;
    // Hidden until the browser makes it the active tab.
    view->initialize_tab(Web::HTML::VisibilityState::Hidden, traversable);
    // Frames must be in CPU memory: the UI samples their pixels.
    view->set_presents_from_cpu_memory(true);
    // 30 frames per second is plenty for a terminal and halves the work.
    view->set_display_metadata({}, 30, {});
    return view;
}

static bool is_share_dialog(Optional<u32> kind)
{
    return kind == TETRON_DIALOG_SHARE || kind == TETRON_DIALOG_SHARE_TETRON_WM || kind == TETRON_DIALOG_SHARE_SCREEN;
}

TetronView::TetronView(Core::AnonymousBuffer theme, Web::DevicePixelSize viewport_size, Browser& browser, u32 id)
    : HeadlessWebView(move(theme), viewport_size)
    , m_browser(browser)
    , m_ui(browser.ui())
    , m_id(id)
{
    // A page opening a new window or a link with target=_blank: a new tab.
    on_new_web_view = [this](Web::HTML::ActivateTab activate, auto, WebView::CanonicalTraversable& traversable) {
        auto& tab = m_browser.create_tab({}, activate == Web::HTML::ActivateTab::Yes, traversable);
        return tab.handle();
    };
    // window.close()
    on_close = [this] { m_browser.close_tab(m_id); };
    // Links for other applications (magnet:, mailto:): open them in the
    // system's default application without asking, as tetron-browser does
    // (TetronOS opens magnet links in torrentTUI).
    on_request_external_url_confirmation = [this](URL::URL const& url, URL::Origin const&, WebView::ExternalURLHandler const& handler, Function<void(bool)> callback) {
        auto text = ByteString::formatted("opening in {}: {}", handler.application_name(), url.serialize());
        tetron_ui_notice(m_ui, text.characters());
        callback(true);
    };
    on_crash_overlay_state_change = [this](bool crashed) {
        if (crashed)
            offer_reload_after_crash();
        else if (exchange(m_offers_reload, false))
            tetron_ui_dialog(m_ui, m_id, TETRON_DIALOG_NONE, "", "");
    };
    on_title_change = [this](Utf16String const& title) {
        m_title = title.to_utf8().to_byte_string();
        send_page_state();
    };
    on_url_change = [this](URL::URL const&) { send_page_state(); };
    on_loading_state_change = [this](bool loading) {
        m_loading = loading;
        send_page_state();
    };
    on_top_level_navigation_commit = [this] {
        // Another page: it was not asked for this one.
        stop_screen();
        mark_moving(1000);
        apply_cell_fonts();
        apply_placeholder_names();
        apply_mark_styles();
        apply_image_view();
    };
    on_load_finish = [this](URL::URL const& url) {
        if (url.serialize().starts_with_bytes("about:settings"sv)) {
            run_javascript(GpuSetting::settings_script());
            WebView::Application::the().when_compositor_gpu_device_is_known([weak_this = make_weak_ptr<TetronView>()](auto const& device) {
                if (weak_this)
                    weak_this->run_javascript(GpuSetting::state_script(device.identity));
            });
        }
        mark_moving(1000);
        apply_cell_fonts();
        apply_placeholder_names();
        apply_mark_styles();
        apply_image_view();
        send_page_state();
        schedule_text_request();
    };
    on_accessibility_tree_received = [this](u64 sequence, WebView::EncodedAccessibilityTree tree) {
        // (A tree that can not be read is dropped; the frame timeout sends
        // the frame without new text.)
        auto decoded = tree.decode();
        if (decoded.is_error()) {
            m_tree_in_flight = false;
            return;
        }
        auto nodes = decoded.release_value();
        m_whole_tree_pending = false;
        trace(MUST(String::formatted("tree received, {} nodes", nodes.size())));
        m_tree.update_tree(move(nodes), sequence);
        // The frame that was waiting for this text goes out with it.
        m_tree_in_flight = false;
        deliver_when_ready();
    };
    on_received_js_console_result = [this](WebView::DebuggerValue result) {
        if (!take_screen_state(result) && !take_source(result) && !take_links(result) && !take_start_focus(result) && !take_image_view(result))
            take_media(result);
    };
    on_accessibility_tree_changed = [this](u64 base_sequence, u64 sequence, WebView::EncodedAccessibilityTreeDelta encoded) {
        if (m_whole_tree_pending)
            return;
        // A change that does not fit the tree held: start over from the whole tree.
        auto delta = encoded.decode();
        if (delta.is_error() || !m_tree.apply_delta(delta.value(), base_sequence, sequence).has_value()) {
            m_whole_tree_pending = true;
            request_accessibility_tree();
            return;
        }
        mark_moving();
        send_text();
    };
    m_text_request_timer = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(150), [this] {
        trace("tree request"sv);
        // The page scripts once more, for a document that got them neither
        // at commit (which can still be the previous document) nor at load
        // finish (which a busy site reaches late or never). Each runs once
        // per document; later calls return at once.
        apply_cell_fonts();
        apply_placeholder_names();
        apply_mark_styles();
        apply_image_view();
        m_whole_tree_pending = true;
        request_accessibility_tree();
    });
    // A frame does not wait for its text longer than this.
    m_frame_timeout = Core::Timer::create_single_shot(AK::Duration::from_milliseconds(200), [this] {
        trace("frame timeout"sv);
        // A page too busy to answer the media script does not hold frames back.
        m_media_in_flight = false;
        deliver_frame();
        // A newer frame may have come meanwhile: it must not stay held until
        // something else happens (a page that was loading stayed blank).
        if (!m_tree_in_flight)
            send_text();
        request_text_for_frame();
    });
    on_find_in_page = [this](size_t current, Optional<size_t> const& total) {
        if (m_active)
            tetron_ui_find_result(m_ui, m_id, static_cast<u32>(current), total.has_value() ? static_cast<i32>(*total) : -1);
    };
    on_link_hover = [this](URL::URL const& url) {
        if (m_active)
            tetron_ui_hovered_link(m_ui, m_id, url.serialize().to_byte_string().characters());
    };
    on_link_unhover = [this] {
        if (m_active)
            tetron_ui_hovered_link(m_ui, m_id, nullptr);
    };
    // Dialogs: the UI shows them over the page and answers with
    // TETRON_MSG_DIALOG; the page waits until then.
    on_request_alert = [this](Utf16String const& message) {
        // Our switch in about:settings, not a dialog. Only that page may set it.
        if (url().serialize().starts_with_bytes("about:settings"sv) && GpuSetting::save_from_message(message.to_utf8())) {
            Core::deferred_invoke([weak_this = make_weak_ptr<TetronView>()] {
                if (weak_this)
                    weak_this->alert_closed();
            });
            return;
        }
        show_dialog(TETRON_DIALOG_ALERT, message.to_utf8().to_byte_string(), nullptr);
    };
    on_request_confirm = [this](Utf16String const& message) {
        show_dialog(TETRON_DIALOG_CONFIRM, message.to_utf8().to_byte_string(), nullptr);
    };
    on_request_prompt = [this](Utf16String const& message, Utf16String const& default_) {
        // Our getDisplayMedia(), not a dialog. The page waits for this answer,
        // so it gets it now; the user is asked after that.
        if (message.to_utf8() == ScreenShare::request_marker) {
            bool asks = (tetron_ui_screen_available() & (TETRON_SCREEN_TETRON_WM | TETRON_SCREEN_WHOLE)) && !m_screen_request && !m_screen_shared;
            Core::deferred_invoke([weak_this = make_weak_ptr<TetronView>(), asks] {
                if (!weak_this)
                    return;
                weak_this->prompt_closed(asks ? Optional<Utf16String> { "ok"_utf16 } : Optional<Utf16String> {});
                if (asks)
                    weak_this->request_screen();
            });
            return;
        }
        show_dialog(TETRON_DIALOG_PROMPT, message.to_utf8().to_byte_string(), default_.to_utf8().to_byte_string().characters());
    };
    on_request_file_picker = [this](Web::HTML::FileFilter const& filter, Web::HTML::AllowMultipleFiles multiple) {
        open_file_picker(filter, multiple == Web::HTML::AllowMultipleFiles::Yes);
    };
    on_request_select_dropdown = [this](Gfx::IntPoint position, i32, Vector<Web::HTML::SelectItem> items) {
        open_select(position, items);
    };
    // Camera, microphone and notifications: the user decides. Without this the engine
    // refuses every request.
    on_request_permission = [this](WebView::PermissionPromptRequest const& request, WebView::PermissionPromptCallback on_outcome) {
        request_permission(request, move(on_outcome));
    };
    // The page went away or took its request back: the prompt goes with it.
    // The engine has answered the request itself.
    on_cancel_permission_prompt = [this](WebView::PermissionPromptRequest const& request) {
        bool was_shown = m_dialog == TETRON_DIALOG_PERMISSION && !m_permission_prompts.is_empty() && m_permission_prompts.first().request.is_same_request_as(request);
        m_permission_prompts.remove_first_matching([&](auto const& prompt) { return prompt.request.is_same_request_as(request); });
        if (!was_shown)
            return;
        m_dialog = {};
        tetron_ui_dialog(m_ui, m_id, TETRON_DIALOG_NONE, nullptr, nullptr);
        show_next_permission_prompt();
    };
    on_tab_indicator_change = [this](WebView::TabIndicator indicator, bool visible) {
        if (indicator == WebView::TabIndicator::UsingCamera)
            m_camera_in_use = visible;
        else if (indicator == WebView::TabIndicator::UsingMicrophone)
            m_microphone_in_use = visible;
        else
            return;
        send_capture();
    };
}

// A dialog of the page. The UI shows it in place of a permission prompt, which
// waits in m_permission_prompts and comes up again after the answer.
// The page's process ended (a crash, or too much memory): without this the tab
// was blank and said nothing. It takes the place of a dialog the page had open.
void TetronView::offer_reload_after_crash()
{
    m_dialog = {};
    m_waiting_keys.clear();
    m_loading = false;
    m_offers_reload = true;
    auto message = ByteString::formatted("{}:\n{}\n\nReload it? (Later: Ctrl+R)",
        crash_overlay_is_for_memory_limit() ? "This page was stopped, it used too much memory"sv : "This page crashed"sv, crash_overlay_failed_url());
    tetron_ui_dialog(m_ui, m_id, TETRON_DIALOG_CRASHED, message.characters(), "");
    send_page_state();
}

void TetronView::show_dialog(u32 kind, ByteString const& message, char const* default_text)
{
    m_dialog = kind;
    tetron_ui_dialog(m_ui, m_id, kind, message.characters(), default_text);
}

void TetronView::request_permission(WebView::PermissionPromptRequest const& request, WebView::PermissionPromptCallback on_outcome)
{
    // Location stays refused, and notifications where nothing can show them
    // (TetronApplication::create_notification_backend).
#if defined(AK_OS_MACOS)
    constexpr bool can_notify = false;
#else
    constexpr bool can_notify = true;
#endif
    bool asks = request.name == Web::Permissions::PermissionName::Camera
        || request.name == Web::Permissions::PermissionName::Microphone
        || (can_notify && request.name == Web::Permissions::PermissionName::Notifications);
    if (!asks) {
        on_outcome(Web::Permissions::PromptOutcome::Cancelled);
        return;
    }
    m_permission_prompts.append({ m_next_permission_token++, request, move(on_outcome) });
    show_next_permission_prompt();
}

void TetronView::show_next_permission_prompt()
{
    if (m_dialog.has_value())
        return;
    if (m_permission_prompts.is_empty()) {
        if (!m_screen_request || m_screen_shared)
            return;
        auto sources = tetron_ui_screen_available();
        bool whole = sources & TETRON_SCREEN_WHOLE, tetron_wm = sources & TETRON_SCREEN_TETRON_WM;
        m_dialog = whole && tetron_wm ? TETRON_DIALOG_SHARE : whole ? TETRON_DIALOG_SHARE_SCREEN : TETRON_DIALOG_SHARE_TETRON_WM;
        StringBuilder text;
        text.appendff("{} wants to see your screen, until you stop it.", m_screen_origin.serialize());
        if (whole)
            text.append("\nWhole screen: everything on it, all programs and messages that come up."sv);
        else if (sources & TETRON_SCREEN_NEEDS_FFMPEG)
            text.append("\n(To share the whole screen, install ffmpeg.)"sv);
        if (tetron_wm)
            text.append("\ntetron-wm only: its desktop and all its windows."sv);
        auto message = text.to_byte_string();
        tetron_ui_dialog(m_ui, m_id, *m_dialog, message.characters(), ByteString::number(m_screen_request).characters());
        return;
    }
    auto const& prompt = m_permission_prompts.first();
    auto const& request = prompt.request;
    bool camera = request.name == Web::Permissions::PermissionName::Camera;
    auto device = camera ? "camera"sv : "microphone"sv;
    // The site the decision is kept for, not the page's own words: a frame
    // asks in the name of the page it is in.
    auto site = request.is_file ? "This file"_string : request.top_level_origin.serialize();
    StringBuilder message;
    if (request.kind == WebView::PermissionPromptKind::SystemDeniedNotice) {
        message.appendff("{} asked for your {}, but the system does not let this terminal use it. Allow it in the system settings.", site, device);
    } else if (request.name == Web::Permissions::PermissionName::Notifications) {
        message.appendff("{} wants to show you notifications.", site);
    } else {
        message.appendff("{} wants to use your {}.", site, device);
        // With several cameras, the one it gets. The page can offer the others.
        for (auto const& offered : request.devices) {
            if (offered.is_default)
                message.appendff("\n{}", offered.label);
        }
    }
    m_dialog = TETRON_DIALOG_PERMISSION;
    auto token = ByteString::number(prompt.token);
    tetron_ui_dialog(m_ui, m_id, TETRON_DIALOG_PERMISSION, message.to_byte_string().characters(), token.characters());
    did_show_permission_prompt(request);
}

void TetronView::answer_permission(i32 answer, StringView token)
{
    // An answer to a prompt that is gone, or covered by a dialog of the page
    // since, decides nothing.
    if (m_dialog != TETRON_DIALOG_PERMISSION || m_permission_prompts.is_empty() || ByteString::number(m_permission_prompts.first().token) != token)
        return;
    m_dialog = {};
    auto prompt = m_permission_prompts.take_first();
    auto outcome = Web::Permissions::PromptOutcome::Dismissed;
    if (answer == TETRON_PERMISSION_ONCE)
        outcome = Web::Permissions::PromptOutcome::AllowOnce;
    else if (answer == TETRON_PERMISSION_ALWAYS)
        outcome = Web::Permissions::PromptOutcome::AllowAlways;
    else if (answer == TETRON_PERMISSION_BLOCK)
        outcome = Web::Permissions::PromptOutcome::Block;
    prompt.on_outcome(outcome);
    show_next_permission_prompt();
}

void TetronView::send_capture()
{
    tetron_ui_capture(m_ui, m_id, m_camera_in_use, m_microphone_in_use, m_screen_shared);
}

void TetronView::request_screen()
{
    m_screen_request = m_next_permission_token++;
    m_screen_origin = url().origin();
    show_next_permission_prompt();
}

void TetronView::answer_screen(i32 answer, StringView token)
{
    if (!is_share_dialog(m_dialog) || !m_screen_request || ByteString::number(m_screen_request) != token)
        return;
    m_dialog = {};
    m_screen_request = 0;
    // Asked for one site, so only for that one.
    if ((answer != TETRON_SCREEN_TETRON_WM && answer != TETRON_SCREEN_WHOLE) || !url().origin().is_same_origin(m_screen_origin)) {
        run_javascript(ScreenShare::refuse("Permission denied"sv));
    } else if (!tetron_ui_screen_start(m_ui, m_id, static_cast<u32>(answer))) {
        run_javascript(ScreenShare::refuse("The screen is shared already"sv));
        tetron_ui_notice(m_ui, "the screen is shared already");
    } else {
        m_screen_shared = true;
        send_capture();
        // Asks the page once a second if it still uses the picture, also when
        // nothing changes on the desktop.
        m_screen_check = Core::Timer::create_repeating(AK::Duration::from_milliseconds(1000), [this] { push_screen(); });
        m_screen_check->start();
    }
    show_next_permission_prompt();
}

// A line of the desktop, or its end.
void TetronView::receive_screen(tetron_msg const& msg)
{
    if (!m_screen_shared)
        return;
    if (msg.a == 0) {
        if (msg.text) {
            auto notice = ByteString::formatted("sharing the screen: {}", msg.text);
            tetron_ui_notice(m_ui, notice.characters());
            // Still waiting for a first picture: the page learns why.
            run_javascript(ScreenShare::refuse(StringView { msg.text, strlen(msg.text) }));
        }
        stop_screen();
        return;
    }
    if (!msg.text)
        return;
    // A picture of the whole screen replaces one the page has not got yet.
    if (StringView { msg.text, strlen(msg.text) }.starts_with("{\"t\":\"jpeg\""sv)) {
        m_screen_lines.clear();
        m_screen_lines_size = 0;
    }
    m_screen_lines.append(msg.text);
    m_screen_lines_size += m_screen_lines.last().length();
    // A page that has not drawn for this long does not draw any more.
    if (m_screen_lines_size > 16 * MiB) {
        tetron_ui_notice(m_ui, "sharing the screen: the page does not answer, stopped");
        stop_screen();
        return;
    }
    if (!m_screen_push_in_flight)
        push_screen();
}

// What has come since the page drew the last time, all at once.
void TetronView::push_screen()
{
    if (!m_screen_shared || m_screen_push_in_flight)
        return;
    m_screen_push_in_flight = true;
    js_console_input(ScreenShare::push(m_screen_lines));
    m_screen_lines.clear();
    m_screen_lines_size = 0;
}

bool TetronView::take_screen_state(WebView::DebuggerValue const& result)
{
    if (result.type != WebView::DebuggerValueType::String)
        return false;
    auto text = result.text.to_utf8();
    if (!text.bytes_as_string_view().starts_with(ScreenShare::state_marker))
        return false;
    m_screen_push_in_flight = false;
    if (!m_screen_shared)
        return true;
    if (text.bytes_as_string_view().substring_view(ScreenShare::state_marker.length()) != "1"sv)
        stop_screen();
    else if (!m_screen_lines.is_empty())
        push_screen();
    return true;
}

// The end, whoever wants it: the user, the page, the stream, another page.
void TetronView::stop_screen()
{
    if (m_screen_request) {
        m_screen_request = 0;
        if (is_share_dialog(m_dialog)) {
            m_dialog = {};
            tetron_ui_dialog(m_ui, m_id, TETRON_DIALOG_NONE, nullptr, nullptr);
            show_next_permission_prompt();
        }
    }
    if (!m_screen_shared)
        return;
    m_screen_shared = false;
    m_screen_check = nullptr;
    m_screen_lines.clear();
    m_screen_lines_size = 0;
    m_screen_push_in_flight = false;
    tetron_ui_screen_stop(m_ui, m_id);
    run_javascript(ScreenShare::end());
    send_capture();
}

// The list of a <select>, flattened: a group is its heading, then its options.
void TetronView::open_select(Gfx::IntPoint position, Vector<Web::HTML::SelectItem> const& items)
{
    Vector<ByteString> labels;
    Vector<tetron_select_item> list;
    auto option = [&](Web::HTML::SelectItemOption const& item, u32 flags) {
        labels.append(item.label.to_utf8().to_byte_string());
        flags |= (item.selected ? TETRON_SELECT_SELECTED : 0) | (item.disabled ? TETRON_SELECT_DISABLED : 0);
        list.append({ nullptr, item.id, flags });
    };
    for (auto const& item : items) {
        item.visit(
            [&](Web::HTML::SelectItemOption const& item) { option(item, 0); },
            [&](Web::HTML::SelectItemOptionGroup const& group) {
                labels.append(group.label.to_utf8().to_byte_string());
                list.append({ nullptr, 0, TETRON_SELECT_GROUP });
                for (auto const& item : group.items)
                    option(item, TETRON_SELECT_IN_GROUP);
            },
            [&](Web::HTML::SelectItemSeparator const&) {
                labels.append({});
                list.append({ nullptr, 0, TETRON_SELECT_SEPARATOR });
            });
    }
    // Labels are all appended first: the vector may move them while it grows.
    for (size_t i = 0; i < list.size(); ++i)
        list[i].label = labels[i].characters();
    trace(MUST(String::formatted("select list, {} items at {},{}", list.size(), position.x(), position.y())));
    tetron_ui_select(m_ui, m_id, position.x(), position.y(), list.data(), list.size());
}

// A picture of the whole page, saved to the downloads directory. The view
// paints at a few device pixels per cell, too few for a picture: the page is
// painted once at one device pixel per CSS pixel (the same layout), as a
// desktop browser at 100%, and the viewport goes back after.
void TetronView::take_page_screenshot()
{
    if (m_screenshot_pending)
        return;
    m_screenshot_pending = true;
    double ratio = 1.0;
    auto size = ui_viewport(m_ui, ratio);
    ratio *= page_zoom(ratio);
    m_device_pixel_ratio = 1.0;
    reset_viewport_size({ max(1, static_cast<int>(size.width().value() / ratio)), max(1, static_cast<int>(size.height().value() / ratio)) });
    auto done = [weak_this = make_weak_ptr<TetronView>()] {
        if (!weak_this)
            return;
        weak_this->m_screenshot_pending = false;
        weak_this->apply_viewport();
    };
    take_screenshot(ScreenshotType::Full)
        ->when_resolved([this, done](auto const& path) {
            tetron_ui_notice(m_ui, ByteString::formatted("screenshot saved to {}", path).characters());
            done();
        })
        .when_rejected([this, done](auto const& error) {
            tetron_ui_notice(m_ui, ByteString::formatted("screenshot failed: {}", error).characters());
            done();
        });
}

void TetronView::send_page_state()
{
    auto url = this->url().serialize().to_byte_string();
    bool back = !session_history_traversal_items(-1).is_empty();
    bool forward = !session_history_traversal_items(1).is_empty();
    tetron_ui_page_state(m_ui, m_id, url.characters(), m_title.characters(), m_loading, back, forward);
}

// Runs a script in the page and in its frames, and the frames in those.
// `body` sees `document`, `window` and the window's own constructors of the
// document it runs for (a style sheet, for one, belongs to the document it was
// made for). A frame of another site can not be reached from the page; its
// `contentDocument` is null.
static String script_for_all_documents(StringView body)
{
    return MUST(String::formatted(
        "(()=>{{const run=window=>{{const document=window.document,CSSStyleSheet=window.CSSStyleSheet,MutationObserver=window.MutationObserver,"
        "addEventListener=window.addEventListener.bind(window),getComputedStyle=window.getComputedStyle.bind(window);{}}};"
        "const walk=w=>{{try{{run(w)}}catch(e){{}}"
        "for(const f of w.document.querySelectorAll('iframe,frame')){{let d=null;try{{d=f.contentDocument}}catch(e){{}}"
        "if(d&&d.defaultView)walk(d.defaultView)}}}};walk(window)}})()",
        body));
}

// Elements drawn with an icon font: a name such as "mic" or a character of
// private use that only that font shows as a picture. They keep their font, and
// media_script reports them as icons. Known by the class names the fonts'
// makers give: Google (Material Icons, Symbols), Font Awesome, Bootstrap.
static constexpr StringView icon_font_elements = "[class*=material-icons],[class*=material-symbols],[class*=google-symbols],.fa,.fas,.far,.fab,.fa-solid,.fa-regular,.fa-brands,.bi,.glyphicon"sv;

// The cell font stylesheet: every element in a monospace font whose advance is
// one cell and whose line height is one row, so text laid out by the page
// lands exactly on terminal cells (tetron-browser's Carbonyl did the same in a
// Chromium patch). Injected as a constructed stylesheet, which sites' content
// security policies do not block, once per document; another page zoom changes the
// sheet, because letters stay one cell wide whatever a CSS pixel is.
void TetronView::apply_cell_fonts()
{
    if (!tetron_ui_cell_fonts(m_ui) || m_device_pixel_ratio <= 0)
        return;
    // A cell is cell_pixels() device pixels; in CSS pixels that is divided by the ratio.
    auto [cw, ch] = cell_pixels();
    double cell_width = cw / m_device_pixel_ratio;
    double cell_height = ch / m_device_pixel_ratio;
    // Monospace fonts advance about 0.6 em per character.
    double font_size = cell_width / 0.6;
    auto script = MUST(String::formatted(
        "const key='{:.2f} {:.2f}',old=document.__tetronCellFonts;if(old&&old.key===key)return;"
        "const s=old?old.sheet:new CSSStyleSheet(),n=':not({})';document.__tetronCellFonts={{key,sheet:s}};s.replaceSync('*'+n+',*'+n+'::before,*'+n+'::after{{"
        "font-family:monospace!important;font-size:{:.2f}px!important;line-height:{:.2f}px!important;"
        "letter-spacing:0!important;word-spacing:0!important}}');"
        "if(!old)document.adoptedStyleSheets=[...document.adoptedStyleSheets,s];",
        font_size, cell_height, icon_font_elements, font_size, cell_height));
    run_javascript(script_for_all_documents(script.bytes_as_string_view()));

    // Boxes the page made just large enough for its own, smaller letters:
    // - Tabs of a fixed width in a row, with text that can not wrap: widened to
    //   their text, or each tab's name runs into the next. (Text in a submenu
    //   of the tab does not count.) Not if that takes another row, and not in
    //   a flex row: such pages often measure and arrange their tabs themselves.
    // - A table in a box with a height in pixels in its own style, where the
    //   text is already higher than the box: its short cells stay on one line,
    //   also those filled in later, so no more of it than needed is written
    //   over what follows. The box does not grow: that would move the page, and
    //   old menu libraries (YUI 2) place their menus by fixed distances.
    // Again when the page adds elements, at most twice a second.
    auto fit = MUST(String::formatted(
        "const key='{:.2f} {:.2f}',old=document.__tetronFit;if(old&&old.key===key)return;"
        "let C={:.2f},L={:.2f};if(old){{old.key=key;old.fit(C,L);return}}"
        "const num=v=>parseFloat(v)||0;"
        // The right and bottom end of the text in an element, as laid out in it.
        "const extent=e=>{{let right=-1e9,bottom=-1e9,high=0,pad=0;const w=document.createTreeWalker(e,4);"
        "for(let n;n=w.nextNode();){{if(!n.data.trim())continue;let p=n.parentElement,out=false;"
        "for(let q=p;q&&q!==e;q=q.parentElement)if(/^(absolute|fixed)$/.test(getComputedStyle(q).position)){{out=true;break}}"
        "if(out)continue;const g=document.createRange();g.selectNodeContents(n);const r=g.getBoundingClientRect();"
        "if(!r.width||!r.height)continue;"
        "if(r.right>right){{right=r.right;pad=p===e?0:num(getComputedStyle(p).paddingRight)}}"
        "bottom=Math.max(bottom,r.bottom);high=Math.max(high,r.height)}}return {{right,bottom,high,pad}}}};"
        "const extra=(c,a,b)=>c.boxSizing==='border-box'?0:num(c['padding'+a])+num(c['padding'+b])+num(c['border'+a+'Width'])+num(c['border'+b+'Width']);"
        "let t=0;const f=()=>{{t=0;"
        "const rows=new Map();for(const e of document.querySelectorAll('li,[role=tab],[role=menuitem]')){{"
        "const c=getComputedStyle(e);if(c.overflowX!=='visible'||(c.float==='none'&&c.display!=='inline-block'))continue;"
        "const r=e.getBoundingClientRect();if(!r.width||r.width<3*C)continue;"
        "const x=extent(e);if(x.right<=r.right-C/2||x.high>1.5*L)continue;"
        "const p=e.parentElement;if(!rows.has(p))rows.set(p,[]);"
        "rows.get(p).push([e,Math.ceil(x.right-r.left+Math.max(x.pad,C)-extra(c,'Left','Right'))])}}"
        "const lines=p=>new Set([...p.children].map(e=>Math.round(e.getBoundingClientRect().top))).size;"
        "for(const [p,tabs] of rows){{const n=lines(p),was=tabs.map(([e])=>e.style.minWidth);"
        "for(const [e,w] of tabs)e.style.setProperty('min-width',w+'px','important');"
        "const undo=lines(p)>n;if(undo)tabs.forEach(([e],k)=>{{e.style.minWidth=was[k]}});"
        "if({})console.log('debug-fit: '+(undo?'undone ':'widened ')+tabs.map(([e,w])=>e.className+' '+e.textContent.trim().slice(0,20)+' '+w).join('; '))}}"
        "for(const e of document.querySelectorAll('[style*=\"height\"]')){{"
        "if(!/px$/.test(e.style.height))continue;"
        "const c=getComputedStyle(e);if(c.overflowY!=='visible'||/^(absolute|fixed)$/.test(c.position))continue;"
        "const r=e.getBoundingClientRect();if(!r.height||r.height<L)continue;"
        "if(extent(e).bottom<=r.bottom+2)continue;"
        "for(const d of e.querySelectorAll('td,th'))if(d.textContent.trim().length<=30)d.style.setProperty('white-space','nowrap','important');"
        "}}}};"
        "document.__tetronFit={{key,fit:(c,l)=>{{C=c;L=l;f()}}}};"
        "f();new MutationObserver(()=>{{if(!t)t=setTimeout(f,500)}}).observe(document,{{childList:true,subtree:true}});",
        // TETRON_DEBUG_FIT: log the tabs widened, for debugging.
        cell_width, cell_height, cell_width, cell_height, getenv("TETRON_DEBUG_FIT") ? 1 : 0));
    run_javascript(script_for_all_documents(fit.bytes_as_string_view()));
}

// Marks the UI reads from the frame, in backgrounds no page uses. Find in
// page: the current match (see tetron_ui_find_result), so the UI can tell it
// from the other matches, which it marks itself. Selection: text and
// background in one color, so every pixel of a selected cell shows it; the UI
// draws the selected characters highlighted. Once per document.
void TetronView::apply_mark_styles()
{
    run_javascript(script_for_all_documents("if(document.__tetronMarks)return;document.__tetronMarks=1;"
                   "const s=new CSSStyleSheet();s.replaceSync('::search-text:current{background-color:#ff00ff!important}"
                   "::selection{background-color:#00ff80!important;color:#00ff80!important}');"
                                            "document.adoptedStyleSheets=[...document.adoptedStyleSheets,s];"sv));
}

// The view of an image opened by its own address. The engine makes a page with
// the image shrunk to the window; this adds the way to its full size and
// closer, as other browsers do:
// - a click switches between fitted and full size, at the place clicked
// - + and - zoom, 0 fits, 1 is full size; Ctrl and the wheel zoom too, where
//   the terminal passes that on
// - dragging and the arrow keys move the picture (the wheel scrolls anyway)
// The title says the size and the zoom. Full size is one image pixel for one
// CSS pixel, which is one pixel of the terminal. Once per document; the answer
// starts with a marker and says whether the tab shows an image.
// (SVG images are documents of their own, not in an img: they are left alone.)
static constexpr StringView image_script = R"~~~((FULL=>{const M='\u0001tetron-image ',d=document,e=d.body&&d.body.firstElementChild;
if(!/^image\//.test(d.contentType)||!e||e.localName!=='img')return M+'0';
if(d.__tetronImage)return M+'1';d.__tetronImage=1;
let zoom=0;
const MOST=16,W=()=>e.naturalWidth,H=()=>e.naturalHeight,room=()=>Math.min(innerWidth/W(),innerHeight/H()),fit=()=>Math.min(1,room()),now=()=>zoom||fit();
let name='image';if(/^(https?|file):$/.test(location.protocol)){name=location.pathname.split('/').pop()||name;try{name=decodeURIComponent(name)}catch(x){}}
const title=()=>{if(W())d.title=name+' ('+W()+'×'+H()+') '+Math.round(now()*100)+'%'};
const show=(z,x=innerWidth/2,y=innerHeight/2)=>{if(!W())return;const at=(p,a,n)=>Math.min(1,Math.max(0,(p-a)/n)),s=e.style,b=e.getBoundingClientRect(),X=at(x,b.left,b.width),Y=at(y,b.top,b.height);
zoom=z;s.maxWidth=z?'none':'100vw';s.maxHeight=z?'none':'100vh';s.width=z?W()*z+'px':'';s.height=z?H()*z+'px':'';
const c=e.getBoundingClientRect();scrollBy(c.left+X*c.width-x,c.top+Y*c.height-y);title()};
const step=(f,x,y)=>{const o=now();let z=o*f;if((o<.999&&z>1)||(o>1.001&&z<1))z=1;show(z<=fit()*1.001?0:Math.min(z,MOST),x,y)};
const full=()=>fit()<1?1:room()>1.2?Math.min(room(),MOST):2;
let from=null,last=null,moved=false;
addEventListener('mousedown',v=>{if(v.button)return;from=last=[v.clientX,v.clientY];moved=false;v.preventDefault()});
addEventListener('mousemove',v=>{if(!from)return;if(!(v.buttons&1)){from=null;return}
if(!moved&&Math.hypot(v.clientX-from[0],v.clientY-from[1])<12)return;moved=true;scrollBy(last[0]-v.clientX,last[1]-v.clientY);last=[v.clientX,v.clientY]});
addEventListener('mouseup',()=>{from=null});
addEventListener('dragstart',v=>v.preventDefault());
e.addEventListener('click',v=>{if(moved||v.button)return;zoom?show(0):show(full(),v.clientX,v.clientY)});
addEventListener('wheel',v=>{if(!v.ctrlKey||!v.deltaY)return;v.preventDefault();step(v.deltaY<0?1.25:.8,v.clientX,v.clientY)},{passive:false});
addEventListener('keydown',v=>{if(v.ctrlKey||v.altKey||v.metaKey)return;const w=innerWidth/8,h=innerHeight/8,
go={'+':()=>step(1.25),'=':()=>step(1.25),'-':()=>step(.8),'_':()=>step(.8),'0':()=>show(0),'1':()=>show(1),
ArrowLeft:()=>scrollBy(-w,0),ArrowRight:()=>scrollBy(w,0),ArrowUp:()=>scrollBy(0,-h),ArrowDown:()=>scrollBy(0,h)}[v.key];if(go){v.preventDefault();go()}});
addEventListener('resize',title);
const start=()=>{FULL&&fit()<1?show(1):title()};W()?start():e.addEventListener('load',start,{once:true});
return M+'1'})(@FULL@))~~~"sv;

void TetronView::apply_image_view()
{
    js_console_input(MUST(MUST(String::from_utf8(image_script)).replace("@FULL@"sv, m_image_full_size ? "true"sv : "false"sv, ReplaceMode::FirstOnly)));
}

bool TetronView::take_image_view(WebView::DebuggerValue const& result)
{
    if (result.type != WebView::DebuggerValueType::String)
        return false;
    auto text = result.text.to_utf8();
    auto marker = "\x01tetron-image "sv;
    if (!text.bytes_as_string_view().starts_with(marker))
        return false;
    bool image = text.bytes_as_string_view().ends_with('1');
    if (image != m_shows_image) {
        m_shows_image = image;
        tetron_ui_image_page(m_ui, m_id, image);
        if (m_zoom_percent != 100)
            apply_viewport();
    }
    return true;
}

// Device pixels per terminal cell, from the UI.
TetronView::CellPixels TetronView::cell_pixels() const
{
    u32 width = 2, height = 4;
    tetron_ui_cell_pixels(m_ui, &width, &height);
    return { static_cast<int>(max(width, 1u)), static_cast<int>(max(height, 1u)) };
}

// Pictures on the page, for Kitty graphics: img, video, canvas, svg and iframe
// elements, and elements with an inline background image (video posters,
// hero banners), that are visible in the viewport, as "x,y,w,h,kind,id;..." in CSS
// pixels. Video, canvas and decorative images (alt="") are not in the
// accessibility tree, so the page is asked directly. Each element keeps an id
// for the life of the document (a WeakMap), so the UI can tell a picture that
// moved from a new one.
//
// Characters of an icon font (icon_font_elements) are icons too. Their text is
// a name for the font, not for people: marked so, it is not shown as text.
//
// Small ones are icons (kind 5), as are small elements an icon is drawn on
// with CSS: a background or mask image of the element or its ::before/::after.
// An icon counts only where a click would hit it or an element near it in the
// page (a transparent checkbox over a menu button), so that covered ones are
// not shown. Icons come last: the UI takes a limited number.
//
// Kind 100 is no picture but a box drawn over the page, such as an open menu or
// a header that stays in place: positioned, on top at most of five points, and
// with a background. send_text() leaves out the text it covers.
//
// Kind 101 is a text field; its id is how far in from the left its text starts
// (border and padding), for send_text().
//
// A frame (iframe, frame) whose document the page can reach is looked into, and
// what it shows is cut to its box. One of another site is a picture as a whole.
static constexpr StringView media_script = R"~~~((()=>{const top=document;if(!top.__tetronMedia){top.__tetronMedia=new WeakMap();top.__tetronMediaNext=0;}
const ICONS='@ICONS@',ids=top.__tetronMedia,out=[],icons=[],over=[];
const opaque=c=>{const m=/^rgba?\(([^)]*)\)$/.exec(c),a=m?m[1].split(/[ ,/]+/)[3]:1;return c!=='transparent'&&(a===undefined||parseFloat(a)>=0.5)};
const covers=(d,w,e,r)=>{let n=0;for(const [x,y] of [[.5,.5],[.1,.2],[.9,.2],[.1,.8],[.9,.8]]){
let h=d.elementFromPoint(r.left+r.width*x,r.top+r.height*y);if(!h||!e.contains(h))continue;
for(;h;h=h===e?null:h.parentElement){const b=w.getComputedStyle(h);if(opaque(b.backgroundColor)||b.backgroundImage!=='none'){n++;break}}}
return n>=3};
const scan=(d,X,Y,clip)=>{const w=d.defaultView,W=w.innerWidth,H=w.innerHeight,getComputedStyle=w.getComputedStyle.bind(w);
const add=(e,r,k)=>{let id=ids.get(e);if(!id){id=++top.__tetronMediaNext;ids.set(e,id);}
const l=Math.max(r.left+X,clip[0]),t=Math.max(r.top+Y,clip[1]),R=Math.min(r.right+X,clip[2]),B=Math.min(r.bottom+Y,clip[3]);
if(R-l<1||B-t<1)return;
(k===5?icons:out).push(Math.round(l)+','+Math.round(t)+','+Math.round(R-l)+','+Math.round(B-t)+','+k+','+id);};
const small=r=>r.width<=48&&r.height<=48;
const hit=(e,r)=>{const h=d.elementFromPoint(r.left+r.width/2,r.top+r.height/2),g=e.parentElement&&e.parentElement.parentElement;
return !h||e.contains(h)||h.contains(e)||!!(g&&g!==d.body&&g.contains(h))};
const url=s=>s&&s.includes('url(');
const drawn=s=>url(s.backgroundImage)||url(s.maskImage)||url(s.webkitMaskImage);
for(const e of d.querySelectorAll('img,video,canvas,svg,iframe,frame,[style*="background-image"]')){
const r=e.getBoundingClientRect(),t=e.localName,frame=t==='iframe'||t==='frame',m=frame?32:4;
if(r.width<m||r.height<m||r.bottom<=0||r.right<=0||r.top>=H||r.left>=W)continue;
if(t==='svg'&&e.parentElement&&e.parentElement.closest('svg'))continue;
if(t==='img'&&e.complete&&e.naturalWidth===0)continue;
if(!/^(img|video|canvas|svg|i?frame)$/.test(t)&&!e.style.backgroundImage.includes('url('))continue;
const cs=getComputedStyle(e);
if(cs.visibility!=='visible'||cs.opacity==='0')continue;
if(frame){let c=null;try{c=e.contentDocument}catch(x){}
if(c&&c.defaultView){const p=v=>parseFloat(v)||0,x=r.left+e.clientLeft+p(cs.paddingLeft)+X,y=r.top+e.clientTop+p(cs.paddingTop)+Y;
scan(c,x,y,[Math.max(x,clip[0]),Math.max(y,clip[1]),Math.min(x+c.defaultView.innerWidth,clip[2]),Math.min(y+c.defaultView.innerHeight,clip[3])]);continue;}}
const k=t==='video'?1:t==='canvas'?2:t==='svg'?3:frame?4:0;
add(e,r,(k===0||k===3)&&small(r)?5:k);}
for(const e of d.body?d.body.getElementsByTagName('*'):[]){
const t=e.localName;if(/^(img|video|canvas|svg|i?frame)$/.test(t)||e.closest('svg'))continue;
const r=e.getBoundingClientRect();
if(r.width<8||r.height<8||r.bottom<=0||r.right<=0||r.top>=H||r.left>=W)continue;
const cs=getComputedStyle(e);
if(/^(absolute|fixed|sticky)$/.test(cs.position)&&r.width*r.height<0.6*innerWidth*innerHeight&&covers(d,w,e,r))over.push([r.left+X,r.top+Y,r.width,r.height].map(Math.round)+',100,0');
if(t==='input'||t==='textarea')over.push([r.left+X,r.top+Y,r.width,r.height].map(Math.round)+',101,'+Math.round(e.clientLeft+(parseFloat(cs.paddingLeft)||0)));
if(!small(r))continue;
if(e.matches(ICONS)){if(cs.visibility==='visible'&&cs.opacity!=='0'&&hit(e,r)){if(!e.hasAttribute('aria-hidden'))e.setAttribute('aria-hidden','true');add(e,r,5)}continue}
if(cs.visibility!=='visible'||cs.opacity==='0')continue;
if(!(drawn(cs)||['::before','::after'].some(p=>{const s=getComputedStyle(e,p);return s.content!=='none'&&drawn(s)}))||!hit(e,r))continue;
add(e,r,5);}};
scan(document,0,0,[-1e9,-1e9,1e9,1e9]);
return out.concat(icons,over).join(';');})())~~~"sv;

void TetronView::request_media()
{
    // (Without Kitty graphics too: the boxes over the page matter to the text.)
    if (m_media_in_flight)
        return;
    m_media_in_flight = true;
    static auto const script = MUST(MUST(String::from_utf8(media_script)).replace("@ICONS@"sv, icon_font_elements, ReplaceMode::FirstOnly));
    js_console_input(script);
}

// The page source as the server sent it: the page's address fetched again
// (from the cache, with the page's cookies), as other browsers do for view
// source. Where that fails (a policy blocks it, a page from a form post, a
// file the page can not read), the document as it is now. The answer starts
// with a marker, so it is told from the media script's.
static constexpr StringView source_script = R"~~~((()=>{let t=null;try{const x=new XMLHttpRequest();x.open('GET',location.href,false);x.send();if(x.status<400&&x.responseText)t=x.responseText}catch(e){}
if(t===null){const d=document.doctype;t=(d?'<!DOCTYPE '+d.name+'>\n':'')+document.documentElement.outerHTML}
return '\u0001tetron-source\n'+t})())~~~"sv;

// A local file is read here: a page can not fetch file: addresses, and the
// document is not the file (Markdown is shown as the page made from it).
static Optional<ByteString> local_file_source(URL::URL const& url)
{
    if (url.scheme() != "file"sv)
        return {};
    auto path = url.file_path();
    if (struct stat st; ::stat(path.characters(), &st) != 0 || !S_ISREG(st.st_mode))
        return {};
    auto file = Core::File::open(path, Core::File::OpenMode::Read);
    if (file.is_error())
        return {};
    auto bytes = file.value()->read_until_eof();
    if (bytes.is_error())
        return {};
    return ByteString { bytes.value().bytes() };
}

void TetronView::request_source()
{
    if (auto source = local_file_source(url()); source.has_value()) {
        tetron_ui_source(m_ui, m_id, source->characters());
        return;
    }
    js_console_input(MUST(String::from_utf8(source_script)));
}

bool TetronView::take_source(WebView::DebuggerValue const& result)
{
    if (result.type != WebView::DebuggerValueType::String)
        return false;
    auto text = result.text.to_utf8();
    auto marker = "\x01tetron-source\n"sv;
    if (!text.bytes_as_string_view().starts_with(marker))
        return false;
    auto source = ByteString { text.bytes_as_string_view().substring_view(marker.length()) };
    tetron_ui_source(m_ui, m_id, source.characters());
    return true;
}

// What can be clicked on screen, for link labels: links, buttons, form fields
// and elements the page gave such a role or a click handler attribute, also in
// open shadow trees and in frames the page can reach. R is the device pixel
// ratio. The answer has a line "x,y,w,h,url" for each, in device pixels.
//
// An element counts if a click reaches it: point() looks for a device pixel
// (clicks are sent in whole ones) where the element, or something in it, is on
// top, in its document and in those its frame is in. That leaves out what is
// covered, hidden or scrolled away. Only one label for a link with a button in
// it, and none for a box with a tabindex around other links.
//
// The elements stay in document.__tetronLinks until the next list. A pick looks
// for the point again (link_click_script), so that a page that moved meanwhile
// is clicked at the right place, or not at all.
static constexpr StringView links_script = R"~~~((R=>{const out=[],list=[];document.__tetronLinks=list;
const strong='a[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable=""],[contenteditable=true],'+
['button','link','tab','menuitem','menuitemcheckbox','menuitemradio','checkbox','radio','switch','option','combobox','textbox','searchbox'].map(r=>'[role='+r+']').join(',');
const weak='label,[onclick],[tabindex]:not([tabindex="-1"])';
const inside=(h,e)=>{for(;h;h=h.assignedSlot||h.parentNode||h.host)if(h===e)return true;return false};
const place=c=>{if(!c.frame)return [0,0,[0,0,innerWidth,innerHeight]];
const [X,Y,k]=place(c.parent),f=c.frame,r=f.getBoundingClientRect(),s=c.parent.doc.defaultView.getComputedStyle(f),p=v=>parseFloat(v)||0;
const x=X+r.left+f.clientLeft+p(s.paddingLeft),y=Y+r.top+f.clientTop+p(s.paddingTop),w=c.doc.defaultView;
return [x,y,[Math.max(x,k[0]),Math.max(y,k[1]),Math.min(x+w.innerWidth,k[2]),Math.min(y+w.innerHeight,k[3])]]};
const reaches=(c,x,y)=>{for(;c.frame;c=c.parent){const [X,Y]=place(c.parent);if(c.parent.root.elementFromPoint(x-X,y-Y)!==c.frame)return false}return true};
const point=(c,e,at)=>{const [X,Y,k]=at||place(c),find=rects=>{for(const r of rects){
const l=Math.max(r.left+X,k[0]),t=Math.max(r.top+Y,k[1]),q=Math.min(r.right+X,k[2]),b=Math.min(r.bottom+Y,k[3]);
const x0=Math.ceil(l*R),x1=Math.ceil(q*R)-1,y0=Math.ceil(t*R),y1=Math.ceil(b*R)-1;if(x1<x0||y1<y0)continue;
const x=(x0+x1)>>1,y=(y0+y1)>>1;
for(const [a,o] of [[x,y],[x0,y],[x1,y],[x,y0],[x,y1]]){const h=c.root.elementFromPoint(a/R-X,o/R-Y);
if(h&&inside(h,e)&&reaches(c,a/R,o/R))return {x:a,y:o,box:[l*R,t*R,(q-l)*R,(b-t)*R].map(Math.round)}}}return null};
return find(e.getClientRects())||find([...e.querySelectorAll('img,svg,video,canvas')].slice(0,4).map(i=>i.getBoundingClientRect()))};
const scan=c=>{const at=place(c);for(const e of c.root.querySelectorAll('*')){if(list.length>=1000)return;
if(e.shadowRoot)scan({...c,root:e.shadowRoot});
const t=e.localName;if(t==='iframe'||t==='frame'){let d=null;try{d=e.contentDocument}catch(x){}
if(d&&d.defaultView)scan({doc:d,root:d,frame:e,parent:c});continue}
const s=e.matches(strong);if(!s&&!e.matches(weak)||e.disabled||e.getAttribute('aria-disabled')==='true')continue;
if(e.parentElement&&e.parentElement.closest('a[href],button'))continue;
if(t==='label'){if(!e.control||point(c,e.control,at))continue}else if(!s&&e.querySelector(strong))continue;
const p=point(c,e,at);if(!p)continue;
const own=c.doc.defaultView.location.protocol,web=typeof e.href==='string'&&t==='a'&&(/^https?:$/.test(e.protocol)||e.protocol==='file:'&&own==='file:');
list.push(()=>e.isConnected?point(c,e):null);out.push(p.box.join(',')+','+(web?e.href:''))}};
scan({doc:document,root:document});
return '\u0001tetron-links\n'+out.join('\n')})~~~"sv;

static constexpr StringView link_click_script = R"~~~((i=>{const l=document.__tetronLinks,p=l&&l[i]&&l[i]();
return '\u0001tetron-link-point\n'+(p?p.x+','+p.y:'')})~~~"sv;

void TetronView::request_links()
{
    js_console_input(MUST(String::formatted("{})({})", links_script, m_device_pixel_ratio)));
}

void TetronView::request_link_click(i32 index)
{
    js_console_input(MUST(String::formatted("{})({})", link_click_script, index)));
}

// The page's answer to either script. False: it is for another one.
bool TetronView::take_links(WebView::DebuggerValue const& result)
{
    if (result.type != WebView::DebuggerValueType::String)
        return false;
    auto text = result.text.to_utf8();
    auto answer = text.bytes_as_string_view();
    auto links_marker = "\x01tetron-links\n"sv;
    auto point_marker = "\x01tetron-link-point\n"sv;

    if (answer.starts_with(links_marker)) {
        Vector<ByteString> urls;
        Vector<tetron_link> links;
        for (auto line : answer.substring_view(links_marker.length()).split_view('\n')) {
            // Four numbers; the rest is the address, which may have commas.
            i32 box[4] {};
            bool valid = true;
            for (auto& number : box) {
                auto comma = line.find(',');
                auto value = comma.has_value() ? line.substring_view(0, *comma).to_number<i32>() : Optional<i32> {};
                if (!value.has_value()) {
                    valid = false;
                    break;
                }
                number = *value;
                line = line.substring_view(*comma + 1);
            }
            if (!valid)
                continue;
            urls.append(line);
            links.append({ box[0], box[1], box[2], box[3], nullptr });
        }
        // The addresses are all appended first: the vector may move them.
        for (size_t i = 0; i < links.size(); ++i)
            links[i].url = urls[i].is_empty() ? nullptr : urls[i].characters();
        tetron_ui_links(m_ui, m_id, links.data(), links.size());
        return true;
    }

    if (!answer.starts_with(point_marker))
        return false;
    auto parts = answer.substring_view(point_marker.length()).split_view(',');
    auto x = parts.size() == 2 ? parts[0].to_number<i32>() : Optional<i32> {};
    auto y = parts.size() == 2 ? parts[1].to_number<i32>() : Optional<i32> {};
    if (!x.has_value() || !y.has_value()) {
        tetron_ui_notice(m_ui, "that link is no longer there");
        return true;
    }
    // A click as the mouse makes it: the page can not tell them apart.
    if (m_active) {
        tetron_msg msg {};
        msg.x = *x;
        msg.y = *y;
        msg.kind = TETRON_MSG_MOUSE_MOVE;
        handle_message(msg);
        msg.a = TETRON_BUTTON_LEFT;
        msg.kind = TETRON_MSG_MOUSE_DOWN;
        handle_message(msg);
        msg.kind = TETRON_MSG_MOUSE_UP;
        handle_message(msg);
    }
    return true;
}

// The search box has autofocus, but the engine acts on that some time after the
// page has loaded: keys sent at once could come first and be lost.
void TetronView::request_start_focus()
{
    m_waiting_keys = Vector<tetron_msg> {};
    js_console_input("(()=>{const e=document.querySelector('[autofocus]');if(e)e.focus();return '\\u0001tetron-start-focus'})()"_string);
}

bool TetronView::take_start_focus(WebView::DebuggerValue const& result)
{
    if (result.type != WebView::DebuggerValueType::String || result.text.to_utf8() != "\x01tetron-start-focus"sv)
        return false;
    auto keys = exchange(m_waiting_keys, {});
    if (keys.has_value()) {
        for (auto const& key : *keys)
            handle_message(key);
    }
    return true;
}

// <input type=file>: a dialog with a path field in the UI. The message
// says what the page accepts; the UI does not filter by it, as a desktop
// file dialog offers "All files" too.
void TetronView::open_file_picker(Web::HTML::FileFilter const& filter, bool multiple)
{
    Vector<ByteString> accepts;
    for (auto const& entry : filter.filters) {
        entry.visit(
            [&](Web::HTML::FileFilter::FileType type) {
                accepts.append(type == Web::HTML::FileFilter::FileType::Audio ? "audio" : type == Web::HTML::FileFilter::FileType::Image ? "images" : "videos");
            },
            [&](Web::HTML::FileFilter::MimeType const& mime) { accepts.append(mime.value.to_utf8().to_byte_string()); },
            [&](Web::HTML::FileFilter::Extension const& extension) { accepts.append(ByteString::formatted(".{}", extension.value.to_utf8())); });
    }
    StringBuilder message;
    message.append(multiple ? "Upload files: type their paths, separated by spaces (* and ? match several)."sv : "Upload a file: type its path."sv);
    if (!accepts.is_empty())
        message.appendff("\nThe page asks for {}.", ByteString::join(", "sv, accepts));
    message.append("\nTab completes; ~ is your home folder."sv);
    auto kind = multiple ? TETRON_DIALOG_FILES : TETRON_DIALOG_FILE;
    show_dialog(kind, message.to_byte_string(), nullptr);
}

// The UI's answer: absolute paths, one per line. A file that can not be read
// now is left out, with a notice.
Vector<Web::HTML::SelectedFile> TetronView::read_selected_files(StringView paths)
{
    Vector<Web::HTML::SelectedFile> files;
    for (auto path : paths.split_view('\n')) {
        if (auto file = WebView::create_selected_file(path); file.is_error())
            tetron_ui_notice(m_ui, ByteString::formatted("cannot read {}: {}", path, file.error()).characters());
        else
            files.append(file.release_value());
    }
    return files;
}

// The page's answer to media_script.
void TetronView::take_media(WebView::DebuggerValue const& result)
{
    trace("media received"sv);
    m_media_in_flight = false;
    m_media.clear();
    m_covering_boxes.clear();
    m_field_insets.clear();
    if (result.type == WebView::DebuggerValueType::String) {
        auto text = result.text.to_utf8();
        for (auto item : text.bytes_as_string_view().split_view(';')) {
            auto parts = item.split_view(',');
            if (parts.size() != 6)
                continue;
            auto number = [&](size_t i) { return parts[i].to_number<i32>().value_or(0); };
            if (number(4) == 100) {
                m_covering_boxes.append({ number(0), number(1), number(2), number(3) });
                continue;
            }
            if (number(4) == 101) {
                m_field_insets.append({ { number(0), number(1), number(2), number(3) }, number(5) });
                continue;
            }
            m_media.append({ number(0), number(1), number(2), number(3), static_cast<u32>(number(4)), static_cast<u32>(number(5)) });
        }
    }
    deliver_when_ready();
}

void TetronView::send_media()
{
    if (!m_active || !tetron_ui_images(m_ui))
        return;
    double ratio = m_device_pixel_ratio;
    Vector<tetron_media_rect> rects;
    rects.ensure_capacity(m_media.size());
    for (auto const& m : m_media) {
        tetron_media_rect r {};
        r.x = static_cast<i32>(m.x * ratio);
        r.y = static_cast<i32>(m.y * ratio);
        r.w = static_cast<i32>(m.w * ratio);
        r.h = static_cast<i32>(m.h * ratio);
        r.kind = m.kind;
        r.id = m.id;
        rects.append(r);
    }
    tetron_ui_page_media(m_ui, m_id, rects.data(), rects.size());
}

// The tree (and the media list, with Kitty graphics) of the waiting frame are
// in: frame, pictures and text go to the UI together.
void TetronView::deliver_when_ready()
{
    if (m_tree_in_flight || m_media_in_flight)
        return;
    trace("deliver"sv);
    m_frame_timeout->stop();
    send_media();
    deliver_frame();
    send_text();
    if (m_newest_frame.has_value())
        request_text_for_frame();
}

// Placeholders as names: the accessibility tree has no placeholder, and
// Ladybird's accessible name does not fall back to it (HTML-AAM says it
// should), so an empty search box would show no hint. This gives every
// field that has a placeholder and no other name an aria-label with the
// placeholder text; send_text() shows an empty field's name dimmed. Fields
// added later (most search boxes are) are caught by a mutation observer,
// throttled to one pass per half second. Remove once Ladybird does this.
void TetronView::apply_placeholder_names()
{
    // What the tree lacks is handed to it as a control's accessible name,
    // through aria-labelledby on a hidden element of ours: it wins over a
    // <label>, which aria-label does not in Ladybird. A control the page names
    // itself (aria-label, aria-labelledby) is left alone.
    //
    // - A field with a placeholder is named by it, so the empty field shows it.
    // - Controls whose text the tree lacks: an input button (button, submit,
    //   reset) has no text leaf; a file, date, time or color input is not in
    //   the tree at all (role=button brings it in); a <select> has no text for
    //   its choice.
    // - Radio buttons, checkboxes and switches: a glyph for their state, as
    //   their pixels are a blot at cell size. Only for one that is seen:
    //   itself, or (made transparent) as the empty drawing beside it. A hidden
    //   checkbox that only opens a menu gets none.
    //
    // Names to draw start with U+2063 (invisible separator): send_text() draws
    // only those. They follow the value on change and input events, and new
    // controls through a MutationObserver.
    run_javascript(script_for_all_documents(
        "if(document.__tetronControls)return;document.__tetronControls=1;const M='⁣';"
        "const q='input,textarea,select:not([multiple])';"
        "const ids=new Map();"
        "const name=(e,v)=>{let id=ids.get(v);if(!id){id='tetron-n'+ids.size;const s=document.createElement('span');"
        "s.id=id;s.textContent=v;s.style.display='none';document.documentElement.append(s);ids.set(v,id)}"
        "if(e.getAttribute('aria-labelledby')!==id)e.setAttribute('aria-labelledby',id)};"
        "const small=e=>{const r=e.getBoundingClientRect();return r.width>=8&&r.width<=40&&r.height>=8&&r.height<=40};"
        "const toggle=e=>{const s=e.nextElementSibling;if(!small(e)||(getComputedStyle(e).opacity==='0'&&!(s&&small(s)&&!s.textContent.trim())))return '';"
        "return e.type==='radio'?(e.checked?'◉':'○'):(e.checked?'☑':'☐')};"
        "const text=e=>{if(e.localName==='select'){const o=e.selectedOptions[0];return o?M+o.label+' ▾':''}"
        "const t=e.type;if(t==='radio'||t==='checkbox'){const g=toggle(e);return g&&M+g}"
        "if(t==='file'){const n=e.files?e.files.length:0;"
        "return M+'Browse… '+(n===0?(e.multiple?'No files selected.':'No file selected.'):n===1?e.files[0].name:n+' files selected.')}"
        "if(t==='submit'||t==='reset')return M+(e.value||(t==='submit'?'Submit':'Reset'));"
        "const f0={date:'yyyy-mm-dd',time:'--:--','datetime-local':'yyyy-mm-dd --:--',month:'yyyy-mm',week:'yyyy-Www'};"
        "if(t in f0||t==='button'||t==='color'){const v=e.value||f0[t];return v&&M+v}"
        "return e.placeholder||''};"
        "let t=0;const f=()=>{t=0;for(const e of document.querySelectorAll(q)){"
        "if(e.hasAttribute('aria-label')||(e.getAttribute('aria-labelledby')||'tetron-n').indexOf('tetron-n')!==0)continue;"
        "const v=text(e);if(!v)continue;name(e,v);"
        "if(/^(file|date|time|datetime-local|month|week|color)$/.test(e.type)&&!e.hasAttribute('role'))e.setAttribute('role','button')}};"
        "f();addEventListener('change',f,true);addEventListener('input',f,true);"
        "new MutationObserver(()=>{if(!t)t=setTimeout(f,500)})"
        ".observe(document,{childList:true,subtree:true});"sv));
}

void TetronView::did_visit_page(URL::URL const& url, Optional<String> const& title, WebView::HistoryVisitTransition transition)
{
    if (auto* history = History::store(); history && is_private() == WebView::IsPrivate::No)
        history->record_visit(url, title, UnixDateTime::now(), transition);
}

void TetronView::did_change_visited_page_title(URL::URL const& url, String const& title)
{
    if (auto* history = History::store(); history && is_private() == WebView::IsPrivate::No)
        history->update_title(url, title);
}

void TetronView::did_request_context_menu(WebView::ContextMenuRequest request)
{
    if (!m_active)
        return;
    tetron_context_menu menu {};
    menu.x = request.widget_position.x();
    menu.y = request.widget_position.y();
    switch (request.kind) {
    case WebView::ContextMenuKind::Page:
        menu.kind = TETRON_MENU_PAGE;
        break;
    case WebView::ContextMenuKind::Link:
        menu.kind = TETRON_MENU_LINK;
        break;
    case WebView::ContextMenuKind::Image:
        menu.kind = TETRON_MENU_IMAGE;
        break;
    case WebView::ContextMenuKind::Media:
        menu.kind = TETRON_MENU_MEDIA;
        break;
    }
    // Strings stay alive for the call; the UI copies them.
    ByteString link, image, selected;
    if (request.link_navigation.has_value())
        link = request.link_navigation->url.serialize().to_byte_string();
    else if (request.kind == WebView::ContextMenuKind::Link && request.navigation.has_value())
        link = request.navigation->url.serialize().to_byte_string();
    if (request.kind == WebView::ContextMenuKind::Image && request.navigation.has_value())
        image = request.navigation->url.serialize().to_byte_string();
    m_menu_image_url = image;
    m_menu_image_mime_type = request.kind == WebView::ContextMenuKind::Image ? request.image_mime_type : Optional<String> {};
    if (request.media.has_value()) {
        auto const& media = *request.media;
        if (media.media_url.has_value())
            image = media.media_url->serialize().to_byte_string();
        menu.media_flags = (media.is_video ? TETRON_MENU_MEDIA_VIDEO : 0)
            | (media.is_playing ? TETRON_MENU_MEDIA_PLAYING : 0)
            | (media.is_muted ? TETRON_MENU_MEDIA_MUTED : 0)
            | (media.has_user_agent_controls ? TETRON_MENU_MEDIA_CONTROLS : 0)
            | (media.is_looping ? TETRON_MENU_MEDIA_LOOPING : 0);
    }
    if (request.selected_text.has_value())
        selected = request.selected_text->to_byte_string();
    menu.link_url = link.is_empty() ? nullptr : link.characters();
    menu.image_url = image.is_empty() ? nullptr : image.characters();
    menu.selected_text = selected.is_empty() ? nullptr : selected.characters();
    menu.editable = request.is_editable;
    tetron_ui_context_menu(m_ui, m_id, &menu);
}

// Ladybird's download_url names the file after the URL's last path segment and
// adds an extension only when given the image's type, else "download". Here an
// image from the last context menu gets its type, and one whose URL has no name
// (data:, blob:, a path ending in /) gets image-YYYYMMDD-HHMMSS.
void TetronView::save_to_downloads(URL::URL const& url)
{
    auto name = url.has_an_opaque_path() ? ByteString {} : url.basename();
    Optional<String> mime;
    if (url.serialize().to_byte_string() == m_menu_image_url)
        mime = m_menu_image_mime_type;
    if (mime.has_value() && name.is_empty()) {
        char stamp[32];
        auto t = time(nullptr);
        struct tm tm;
        localtime_r(&t, &tm);
        strftime(stamp, sizeof stamp, "image-%Y%m%d-%H%M%S", &tm);
        name = stamp;
    }
    // A data: URL carries the file; RequestServer does not fetch data: URLs,
    // so it is decoded and written here.
    Optional<Web::Fetch::Infrastructure::DataURL> data;
    if (url.scheme() == "data"sv) {
        auto decoded = Web::Fetch::Infrastructure::process_data_url(url);
        if (decoded.is_error()) {
            WebView::Application::the().display_error_dialog("Unable to read the data: URL"sv);
            return;
        }
        data = decoded.release_value();
        if (!mime.has_value())
            mime = data->mime_type.essence();
    }
    if (mime.has_value())
        name = WebView::image_filename_with_extension(move(name), *mime);
    auto path = WebView::Application::the().default_path_for_downloaded_file(name);
    if (path.is_error())
        return;
    if (!data.has_value()) {
        WebView::Application::the().file_downloader().download_file(is_private(), url, path.release_value(), WebView::FileDownloader::MayReplaceDestination::No);
        return;
    }
    auto saved = [&]() -> ErrorOr<void> {
        auto file = TRY(Core::File::open(path.value().string(), Core::File::OpenMode::Write | Core::File::OpenMode::MustBeNew));
        return file->write_until_depleted(data->body.bytes());
    }();
    if (saved.is_error())
        WebView::Application::the().display_error_dialog(ByteString::formatted("Unable to save {}: {}", path.value(), saved.error()));
    else
        WebView::Application::the().display_download_confirmation_dialog(path.value().basename(), path.value());
}

void TetronView::set_active(bool active)
{
    m_active = active;
    set_system_visibility_state(active ? Web::HTML::VisibilityState::Visible : Web::HTML::VisibilityState::Hidden);
    if (!active)
        return;
    // Show this tab now: its state, its current frame and text.
    send_page_state();
    mark_moving();
    m_last_frame_hash = 0;
    send_frame();
    schedule_text_request();
}

void TetronView::schedule_text_request()
{
    // At most one request per timer period: a page that presents frames all
    // the time (animation, smooth scrolling) still gets its text refreshed.
    if (!m_text_request_timer->is_active())
        m_text_request_timer->start();
}

// "#rrggbb", "rgb(...)" or "rgba(...)" to 0xRRGGBB; transparent or unknown gives `fallback`.
static u32 parse_color(String const& text, u32 fallback)
{
    auto color = Gfx::Color::from_string(text);
    if (!color.has_value() || color->alpha() < 128)
        return fallback;
    return (color->red() << 16) | (color->green() << 8) | color->blue();
}

// WCAG contrast ratio of two 0xRRGGBB colors: 1 (same) to 21 (black on white).
static double contrast_ratio(u32 a, u32 b)
{
    auto luminance = [](u32 rgb) {
        auto channel = [](u32 c) {
            double v = c / 255.0;
            return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4);
        };
        return 0.2126 * channel((rgb >> 16) & 0xff) + 0.7152 * channel((rgb >> 8) & 0xff) + 0.0722 * channel(rgb & 0xff);
    };
    auto la = luminance(a), lb = luminance(b);
    return (max(la, lb) + 0.05) / (min(la, lb) + 0.05);
}

// The start of a control's name set by apply_placeholder_names(): U+2063.
static constexpr StringView control_mark = "\xe2\x81\xa3"sv;

// A tree node id and its depth, for the walk in send_text().
struct pair_t {
    i64 id;
    int depth;
};

// What an element does to the text in it (engine-patches/
// visible-text-in-accessibility-tree.patch, enum TreeClipping).
enum : int {
    CLIPPING_CLIPS = 1,
    CLIPPING_CONTAINS_ABSOLUTE = 2,
    CLIPPING_ABSOLUTE = 4,
    CLIPPING_FIXED = 8,
    CLIPPING_ONLY = 16,
};

static int clipping_of(WebView::AccessibilityNodeData const& node)
{
    return node.hierarchical_level < 0 ? -node.hierarchical_level : 0;
}

void TetronView::send_text()
{
    Vector<tetron_text_char> chars;
    double ratio = m_device_pixel_ratio;

    // Overlays: previews, dialogs and menus are usually boxes added to the
    // page body after the main content: two or three levels below the
    // document, narrower than the viewport and smaller than most of it. Such a box hides the text
    // listed before it inside its bounds (the accessibility tree has no paint
    // order, and the pixels can not tell covered text from the overlay's own).
    struct Overlay {
        i64 id;
        size_t order;
        Gfx::IntRect bounds;
        // A popup (listbox, menu, dialog, tooltip) hides all other text in
        // its box, before or after it in the tree: a search box's
        // suggestions sit in the header, above content that comes later.
        bool popup { false };
    };
    Vector<Overlay> overlays;
    // The boxes the page says are drawn over it (media_script), with their
    // nodes in the tree: those with the same bounds.
    struct CoveringBox {
        Gfx::IntRect bounds;
        Vector<i64> nodes;
    };
    Vector<CoveringBox> covering;
    for (auto const& box : m_covering_boxes)
        covering.append({ box, {} });
    HashMap<i64, size_t> order;
    // Form fields with text in them (input, textarea): the tree gives the
    // value but no text leaf for it (the text lives in the field's shadow
    // tree), so without this typed text would be pixels only, unreadable.
    Vector<i64> fields;
    {
        auto viewport = viewport_size();
        double viewport_area = (viewport.width().value() / ratio) * (viewport.height().value() / ratio);
        Vector<pair_t> stack;
        if (auto const* root = m_tree.root())
            stack.append({ root->id, 0 });
        while (!stack.is_empty()) {
            auto [id, depth] = stack.take_last();
            auto const* n = m_tree.node(id);
            if (!n)
                continue;
            order.set(id, order.size());
            for (auto& box : covering) {
                auto b = m_tree.bounds_in_viewport(*n);
                if (abs(b.x() - box.bounds.x()) <= 1 && abs(b.y() - box.bounds.y()) <= 1 && abs(b.width() - box.bounds.width()) <= 2 && abs(b.height() - box.bounds.height()) <= 2)
                    box.nodes.append(id);
            }
            if (getenv("TETRON_DEBUG_NODES"))
                warnln("debug-node: role {} name '{}' value '{}' children {} editable {} bounds {}", n->role, n->name, n->details->value, n->child_ids.size(), n->is_editable, m_tree.bounds_in_viewport(*n));
            // An empty editable field with no content of its own shows its
            // name, dimmed, where a browser shows the placeholder: the tree
            // has no placeholder, but the name falls back to it.
            if (n->is_editable && getenv("TETRON_DEBUG_FIELDS"))
                warnln("debug-field: role {} name '{}' value '{}' children {} bounds {}", n->role, n->name, n->details->value, n->child_ids.size(), m_tree.bounds_in_viewport(*n));
            bool shows_name = n->is_editable && n->details->value.is_empty() && n->child_ids.is_empty() && !n->name.is_empty();
            // A control labelled by apply_placeholder_names() (marked name).
            // (A <select> has its options as children.)
            shows_name |= (n->child_ids.is_empty() || n->role == "combobox"sv) && n->name.bytes_as_string_view().starts_with(control_mark);
            // The field with the text cursor, also when it is empty.
            bool has_caret = n->is_editable && n->child_ids.is_empty() && n->caret_offset >= 0;
            if ((!n->details->value.is_empty() || shows_name || has_caret) && n->role != "text leaf"sv && !m_tree.bounds_in_viewport(*n).is_empty())
                fields.append(id);
            // A full-width band (a header, an app shell whose content flows
            // past it) is not an overlay; previews and dialogs are narrower.
            auto area = static_cast<double>(m_tree.bounds_in_viewport(*n).width()) * m_tree.bounds_in_viewport(*n).height();
            bool narrow = m_tree.bounds_in_viewport(*n).width() < 0.8 * (viewport.width().value() / ratio);
            bool popup_role = n->role == "listbox"sv || n->role == "menu"sv || n->role == "dialog"sv
                || n->role == "alertdialog"sv || n->role == "tooltip"sv;
            // A node that is there only for what it cuts off is no level of its own.
            bool only_clips = clipping_of(*n) & CLIPPING_ONLY;
            if (!only_clips && area > 0 && area < 0.6 * viewport_area && narrow) {
                if (popup_role)
                    overlays.append({ id, order.size() - 1, m_tree.bounds_in_viewport(*n), true });
                else if (depth == 2 || depth == 3)
                    overlays.append({ id, order.size() - 1, m_tree.bounds_in_viewport(*n), false });
            }
            for (size_t i = n->child_ids.size(); i > 0; --i)
                stack.append({ n->child_ids[i - 1], only_clips ? depth : depth + 1 });
        }
    }
    auto is_inside = [&](i64 id, i64 ancestor) {
        for (auto const* n = m_tree.node(id); n; n = m_tree.node(n->parent_id)) {
            if (n->id == ancestor)
                return true;
        }
        return false;
    };

    // Splits those boxes for a node: `own`, the ones it is in, where it is on
    // top, and `over`, the ones that cover it. (A box with no node in the tree
    // is left out, as its own text could not be told.)
    struct BoxesOfNode {
        Vector<Gfx::IntRect> own;
        Vector<Gfx::IntRect> over;
        bool shows_at(Gfx::IntPoint point) const
        {
            return any_of(own, [&](auto const& box) { return box.contains(point); });
        }
        bool covered_at(Gfx::IntPoint point) const
        {
            return own.is_empty() && any_of(over, [&](auto const& box) { return box.contains(point); });
        }
        // Whether a box over the line starting at `point` ends in the row of
        // cells at `row_top`, and has enough of it: half, or a quarter for a
        // tall box (a menu, not a badge that touches the line next to it). Not
        // for a band as wide as the page (`widest` is the limit): the line below
        // a banner that is always there would never be seen.
        bool ends_over(Gfx::IntPoint point, double row_top, double row_height, double widest) const
        {
            return own.is_empty() && any_of(over, [&](auto const& box) {
                double part = box.height() >= 3 * row_height ? 0.25 : 0.5;
                return box.width() < widest && box.contains(point) && box.bottom() > row_top + part * row_height;
            });
        }
    };
    // TETRON_DEBUG_BOXES: log the boxes on top, for debugging.
    if (getenv("TETRON_DEBUG_BOXES")) {
        for (auto const& box : covering) {
            StringBuilder nodes;
            for (auto node : box.nodes)
                nodes.appendff("{} '{}', ", m_tree.node(node)->role, m_tree.node(node)->name);
            warnln("debug-box: {} nodes: {}", box.bounds, nodes.string_view());
        }
    }
    auto boxes_of = [&](i64 id) {
        BoxesOfNode boxes;
        for (auto const& box : covering) {
            if (box.nodes.is_empty())
                continue;
            bool inside = any_of(box.nodes, [&](i64 node) { return is_inside(id, node); });
            (inside ? boxes.own : boxes.over).append(box.bounds);
        }
        return boxes;
    };

    int row_height = cell_pixels().height;
    for (auto id : m_tree.text_leaves_in_order()) {
        auto const* node = m_tree.node(id);
        if (!node || node->text_geometry->character_count() == 0)
            continue;
        // Text for screen readers only: visually hidden by clipping it, or an
        // element around it, to a pixel or so.
        // (A zero-size box is an element without a box of its own, such as
        // display: contents, not a hidden one.)
        auto is_tiny = [](Gfx::IntRect const& r) {
            return r.width() > 0 && r.height() > 0 && (r.width() <= 2 || r.height() <= 2);
        };
        auto is_hidden = [&] {
            int depth = 0;
            for (auto const* n = node; n && depth < 4; n = m_tree.node(n->parent_id), ++depth) {
                if (is_tiny(m_tree.bounds_in_viewport(*n)))
                    return true;
            }
            return false;
        };
        if (is_hidden())
            continue;
        // A textarea's initial text is a text leaf of it too; the field's
        // value (sent below) is what it shows now.
        if (auto const* parent = m_tree.node(node->parent_id); parent && fields.contains_slow(parent->id))
            continue;

        // TETRON_DEBUG_TEXT=word: log text leaves containing it, for debugging.
        if (auto const* word = getenv("TETRON_DEBUG_TEXT"); word && node->name.bytes_as_string_view().contains(StringView { word, strlen(word) })) {
            StringBuilder chain;
            for (auto const* n = m_tree.node(node->parent_id); n; n = m_tree.node(n->parent_id))
                chain.appendff("{}{} ", n->role, m_tree.bounds_in_viewport(*n));
            auto const& geometry = *node->text_geometry;
            warnln("debug-text: '{}' color '{}' background '{}' bounds {} first {} last {} breaks {} | {}", node->name, node->text_style->color, node->text_style->background_color, m_tree.bounds_in_viewport(*node), geometry.character_offset(0), geometry.character_offset(geometry.character_count() - 1), node->text_geometry->line_break_character_offsets(), chain.string_view());
        }
        // Style: color and background come with the text leaf. A link is an
        // ancestor with role "link".
        u32 fg = parse_color(node->text_style->color, 0x000000);
        u32 bg = parse_color(node->text_style->background_color, TETRON_NO_BG);
        // The tree gives a translucent background without its alpha (a faint
        // rgba(0, 0, 0, 0.09) highlight comes as #000000): text that would be
        // unreadable on the color given takes the page's own pixels instead.
        if (bg != TETRON_NO_BG && contrast_ratio(fg, bg) < 1.5)
            bg = TETRON_NO_BG;
        u32 flags = 0;
        if (node->text_style->font_weight.to_number<int>().value_or(400) >= 600)
            flags |= TETRON_TEXT_BOLD;
        if (node->text_style->font_style != "normal"sv && !node->text_style->font_style.is_empty())
            flags |= TETRON_TEXT_ITALIC;
        if (node->text_style->text_decoration.contains("underline"sv))
            flags |= TETRON_TEXT_UNDERLINE;
        for (auto const* up = m_tree.node(node->parent_id); up; up = m_tree.node(up->parent_id)) {
            if (up->role == "link"sv) {
                flags |= TETRON_TEXT_LINK;
                break;
            }
        }

        // Text in a frame shows only inside the frame's box: what is scrolled
        // out of it must not be drawn over the page around it.
        Optional<Gfx::IntRect> frame_box;
        for (auto const* up = m_tree.node(node->parent_id); up; up = m_tree.node(up->parent_id)) {
            if (up->role == "iframe"sv) {
                auto box = m_tree.bounds_in_viewport(*up);
                frame_box = frame_box.has_value() ? frame_box->intersected(box) : box;
            }
        }

        auto boxes = boxes_of(id);

        // The boxes that cut the text off: a scroll box, or one with overflow:
        // hidden. Something placed absolutely in a box further out is not cut
        // off by those in between, something fixed by none.
        Vector<Gfx::IntRect> clips;
        {
            bool to_container = false;
            bool none = false;
            for (auto const* up = m_tree.node(node->parent_id); up; up = m_tree.node(up->parent_id)) {
                if (up->role == "iframe"sv)
                    to_container = none = false;
                auto clipping = clipping_of(*up);
                if (clipping & CLIPPING_CONTAINS_ABSOLUTE)
                    to_container = false;
                if ((clipping & CLIPPING_CLIPS) && !to_container && !none)
                    clips.append(m_tree.bounds_in_viewport(*up));
                to_container |= (clipping & CLIPPING_ABSOLUTE) != 0;
                none |= (clipping & CLIPPING_FIXED) != 0;
            }
        }
        // Cell fonts make lines higher and letters wider than the page meant:
        // a box for one line keeps a line that sticks out, and a narrow one, a
        // button, what is too long for it.
        double cell_width = cell_pixels().width / ratio;
        auto cut_off = [&](Gfx::IntPoint at, int line_start, int line_height) {
            return any_of(clips, [&](auto const& box) {
                double room = box.height() < 2 * line_height ? line_height / 2.0 : 0;
                if (at.y() < box.top() - room || at.y() >= box.bottom() + room || at.x() < box.left() - cell_width / 2)
                    return true;
                return (box.width() < 12 * cell_width ? line_start : at.x()) >= box.right();
            });
        };
        Optional<size_t> started_line;
        int line_start = 0;

        // One entry per character, at bounds + the character's offset, in
        // device pixels. The line height is the height of the line it is on.
        size_t index = 0;
        size_t line = 0;
        bool previous_was_space = true;
        bool truncated = false;
        Optional<Gfx::IntPoint> ellipsis_at;
        Optional<Gfx::IntPoint> last_offset;
        int last_advance = 0;
        auto const& breaks = node->text_geometry->line_break_character_offsets();
        for (auto code_point : Utf8View { node->name.bytes_as_string_view() }) {
            if (index >= node->text_geometry->character_count())
                break;
            while (line + 1 < breaks.size() && static_cast<size_t>(breaks[line + 1]) <= index)
                ++line;
            auto offset = node->text_geometry->character_offset(index++);
            // Characters the page did not lay out (cut off by text-overflow:
            // ellipsis, for one) come with offset (0,0) once the text has
            // advanced past its start. (Before that, (0,0) is the real
            // position: leading whitespace takes no width.) Drop them, and
            // show the ellipsis where the page draws it.
            if (offset == Gfx::IntPoint {} && last_offset.has_value()) {
                if (!truncated) {
                    truncated = true;
                    ellipsis_at = Gfx::IntPoint { last_offset->x() + last_advance, last_offset->y() };
                }
                continue;
            }
            if (offset != Gfx::IntPoint {}) {
                if (last_offset.has_value() && offset.y() == last_offset->y() && offset.x() > last_offset->x())
                    last_advance = offset.x() - last_offset->x();
                last_offset = offset;
            }
            // Whitespace: the tree has the source text, so a newline or tab
            // is a space, and a run of whitespace is one space (as the page
            // shows it). Spaces are sent: the UI keeps them between words.
            bool is_space = code_point == ' ' || code_point == '\n' || code_point == '\t' || code_point == '\r';
            if (is_space && previous_was_space)
                continue;
            previous_was_space = is_space;
            if (is_space)
                code_point = ' ';
            int line_height = line < node->text_geometry->line_heights().size() ? node->text_geometry->line_heights()[line] : m_tree.bounds_in_viewport(*node).height();

            Gfx::IntPoint position { m_tree.bounds_in_viewport(*node).x() + offset.x(), m_tree.bounds_in_viewport(*node).y() + offset.y() + line_height / 2 };
            if (frame_box.has_value() && !frame_box->contains(position))
                continue;
            if (started_line != line) {
                started_line = line;
                line_start = position.x();
            }
            if (cut_off(position, line_start, line_height))
                continue;
            if (boxes.covered_at(position))
                continue;
            // A line partly under the bottom of such a box, its middle just
            // below it, goes to the row of cells the box ends in: hidden too, as
            // it would be written over the box.
            int line_top = m_tree.bounds_in_viewport(*node).y() + offset.y();
            int device_middle = static_cast<int>(line_top * ratio) + static_cast<int>(line_height * ratio) / 2;
            if (device_middle >= 0 && boxes.ends_over({ position.x(), line_top }, device_middle / row_height * row_height / ratio, row_height / ratio, 0.8 * viewport_size().width().value() / ratio))
                continue;
            auto leaf_order = order.get(id).value_or(0);
            // Hidden: under a later overlay, or part of an overlay but outside
            // its box (overlays clip their content, like this preview's text).
            // Not for text in a box the page draws on top: a dropdown is outside
            // the menu entry it belongs to.
            bool hidden = !boxes.shows_at(position) && any_of(overlays, [&](auto const& overlay) {
                if (is_inside(id, overlay.id))
                    return !overlay.bounds.contains(position);
                if (overlay.popup)
                    return overlay.bounds.contains(position);
                return overlay.order > leaf_order && overlay.bounds.contains(position);
            });
            if (hidden)
                continue;

            tetron_text_char ch {};
            ch.x = static_cast<i32>((m_tree.bounds_in_viewport(*node).x() + offset.x()) * ratio);
            ch.y = static_cast<i32>((m_tree.bounds_in_viewport(*node).y() + offset.y()) * ratio);
            ch.height = max(1, static_cast<i32>(line_height * ratio));
            ch.fg = fg;
            ch.bg = bg;
            ch.flags = flags;
            // One run per line of one text node: the UI keeps a run's
            // characters in consecutive cells.
            ch.run = static_cast<u32>(pair_int_hash(static_cast<u32>(id), static_cast<u32>(line)));
            StringBuilder builder;
            builder.append_code_point(code_point);
            auto utf8 = builder.string_view();
            memcpy(ch.text, utf8.characters_without_null_termination(), min(utf8.length(), sizeof(ch.text) - 1));
            // The text cursor in an editable element (contenteditable) is on
            // the character after it; after the last one, on a space there.
            auto caret = node->caret_offset;
            if (caret >= 0 && static_cast<size_t>(caret) == index - 1)
                ch.flags |= TETRON_TEXT_CARET;
            chars.append(ch);
            if (caret >= 0 && static_cast<size_t>(caret) >= node->text_geometry->character_count() && index == node->text_geometry->character_count()) {
                ch.x += last_advance > 0 ? static_cast<i32>(last_advance * ratio) : cell_pixels().width;
                ch.flags |= TETRON_TEXT_CARET;
                memset(ch.text, 0, sizeof(ch.text));
                ch.text[0] = ' ';
                chars.append(ch);
            }
        }
        if (ellipsis_at.has_value() && !chars.is_empty()) {
            auto ch = chars.last();
            ch.x = static_cast<i32>((m_tree.bounds_in_viewport(*node).x() + ellipsis_at->x()) * ratio);
            memset(ch.text, 0, sizeof(ch.text));
            memcpy(ch.text, "\xe2\x80\xa6", 3);
            chars.append(ch);
        }
    }

    // Field values: one row per line of the value, starting a cell in from
    // the field's left edge (about where its padding puts the text), the
    // rows centred in the field. The page lays the value out in cell fonts
    // too, so this lands on or next to the pixels of the same text. Text
    // wider than the field shows its end, where the caret usually is.
    auto [cw, ch_px] = cell_pixels();
    for (auto id : fields) {
        auto const* node = m_tree.node(id);
        if (!node)
            continue;
        // A field scrolled out of its frame is not shown.
        bool outside_frame = false;
        for (auto const* up = m_tree.node(node->parent_id); up && !outside_frame; up = m_tree.node(up->parent_id))
            outside_frame = up->role == "iframe"sv && !m_tree.bounds_in_viewport(*up).contains(m_tree.bounds_in_viewport(*node).center());
        if (outside_frame || boxes_of(id).covered_at(m_tree.bounds_in_viewport(*node).center()))
            continue;
        int left = static_cast<int>(m_tree.bounds_in_viewport(*node).x() * ratio);
        int width = static_cast<int>(m_tree.bounds_in_viewport(*node).width() * ratio);
        int top = static_cast<int>(m_tree.bounds_in_viewport(*node).y() * ratio);
        int height = static_cast<int>(m_tree.bounds_in_viewport(*node).height() * ratio);
        auto name = node->name.bytes_as_string_view();
        bool control = name.starts_with(control_mark);
        // A radio button, checkbox or switch: one glyph, over its box
        // (given to the UI as a square: a switch is wider than high).
        if (control && (node->role == "radio"sv || node->role == "checkbox"sv || node->role == "switch"sv)) {
            auto glyph = name.substring_view(control_mark.length());
            tetron_text_char ch {};
            ch.x = left;
            ch.height = max(1, max(width, height));
            ch.y = top - (ch.height - height) / 2;
            ch.bg = TETRON_NO_BG;
            ch.flags = TETRON_TEXT_TOGGLE;
            ch.run = static_cast<u32>(pair_int_hash(static_cast<u32>(id), 0x20000u));
            memcpy(ch.text, glyph.characters_without_null_termination(), min(glyph.length(), sizeof(ch.text) - 1));
            chars.append(ch);
            continue;
        }
        // Lower than a row: a <select> is a little, and a field without padding
        // can be by rounding, as its height is that of one line.
        if (width < 4 * cw || height < (control ? ch_px * 3 / 4 : ch_px / 2))
            continue;
        bool placeholder = node->details->value.is_empty() && !control;
        auto shown = control ? name.substring_view(control_mark.length()) : placeholder ? name : node->details->value.bytes_as_string_view();
        auto lines = shown.split_view('\n', SplitBehavior::KeepEmpty);
        if (placeholder && lines.size() > 1)
            lines.resize(1);
        int max_rows = max(1, height / ch_px);
        // The text starts a cell in, clear of the border; at the very edge in a
        // field without border and padding, and further in with a wide padding,
        // so that it lies on the page's own (and on a copy some pages keep
        // under the field, to show suggestions after it).
        int inset = cw;
        for (auto const& field : m_field_insets) {
            auto b = m_tree.bounds_in_viewport(*node);
            if (abs(b.x() - field.bounds.x()) <= 1 && abs(b.y() - field.bounds.y()) <= 1 && abs(b.width() - field.bounds.width()) <= 2 && abs(b.height() - field.bounds.height()) <= 2) {
                inset = field.inset == 0 ? 0 : max(cw, static_cast<int>(field.inset * ratio));
                break;
            }
        }
        int max_cols = max(1, (width - inset) / cw - 1);
        // A single line field: centred; a text area: from its top, past its
        // border and padding (about a quarter row).
        int rows = min(static_cast<int>(lines.size()), max_rows);
        int first_y = rows == 1 && height < 3 * ch_px ? top + (height - ch_px) / 2 : top + ch_px / 4;
        // The text cursor: its line and its place in that (-1: not here). An
        // empty field, which shows its hint or nothing, has it at the start.
        int caret_line = -1;
        int caret = node->is_editable && !control ? node->caret_offset : -1;
        if (caret >= 0 && node->details->value.is_empty())
            caret = 0;
        if (caret >= 0) {
            caret_line = 0;
            while (caret_line + 1 < static_cast<int>(lines.size())) {
                int length = static_cast<int>(Utf8View { lines[caret_line] }.length());
                if (caret <= length)
                    break;
                caret -= length + 1;
                ++caret_line;
            }
        }
        // More lines than rows: the one with the cursor shows.
        int first_line = max(0, caret_line - rows + 1);
        for (int r = 0; r < rows; ++r) {
            Vector<u32> code_points;
            for (auto cp : Utf8View { lines[first_line + r] })
                code_points.append(cp == '\t' || cp == '\r' ? ' ' : cp);
            int caret_here = first_line + r == caret_line ? min(caret, static_cast<int>(code_points.size())) : -1;
            // After the last character the cursor is on a space.
            if (caret_here == static_cast<int>(code_points.size()))
                code_points.append(' ');
            // A control's label: its start, centred as a button's label is;
            // a field's value: its end, where the caret usually is.
            size_t skip = 0;
            int x0 = left + inset;
            if (control) {
                code_points.resize(min(code_points.size(), static_cast<size_t>(max(1, width / cw - 1))));
                x0 = left + max(cw / 2, (width - static_cast<int>(code_points.size()) * cw) / 2);
            } else if (placeholder) {
                // A hint is read from its start.
                code_points.resize(min(code_points.size(), static_cast<size_t>(max(1, max_cols))));
            } else if (code_points.size() > static_cast<size_t>(max_cols)) {
                skip = code_points.size() - max_cols;
                // The cursor moved further left than that: from there on.
                if (caret_here >= 0)
                    skip = min(skip, static_cast<size_t>(caret_here));
                code_points.resize(min(code_points.size(), skip + max_cols));
            }
            for (size_t i = skip; i < code_points.size(); ++i) {
                tetron_text_char ch {};
                ch.x = x0 + static_cast<int>(i - skip) * cw;
                ch.y = first_y + r * ch_px;
                ch.height = ch_px;
                ch.fg = 0x000000;
                ch.bg = TETRON_NO_BG;
                ch.flags = TETRON_TEXT_FIELD | (placeholder ? TETRON_TEXT_DIM : 0) | (static_cast<int>(i) == caret_here ? TETRON_TEXT_CARET : 0);
                ch.run = static_cast<u32>(pair_int_hash(static_cast<u32>(id), 0x10000u + r));
                StringBuilder builder;
                builder.append_code_point(code_points[i]);
                auto utf8 = builder.string_view();
                memcpy(ch.text, utf8.characters_without_null_termination(), min(utf8.length(), sizeof(ch.text) - 1));
                chars.append(ch);
            }
        }
    }

    if (m_active)
        tetron_ui_page_text(m_ui, m_id, chars.data(), chars.size());
}

void TetronView::did_accept_presented_backing_store(i32, Gfx::IntRect)
{
    // Several presentations can arrive before the event loop is idle again:
    // take the latest one once.
    if (m_frame_scheduled || m_screenshot_pending)
        return;
    m_frame_scheduled = true;
    Core::deferred_invoke([weak_this = make_weak_ptr<TetronView>()] {
        if (!weak_this)
            return;
        weak_this->m_frame_scheduled = false;
        weak_this->send_frame();
    });
}

void TetronView::send_frame()
{
    // Frames in CPU memory are read directly. Frames in GPU memory (the
    // Compositor decides, even when asked for CPU memory) come as a snapshot
    // the Compositor reads back for us.
    if (auto frame = backing_stores().displayed_frame(); frame.has_value() && frame->shared_image_buffer) {
        if (auto bitmap = frame->shared_image_buffer->bitmap_if_present()) {
            take_bitmap(*bitmap);
            return;
        }
    }
    request_snapshot();
}

void TetronView::request_snapshot()
{
    if (m_snapshot_in_flight) {
        m_snapshot_wanted = true;
        return;
    }
    m_snapshot_in_flight = true;
    take_frame_snapshot([weak_this = make_weak_ptr<TetronView>()](Optional<Gfx::ShareableBitmap> snapshot) {
        if (!weak_this)
            return;
        weak_this->m_snapshot_in_flight = false;
        if (snapshot.has_value() && snapshot->is_valid())
            weak_this->take_bitmap(*snapshot->bitmap());
        if (exchange(weak_this->m_snapshot_wanted, false))
            weak_this->request_snapshot();
    });
}

i64 TetronView::now_ms()
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return static_cast<i64>(ts.tv_sec) * 1000 + ts.tv_nsec / 1000000;
}

// Something may move page content (input, scrolling, a resize, a new
// document, changed text): frames sync text and media for `ms` from now.
void TetronView::mark_moving(int ms)
{
    m_sync_until = max(m_sync_until, now_ms() + ms);
}

// A frame from Ladybird: copied as packed BGRA, dropped if its pixels did
// not change (the Compositor presents at the frame rate even when idle),
// else held until its text arrives.
void TetronView::take_bitmap(Gfx::Bitmap const& bitmap)
{
    auto size = bitmap.size();
    Frame frame { {}, size.width(), size.height() };
    frame.bgra.resize(size.width() * size.height() * 4);
    bool rgba = bitmap.format() == Gfx::BitmapFormat::RGBA8888;
    for (int y = 0; y < size.height(); ++y) {
        auto const* row = reinterpret_cast<u8 const*>(bitmap.scanline(y));
        auto* out = &frame.bgra[y * size.width() * 4];
        if (!rgba) {
            memcpy(out, row, size.width() * 4);
            continue;
        }
        for (int x = 0; x < size.width(); ++x) {
            out[x * 4 + 0] = row[x * 4 + 2];
            out[x * 4 + 1] = row[x * 4 + 1];
            out[x * 4 + 2] = row[x * 4 + 0];
            out[x * 4 + 3] = row[x * 4 + 3];
        }
    }
    // FNV-1a on 8-byte words: a byte at a time took a quarter of the UI's CPU
    // on a full screen video.
    u64 hash = 0xcbf29ce484222325ull;
    size_t n = frame.bgra.size(), i = 0;
    for (; i + 8 <= n; i += 8) {
        u64 word;
        memcpy(&word, &frame.bgra[i], 8);
        hash = (hash ^ word) * 0x100000001b3ull;
    }
    for (; i < n; ++i)
        hash = (hash ^ frame.bgra[i]) * 0x100000001b3ull;
    if (hash == m_last_frame_hash)
        return;
    m_last_frame_hash = hash;
    trace("frame changed"sv);
    m_newest_frame = move(frame);
    // Nothing moved since the last sync (a video or animation plays): the
    // frame goes out now with the text and media held; they are refreshed at
    // least twice a second.
    auto now = now_ms();
    if (now >= m_sync_until && now - m_last_sync < 500 && !m_tree_in_flight && !m_media_in_flight) {
        trace("deliver (held text)"sv);
        m_waiting_frame = m_newest_frame.release_value();
        deliver_frame();
        return;
    }
    request_text_for_frame();
}

// Ask for the text of the newest frame, one request at a time.
void TetronView::request_text_for_frame()
{
    if (m_tree_in_flight || m_media_in_flight || !m_newest_frame.has_value())
        return;
    m_waiting_frame = m_newest_frame.release_value();
    m_tree_in_flight = true;
    m_whole_tree_pending = true;
    m_last_sync = now_ms();
    trace("tree request (frame)"sv);
    request_accessibility_tree();
    request_media();
    m_frame_timeout->start();
}

void TetronView::deliver_frame()
{
    if (!m_waiting_frame.has_value())
        return;
    auto frame = m_waiting_frame.release_value();
    if (m_active)
        tetron_ui_frame(m_ui, m_id, frame.bgra.data(), frame.width, frame.height, frame.width * 4);
}

void TetronView::apply_viewport()
{
    mark_moving();
    double ratio = 1.0;
    auto size = ui_viewport(m_ui, ratio);
    m_device_pixel_ratio = ratio * page_zoom(ratio);
    reset_viewport_size(size);
}

// An image has a zoom of its own (image_script), where 100% is one image pixel
// for one terminal pixel: the zoom of the pages in the tab is not for it.
//
// The zoom used is the nearest one to the percentage where a row of the
// terminal is a whole number of CSS pixels (`ratio` is the one without zoom).
// The engine gives the places of text in whole CSS pixels: with rows of 12.8 of
// them, lines one row apart came out in the same row, or with a row between.
double TetronView::page_zoom(double ratio) const
{
    if (m_shows_image || m_zoom_percent == 100)
        return 1.0;
    double row = cell_pixels().height / ratio;
    return row / max(1.0, round(row * 100.0 / m_zoom_percent));
}

static KeyModifier modifiers(u32 bits)
{
    unsigned mods = KeyModifier::Mod_None;
    if (bits & TETRON_MOD_SHIFT)
        mods |= KeyModifier::Mod_Shift;
    if (bits & TETRON_MOD_ALT)
        mods |= KeyModifier::Mod_Alt;
    if (bits & TETRON_MOD_CTRL)
        mods |= KeyModifier::Mod_Ctrl;
    if (bits & TETRON_MOD_SUPER)
        mods |= KeyModifier::Mod_Super;
    return static_cast<KeyModifier>(mods);
}

static MouseButton button(i32 value)
{
    switch (value) {
    case TETRON_BUTTON_LEFT:
        return MouseButton::Primary;
    case TETRON_BUTTON_RIGHT:
        return MouseButton::Secondary;
    case TETRON_BUTTON_MIDDLE:
        return MouseButton::Middle;
    default:
        return MouseButton::None;
    }
}

// Ladybird key code and the code point to insert for a UI key message.
static KeyCode key_code(i32 key, u32 code_point)
{
    switch (key) {
    case TETRON_KEY_UP:
        return KeyCode::Key_Up;
    case TETRON_KEY_DOWN:
        return KeyCode::Key_Down;
    case TETRON_KEY_LEFT:
        return KeyCode::Key_Left;
    case TETRON_KEY_RIGHT:
        return KeyCode::Key_Right;
    case TETRON_KEY_BACKSPACE:
        return KeyCode::Key_Backspace;
    case TETRON_KEY_ENTER:
        return KeyCode::Key_Return;
    case TETRON_KEY_TAB:
        return KeyCode::Key_Tab;
    case TETRON_KEY_ESCAPE:
        return KeyCode::Key_Escape;
    case TETRON_KEY_DELETE:
        return KeyCode::Key_Delete;
    case TETRON_KEY_HOME:
        return KeyCode::Key_Home;
    case TETRON_KEY_END:
        return KeyCode::Key_End;
    case TETRON_KEY_PAGE_UP:
        return KeyCode::Key_PageUp;
    case TETRON_KEY_PAGE_DOWN:
        return KeyCode::Key_PageDown;
    default:
        if (key >= TETRON_KEY_F1 && key < TETRON_KEY_F1 + 12)
            return static_cast<KeyCode>(to_underlying(KeyCode::Key_F1) + (key - TETRON_KEY_F1));
        return Web::UIEvents::code_point_to_key_code(code_point);
    }
}

void TetronView::handle_message(tetron_msg const& msg)
{
    // (A key has no text pointer, so the message can be kept.)
    if (msg.kind == TETRON_MSG_KEY && m_waiting_keys.has_value()) {
        m_waiting_keys->append(msg);
        return;
    }
    // Input can move content (a wheel scrolls smoothly for a while).
    mark_moving();
    Gfx::IntPoint position { msg.x, msg.y };
    auto mouse = [&](Web::MouseEvent::Type type, MouseButton pressed, MouseButton held) {
        Web::MouseEvent event {};
        event.type = type;
        event.position = position.to_type<Web::DevicePixels>();
        event.screen_position = event.position;
        event.button = pressed;
        event.buttons = held;
        event.modifiers = modifiers(msg.modifiers);
        event.click_count = 1;
        enqueue_input_event(move(event));
    };

    // Input can scroll or change the page: refresh its text shortly after.
    if (msg.kind == TETRON_MSG_WHEEL || msg.kind == TETRON_MSG_KEY || msg.kind == TETRON_MSG_MOUSE_UP || msg.kind == TETRON_MSG_RESIZE || msg.kind == TETRON_MSG_FIND) {
        mark_moving();
        schedule_text_request();
    }

    switch (msg.kind) {
    case TETRON_MSG_FOCUS_START:
        request_start_focus();
        break;
    case TETRON_MSG_NAVIGATE:
        m_waiting_keys.clear();
        // Another address in the tab: an image there starts fitted again.
        m_image_full_size = false;
        if (auto url = WebView::sanitize_url(StringView { msg.text, strlen(msg.text) }, WebView::Application::settings().search_engine_settings().engine); url.has_value())
            load_from_browser_ui(*url);
        break;
    case TETRON_MSG_HISTORY:
        traverse_the_history_by_delta(msg.a);
        break;
    case TETRON_MSG_RELOAD:
        reload();
        break;
    case TETRON_MSG_STOP:
        stop_loading();
        break;
    case TETRON_MSG_KEY: {
        // Key events can not be copied: make the press and the release.
        auto code_point = static_cast<u32>(msg.a);
        auto key_event = [&](Web::KeyEvent::Type type) {
            Web::KeyEvent event {};
            event.type = type;
            event.key = key_code(msg.b, code_point);
            event.modifiers = modifiers(msg.modifiers);
            event.code_point = msg.b == TETRON_KEY_NONE ? code_point : 0;
            event.should_insert_text = type == Web::KeyEvent::Type::KeyDown && event.code_point != 0
                && !(msg.modifiers & (TETRON_MOD_CTRL | TETRON_MOD_ALT));
            return event;
        };
        enqueue_input_event(key_event(Web::KeyEvent::Type::KeyDown));
        enqueue_input_event(key_event(Web::KeyEvent::Type::KeyUp));
        break;
    }
    case TETRON_MSG_MOUSE_DOWN:
        mouse(Web::MouseEvent::Type::MouseDown, button(msg.a), button(msg.a));
        break;
    case TETRON_MSG_MOUSE_UP:
        mouse(Web::MouseEvent::Type::MouseUp, button(msg.a), MouseButton::None);
        break;
    case TETRON_MSG_MOUSE_MOVE:
        mouse(Web::MouseEvent::Type::MouseMove, MouseButton::None, button(msg.a));
        break;
    case TETRON_MSG_WHEEL: {
        trace("wheel"sv);
        Web::MouseEvent event {};
        event.type = Web::MouseEvent::Type::MouseWheel;
        event.position = position.to_type<Web::DevicePixels>();
        event.screen_position = event.position;
        event.modifiers = modifiers(msg.modifiers);
        event.wheel_delta_x = msg.a;
        event.wheel_delta_y = msg.b;
        event.wheel_tick_120ths_x = Web::wheel_tick_120ths_from_pixel_delta(event.wheel_delta_x, Web::WheelDeltaPrecision::Discrete);
        event.wheel_tick_120ths_y = Web::wheel_tick_120ths_from_pixel_delta(event.wheel_delta_y, Web::WheelDeltaPrecision::Discrete);
        event.wheel_delta_precision = Web::WheelDeltaPrecision::Discrete;
        enqueue_input_event(move(event));
        break;
    }
    case TETRON_MSG_PASTE:
        commit_text_from_input_method(Utf16String::from_utf8(StringView { msg.text, strlen(msg.text) }));
        break;
    case TETRON_MSG_RESIZE:
        apply_viewport();
        break;
    case TETRON_MSG_DOWNLOAD:
        // Saved with the page's session (cookies), to the downloads directory.
        if (auto url = URL::Parser::basic_parse(StringView { msg.text, strlen(msg.text) }); url.has_value())
            save_to_downloads(*url);
        break;
    case TETRON_MSG_MEDIA: {
        static constexpr WebView::ContextMenuMediaAction actions[] = {
            WebView::ContextMenuMediaAction::TogglePlay,
            WebView::ContextMenuMediaAction::ToggleMute,
            WebView::ContextMenuMediaAction::ToggleControls,
            WebView::ContextMenuMediaAction::ToggleLoop,
        };
        if (msg.a >= 0 && msg.a < 4)
            do_context_menu_media_action(actions[msg.a]);
        break;
    }
    case TETRON_MSG_DIALOG: {
        if (is_share_dialog(static_cast<u32>(msg.b))) {
            answer_screen(msg.a, StringView { msg.text ? msg.text : "", msg.text ? strlen(msg.text) : 0 });
            break;
        }
        if (msg.b == TETRON_DIALOG_PERMISSION) {
            answer_permission(msg.a, StringView { msg.text ? msg.text : "", msg.text ? strlen(msg.text) : 0 });
            break;
        }
        if (exchange(m_offers_reload, false)) {
            if (msg.a != 0)
                reload();
            break;
        }
        // Only the dialog the page is waiting for is answered.
        if (m_dialog == TETRON_DIALOG_PERMISSION || is_share_dialog(m_dialog))
            break;
        bool ok = msg.a != 0;
        auto kind = exchange(m_dialog, Optional<u32> {});
        if (kind == TETRON_DIALOG_ALERT)
            alert_closed();
        else if (kind == TETRON_DIALOG_CONFIRM)
            confirm_closed(ok);
        else if (kind == TETRON_DIALOG_PROMPT)
            prompt_closed(ok ? Optional<Utf16String> { Utf16String::from_utf8(StringView { msg.text ? msg.text : "", msg.text ? strlen(msg.text) : 0 }) } : Optional<Utf16String> {});
        else if (kind == TETRON_DIALOG_FILE || kind == TETRON_DIALOG_FILES)
            file_picker_closed(ok && msg.text ? read_selected_files(StringView { msg.text, strlen(msg.text) }) : Vector<Web::HTML::SelectedFile> {});
        show_next_permission_prompt();
        break;
    }
    case TETRON_MSG_SCREEN:
        receive_screen(msg);
        break;
    case TETRON_MSG_SCREEN_STOP:
        stop_screen();
        break;
    case TETRON_MSG_SELECT:
        select_dropdown_closed(msg.a >= 0 ? Optional<u32> { static_cast<u32>(msg.a) } : Optional<u32> {});
        break;
    case TETRON_MSG_ZOOM:
        m_zoom_percent = clamp(msg.a, 10, 1000);
        apply_viewport();
        apply_cell_fonts();
        schedule_text_request();
        break;
    case TETRON_MSG_SCREENSHOT:
        take_page_screenshot();
        break;
    case TETRON_MSG_SOURCE:
        request_source();
        break;
    case TETRON_MSG_LINKS:
        request_links();
        break;
    case TETRON_MSG_LINK_CLICK:
        request_link_click(msg.a);
        break;
    case TETRON_MSG_FIND:
        // Each step scrolls the current match into view.
        switch (msg.a) {
        case TETRON_FIND_SEARCH:
            apply_mark_styles();
            find_in_page(Utf16String::from_utf8(StringView { msg.text ? msg.text : "", msg.text ? strlen(msg.text) : 0 }));
            break;
        case TETRON_FIND_NEXT:
            find_in_page_next_match();
            break;
        case TETRON_FIND_PREVIOUS:
            find_in_page_previous_match();
            break;
        case TETRON_FIND_END:
            find_in_page_end();
            break;
        }
        break;
    default:
        break;
    }
}

}
