//! The right-click menu: built by the UI from what the page reports under the
//! mouse (tetron_context_menu), drawn over the page, used with the mouse or
//! the arrow keys, Enter and Esc.

use crate::gfx::Color;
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
}

pub struct Menu {
    pub items: Vec<(String, Action)>,
    /// Top-left cell of the box, and the highlighted item.
    pub col: u32,
    pub row: u32,
    pub selected: usize,
}

const MENU_BG: Color = Color::new(250, 250, 250);
const MENU_FG: Color = Color::new(25, 25, 25);
const MENU_BORDER: Color = Color::new(150, 150, 150);
const MENU_SELECTED_BG: Color = Color::new(51, 103, 214);
const MENU_SELECTED_FG: Color = Color::new(255, 255, 255);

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
            items.push((format!("Copy {what} address"), Action::Copy(image.clone())));
            items.push((format!("Save {what} to Downloads"), Action::Download(image.clone())));
        }
        if let Some(text) = target.selection.as_ref().filter(|t| !t.trim().is_empty()) {
            items.push(("Copy".into(), Action::Copy(text.clone())));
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
            items.push(("Bookmark this page".into(), Action::Bookmark));
            items.push(("Copy page address".into(), Action::Copy(page_url.to_owned())));
            items.push(("Open page in default app".into(), Action::OpenInApp(page_url.to_owned())));
            if is_web(page_url) {
                items.push(("Play page in video player".into(), Action::PlayInPlayer(page_url.to_owned())));
            }
        }
        items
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

    /// A menu at the mouse cell, moved to stay inside `cols` x `rows`
    /// (rows below `top` only, so it never covers the tab strip).
    pub fn new(items: Vec<(String, Action)>, col: u32, row: u32, cols: u32, rows: u32, top: u32) -> Menu {
        let (w, h) = Self::size_of(&items);
        let col = col.min(cols.saturating_sub(w));
        let row = row.min(rows.saturating_sub(h + 1)).max(top);
        Menu { items, col, row, selected: 0 }
    }

    fn size_of(items: &[(String, Action)]) -> (u32, u32) {
        let width = items.iter().map(|(label, _)| label.chars().count() as u32).max().unwrap_or(0) + 4;
        (width, items.len() as u32 + 2)
    }

    pub fn size(&self) -> (u32, u32) {
        Self::size_of(&self.items)
    }

    /// The item at a cell, if the cell is on one.
    pub fn item_at(&self, col: u32, row: u32) -> Option<usize> {
        let (w, h) = self.size();
        if col < self.col || col >= self.col + w || row <= self.row || row >= self.row + h - 1 {
            return None;
        }
        Some((row - self.row - 1) as usize)
    }

    pub fn contains(&self, col: u32, row: u32) -> bool {
        let (w, h) = self.size();
        col >= self.col && col < self.col + w && row >= self.row && row < self.row + h
    }

    pub fn draw(&self, screen: &Screen, cells: &mut [Cell]) {
        let (w, h) = self.size();
        let line: String = "─".repeat(w as usize - 2);
        screen.draw_text(cells, self.col, self.row, &format!("┌{line}┐"), MENU_BORDER, MENU_BG, w);
        for (i, (label, _)) in self.items.iter().enumerate() {
            let row = self.row + 1 + i as u32;
            let (fg, bg) = if i == self.selected { (MENU_SELECTED_FG, MENU_SELECTED_BG) } else { (MENU_FG, MENU_BG) };
            screen.draw_text(cells, self.col, row, "│", MENU_BORDER, MENU_BG, 1);
            screen.fill(cells, self.col + 1, row, w - 2, bg);
            screen.draw_text(cells, self.col + 2, row, label, fg, bg, w - 3);
            screen.draw_text(cells, self.col + w - 1, row, "│", MENU_BORDER, MENU_BG, 1);
        }
        screen.draw_text(cells, self.col, self.row + h - 1, &format!("└{line}┘"), MENU_BORDER, MENU_BG, w);
    }
}

/// OSC 52: put `text` on the clipboard of the terminal (and of the machine
/// it runs on, over SSH and in tetron-wm too).
/// `[title](url)`, with the characters that would end the title or the URL
/// early escaped; the URL stands in for an empty title.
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
    fn osc52_base64() {
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
        assert_eq!(osc52("abc"), "\x1b]52;c;YWJj\x07");
    }
}
