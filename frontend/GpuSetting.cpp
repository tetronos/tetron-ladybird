/*
 * GpuSetting: see GpuSetting.h.
 *
 * about:settings is Ladybird's page and has no place for a setting of ours, so
 * the card is added to its Advanced tab by script.
 *
 * Copyright (c) 2026, the tetron-ladybird developers. BSD-3-Clause.
 */
#include "GpuSetting.h"

#include <AK/ByteString.h>
#include <LibCore/Directory.h>
#include <LibCore/File.h>

#include <stdlib.h>
#include <string.h>
#include <unistd.h>

namespace Tetron::GpuSetting {

static constexpr auto message_prefix = "tetron-ladybird-gpu:"sv;
static bool s_running_on_gpu = false;

// $XDG_CONFIG_HOME or ~/.config, as for the bookmarks (ui/src/bookmarks.rs).
static Optional<ByteString> config_directory()
{
    if (auto const* config = getenv("XDG_CONFIG_HOME"); config && *config)
        return ByteString::formatted("{}/tetron-ladybird", config);
    if (auto const* home = getenv("HOME"); home && *home)
        return ByteString::formatted("{}/.config/tetron-ladybird", home);
    return {};
}

static bool saved()
{
    auto dir = config_directory();
    if (!dir.has_value())
        return false;
    auto file = Core::File::open(ByteString::formatted("{}/gpu", *dir), Core::File::OpenMode::Read);
    if (file.is_error())
        return false;
    auto bytes = file.value()->read_until_eof();
    return !bytes.is_error() && StringView { bytes.value() }.trim_whitespace() == "on"sv;
}

static ErrorOr<void> save(bool on)
{
    auto dir = config_directory();
    if (!dir.has_value())
        return Error::from_string_literal("no config directory");
    TRY(Core::Directory::create(*dir, Core::Directory::CreateDirectories::Yes));
    auto file = TRY(Core::File::open(ByteString::formatted("{}/gpu", *dir), Core::File::OpenMode::Write));
    return file->write_until_depleted((on ? "on\n"sv : "off\n"sv).bytes());
}

bool start()
{
    if (auto const* gpu = getenv("TETRON_LADYBIRD_GPU"); gpu && *gpu)
        s_running_on_gpu = strcmp(gpu, "1") == 0;
    else
        s_running_on_gpu = saved();
    return s_running_on_gpu;
}

// Linux: the GPU is reached through a render node, which needs the render
// group or a login on the console.
static bool can_open_gpu()
{
#if defined(AK_OS_LINUX)
    for (int node = 128; node < 136; ++node) {
        if (access(ByteString::formatted("/dev/dri/renderD{}", node).characters(), R_OK | W_OK) == 0)
            return true;
    }
    return false;
#else
    return true;
#endif
}

String settings_script()
{
    return MUST(String::formatted(
        "(()=>{{const tab=document.querySelector('#tab-advanced');"
        "if(!tab||document.querySelector('#tetron-gpu'))return;"
        "tab.insertAdjacentHTML('afterbegin',"
        "'<h3 class=\"card-title\">tetron-ladybird</h3><div class=\"card\"><div class=\"card-body\">"
        "<div class=\"card-group inline-container control-row\"><label for=\"tetron-gpu\">"
        "<p>GPU painting</p><p class=\"description\">Paint pages on the GPU. Off keeps the GPU free. "
        "Takes effect at the next start.</p><p class=\"description\" id=\"tetron-gpu-state\"></p></label>"
        "<input id=\"tetron-gpu\" type=\"checkbox\" switch></div></div></div>');"
        "const box=document.querySelector('#tetron-gpu');box.checked={};"
        "document.querySelector('#tetron-gpu-state').textContent='This run: {}.{}';"
        "box.addEventListener('change',()=>alert('{}'+(box.checked?'on':'off')))}})()",
        saved(),
        s_running_on_gpu ? "GPU"sv : "CPU"sv,
        can_open_gpu() ? ""sv : " No access to /dev/dri/renderD*: add your user to the render group and log in again."sv,
        message_prefix));
}

bool save_from_message(StringView message)
{
    if (!message.starts_with(message_prefix))
        return false;
    if (auto result = save(message.substring_view(message_prefix.length()) == "on"sv); result.is_error())
        warnln("tetron-ladybird: cannot save the GPU setting: {}", result.error());
    return true;
}

}
