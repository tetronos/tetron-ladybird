//! The right-click menu: built by the UI from what the page reports under the
//! mouse (tetron_context_menu), drawn over the page, used with the mouse or
//! the arrow keys, Enter and Esc.

use crate::gfx::Color;
use crate::input::{Key, ALT, CTRL};
use crate::screen::Screen;
use crate::output::Cell;

/// What the page reported under the mouse.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub kind: u32,
    pub link: Option<String>,
    pub image: Option<String>,
    pub selection: Option<String>,
    pub editable: bool,
    pub media_flags: u32,
}

pub const KIND_IMAGE: u32 = 2;
pub const KIND_MEDIA: u32 = 3;
pub const MEDIA_VIDEO: u32 = 1;
pub const MEDIA_PLAYING: u32 = 2;
pub const MEDIA_MUTED: u32 = 4;
pub const MEDIA_CONTROLS: u32 = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    OpenTab(String),
    OpenBackgroundTab(String),
    /// An image in a new tab at its full size, not shrunk to the window.
    OpenImage(String),
    Copy(String),
    Download(String),
    OpenInApp(String),
    /// Play the video of a web page in mpv with yt-dlp, in a tetron-wm window.
    PlayInPlayer(String),
    /// Switch page pictures between Kitty images and cells (saved).
    ToggleImages,
    Back,
    Forward,
    Reload,
    Media(i32),
    Bookmark,
    /// Open the find bar.
    Find,
    /// Page zoom: a step up (1) or down (-1), or 100% (0).
    Zoom(i32),
    /// The list of keys, and one key of it: choosing it does what the key does.
    ShowKeys,
    Press(char, Key, u32),
    /// Label the links on screen; true: the pick opens in a background tab.
    LinkLabels(bool),
    /// Save a screenshot of the whole page to the downloads directory.
    Screenshot,
    /// Show the page's source in $PAGER.
    ViewSource,
    /// Search for the text (cleaned by `search_query`) in a new tab.
    Search(String),
    /// An option of a <select> list: its id.
    Choose(u32),
    /// A group heading or a separator of a <select> list: not an item.
    Heading,
    /// A disabled option: shown, not chosen.
    Disabled,
}

impl Action {
    /// Whether the item can be highlighted and chosen.
    pub fn active(&self) -> bool {
        !matches!(self, Action::Heading | Action::Disabled)
    }
}

/// One option of a <select> list (tetron_select_item).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectItem {
    pub label: String,
    pub id: u32,
    pub flags: u32,
}

pub const SELECT_SELECTED: u32 = 1;
pub const SELECT_DISABLED: u32 = 2;
pub const SELECT_GROUP: u32 = 4;
pub const SELECT_SEPARATOR: u32 = 8;
pub const SELECT_IN_GROUP: u32 = 16;

pub struct Menu {
    pub items: Vec<(String, Action)>,
    /// Top-left cell of the box, and the highlighted item.
    pub col: u32,
    pub row: u32,
    pub selected: usize,
    /// A list longer than the screen: the first item shown, and how many.
    pub scroll: usize,
    pub shown: usize,
    /// A <select> list ignores the release of the click that opened it
    /// until the mouse moves or presses again.
    pub armed: bool,
}

const MENU_BG: Color = Color::new(250, 250, 250);
const MENU_FG: Color = Color::new(25, 25, 25);
const MENU_BORDER: Color = Color::new(150, 150, 150);
const MENU_SELECTED_BG: Color = Color::new(51, 103, 214);
const MENU_SELECTED_FG: Color = Color::new(255, 255, 255);
const MENU_DISABLED_FG: Color = Color::new(150, 150, 150);

