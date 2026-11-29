//! Browser UI state and behaviour: what the top bar and status line show, what
//! a click or key does, and the messages that go to the engine.
//!
//! Layout (rows): 0 top bar (navigation buttons, then the page title or URL),
//! 1..rows-1 the page, rows-1 the status line (URL editor, link under the
//! mouse, notices). Mouse first: every action has a button; keys are a second
//! path.

use std::time::{Duration, Instant};

use crate::gfx::{Color, Point};
use crate::input::{self, Input, Key, MouseKind, ALT, CTRL};
use crate::screen::{Frame, Screen, TextChar, CELL_H, CELL_W};
use crate::term::TermSize;

/// A message for the engine; mirrors `tetron_msg` in tetron_ui.h.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Msg {
    pub kind: u32,
    pub tab: u32,
    pub x: i32,
    pub y: i32,
    pub a: i32,
    pub b: i32,
    pub modifiers: u32,
    pub text: Option<String>,
}

pub mod kind {
    pub const QUIT: u32 = 1;
    pub const NAVIGATE: u32 = 2;
    pub const HISTORY: u32 = 3;
    pub const RELOAD: u32 = 4;
    pub const STOP: u32 = 5;
    pub const KEY: u32 = 6;
    pub const MOUSE_DOWN: u32 = 7;
    pub const MOUSE_UP: u32 = 8;
    pub const MOUSE_MOVE: u32 = 9;
    pub const WHEEL: u32 = 10;
    pub const PASTE: u32 = 11;
    pub const RESIZE: u32 = 12;
}

/// Terminal rows the page scrolls per wheel notch.
const WHEEL_ROWS: f64 = 3.0;

/// Light theme, as tetron-browser and the tetron-wm Start Page.
const BAR_BG: Color = Color::new(232, 232, 232);
const BAR_FG: Color = Color::new(30, 30, 30);
const BUTTON_OFF: Color = Color::new(160, 160, 160);
const STATUS_BG: Color = Color::new(245, 245, 245);
const STATUS_FG: Color = Color::new(70, 70, 70);
const NOTICE_FG: Color = Color::new(150, 60, 0);

/// What a top bar button does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Button {
    Back,
    Forward,
    ReloadOrStop,
    EditUrl,
}

#[derive(Default)]
struct Page {
    url: String,
    title: String,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    hovered_link: Option<String>,
}

/// URL being typed in the status line: the text and the cursor (char index).
struct Editor {
    text: Vec<char>,
    cursor: usize,
}

pub struct App {
    size: TermSize,
    zoom: f64,
    page: Page,
    frame: Option<Frame>,
    text: Vec<TextChar>,
    editor: Option<Editor>,
    notice: Option<(String, Instant)>,
    /// Top bar hit areas, from the last render: columns start..end.
    buttons: Vec<(u32, u32, Button)>,
    outbox: Vec<Msg>,
    pub quit: bool,
}

impl App {
    pub fn new(size: TermSize, start_url: &str) -> App {
        let mut app = App {
            size,
            zoom: 1.0,
            page: Page { url: start_url.to_owned(), ..Default::default() },
            frame: None,
            text: Vec::new(),
            editor: None,
            notice: None,
            buttons: Vec::new(),
            outbox: Vec::new(),
            quit: false,
        };
        // Nothing to show yet: start in the URL editor so typing goes somewhere.
        if start_url == "about:blank" {
            app.editor = Some(Editor { text: Vec::new(), cursor: 0 });
        }
        app
    }

    /// Rows of the page area: all but the top bar and the status line.
    pub fn page_rows(&self) -> u32 {
        self.size.rows.saturating_sub(2).max(1)
    }

    /// Page size in device pixels and the device pixel ratio for the engine.
    ///
    /// The page is rendered at 2 x 4 device pixels per cell (one quadrant block),
    /// and laid out as if a cell were as wide as a real terminal cell in CSS
    /// pixels (divided by zoom). So text wraps where it would on a desktop
    /// browser window of the terminal's pixel size.
    pub fn viewport(&self) -> (u32, u32, f64) {
        let (cell_w, _) = self.size.cell_px();
        let ratio = CELL_W as f64 * self.zoom / cell_w;
        (self.size.cols * CELL_W, self.page_rows() * CELL_H, ratio)
    }

    pub fn take_messages(&mut self) -> Vec<Msg> {
        std::mem::take(&mut self.outbox)
    }

    fn send(&mut self, msg: Msg) {
        self.outbox.push(msg)
    }

    pub fn resize(&mut self, size: TermSize) {
        self.size = size;
        self.send(Msg { kind: kind::RESIZE, ..Default::default() });
    }

    pub fn set_frame(&mut self, frame: Frame) {
        self.frame = Some(frame)
    }

    pub fn set_text(&mut self, text: Vec<TextChar>) {
        self.text = text
    }

    pub fn set_page_state(&mut self, url: String, title: String, loading: bool, back: bool, forward: bool) {
        self.page.url = url;
        self.page.title = title;
        self.page.loading = loading;
        self.page.can_go_back = back;
        self.page.can_go_forward = forward;
    }

