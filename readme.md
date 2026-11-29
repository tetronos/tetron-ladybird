# tetron-ladybird

A web browser for the terminal, built on the [Ladybird](https://github.com/LadybirdBrowser/ladybird) engine. Part of TetronOS, beside [tetron-browser](https://github.com/tetronos/tetron-browser) (Chromium based).

Status: early, usable for reading and browsing. Design: [docs/DESIGN_tetron-ladybird_terminal_browser_architecture.md](docs/DESIGN_tetron-ladybird_terminal_browser_architecture.md).

tetron-ladybird is not an official Ladybird product; it is a separate program built on the Ladybird engine.

## Use

```sh
tetron-ladybird [URL]          # no URL: the start page with your bookmarks
tetron-ladybird --help
```

- **Mouse first:** tabs (click, × or middle click to close, + for a new one), back, forward, reload, ⌂ start page, ☆/★ bookmark, the address field (click and type a URL or search). Right click for the menu (open in new or background tab, copy address, save to Downloads, open in the default app, media controls). Middle click opens a link in a background tab. Wheel scrolls.
- **Keys:** Ctrl+L, Alt+D or F6 address; Ctrl+T new tab; Ctrl+W close tab; Ctrl+PageUp/PageDown or Alt+1..9 tabs; Ctrl+D bookmark; Alt+Left/Right back/forward; Ctrl+R reload; Ctrl+Q quit.
- **Bookmarks** live in `~/.config/tetron-ladybird/bookmarks.html` (Netscape format). The first run imports tetron-browser's. `--import-bookmarks FILE` and `--export-bookmarks FILE` work with any browser's file.
- **Copy** uses OSC 52, so it reaches the clipboard over SSH and in tetron-wm.
- **Links for other programs** (magnet:, mailto:) open in the default application.

Known limits: text inside iframes is not shown as text (for example some cookie dialogs); the engine is pre-alpha, so some sites break.

## Build

Needs Docker. The Ladybird release used is named in `ladybird.tag`.

```sh
scripts/ladybird-build.sh      # fetch, build and install Ladybird to build/ladybird-prefix (long, first time)
scripts/build.sh               # build the UI and adapter, install build/ladybird-prefix/bin/tetron-ladybird
build/ladybird-prefix/bin/tetron-ladybird https://en.wikipedia.org/
```

Logs go to `~/.local/state/tetron-ladybird/log`.

## License

BSD-3-Clause, see [license.md](license.md). Code in `ui/` started from tetron-browser, which continues Carbonyl by Fathy Boundjadj. Ladybird is BSD-2-Clause.