impl Menu {
    /// The entries for `target`; `page_url` for page entries, `can_back` and
    /// `can_forward` from the page state.
    pub fn build(target: &Target, page_url: &str, can_back: bool, can_forward: bool) -> Vec<(String, Action)> {
        let mut items = Vec::new();
        if let Some(link) = &target.link {
            items.push(("Open link in new tab".into(), Action::OpenTab(link.clone())));
            items.push(("Open link in background tab".into(), Action::OpenBackgroundTab(link.clone())));
            items.push(("Copy link address".into(), Action::Copy(link.clone())));
            items.push(("Save link to Downloads".into(), Action::Download(link.clone())));
            items.push(("Open link in default app".into(), Action::OpenInApp(link.clone())));
            if is_web(link) {
                items.push(("Play link in video player".into(), Action::PlayInPlayer(link.clone())));
            }
        }
        if let Some(image) = &target.image {
            let what = if target.kind == KIND_MEDIA { if target.media_flags & MEDIA_VIDEO != 0 { "video" } else { "audio" } } else { "image" };
            if target.kind == KIND_MEDIA {
                let play = if target.media_flags & MEDIA_PLAYING != 0 { "Pause" } else { "Play" };
                let mute = if target.media_flags & MEDIA_MUTED != 0 { "Unmute" } else { "Mute" };
                let controls = if target.media_flags & MEDIA_CONTROLS != 0 { "Hide controls" } else { "Show controls" };
                items.push((play.into(), Action::Media(0)));
                items.push((mute.into(), Action::Media(1)));
                items.push((controls.into(), Action::Media(2)));
                // The page, not the video's source: a site's player streams
                // into a blob: address no other program can open.
                if target.media_flags & MEDIA_VIDEO != 0 && is_web(page_url) {
                    items.push(("Play page in video player".into(), Action::PlayInPlayer(page_url.to_owned())));
                }
            }
            items.push((format!("Open {what} in new tab"), Action::OpenTab(image.clone())));
            // (Not in a tab that shows the image already: a click does it there.)
            if target.kind == KIND_IMAGE && image != page_url {
                items.push(("View image full size".into(), Action::OpenImage(image.clone())));
            }
            items.push((format!("Copy {what} address"), Action::Copy(image.clone())));
            items.push((format!("Save {what} to Downloads"), Action::Download(image.clone())));
        }
        if let Some(text) = target.selection.as_ref().filter(|t| !t.trim().is_empty()) {
            items.push(("Copy".into(), Action::Copy(text.clone())));
            let query = search_query(text);
            items.push((format!("Search \"{}\"", search_label(&query)), Action::Search(query)));
        }
        if target.link.is_none() && target.image.is_none() {
            if can_back {
                items.push(("Back".into(), Action::Back));
            }
            if can_forward {
                items.push(("Forward".into(), Action::Forward));
            }
            items.push(("Reload".into(), Action::Reload));
            items.push(("Find in page".into(), Action::Find));
            items.push(("Zoom in".into(), Action::Zoom(1)));
            items.push(("Zoom out".into(), Action::Zoom(-1)));
            items.push(("Show link labels".into(), Action::LinkLabels(false)));
            items.push(("Keyboard shortcuts".into(), Action::ShowKeys));
            items.push(("Save screenshot of page".into(), Action::Screenshot));
            items.push(("View page source".into(), Action::ViewSource));
            items.push(("Bookmark this page".into(), Action::Bookmark));
            items.push(("History".into(), Action::OpenTab("about:history".into())));
            items.push(("Copy page address".into(), Action::Copy(page_url.to_owned())));
            items.push(("Open page in default app".into(), Action::OpenInApp(page_url.to_owned())));
            if is_web(page_url) {
                items.push(("Play page in video player".into(), Action::PlayInPlayer(page_url.to_owned())));
            }
        }
        items
    }

    /// The list of keys (F1). Each can be chosen, so it is also a menu of what
    /// the program does. Notes are headings; the last entry is a key, so that
    /// End scrolls past the notes.
    pub fn build_keys() -> Vec<(String, Action)> {
        let none = Key::None;
        let key = |keys: &str, what: &str, ch, key, mods| (format!("{keys:<10} {what}"), Action::Press(ch, key, mods));
        let note = |text: &str| (text.to_owned(), Action::Heading);
        vec![
            key("Alt+J", "Labels on everything: type one to open it", 'j', none, ALT),
            key("Alt+K", "The same, links open in background tabs", 'k', none, ALT),
            note(""),
            key("Alt+Left", "Back", '\0', Key::Left, ALT),
            key("Alt+Right", "Forward", '\0', Key::Right, ALT),
            key("Alt+O", "Home (start page)", 'o', none, ALT),
            key("Ctrl+R", "Reload", 'r', none, CTRL),
            key("Ctrl+L", "Edit the address (also F6, Alt+D)", 'l', none, CTRL),
            key("Alt+Y", "Copy the page address", 'y', none, ALT),
            key("Ctrl+D", "Bookmark the page, or remove it", 'd', none, CTRL),
            note(""),
            key("Alt+N", "Next tab", 'n', none, ALT),
            key("Alt+P", "Previous tab", 'p', none, ALT),
            key("Ctrl+T", "New tab", 't', none, CTRL),
            key("Ctrl+W", "Close tab", 'w', none, CTRL),
            note(""),
            key("Ctrl+F", "Find in page", 'f', none, CTRL),
            key("F3", "Next match (Shift+F3: previous)", '\0', Key::F(3), 0),
            note(""),
            key("Alt++", "Zoom in: pictures and layout, not letters", '+', none, ALT),
            key("Alt+-", "Zoom out", '-', none, ALT),
            key("Alt+0", "Zoom 100%", '0', none, ALT),
            note(""),
            note("A picture in its own tab: click it for full size"),
            note("  and back, + and - zoom, 0 fits, drag moves it"),
            note(""),
            note("Tabs too, if your terminal passes these on:"),
            note("  Ctrl+Tab, Ctrl+PageUp/PageDown, Alt+1..9"),
            note("macOS: if Alt+N types a character, set the Option"),
            note("  key to Esc+ or Meta in the terminal's settings."),
            note(""),
            key("Ctrl+Q", "Quit", 'q', none, CTRL),
        ]
    }