    pub fn set_hovered_link(&mut self, url: Option<String>) {
        self.page.hovered_link = url
    }

    pub fn set_notice(&mut self, text: String) {
        self.notice = Some((text, Instant::now()))
    }

    /// Page device pixel position of the middle of a terminal cell.
    fn page_px(&self, col: u32, row: u32) -> (i32, i32) {
        let row = row.saturating_sub(1);
        ((col * CELL_W + CELL_W / 2) as i32, (row * CELL_H + CELL_H / 2) as i32)
    }

    fn in_page(&self, row: u32) -> bool {
        row >= 1 && row < 1 + self.page_rows()
    }

    pub fn handle(&mut self, event: Input) {
        match event {
            Input::Key { ch, key, mods } => self.key(ch, key, mods),
            Input::Paste(text) => match self.editor.as_mut() {
                Some(editor) => {
                    for c in text.chars().filter(|c| !c.is_control()) {
                        editor.text.insert(editor.cursor, c);
                        editor.cursor += 1;
                    }
                }
                None => self.send(Msg { kind: kind::PASTE, text: Some(text), ..Default::default() }),
            },
            Input::Mouse { kind: mouse, button, col, row, mods } => self.mouse(mouse, button, col, row, mods),
            Input::Wheel { col, row, dx, dy, mods } => {
                if self.in_page(row) {
                    // Ladybird reads wheel deltas in CSS pixels: a cell row is
                    // CELL_H device pixels, CELL_H / ratio CSS pixels.
                    let (x, y) = self.page_px(col, row);
                    let (_, _, ratio) = self.viewport();
                    let step = (WHEEL_ROWS * CELL_H as f64 / ratio).round() as i32;
                    self.send(Msg { kind: kind::WHEEL, x, y, a: dx * step, b: dy * step, modifiers: mods, ..Default::default() });
                }
            }
            Input::Focus(_) => (),
        }
    }

    fn press(&mut self, button: Button) {
        match button {
            Button::Back if self.page.can_go_back => self.send(Msg { kind: kind::HISTORY, a: -1, ..Default::default() }),
            Button::Forward if self.page.can_go_forward => self.send(Msg { kind: kind::HISTORY, a: 1, ..Default::default() }),
            Button::ReloadOrStop => {
                let kind = if self.page.loading { kind::STOP } else { kind::RELOAD };
                self.send(Msg { kind, ..Default::default() })
            }
            Button::EditUrl => self.edit_url(),
            _ => (),
        }
    }

    fn edit_url(&mut self) {
        let text: Vec<char> = self.page.url.chars().collect();
        let cursor = text.len();
        self.editor = Some(Editor { text, cursor });
    }

    fn mouse(&mut self, mouse: MouseKind, button: u32, col: u32, row: u32, mods: u32) {
        // Top bar: buttons act on release of the left button.
        if row == 0 {
            if mouse == MouseKind::Up && button == input::LEFT {
                if let Some(&(_, _, b)) = self.buttons.iter().find(|(start, end, _)| col >= *start && col < *end) {
                    self.press(b);
                }
            }
            return;
        }
        // Status line: a click edits the URL.
        if row == self.size.rows - 1 {
            if mouse == MouseKind::Up && button == input::LEFT && self.editor.is_none() {
                self.edit_url();
            }
            return;
        }
        // Page: a click there ends URL editing, as in a desktop browser.
        if mouse == MouseKind::Down {
            self.editor = None;
        }
        let (x, y) = self.page_px(col, row);
        let kind = match mouse {
            MouseKind::Down => kind::MOUSE_DOWN,
            MouseKind::Up => kind::MOUSE_UP,
            MouseKind::Move => kind::MOUSE_MOVE,
        };
        self.send(Msg { kind, x, y, a: button as i32, modifiers: mods, ..Default::default() });
    }

    fn key(&mut self, ch: char, key: Key, mods: u32) {
        if let Some(editor) = self.editor.as_mut() {
            match key {
                Key::Enter => {
                    let text: String = editor.text.iter().collect();
                    self.editor = None;
                    if !text.trim().is_empty() {
                        self.send(Msg { kind: kind::NAVIGATE, text: Some(text.trim().to_owned()), ..Default::default() });
                    }
                }
                Key::Escape => self.editor = None,
                Key::Backspace if editor.cursor > 0 => {
                    editor.cursor -= 1;
                    editor.text.remove(editor.cursor);
                }
                Key::Delete if editor.cursor < editor.text.len() => {
                    editor.text.remove(editor.cursor);
                }
                Key::Left => editor.cursor = editor.cursor.saturating_sub(1),
                Key::Right => editor.cursor = (editor.cursor + 1).min(editor.text.len()),
                Key::Home => editor.cursor = 0,
                Key::End => editor.cursor = editor.text.len(),
                Key::None if mods & CTRL != 0 && ch == 'u' => {
                    editor.text.clear();
                    editor.cursor = 0;
                }
                Key::None if mods & CTRL != 0 && ch == 'q' => self.quit(),
                Key::None if mods & (CTRL | ALT) == 0 && !ch.is_control() => {
                    editor.text.insert(editor.cursor, ch);
                    editor.cursor += 1;
                }
                _ => (),
            }
            return;
        }

        // Browser shortcuts; everything else goes to the page.
        match (key, ch, mods) {
            (Key::None, 'q', CTRL) => self.quit(),
            (Key::None, 'l', CTRL) => self.edit_url(),
            (Key::None, 'r', CTRL) => self.send(Msg { kind: kind::RELOAD, ..Default::default() }),
            (Key::Left, _, ALT) => self.press(Button::Back),
            (Key::Right, _, ALT) => self.press(Button::Forward),
            _ => self.send(Msg { kind: kind::KEY, a: ch as i32, b: key as i32, modifiers: mods, ..Default::default() }),
        }
    }

