// Sharing the screen or the tetron-wm desktop with a page: the scripts that give pages
// getDisplayMedia(), which the engine does not have, and that draw the picture.
#pragma once

#include <AK/String.h>
#include <AK/StringView.h>

namespace Tetron::ScreenShare {

// What a page's getDisplayMedia() passes to prompt() to reach the browser; the
// answer is "ok" if the user will be asked.
inline constexpr StringView request_marker = "\x01tetron-screen"sv;
// What a script of push() returns: the marker, then 1 while the page still
// uses the picture, 0 when it has stopped all of it.
inline constexpr StringView state_marker = "\x01tetron-screen-state\n"sv;

// Gives every page process, also this new one, the script that runs before a
// page's own. Called when one is about to be launched.
void install_in_page_processes();

// Scripts for the page that asked.
String refuse(StringView reason);
String push(ReadonlySpan<ByteString> lines);
String end();

}