    /// The entries for a right click on the address field: the URL, plain or
    /// as a Markdown link with the page title (for pasting into documents).
    /// `url` is the text in the field while it is being edited.
    pub fn build_address(url: &str, title: &str) -> Vec<(String, Action)> {
        if url.is_empty() || url == "about:blank" {
            return Vec::new();
        }
        let mut items = vec![("Copy address".to_owned(), Action::Copy(url.to_owned()))];
        items.push(("Copy as Markdown link".to_owned(), Action::Copy(markdown_link(title, url))));
        items
    }

    /// The items of a <select> list: options in groups indented under their
    /// heading, the chosen option marked and highlighted.
    pub fn build_select(list: &[SelectItem]) -> (Vec<(String, Action)>, usize) {
        let mut items = Vec::new();
        let mut selected = None;
        for item in list {
            let indent = if item.flags & SELECT_IN_GROUP != 0 { "  " } else { "" };
            let label = item.label.trim();
            let entry = if item.flags & SELECT_SEPARATOR != 0 {
                (String::new(), Action::Heading)
            } else if item.flags & SELECT_GROUP != 0 {
                (label.to_owned(), Action::Heading)
            } else if item.flags & SELECT_DISABLED != 0 {
                (format!("  {indent}{label}"), Action::Disabled)
            } else {
                let mark = if item.flags & SELECT_SELECTED != 0 { "✓ " } else { "  " };
                (format!("{mark}{indent}{label}"), Action::Choose(item.id))
            };
            if item.flags & SELECT_SELECTED != 0 && entry.1.active() {
                selected.get_or_insert(items.len());
            }
            items.push(entry);
        }
        let selected = selected.or_else(|| items.iter().position(|(_, a)| a.active())).unwrap_or(0);
        (items, selected)
    }

    /// A menu at the mouse cell, moved to stay inside `cols` x `rows`
    /// (rows below `top` only, so it never covers the tab strip); a list too
    /// long for those rows scrolls.
    pub fn new(items: Vec<(String, Action)>, col: u32, row: u32, cols: u32, rows: u32, top: u32) -> Menu {
        let shown = items.len().min(rows.saturating_sub(top + 3).max(1) as usize);
        let mut menu = Menu { items, col: 0, row: 0, selected: 0, scroll: 0, shown, armed: true };
        let (w, h) = menu.size();
        menu.col = col.min(cols.saturating_sub(w));
        menu.row = row.min(rows.saturating_sub(h + 1)).max(top);
        menu
    }

    pub fn size(&self) -> (u32, u32) {
        let width = self.items.iter().map(|(label, _)| label.chars().count() as u32).max().unwrap_or(0) + 4;
        (width.max(8), self.shown as u32 + 2)
    }