    fn quit(&mut self) {
        self.quit = true;
        self.send(Msg { kind: kind::QUIT, ..Default::default() });
    }

    /// Draw everything into `screen`.
    pub fn render(&mut self, screen: &mut Screen) -> std::io::Result<()> {
        if screen.cols() != self.size.cols || screen.rows() != self.size.rows {
            screen.resize(self.size.cols, self.size.rows);
        }
        let cols = self.size.cols;
        let mut cells = screen.blank(Color::new(255, 255, 255));

        if let Some(frame) = &self.frame {
            screen.draw_frame(&mut cells, frame, 1, self.page_rows());
        }
        screen.draw_page_text(&mut cells, &self.text, 1, self.page_rows());

        // Top bar: buttons, then the title (or URL while there is none).
        screen.fill(&mut cells, 0, 0, cols, BAR_BG);
        self.buttons.clear();
        let mut x = 1;
        let reload = if self.page.loading { " ✕ " } else { " ↻ " };
        for (label, button, enabled) in [
            (" ← ", Button::Back, self.page.can_go_back),
            (" → ", Button::Forward, self.page.can_go_forward),
            (reload, Button::ReloadOrStop, true),
        ] {
            let fg = if enabled { BAR_FG } else { BUTTON_OFF };
            let width = screen.draw_text(&mut cells, x, 0, label, fg, BAR_BG, cols.saturating_sub(x));
            self.buttons.push((x, x + width, button));
            x += width;
        }
        x += 1;
        let title = if self.page.title.is_empty() { &self.page.url } else { &self.page.title };
        let width = screen.draw_text(&mut cells, x, 0, title, BAR_FG, BAR_BG, cols.saturating_sub(x + 1));
        self.buttons.push((x, x + width.max(1), Button::EditUrl));

        // Status line: editor, or a recent notice, or the link under the mouse, or the URL.
        let row = self.size.rows - 1;
        screen.fill(&mut cells, 0, row, cols, STATUS_BG);
        let mut cursor = None;
        if let Some(editor) = &self.editor {
            let prompt = " Go to: ";
            let used = screen.draw_text(&mut cells, 0, row, prompt, STATUS_FG, STATUS_BG, cols);
            // Scroll the text so the cursor stays visible.
            let room = cols.saturating_sub(used + 1) as usize;
            let start = editor.cursor.saturating_sub(room);
            let shown: String = editor.text[start..].iter().collect();
            screen.draw_text(&mut cells, used, row, &shown, BAR_FG, STATUS_BG, cols - used);
            cursor = Some(Point::new((used + (editor.cursor - start) as u32) as i32, row as i32));
        } else if let Some((text, at)) = self.notice.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(5)) {
            let _ = at;
            screen.draw_text(&mut cells, 1, row, text, NOTICE_FG, STATUS_BG, cols - 1);
        } else {
            let text = self.page.hovered_link.as_deref().unwrap_or(&self.page.url);
            screen.draw_text(&mut cells, 1, row, text, STATUS_FG, STATUS_BG, cols - 1);
        }

        screen.present(cells, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, "https://example.org/")
    }

    #[test]
    fn viewport_from_terminal() {
        let (w, h, ratio) = app().viewport();
        assert_eq!((w, h), (160, 88));
        assert!((ratio - 0.25).abs() < 1e-9, "8 px cells: a cell is 8 CSS px drawn as 2 device px");
    }

    #[test]
    fn click_in_page_goes_to_engine() {
        let mut app = app();
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col: 10, row: 3, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::MOUSE_DOWN, x: 21, y: 10, a: 1, ..Default::default() }]);
    }

    #[test]
    fn typing_a_url() {
        let mut app = app();
        app.handle(Input::Key { ch: 'l', key: Key::None, mods: CTRL });
        app.handle(Input::Key { ch: 'u', key: Key::None, mods: CTRL });
        for c in "wikipedia.org".chars() {
            app.handle(Input::Key { ch: c, key: Key::None, mods: 0 });
        }
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::NAVIGATE, text: Some("wikipedia.org".into()), ..Default::default() }]);
    }

    #[test]
    fn keys_reach_the_page() {
        let mut app = app();
        app.handle(Input::Key { ch: 'x', key: Key::None, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::KEY, a: 'x' as i32, ..Default::default() }]);
    }
}
