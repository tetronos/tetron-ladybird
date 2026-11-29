# DESIGN: tetron-ladybird terminal browser architecture

Date: 2026-11-28. Status: accepted by USER 2026-11-28 (decisions in section 5). Engine: [Ladybird](https://github.com/LadybirdBrowser/ladybird), pinned in `ladybird.tag`.

tetron-ladybird is a web browser for the terminal built on Ladybird. It is a separate program from tetron-browser (Chromium/Carbonyl). It may reuse code from tetron-browser, but it is **not a port of Carbonyl**: Carbonyl had to scrape Chromium (patched text capture, single input bytes, `javascript:` URLs for clicks, scrolling and link probing, a second process to fetch tab titles). Ladybird hands a frontend structured data, so the design starts from that.

## 1. What Ladybird gives a frontend

All through public `LibWebView` API, no engine patches (paths are in the Ladybird tree):

| Need | Ladybird API |
|---|---|
| Page pixels | `HeadlessWebView` + `did_accept_presented_backing_store()`, frames in CPU memory (`set_presents_from_cpu_memory(true)`), with damage rectangles |
| Page text, with position and color of every character | accessibility tree: `request_accessibility_tree()`, `on_accessibility_tree_received`, incremental `on_accessibility_tree_changed` (`LibWebCommon/WebView/AccessibilityNodeData.h`: role, name, bounds, `AccessibilityTextGeometry`, `AccessibilityTextStyle` with color and background) |
| Links, buttons, form fields, focus, caret, selection | same tree: roles, editable, password, checked, expanded, caret and selection offsets; `perform_accessibility_action()` to activate a node; `on_accessibility_focus_changed` |
| Input | `enqueue_input_event()` with full `Web::KeyEvent` (Unicode code point, key, modifiers, repeat) and `Web::MouseEvent` (buttons, wheel, modifiers); `commit_text_from_input_method()` for paste |
| Navigation | `load_from_browser_ui()`, `traverse_the_history_by_delta()`, `reload()`, `set_zoom()`, `on_url_change`, `on_title_change`, `on_load_start/finish`, `on_loading_state_change`, `on_link_hover` |
| Right-click menu | `ContextMenuRequest` (`LibWebView/ContextMenuRequest.h`): link target, page navigation, image bitmap and type, selected text, editable, media actions (play, mute, controls) |
| Tabs and popups | `on_new_web_view` (target=_blank, `window.open`), `create_view_for_new_tab_or_window`, `Application::open_url_in_new_tab` |
| Dialogs | `on_request_alert/confirm/prompt`, `on_request_before_unload`, permission prompts |
| Downloads, external apps | `Application::path_for_downloaded_file`, `display_download_confirmation_dialog`, `on_request_external_url_confirmation` + `ExternalURLHandler` (magnet:, mailto:) |
| Profile | persistent profile (cookies, history, sessions, HSTS, favicons) chosen by `Application` options |
| Reference terminal frontend | `LibWebView/TerminalWebView` (`--headless=terminal`, Kitty graphics only) and `TerminalInputParser`; maintained upstream, the map for how to call the API |

## 2. Product design

### 2.1 Three output modes, picked automatically, switchable with one key

1. **pixels**: full resolution page through the Kitty graphics protocol, when the terminal supports it (Kitty, Ghostty, WezTerm). Best fidelity: images, video, fonts as on a desktop.
2. **cells** (default elsewhere): page pixels as Unicode block cells (half blocks, quadrants or sextants, quantized to truecolor or 256 colors), with **page text drawn as real characters** on top, in the page's colors, from the accessibility tree. Works in any terminal: tetron-wm panes, xterm, tmux, SSH, the Linux console (reduced colors). This is what Carbonyl did, without engine patches.
3. **text**: a reflowed reading view built from the accessibility tree: headings, paragraphs, numbered links, form fields, alt text. Like w3m or lynx, but the page has run its JavaScript. Fast over slow links, copyable, screen-reader friendly.

Detection: Kitty graphics query plus `TERM`, `COLORTERM`; config and `--mode` override (configurable default, sensible auto).

### 2.2 Mouse driven first, full keyboard as well

tetron-wm is mouse driven as well as keyboard driven, so every function must be reachable with the mouse: tabs bar (click to switch, middle-click to close, click + for a new tab), back, forward, reload, home and bookmark buttons on the tab line, click the URL to edit it, right-click menu everywhere, wheel scrolling, drag to select text. The right-click functions and bookmarks of tetron-browser are required from the first usable release. Keyboard as a second path:


- **Link hints**: press `f`, every link, button and field on screen gets a short label (from the accessibility tree), type the label to follow or focus it. `F` opens in a new background tab.
- Tab and Shift-Tab move focus; Enter activates; typing goes to the focused field.
- `/` find in page (search the accessibility text, scroll to the match).
- Selection and copy: select text with the mouse or keyboard, copy through OSC 52 (works over SSH and in tetron-wm).
- Full keys reach the page (Unicode, modifiers, Kitty keyboard protocol when the terminal has it), paste as one text input (bracketed paste).
- Mouse: click, drag, wheel, horizontal wheel, right-click menu, cell or pixel coordinates.

### 2.3 Browser features from the engine, not from scripts

- Tabs: one `HeadlessWebView` per tab, real background tabs (loaded, titled, favicons as one cell when space allows).
- Right-click or `m` menu from `ContextMenuRequest`: open link in new tab, copy link, save link, save image, copy text, media play/mute.
- Downloads to `~/Downloads` (configurable) with progress in the status line; `magnet:` and `.torrent` to the default app (`xdg-open`, TetronOS default is torrentTUI).
- Dialogs and permission prompts in the status line.
- Session restore and history from the Ladybird profile.
- Bookmarks are required, with our own implementation (not tetron-browser's): add, open, organize from the mouse and keys, a bookmarks page as start page. Import and export of Netscape `bookmarks.html` keeps them usable with tetron-wm Start Page and other browsers.
- Light theme by default (as tetron-browser), dark on request.

### 2.4 Screen layout

One top line: navigation buttons (back, forward, reload, home, bookmarks), tabs, and a + for a new tab, all clickable. One bottom line: URL, loading, link under the mouse, hints, prompts and messages. Everything else is the page. Both lines can be hidden (configurable).

## 3. Software design

### 3.1 Split

```
tetron-ladybird (one process; Ladybird helper processes beside it)
├── frontend/   C++ adapter, the only code that touches Ladybird
│     TetronApplication : WebView::Application   profile, downloads, new tabs, dialogs
│     TetronView        : WebView::HeadlessWebView  frames, accessibility tree, input, page state
│     main.cpp          terminal setup, event loop, wakeup pipe from the UI thread
└── ui/         Rust terminal UI, knows nothing about Ladybird
      terminal I/O (input parser, output, mode detection), cells renderer (quantizer, block glyphs),
      pixels backend (Kitty), text mode layout, link hints, tabs, menus, status line, config, bookmarks
```

The boundary is a small **engine-neutral C ABI of plain messages**, designed fresh (not Carbonyl's):

- engine to UI: `frame(tab, bgra, size, stride, damage)`, `page_text(tab, runs[])` (text, cell position, fg, bg, bold, italic, underline, link id), `page_nodes(tab, nodes[])` (links and controls with bounds, role, label, url), `page_state(tab, url, title, loading, can_back, can_forward, hovered_link)`, `tab_opened/closed`, `context_menu(tab, items)`, `dialog(tab, kind, text)`, `download(progress)`;
- UI to engine: `navigate(tab, url)`, `history(tab, delta)`, `reload`, `stop`, `zoom`, `key(tab, code_point, key, modifiers, phase)`, `mouse(tab, x, y, button, buttons, modifiers, kind)`, `wheel`, `paste(text)`, `activate_node(tab, id)`, `focus_node`, `new_tab(url, background)`, `close_tab`, `menu_choice`, `dialog_answer`, `resize(cells, cell_pixel_size)`.

Why this split:

- Ladybird API churn is confined to `frontend/` (target under 1500 lines), which is modelled on upstream `TerminalWebView`, so a tag bump means reading upstream's own diff of that file.
- The Rust UI can be tested and developed without building Ladybird (feed it recorded frames and text).
- What is worth keeping from tetron-browser (block renderer, quantizer, color handling, bookmarks reader, download helpers) is Rust already.

### 3.2 Threads and processes

- One process, no Carbonyl parent and child. On start the terminal fd is duplicated for the UI, stdout and stderr go to a log file (`$XDG_STATE_HOME/tetron-ladybird/log`), so helper processes never draw over the page; upstream `take_over_terminal()` does the same.
- Ladybird runs on the main thread event loop. The Rust UI has an input thread and a render thread. UI to engine messages go through a pipe watched by a `Core::Notifier` on the main loop (async-signal and thread safe, no Ladybird locking).
- Frames are copied once from the shared backing store into the render thread; text and frame for the same tab carry a sequence so the cells mode never shows text from one scroll position over pixels of another.

### 3.3 Build and updates

- `ladybird.tag` names the Ladybird release; `scripts/ladybird-fetch.sh` clones it; `scripts/ladybird-build.sh` builds it in the Ubuntu 24.04 container (`docker/Dockerfile`, clang-22, CMake 3.30+, vcpkg) and installs it with headers to `build/ladybird-prefix` (`ENABLE_INSTALL_HEADERS`, `find_package(Lagom)`).
- `frontend/` and `ui/` build against that prefix in seconds.
- Weekly CI job tries the newest Ladybird tag and reports breakage; bumps are deliberate.
- Package: `/opt/tetron-ladybird/` with bundled libraries and helper processes, binary `tetron-ladybird`, LGPL notices for Qt and ffmpeg. Versions follow the tetron rule (0.15.x patch releases until the TetronOS ISO, then 1.x.x).

## 4. Iterations

1. **Engine baseline**: Ladybird built and installed in the container; `ladybird --headless=terminal` checked in Ghostty; screenshots of the test sites.
2. **First light**: `tetron-ladybird URL`, one tab, cells mode pixels only, keyboard and mouse, URL prompt, status line. Run in tetron-wm and Ghostty.
3. **Text**: page text as characters from the accessibility tree, in sync with pixels.
4. **Browse**: tabs bar and navigation buttons (mouse), right-click menu (open in new tab, copy link, save link, save image, open in default app), bookmarks and start page, link hints, find, downloads, external apps, dialogs, session restore.
5. **Modes**: pixels (Kitty) and text modes, auto detection.
6. **Ship**: package, apt, update automation, readme and site.

Each iteration ends with the test set: Wikipedia, GitHub, DuckDuckGo, a news site, YouTube, a Cloudflare page, a login form, a download, a magnet link, web fonts, a long page.

## 5. Decisions (USER, 2026-11-28)

- Code split: Rust UI plus thin C++ adapter over Ladybird.
- Input: mouse driven first (tetron-wm emphasis), with tetron-browser's right-click functions required, and bookmarks required (own implementation, USER 2026-11-28); keyboard vim-like (`f` hints, `/` find, `H`/`L` history, `J`/`K` tabs) plus tetron-browser keys where they do not clash.
- Output: cells mode first; Kitty pixels and text mode in a later iteration.