    /// Highlight `index` (clamped), scrolled into view.
    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.items.len().saturating_sub(1));
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + self.shown {
            self.scroll = self.selected + 1 - self.shown;
        }
    }

    /// Move the highlight `steps` active items (negative: up), wrapping
    /// around at the ends when `wrap`.
    pub fn step(&mut self, steps: i32, wrap: bool) {
        let n = self.items.len() as i32;
        if n == 0 || !self.items.iter().any(|(_, a)| a.active()) {
            return;
        }
        let dir = steps.signum();
        let mut at = self.selected as i32;
        for _ in 0..steps.abs() {
            let mut next = at;
            loop {
                next += dir;
                if next < 0 || next >= n {
                    if !wrap {
                        break;
                    }
                    next = next.rem_euclid(n);
                }
                if self.items[next as usize].1.active() {
                    at = next;
                    break;
                }
            }
        }
        self.select(at as usize);
    }

    /// Scroll the shown items by `rows`, without moving the highlight.
    pub fn scroll_by(&mut self, rows: i32) {
        let last = self.items.len().saturating_sub(self.shown) as i32;
        self.scroll = (self.scroll as i32 + rows).clamp(0, last) as usize;
    }

    /// The item at a cell, if the cell is on an active one.
    pub fn item_at(&self, col: u32, row: u32) -> Option<usize> {
        let (w, h) = self.size();
        if col < self.col || col >= self.col + w || row <= self.row || row >= self.row + h - 1 {
            return None;
        }
        let i = self.scroll + (row - self.row - 1) as usize;
        self.items.get(i).filter(|(_, a)| a.active()).map(|_| i)
    }

    pub fn contains(&self, col: u32, row: u32) -> bool {
        let (w, h) = self.size();
        col >= self.col && col < self.col + w && row >= self.row && row < self.row + h
    }

    pub fn draw(&self, screen: &Screen, cells: &mut [Cell]) {
        let (w, h) = self.size();
        let line: String = "─".repeat(w as usize - 2);
        // More items above or below: an arrow in the border.
        let edge = |more: bool, left: char, right: char, arrow: char| {
            let mut s: Vec<char> = format!("{left}{line}{right}").chars().collect();
            if more {
                s[w as usize / 2] = arrow;
            }
            s.into_iter().collect::<String>()
        };
        screen.draw_text(cells, self.col, self.row, &edge(self.scroll > 0, '┌', '┐', '▲'), MENU_BORDER, MENU_BG, w);
        for (i, (label, action)) in self.items.iter().enumerate().skip(self.scroll).take(self.shown) {
            let row = self.row + 1 + (i - self.scroll) as u32;
            let (fg, bg) = match action {
                _ if i == self.selected && action.active() => (MENU_SELECTED_FG, MENU_SELECTED_BG),
                Action::Disabled => (MENU_DISABLED_FG, MENU_BG),
                _ => (MENU_FG, MENU_BG),
            };
            screen.draw_text(cells, self.col, row, "│", MENU_BORDER, MENU_BG, 1);
            screen.fill(cells, self.col + 1, row, w - 2, bg);
            if *action == Action::Heading && label.is_empty() {
                screen.draw_text(cells, self.col + 1, row, &line, MENU_BORDER, MENU_BG, w - 2);
            } else {
                screen.draw_text(cells, self.col + 2, row, label, fg, bg, w - 3);
            }
            screen.draw_text(cells, self.col + w - 1, row, "│", MENU_BORDER, MENU_BG, 1);
        }
        let more_below = self.scroll + self.shown < self.items.len();
        screen.draw_text(cells, self.col, self.row + h - 1, &edge(more_below, '└', '┘', '▼'), MENU_BORDER, MENU_BG, w);
    }
}

/// OSC 52: put `text` on the clipboard of the terminal (and of the machine
/// it runs on, over SSH and in tetron-wm too).
/// `[title](url)`, with the characters that would end the title or the URL
/// early escaped; the URL stands in for an empty title.
/// Longest search query sent: a large selection should not make a huge URL.
const MAX_QUERY: usize = 300;
/// Characters of the query shown in the menu item.
const LABEL_CHARS: usize = 20;

/// Selected text as a search query: whitespace runs (newlines too) as one
/// space, trimmed, at most MAX_QUERY characters.
pub fn search_query(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_QUERY).collect()
}

/// The start of a query for the menu, with … when cut.
pub fn search_label(query: &str) -> String {
    let mut label: String = query.chars().take(LABEL_CHARS).collect();
    if query.chars().count() > LABEL_CHARS {
        label = label.trim_end().to_owned() + "…";
    }
    label
}

pub fn markdown_link(title: &str, url: &str) -> String {
    let title = title.trim();
    let title = if title.is_empty() { url } else { title };
    let mut label = String::new();
    for c in title.chars() {
        if matches!(c, '[' | ']' | '\\') {
            label.push('\\');
        }
        label.push(c);
    }
    let target = url.replace('(', "%28").replace(')', "%29").replace(' ', "%20");
    format!("[{label}]({target})")
}

