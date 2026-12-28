# tetron-ladybird

A web browser for the terminal, built on the [Ladybird](https://github.com/LadybirdBrowser/ladybird) engine. Part of TetronOS, beside [tetron-browser](https://github.com/tetronos/tetron-browser) (Chromium based).

Status: early, usable for reading and browsing.

tetron-ladybird is not an official Ladybird product; it is a separate program built on the Ladybird engine.

## Install

Linux amd64 and arm64 (Raspberry Pi 5), Debian 13 or Ubuntu 24.04 and later (built against glibc 2.39), and macOS on Apple silicon. On Linux, from the [TetronOS apt repository](https://github.com/tetronos/tetronos-apt):

```sh
sudo apt install tetron-ladybird
```

Or download the `.deb` or the zip from the [releases](https://github.com/tetronos/tetron-ladybird/releases). The zip runs from any folder: `tetron-ladybird/bin/tetron-ladybird`. The package installs to `/usr/lib/tetron-ladybird`, about 230 MB unpacked (the Ladybird engine, its helper processes and bundled libraries such as FFmpeg). The arm64 build needs an Armv8.2 CPU: Raspberry Pi 5 yes, Raspberry Pi 4 not yet.

On macOS (Apple silicon), download `tetron-ladybird.macos-arm64.tar.gz` from the [releases](https://github.com/tetronos/tetron-ladybird/releases) with curl, unpack it to `/usr/local/lib` and link the command into `/usr/local/bin`, which is on the default PATH. The same commands upgrade it:

```sh
curl -LO https://github.com/tetronos/tetron-ladybird/releases/latest/download/tetron-ladybird.macos-arm64.tar.gz
sudo mkdir -p /usr/local/lib /usr/local/bin
sudo rm -rf /usr/local/lib/tetron-ladybird
sudo tar -xzf tetron-ladybird.macos-arm64.tar.gz --no-same-owner -C /usr/local/lib
sudo ln -sf /usr/local/lib/tetron-ladybird/bin/tetron-ladybird /usr/local/bin/tetron-ladybird
tetron-ladybird
```

The tree also runs unpacked from any folder (`tetron-ladybird/bin/tetron-ladybird`), and the command works through a symlink from any other PATH folder, such as `~/bin`. The program is signed ad hoc, not notarized. A file downloaded with a web browser is quarantined and macOS refuses to open it; clear that once with `xattr -dr com.apple.quarantine tetron-ladybird`. curl does not quarantine. Use a terminal with Kitty graphics (Ghostty, kitty, WezTerm) for pictures as pixels; Terminal.app shows them as cells. Play in video player is not available on macOS (it needs tetron-wm).

Terminal on macOS: [Ghostty](https://ghostty.org/) is recommended. It shows pictures and video as real pixels (Kitty graphics) and keeps up with them. iTerm2 shows them too but scrolls and plays video more slowly; Terminal.app runs at normal speed with pictures as cells.

## Use

```sh
tetron-ladybird [URL]          # no URL: the start page with your bookmarks
tetron-ladybird --help
```

- **Mouse first:** tabs (click, × or middle click to close, + for a new one), back, forward, reload, ⌂ start page, ☆/★ bookmark, the address field (click and type a URL or search). Right click for the menu (open in new or background tab, copy address, save to Downloads, open in the default app, media controls). Middle click opens a link in a background tab. Wheel scrolls.
- **Labels on everything:** Alt+J puts a short label on every link, button and field on screen, and on the tabs and buttons of the browser; type the label, or click it, to open or focus it. Labels stand in front of the text and cover none of it: where there is no room, the line moves right while they are open. Alt+K does the same and opens links in a background tab. The browser's own labels never change: 1 to 9 tabs, B back, N forward, R reload, H home, M bookmark, U address, T new tab, X close tab. Esc, the same key, a click or scrolling closes the labels. Also in the right click menu (Show link labels). Not labelled: what is inside a frame from another site.
- **Keys:** F1 lists them, and an entry can be chosen to run it. Alt+J labels; Ctrl+L, Alt+D or F6 address; Alt+Y copy the address; Alt+`+`, Alt+`-`, Alt+0 zoom; Alt+Left/Right back/forward; Alt+O start page; Ctrl+R reload; Alt+N/Alt+P next/previous tab; Ctrl+T new tab; Ctrl+W close tab; Ctrl+D bookmark; Ctrl+F find; Ctrl+Q quit. Ctrl+Tab, Ctrl+PageUp/PageDown and Alt+1..9 also change tabs, but many terminals keep these for their own tabs. On macOS, if Alt+N types a character, set the Option key to Esc+ or Meta in the terminal's settings (Alt+J and Alt+K work without that on a US keyboard).
- **Find in page:** Ctrl+F, or right click the page for Find in page. The bar on the status line searches as you type (any case); Enter, Down or F3 goes to the next match, Up or Shift+F3 to the previous one, Esc or × closes it; ↑ and ↓ are buttons too. Matches on screen show yellow, the current one orange, with "3 of 17" beside the bar. A click on the page gives keys back to the page and leaves the bar open.
- **Page dialogs:** alert(), confirm() and prompt() open a box over the page; Enter or OK accepts, Esc or Cancel declines, and a prompt's field takes typing and paste. The page gets no keys or clicks until it is answered; other tabs and the address field still work.
- **Drop-down lists** (`<select>`) open as a list below the field, with groups, disabled options and the current choice marked ✓. Click an option, or use Up/Down, PageUp/PageDown, Home/End and Enter; the wheel scrolls a long list; Esc or a click outside closes it unchanged.
- **Screenshot:** right click the page for Save screenshot of page. The whole page is painted at one pixel per CSS pixel, as a desktop browser at 100%, and saved as a PNG to Downloads; the status line shows the file.
- **Page source:** right click the page for View page source. The source opens in `$PAGER` (`less` when unset) on the same terminal; quit the pager to get back to the page. It is the file or the page's address read again (from the cache, with the page's cookies), so a Markdown page shows its Markdown, or the current document where that is not allowed.
- **Images at full size:** right click a picture for View image full size, or click a picture that is open in its own tab to switch between fitted and full size at that spot. There `+` and `-` zoom (up to 1600%), `0` fits the window, `1` is full size (one image pixel for one pixel of the terminal, with Kitty graphics), and dragging, the arrow keys and the wheel move it. The tab title shows the size and the zoom.
- **Page zoom:** Alt with `+`, `-` or `0`, or right click the page for Zoom in and Zoom out. Pictures, columns and spaces grow or shrink as in a desktop browser; letters stay one terminal cell (the font size of the terminal is for those). Each tab has its own zoom, shown at the right end of the status line; click it there for 100%.
- **Local folders:** `tetron-ladybird ~/Documents`, or `file:///` or a folder's path in the address field, lists the files in the folder with their sizes and dates. A click opens a file or folder. Source code, scripts, logs and other text files show as text, whatever their extension.
- **Markdown:** `.md` and `.markdown` files, on disk or sent by a server as `text/markdown`, open as formatted pages with GitHub's extensions (tables, task lists, alerts, footnotes), light or dark. HTML in the file is shown, scripts and styles in it are removed.
- **File upload:** a file field on a page opens a box with a path field, starting at `~/`. Tab completes as in a shell and lists the matches under the field when there are several; `\` or quotes keep a space in a name. Where the page takes several files, separate paths with spaces; `*` and `?` match several. Enter uploads, Esc cancels; a path that is not a file keeps the box open and says why. The box shows what the page asks for (images, .pdf); other files are allowed, as in a desktop file dialog.
- **Form controls as text:** input buttons (button, submit, reset), file fields ("Browse… No file selected." or the chosen file), and date, time and month fields show their labels as text on any site, not only as pixels.
- **Search engine:** words typed in the address field, the start page's search box and Search for selected text use the engine chosen in `about:settings` (Search): Bing, Brave, DuckDuckGo, Ecosia, Google, Kagi, Mojeek, Qwant, Startpage, Yahoo, Yandex, or your own. DuckDuckGo is chosen on the first start; choosing None there is kept. Search suggestions are off until you turn them on there (they send what you type to the engine).
- **GPU painting:** off by default. In `about:settings` (Advanced) choose Automatic (the integrated GPU if there is one, which is usually the one driving the display and leaves a discrete card free) or one GPU by name and PCI address, then restart; it helps pages that paint a lot, such as large canvases. A chosen GPU that is missing or fails means CPU painting, never another GPU. The page says what is in use. `TETRON_LADYBIRD_GPU=0`, `1` (Automatic) or a PCI address overrides the setting for one run. On Linux the user needs access to `/dev/dri/renderD*`: a login on the console, or membership of the `render` group (`sudo usermod -aG render $USER`, then log in again). The choice is kept in `~/.config/tetron-ladybird/gpu`.
- **Sites with a bad certificate** (self-signed, expired, issued for another name), such as routers and server management pages: a page says what is wrong and asks whether to trust the certificate until the browser is closed. On by default; to refuse such sites instead, turn off the two "Offer to trust" settings in `about:settings` (Advanced).
- **Engine profile:** cookies, logins, history and settings (`about:settings`) are kept in tetron-ladybird's own Ladybird profile, `tetron-ladybird`: `~/.config/Ladybird/Profiles/tetron-ladybird/`, `~/.local/share/Ladybird/Profiles/tetron-ladybird/` and `~/.cache/Ladybird/Profiles/tetron-ladybird/` (on macOS the same under `~/Library`), so a desktop Ladybird never shares them. Up to 0.15.7 they were in Ladybird's default profile (`developer`); the first start copies them over once and leaves the old profile unchanged.
- **Profiles:** `--profile NAME` (or `TETRON_LADYBIRD_PROFILE=NAME`) gives a window its own cookies, logins, history, settings and bookmarks, for example `work` and `personal`; the name (lowercase letters, digits, `_`, `-`) shows at the right of the tab bar. The engine keeps them in the Ladybird profile `tetron-ladybird-NAME`, the bookmarks in `~/.config/tetron-ladybird/profiles/NAME/bookmarks.html`; a new profile starts empty. `--list-profiles` prints them. `--private` keeps nothing after the window closes (a temporary engine profile, removed on exit), shows `private` in the tab bar, and shows the default bookmarks without changing them. Two windows on one profile both run, with a notice: settings saved last win.
- **Bookmarks** live in `~/.config/tetron-ladybird/bookmarks.html` (Netscape format). The first run imports tetron-browser's. `--import-bookmarks FILE` and `--export-bookmarks FILE` work with any browser's file.
- **Typing on a page:** the terminal's cursor shows where typing goes in a text field of the page. Started with no address, it is in the start page's search box: type and press Enter. A new tab starts in the address field.
- **Start page** (new tab, ⌂, and starting with no address): links to Settings (`about:settings`), History (`about:history`) and the tetronos website, a search box, and your bookmarks by folder.
- **History:** right click the page for History, or type `about:history`. Visited pages are kept in the engine profile (`History.db`, see Engine profile), with a search field and per page or per site removal; Clear browsing data in `about:settings` clears it.
- **Address suggestions:** typing in the address field lists up to 8 matches under it: visited pages, browser pages (`about:`), and the search engine's suggestions when one is chosen in `about:settings` (Search). Up and Down put a row in the field, Enter or a click goes there, Esc closes the list and a second Esc the field. Ranking is Ladybird's own omnibox.
- **Copy the address:** right click the address field for Copy address or Copy as Markdown link (`[Page title](url)`, for documents); in the field Ctrl+C copies and Ctrl+X cuts.
- **Copy page text:** drag over text to select it (the selection shows blue), then Ctrl+C or right click and Copy. In most terminals Shift+drag also selects with the terminal's own selection.
- **Search for selected text:** select text, right click it, and choose `Search "first words…"`: a new tab shows the search engine's results (the one chosen in `about:settings`, else DuckDuckGo). Text that looks like an address, such as `example.com`, is searched for too.
- **Copy** uses OSC 52, so it reaches the clipboard over SSH and in tetron-wm. Terminals that block OSC 52 need it allowed (in tmux: `set -g set-clipboard on`).
- **Links for other programs** (magnet:, mailto:) open in the default application.
- **Play in video player** (right click a link, a video or the page, inside tetron-wm): mpv plays the page's video in a new tetron-wm window with Kitty graphics, yt-dlp finds it (YouTube and the other sites yt-dlp knows). YouTube stops playing inside Ladybird after about 28 seconds (its stream protection rejects the browser), so this is the way to watch it. When mpv or yt-dlp is missing, the window offers to install them (mpv from the distribution; yt-dlp and deno, the JavaScript runtime yt-dlp uses for YouTube, from their GitHub releases into ~/.local/bin). The script is `tetron-ladybird-play URL`.
- **Notifications** (Linux): a page may show notifications when you allow it, asked for each site. They go to the desktop over D-Bus: in tetron-wm a card at the top right, and a click on it opens the tab. The page must be open in a tab.
- **Video calls** (tried with Google Meet): camera and microphone work when you allow them. The browser asks for each site: Not now, Allow once, Always or Block, and a red sign in the tab row shows while they are on. Stored answers are in `about:settings`. On Linux the camera comes through PipeWire, as uncompressed video: many USB webcams then give 640x480, or 1280x720 at a low rate.
- **Share your screen in a call** ("Present now"): the browser asks each time and offers the whole screen (X11 and macOS, needs `ffmpeg`) or only the [tetron-wm](https://github.com/tetronos/tetron-wm) desktop (0.15.55 or newer, in a window of it, also on a console without X11). Click the red `● screen [stop]` to end it. Sharing from Wayland desktops is not supported yet.
- **Pictures and video as real pixels** on terminals with Kitty graphics (VTium, kitty, Ghostty, WezTerm, and inside a tetron-wm window on them): page text stays as characters, and each image, video, canvas, SVG and iframe (an embedded YouTube player, for example) shows at the terminal's resolution over its cells, as do small icons drawn with CSS. Radio buttons, checkboxes, switches and dropdowns are drawn as characters in every terminal. Found automatically; right click the page, a picture or a video for Show pictures as cells / Show pictures as images (saved in `~/.config/tetron-ladybird/images` for the next start); `--images=kitty` or `--images=cells` (or `TETRON_LADYBIRD_IMAGES`) decides instead. Other terminals (kmscon, the Linux console) show pictures as cells. `TETRON_LADYBIRD_VIDEO_FPS` (default 30) caps how often a moving picture is sent; `TETRON_LADYBIRD_VIDEO_MBPS` (default 40, 0 for no cap) caps the megabytes a second moving pictures send, by sending them at a lower resolution while they move and at full resolution once still; `TETRON_LADYBIRD_MAX_SCALE` (default 4, and 12 for an image in its own tab) caps the paint resolution, which costs CPU.

Known limits: text inside iframes is not shown as text (for example some cookie dialogs); large CSS background pictures from stylesheets stay cells; icons from less common icon fonts are drawn as letters or blocks; the engine is pre-alpha, so some sites break.

### Print a page as text

`tetron-ladybird --dump URL` prints the page as text after its scripts have run, with links numbered and listed at the end (as `lynx -dump`), and exits. It needs no terminal, so it works in pipes and scripts.

- `--width N` wraps at N columns (default: the terminal's, else `$COLUMNS`, else 80; 0 does not wrap), `--no-links` leaves the link numbers and list out.
- The page is printed once it has loaded and stayed unchanged for `--wait MS` (default 750), at the latest 10 seconds after loading. Raise it for pages that fetch content late.
- `--timeout S` (default 30) bounds the whole run.
- A temporary profile is used; `--profile NAME` reads the page with that profile's cookies and logins.
- The exit status is 1 when the page can not be reached.

`tetron-ladybird --search some words` prints DuckDuckGo results as a numbered list of title, link and summary, and exits. `--width`, `--timeout` and `--profile` work as above.


## Build

Linux: needs Docker (amd64 or arm64; the build runs in `docker/Dockerfile`). macOS: builds natively, with the Xcode Command Line Tools, rustup and the Homebrew packages `autoconf autoconf-archive automake ccache cmake libtool make nasm ninja pkg-config`. The Ladybird release used is named in `ladybird.tag`.

```sh
scripts/ladybird-build.sh      # fetch, build and install Ladybird to build/ladybird-prefix (long, first time)
scripts/build.sh               # build the UI and adapter, install build/ladybird-prefix/bin/tetron-ladybird
build/ladybird-prefix/bin/tetron-ladybird https://en.wikipedia.org/
```

On macOS the binary is installed beside Ladybird's helpers: `build/ladybird-prefix/bundle/Ladybird.app/Contents/MacOS/tetron-ladybird`.

Logs go to `~/.local/state/tetron-ladybird/log`.

## Release

```sh
scripts/release-tetron-ladybird.sh   # tests, build, dist/ zip and .deb (mkdeb from ../tetron-packaging)
scripts/test-tetron-ladybird-deb.sh  # install the .deb in a clean Debian 13 and load a page
scripts/release-tetron-ladybird-macos.sh  # on a Mac: dist/tetron-ladybird.macos-arm64.tar.gz, checked unpacked
```

The Linux scripts make the files for the machine's architecture (amd64, or arm64 on an arm64 host such as an Apple silicon Mac running Docker). Then tag `v<version>` (the version in `ui/Cargo.toml`) and attach the files from each `dist/` to the GitHub release. The apt repository picks up the `.deb` from the release. Versions follow the TetronOS suite: the minor version is that of tetron (0.16.x now), until the TetronOS ISO moves everything to 1.x.x.

## License

BSD-3-Clause, see [license.md](license.md). Code in `ui/` started from tetron-browser, which continues Carbonyl by Fathy Boundjadj. Ladybird is BSD-2-Clause.