pub fn osc52(text: &str) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 12);
    out.push_str("\x1b]52;c;");
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out.push('\x07');
    out
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// The command that plays `url` in a new tetron-wm window: the
/// tetron-ladybird-play script beside the binary (or on PATH).
pub fn player_command(url: &str, exe_dir: Option<&std::path::Path>) -> Vec<String> {
    let script = exe_dir
        .map(|d| d.join("tetron-ladybird-play"))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "tetron-ladybird-play".to_owned());
    vec!["tetron-wm".into(), "launch".into(), script, url.to_owned()]
}

/// Play `url` in mpv in a new tetron-wm window (USER: window only, so
/// outside tetron-wm this says so instead).
pub fn play_in_player(url: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    if std::env::var_os("TETRON_WM_ACTIVE").is_none() {
        return Err("Play in video player works inside tetron-wm".into());
    }
    let exe = std::env::current_exe().ok();
    let cmd = player_command(url, exe.as_deref().and_then(|e| e.parent()));
    Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("tetron-wm launch: {e}"))
}

/// Also put `text` on the desktop clipboard with wl-copy, xclip or xsel,
/// for terminals that ignore OSC 52. Needs a display; the first tool that
/// starts wins. The tool is left running (X11 selections live in the owner).
pub fn desktop_clipboard(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    let mut tools: Vec<(&str, &[&str])> = Vec::new();
    if wayland {
        tools.push(("wl-copy", &[]));
    }
    if x11 {
        tools.push(("xclip", &["-selection", "clipboard"]));
        tools.push(("xsel", &["--clipboard", "--input"]));
    }
    for (tool, args) in tools {
        let Ok(mut child) = Command::new(tool)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        return;
    }
}

/// Open `url` in the system's default application, detached.
pub fn open_in_app(url: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("xdg-open: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_menu() {
        let target = Target { kind: 1, link: Some("https://a/".into()), ..Default::default() };
        let items = Menu::build(&target, "https://page/", true, false);
        assert_eq!(items[0], ("Open link in new tab".into(), Action::OpenTab("https://a/".into())));
        assert!(items.iter().all(|(_, a)| *a != Action::Back), "page entries only off links");
    }

    #[test]
    fn view_image_full_size_for_pictures_on_a_page() {
        let full = |kind, page: &str| {
            let target = Target { kind, image: Some("https://a/i.png".into()), ..Default::default() };
            Menu::build(&target, page, false, false).iter().any(|(_, a)| *a == Action::OpenImage("https://a/i.png".into()))
        };
        assert!(full(KIND_IMAGE, "https://a/"));
        assert!(!full(KIND_IMAGE, "https://a/i.png"), "the tab of the image itself");
        assert!(!full(KIND_MEDIA, "https://a/"), "not a video");
    }

    #[test]
    fn play_in_video_player_for_web_links_pages_and_videos() {
        let play = |items: &[(String, Action)]| items.iter().find(|(l, _)| l.contains("video player")).map(|(_, a)| a.clone());
        let link = Target { kind: 1, link: Some("https://v/watch?x".into()), ..Default::default() };
        assert_eq!(play(&Menu::build(&link, "https://page/", false, false)), Some(Action::PlayInPlayer("https://v/watch?x".into())));
        let mail = Target { kind: 1, link: Some("mailto:a@b".into()), ..Default::default() };
        assert_eq!(play(&Menu::build(&mail, "https://page/", false, false)), None);
        assert_eq!(play(&Menu::build(&Target::default(), "https://page/", false, false)), Some(Action::PlayInPlayer("https://page/".into())));
        assert_eq!(play(&Menu::build(&Target::default(), "about:blank", false, false)), None);
        // A video plays the page: its own source is a blob: address.
        let video = Target { kind: KIND_MEDIA, image: Some("blob:https://page/1".into()), media_flags: MEDIA_VIDEO, ..Default::default() };
        assert_eq!(play(&Menu::build(&video, "https://page/", false, false)), Some(Action::PlayInPlayer("https://page/".into())));
    }

    #[test]
    fn the_player_runs_the_script_beside_the_binary_in_a_tetron_wm_window() {
        let dir = std::env::temp_dir().join(format!("tlb-play-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(player_command("https://v/", Some(&dir)), ["tetron-wm", "launch", "tetron-ladybird-play", "https://v/"]);
        std::fs::write(dir.join("tetron-ladybird-play"), "").unwrap();
        let cmd = player_command("https://v/", Some(&dir));
        assert_eq!(cmd[2], dir.join("tetron-ladybird-play").to_string_lossy());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn page_menu_has_back_and_bookmark() {
        let items = Menu::build(&Target::default(), "https://page/", true, false);
        let labels: Vec<&str> = items.iter().map(|(l, _)| l.as_str()).collect();
        assert!(labels.contains(&"Back") && !labels.contains(&"Forward") && labels.contains(&"Bookmark this page"));
    }

    #[test]
    fn menu_stays_on_screen_and_hits_items() {
        let items = Menu::build(&Target::default(), "u", false, false);
        let menu = Menu::new(items, 78, 22, 80, 24, 2);
        let (w, h) = menu.size();
        assert!(menu.col + w <= 80 && menu.row + h <= 23);
        assert_eq!(menu.item_at(menu.col + 1, menu.row + 1), Some(0));
        assert_eq!(menu.item_at(menu.col + 1, menu.row), None, "border");
    }

    fn select_list() -> Vec<SelectItem> {
        let item = |label: &str, id, flags| SelectItem { label: label.into(), id, flags };
        vec![
            item("One", 1, 0),
            item("Fruit", 0, SELECT_GROUP),
            item("Apple", 2, SELECT_IN_GROUP | SELECT_SELECTED),
            item("Pear", 3, SELECT_IN_GROUP | SELECT_DISABLED),
            item("", 0, SELECT_SEPARATOR),
            item("Two", 4, 0),
        ]
    }

    #[test]
    fn select_lists_mark_the_choice_and_skip_headings() {
        let (items, selected) = Menu::build_select(&select_list());
        assert_eq!(selected, 2);
        assert_eq!(items[2], ("✓   Apple".into(), Action::Choose(2)));
        assert_eq!(items[1].1, Action::Heading);
        assert_eq!(items[3].1, Action::Disabled);
        let mut menu = Menu::new(items, 0, 0, 80, 24, 2);
        menu.select(selected);
        menu.step(1, true);
        assert_eq!(menu.selected, 5, "past the disabled option and the separator");
        menu.step(1, true);
        assert_eq!(menu.selected, 0, "wraps");
        menu.step(-1, false);
        assert_eq!(menu.selected, 0, "stops at the top");
        assert_eq!(menu.item_at(menu.col + 1, menu.row + 2), None, "a heading is not an item");
    }

    #[test]
    fn long_lists_scroll() {
        let list: Vec<SelectItem> = (0..100).map(|i| SelectItem { label: format!("{i}"), id: i, flags: 0 }).collect();
        let (items, _) = Menu::build_select(&list);
        let mut menu = Menu::new(items, 0, 5, 80, 24, 2);
        assert_eq!(menu.shown, 19);
        assert!(menu.row + menu.size().1 <= 23);
        menu.select(50);
        assert_eq!(menu.scroll, 50 + 1 - 19);
        assert_eq!(menu.item_at(menu.col + 1, menu.row + 1), Some(menu.scroll));
        menu.scroll_by(1000);
        assert_eq!(menu.scroll, 100 - 19);
    }

    #[test]
    fn markdown_links() {
        assert_eq!(markdown_link("Rust [lang]", "https://x.org/a_(b)"), "[Rust \\[lang\\]](https://x.org/a_%28b%29)");
        assert_eq!(markdown_link("  ", "https://x.org/"), "[https://x.org/](https://x.org/)");
        assert!(Menu::build_address("about:blank", "").is_empty());
        let items = Menu::build_address("https://x.org/", "X");
        assert_eq!(items[0].1, Action::Copy("https://x.org/".into()));
        assert_eq!(items[1].1, Action::Copy("[X](https://x.org/)".into()));
    }

    #[test]
    fn search_query_and_label() {
        assert_eq!(search_query("  one\n two\t\tthree "), "one two three");
        assert_eq!(search_query(&"a".repeat(1000)).len(), MAX_QUERY);
        assert_eq!(search_label("short"), "short");
        assert_eq!(search_label("the quick brown fox jumps over"), "the quick brown fox…");
    }

    #[test]
    fn selection_offers_copy_and_search() {
        let with = Target { selection: Some(" example.com\n".into()), ..Default::default() };
        let items = Menu::build(&with, "https://example.org/", false, false);
        assert!(items.iter().any(|(label, a)| label == "Search \"example.com\"" && *a == Action::Search("example.com".into())));
        let blank = Target { selection: Some("  \n ".into()), ..Default::default() };
        assert!(!Menu::build(&blank, "https://example.org/", false, false).iter().any(|(_, a)| matches!(a, Action::Search(_))));
    }

    #[test]
    fn osc52_base64() {
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
        assert_eq!(osc52("abc"), "\x1b]52;c;YWJj\x07");
    }
}
