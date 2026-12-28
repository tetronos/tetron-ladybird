//! Browser UI state and behaviour: what the top bar and status line show, what
//! a click or key does, and the messages that go to the engine.
//!
//! Layout (rows): 0 tab strip (click a tab to show it, its × or a middle
//! click to close it, + for a new tab), 1 navigation buttons and the address
//! field (click it, or Ctrl+L, Alt+D or F6, to type a URL or search), 2..rows-1
//! the page, rows-1 the status line (page title, link under the mouse,
//! notices), or the find bar (Ctrl+F, F3: the query, the match count, ↑ ↓
//! for the previous and next match, × to close). Mouse first: every action
//! has a button; keys are a second path.

use std::time::{Duration, Instant};

use crate::gfx::{Color, Point};
use crate::input::{self, Input, Key, MouseKind, ALT, CTRL, SHIFT};
use crate::bookmarks::Bookmarks;
use crate::dialog;
use crate::files;
use crate::find;
use crate::menu::{self, Action, Menu, SelectItem, Target};
use crate::images::MediaRect;
use crate::links;
use crate::screen::{Frame, Screen, TextChar, CELL_H, CELL_W};
use crate::suggest::{self, Suggestion};
use crate::term::{Graphics, TermSize};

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
    /// Page zoom: a = percent.
    pub const ZOOM: u32 = 13;
    pub const NEW_TAB: u32 = 14;
    pub const CLOSE_TAB: u32 = 15;
    pub const ACTIVATE_TAB: u32 = 16;
    pub const DOWNLOAD: u32 = 17;
    pub const MEDIA: u32 = 18;
    pub const FIND: u32 = 19;
    pub const DIALOG: u32 = 20;
    pub const SELECT: u32 = 21;
    pub const SCREENSHOT: u32 = 22;
    pub const SOURCE: u32 = 23;
    pub const SUGGEST: u32 = 24;
    pub const SEARCH: u32 = 25;
    /// The desktop being shared: a line of its cell stream (a = 1), or its end.
    pub const SCREEN: u32 = 29;
    /// The user stops sharing the desktop.
    pub const SCREEN_STOP: u32 = 30;
    pub const LINKS: u32 = 26;
    pub const LINK_CLICK: u32 = 27;
    pub const FOCUS_START: u32 = 28;
}

/// TETRON_MSG_FIND's a: search for the text, the next or previous match, end.
pub mod find_step {
    pub const SEARCH: i32 = 0;
    pub const NEXT: i32 = 1;
    pub const PREVIOUS: i32 = -1;
    pub const END: i32 = 2;
}

/// Cells of the find bar's query field.
const FIND_FIELD_WIDTH: u32 = 30;

/// First row of the page: below the tab strip and the navigation row.
const PAGE_TOP: u32 = 2;
/// Widest a tab gets in the strip, in cells.
const TAB_WIDTH: u32 = 24;

/// Terminal rows the page scrolls per wheel notch.
const WHEEL_ROWS: f64 = 3.0;

/// Light theme, as tetron-browser and the tetron-wm Start Page.
const BAR_BG: Color = Color::new(232, 232, 232);
const BAR_FG: Color = Color::new(30, 30, 30);
const BUTTON_OFF: Color = Color::new(160, 160, 160);
const STATUS_BG: Color = Color::new(245, 245, 245);
const STATUS_FG: Color = Color::new(70, 70, 70);
const NOTICE_FG: Color = Color::new(150, 60, 0);
const FIELD_BG: Color = Color::new(255, 255, 255);
const FIELD_FG: Color = Color::new(20, 20, 20);
const SELECTION_BG: Color = Color::new(51, 103, 214);
const SELECTION_FG: Color = Color::new(255, 255, 255);
/// Tab strip: the active tab grey with dark text, the others light with
/// muted text, so the current tab stands out at a glance.
const TABS_BG: Color = Color::new(210, 210, 210);
const PROFILE_BG: Color = Color::new(190, 210, 240);
const PRIVATE_BG: Color = Color::new(90, 40, 130);
const PRIVATE_FG: Color = Color::new(255, 255, 255);
/// A page uses the camera or the microphone.
const CAPTURE_BG: Color = Color::new(190, 20, 20);
const CAPTURE_FG: Color = Color::new(255, 255, 255);
const TAB_BG: Color = Color::new(232, 232, 232);
const TAB_FG: Color = Color::new(90, 90, 90);
const TAB_ACTIVE_BG: Color = Color::new(165, 165, 165);
const TAB_ACTIVE_FG: Color = Color::new(0, 0, 0);

/// Link labels: dark on yellow, as other browsers' link hint extensions; the
/// letters typed already are muted.
const LABEL_BG: Color = Color::new(255, 214, 70);
/// For a label that touches the one before it, or the two would read as one.
const LABEL_BG_NEXT: Color = Color::new(255, 165, 60);
const LABEL_FG: Color = Color::new(20, 20, 20);
const LABEL_TYPED_FG: Color = Color::new(160, 125, 20);
/// How long the page may take to list its links.
const LINKS_TIMEOUT: Duration = Duration::from_secs(2);

/// What a top bar button does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Button {
    /// The zoom in the status line: back to 100%.
    ZoomReset,
    Back,
    Forward,
    ReloadOrStop,
    Home,
    Bookmark,
    EditUrl,
    Tab(u32),
    CloseTab(u32),
    NewTab,
    FindField,
    FindPrevious,
    FindNext,
    FindClose,
    DialogOk,
    DialogCancel,
    /// The sign of a shared desktop: stops it.
    StopSharing(u32),
    /// An answer of a permission prompt: its place in dialog::answers().
    Permission(usize),
}

#[derive(Default)]
struct Page {
    url: String,
    title: String,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    hovered_link: Option<String>,
    /// The page uses the camera, the microphone.
    camera: bool,
    microphone: bool,
    /// The page gets the screen or the tetron-wm desktop.
    screen: bool,
    /// The tab shows one image (its own address, not a page with pictures).
    image: bool,
    /// Page zoom in percent; 0 before the first change, which is 100.
    zoom: u32,
}

/// The steps of the page zoom in percent, as in desktop browsers.
const ZOOM_STEPS: [u32; 15] = [30, 50, 67, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500];

impl Page {
    fn zoom(&self) -> u32 {
        if self.zoom == 0 { 100 } else { self.zoom }
    }
}

/// The x of a drag point at a cell's edge: `middle` is the cell's middle,
/// `width` its width; the right edge going forward, the left edge going back.
fn drag_edge_x(middle: i32, width: u32, forward: bool) -> i32 {
    let half = (width / 2) as i32;
    if forward { middle - half + width as i32 - 1 } else { middle - half }
}

/// URL being typed in the address field: the text, the cursor (char index),
/// and whether all of it is selected (as when the field is first clicked:
/// typing then replaces the URL, as in a desktop browser).
struct Editor {
    text: Vec<char>,
    cursor: usize,
    selected: bool,
}

impl Editor {
    /// Drop the text if it is all selected, before typing over it.
    fn replace_selection(&mut self) {
        if std::mem::take(&mut self.selected) {
            self.text.clear();
            self.cursor = 0;
        }
    }

    fn insert(&mut self, c: char) {
        self.replace_selection();
        self.text.insert(self.cursor, c);
        self.cursor += 1;
    }

    fn text(&self) -> String {
        self.text.iter().collect()
    }

    /// The editing keys both fields share. Some(whether the text changed)
    /// when the key was one of them.
    fn edit(&mut self, ch: char, key: Key, mods: u32) -> Option<bool> {
        let before = self.text.clone();
        match key {
            Key::Backspace | Key::Delete if self.selected => self.replace_selection(),
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.cursor);
            }
            Key::Delete if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
            }
            Key::Backspace | Key::Delete => (),
            Key::Left | Key::Home => {
                self.cursor = if key == Key::Home || self.selected { 0 } else { self.cursor.saturating_sub(1) };
                self.selected = false;
            }
            Key::Right | Key::End => {
                self.cursor = if key == Key::End || self.selected { self.text.len() } else { (self.cursor + 1).min(self.text.len()) };
                self.selected = false;
            }
            Key::None if mods & CTRL != 0 && ch == 'a' => self.selected = true,
            Key::None if mods & CTRL != 0 && ch == 'u' => {
                self.text.clear();
                self.cursor = 0;
                self.selected = false;
            }
            Key::None if mods & (CTRL | ALT) == 0 && !ch.is_control() => self.insert(ch),
            _ => return None,
        }
        Some(self.text != before)
    }
}

/// The find bar: the query, whether keys go to it, and the engine's answer
/// (current match from 0, and the count when known).
struct FindBar {
    editor: Editor,
    focused: bool,
    result: Option<(u32, Option<u32>)>,
}

/// A page dialog waiting for an answer: its tab, kind (dialog::ALERT, ...),
/// message, and the prompt's answer being typed.
struct Dialog {
    tab: u32,
    kind: u32,
    message: String,
    editor: Editor,
    /// File upload: the names Tab found, or what is wrong with the paths.
    hint: String,
    /// Permission prompt: the button with the focus, and the token the answer
    /// carries back.
    focus: usize,
    token: String,
}

/// Link labels, from Alt+J or Alt+K until a pick or Esc. The engine is asked
/// first: `shown` is None until its answer, and letters typed meanwhile wait
/// in `typed`, so typing a known label fast does not send them to the page.
struct Links {
    background: bool,
    asked: Instant,
    typed: String,
    /// The targets, their labels, and the cells those start at (page rows).
    shown: Option<(Vec<links::Target>, Vec<String>, Vec<(u32, u32)>)>,
}

const DIALOG_BG: Color = Color::new(240, 240, 240);
const DIALOG_BORDER: Color = Color::new(120, 120, 120);

pub struct App {
    size: TermSize,
    /// Tabs in strip order, by engine tab id, and the active one (0 before
    /// the engine opened any).
    tabs: Vec<(u32, Page)>,
    active: u32,
    /// Shown before the first tab exists.
    no_page: Page,
    /// Focus the address field when the next tab opens (Ctrl+T, +).
    edit_on_open: bool,
    frame: Option<Frame>,
    text: Vec<TextChar>,
    /// Pictures on the page (Kitty graphics), with the frame and text.
    media: Vec<MediaRect>,
    /// Cells, or Kitty images for page pictures.
    graphics: Graphics,
    /// Largest paint scale (TETRON_LADYBIRD_MAX_SCALE): the frame costs
    /// scale squared more pixels to paint.
    max_scale: u32,
    /// The same cap for a tab that shows one image, so that its full size is
    /// real pixels also where cells are large. A still picture costs little CPU.
    image_max_scale: u32,
    /// The paint scale the engine was last told about.
    engine_scale: Option<u32>,
    /// The terminal can show Kitty images (the menu offers the switch).
    images_available: bool,
    /// Where the switch saves its choice (None: not saved, as in tests).
    images_choice: Option<std::path::PathBuf>,
    editor: Option<Editor>,
    /// Started on the start page: keys typed before its search box is there,
    /// sent to it then. None once it is.
    held_keys: Option<Vec<Msg>>,
    /// Suggestions under the address field while it is edited, the id of
    /// the last query sent for them, and the field's column and width.
    suggest: Option<suggest::List>,
    suggest_query: u32,
    field: (u32, u32),
    /// Where a left button drag on the page started (column, row).
    drag_from: Option<(u32, u32)>,
    /// Find in page, while its bar is open.
    find: Option<FindBar>,
    notice: Option<(String, Instant)>,
    /// Page source for the pager (see `source`).
    pager: Option<String>,
    /// The profile shown at the right of the tab strip, and whether it is
    /// private (bookmarks are then not changed).
    profile_label: Option<String>,
    private: bool,
    /// The search engine for the start page (see `set_search_engine`).
    search_engine: Option<(String, String)>,
    /// Hit areas from the last render: row, columns start..end.
    buttons: Vec<(u32, u32, u32, Button)>,
    outbox: Vec<Msg>,
    /// The right-click menu, while open.
    menu: Option<Menu>,
    /// Link labels, while open or asked for.
    links: Option<Links>,
    /// Where the last render drew the page's labels (see `draw_link_labels`).
    label_cells: Vec<(u32, u32, u32, usize)>,
    /// A press closed the labels: its drag and release are not for the page.
    press_taken: bool,
    /// The tab whose <select> list the menu is: it gets an answer however
    /// the menu closes.
    select_tab: Option<u32>,
    /// Page dialogs waiting for an answer, at most one per tab; the active
    /// tab's is shown, and takes the page's keys and clicks.
    dialogs: Vec<Dialog>,
    /// Bookmarks, the file they live in, and the start page made from them
    /// (its file and its URL).
    bookmarks: Bookmarks,
    bookmarks_path: Option<std::path::PathBuf>,
    start_page_path: Option<std::path::PathBuf>,
    start_url: String,
    /// Raw output for the terminal at the next render (OSC 52).
    terminal_output: Vec<String>,
    pub quit: bool,
}

impl App {
    pub fn new(size: TermSize, start_url: &str) -> App {
        let mut app = App {
            size,
            tabs: Vec::new(),
            active: 0,
            no_page: Page { url: start_url.to_owned(), ..Default::default() },
            edit_on_open: false,
            frame: None,
            text: Vec::new(),
            media: Vec::new(),
            graphics: Graphics::Cells,
            max_scale: 4,
            image_max_scale: 12,
            engine_scale: None,
            images_available: false,
            images_choice: None,
            editor: None,
            held_keys: None,
            suggest: None,
            suggest_query: 0,
            field: (0, 0),
            drag_from: None,
            find: None,
            notice: None,
            pager: None,
            profile_label: None,
            private: false,
            // The engine's default (see main.cpp) until it says otherwise.
            search_engine: Some(("DuckDuckGo".into(), "https://duckduckgo.com/?q=%s".into())),
            buttons: Vec::new(),
            outbox: Vec::new(),
            menu: None,
            links: None,
            label_cells: Vec::new(),
            press_taken: false,
            select_tab: None,
            dialogs: Vec::new(),
            bookmarks: Bookmarks::default(),
            bookmarks_path: None,
            start_page_path: None,
            start_url: "about:blank".into(),
            terminal_output: Vec::new(),
            quit: false,
        };
        // Nothing to show yet: start in the URL editor so typing goes somewhere.
        if start_url == "about:blank" || start_url.ends_with("/start.html") {
            app.editor = Some(Editor { text: Vec::new(), cursor: 0, selected: false });
        }
        app
    }

    /// Rows of the page area: all but the tab strip, the navigation row and
    /// the status line.
    pub fn page_rows(&self) -> u32 {
        self.size.rows.saturating_sub(PAGE_TOP + 1).max(1)
    }

    /// The active tab's page.
    fn page(&self) -> &Page {
        self.tabs.iter().find(|(id, _)| *id == self.active).map_or(&self.no_page, |(_, page)| page)
    }

    fn page_of(&mut self, tab: u32) -> Option<&mut Page> {
        self.tabs.iter_mut().find(|(id, _)| *id == tab).map(|(_, page)| page)
    }

    /// The engine opened a tab (asked for by the UI or by a page).
    pub fn tab_opened(&mut self, tab: u32, active: bool) {
        // A new tab goes right of the active one, as in desktop browsers.
        let at = self.tabs.iter().position(|(id, _)| *id == self.active).map_or(self.tabs.len(), |i| i + 1);
        self.tabs.insert(at, (tab, Page { url: "about:blank".into(), ..Default::default() }));
        if active || self.active == 0 {
            self.tab_activated(tab);
        }
        if std::mem::take(&mut self.edit_on_open) {
            self.edit_url();
        }
    }

    /// The engine made `tab` the active tab.
    pub fn tab_activated(&mut self, tab: u32) {
        if self.active == tab {
            return;
        }
        let first = self.active == 0;
        // Find is per page: the bar closes with the tab it searched.
        self.close_find();
        self.close_menu();
        self.links = None;
        self.active = tab;
        // The new tab's frame and text come next; do not show the old ones.
        self.frame = None;
        self.text.clear();
        self.media.clear();
        // (The first tab keeps the address field open when started blank.)
        if !first {
            self.editor = None;
        }
    }

    pub fn tab_closed(&mut self, tab: u32) {
        self.tabs.retain(|(id, _)| *id != tab);
        self.dialogs.retain(|d| d.tab != tab);
        if self.select_tab == Some(tab) {
            self.select_tab = None;
            self.menu = None;
        }
    }

    fn new_tab(&mut self) {
        self.edit_on_open = true;
        let text = if self.start_url == "about:blank" { None } else { Some(self.start_url.clone()) };
        self.send(Msg { kind: kind::NEW_TAB, text, ..Default::default() });
    }

    /// Use these bookmarks (from `path`) and keep the start page made from
    /// them at `start_page` (file), which new tabs and ⌂ open.
    pub fn set_bookmarks(&mut self, bookmarks: Bookmarks, path: Option<std::path::PathBuf>, start_page: Option<std::path::PathBuf>) {
        self.bookmarks = bookmarks;
        self.bookmarks_path = path;
        self.start_page_path = start_page;
        if let Some(page) = &self.start_page_path {
            self.start_url = format!("file://{}", page.display());
        }
        // Started on that page: the cursor goes to its search box (which has
        // autofocus), not to the address field.
        if self.tabs.is_empty() && self.no_page.url == self.start_url && self.search_engine.is_some() {
            self.editor = None;
            self.held_keys = Some(Vec::new());
        }
        self.write_start_page();
    }

    /// The search engine chosen in about:settings (name, query URL with %s),
    /// or None: the start page's search form follows it.
    pub fn set_search_engine(&mut self, engine: Option<(String, String)>) {
        if self.search_engine != engine {
            self.search_engine = engine;
            self.write_start_page();
            // A start page without a search box: to the address field, with
            // what was typed so far.
            if let (None, Some(keys)) = (&self.search_engine, self.held_keys.take()) {
                let text: Vec<char> = keys.iter().filter_map(|m| char::from_u32(m.a as u32)).filter(|c| !c.is_control()).collect();
                self.editor = Some(Editor { cursor: text.len(), text, selected: false });
            }
        }
    }

    fn write_start_page(&self) {
        if let Some(page) = &self.start_page_path {
            if let Some(dir) = page.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let search = self.search_engine.as_ref().map(|(name, url)| (name.as_str(), url.as_str()));
            let _ = std::fs::write(page, self.bookmarks.start_page(search));
        }
    }

    /// The profile (profile.rs): its label for the tab strip, None for the
    /// default one; private mode keeps the bookmarks as they are.
    pub fn set_profile(&mut self, label: Option<String>, private: bool) {
        self.profile_label = label;
        self.private = private;
    }

    /// Bookmark the page, or remove its bookmark.
    fn toggle_bookmark(&mut self) {
        if self.private {
            self.set_notice("private window: bookmarks are not changed".into());
            return;
        }
        let page = self.page();
        let (url, title) = (page.url.clone(), page.title.clone());
        if url == "about:blank" || url == self.start_url {
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let added = self.bookmarks.toggle(&title, &url, now);
        let saved = match &self.bookmarks_path {
            Some(path) => self.bookmarks.save(path).map_err(|e| e.to_string()),
            None => Err("no config directory".into()),
        };
        self.write_start_page();
        self.set_notice(match (added, saved) {
            (_, Err(e)) => format!("bookmarks not saved: {e}"),
            (true, Ok(())) => format!("bookmarked: {}", if title.is_empty() { &url } else { &title }),
            (false, Ok(())) => "bookmark removed".into(),
        });
    }

    fn close_tab(&mut self, tab: u32) {
        self.send(Msg { kind: kind::CLOSE_TAB, tab, ..Default::default() });
    }

    /// Show the tab `offset` places right (or left) of the active one, wrapping.
    fn cycle_tab(&mut self, offset: i32) {
        let Some(i) = self.tabs.iter().position(|(id, _)| *id == self.active) else { return };
        let n = self.tabs.len() as i32;
        let tab = self.tabs[((i as i32 + offset).rem_euclid(n)) as usize].0;
        self.send(Msg { kind: kind::ACTIVATE_TAB, tab, ..Default::default() });
    }

    /// `available`: the terminal can show Kitty images, so the page menu
    /// offers the switch between images and cells.
    pub fn set_graphics(&mut self, graphics: Graphics, max_scale: u32, available: bool) {
        self.graphics = graphics;
        self.max_scale = max_scale.max(1);
        self.images_available = available;
    }

    pub fn set_image_max_scale(&mut self, max_scale: u32) {
        self.image_max_scale = max_scale.max(1);
    }

    /// The tab shows one image, or a page again.
    pub fn set_image_page(&mut self, tab: u32, image: bool) {
        if let Some(page) = self.page_of(tab) {
            page.image = image;
        }
    }

    /// Page zoom of the active tab: a step up (1) or down (-1), or 100% (0).
    /// The page lays out as in a smaller or larger window. Its pictures and
    /// spaces change size, its letters can not: they are the terminal's.
    /// In a tab that shows an image, the image's own zoom (its keys).
    fn zoom(&mut self, step: i32) {
        if self.page().image {
            let ch = match step { 0 => '0', 1.. => '+', _ => '-' };
            self.send(Msg { kind: kind::KEY, a: ch as i32, ..Default::default() });
            return;
        }
        let was = self.page().zoom();
        let zoom = match step {
            0 => 100,
            1.. => ZOOM_STEPS.into_iter().find(|&z| z > was).unwrap_or(was),
            _ => ZOOM_STEPS.into_iter().rev().find(|&z| z < was).unwrap_or(was),
        };
        self.set_notice(format!("zoom {zoom}%"));
        if zoom == was {
            return;
        }
        let tab = self.active;
        if let Some(page) = self.page_of(tab) {
            page.zoom = zoom;
        }
        // The labels are for places on the page that move now.
        self.links = None;
        self.send(Msg { kind: kind::ZOOM, a: zoom as i32, tab, ..Default::default() });
    }

    /// The scale depends on what the active tab shows: tell the engine when it
    /// is another one than before, after a tab change for example. Called
    /// before the messages go out.
    pub fn sync_scale(&mut self) {
        let scale = self.scale();
        if self.engine_scale.replace(scale).is_some_and(|was| was != scale) {
            self.send(Msg { kind: kind::RESIZE, ..Default::default() });
        }
    }

    pub fn set_images_choice_path(&mut self, path: Option<std::path::PathBuf>) {
        self.images_choice = path;
    }

    /// Kitty images <-> cells: saved for the next start, and the engine paints
    /// at the new scale (a resize message makes it read the viewport again).
    fn toggle_images(&mut self) {
        self.graphics = if self.graphics == Graphics::Kitty { Graphics::Cells } else { Graphics::Kitty };
        let word = if self.graphics == Graphics::Kitty { "kitty" } else { "cells" };
        self.send(Msg { kind: kind::RESIZE, ..Default::default() });
        let what = if self.graphics == Graphics::Kitty { "pictures as images" } else { "pictures as cells" };
        let note = match &self.images_choice {
            Some(path) => match crate::term::save_images_choice(path, word) {
                Ok(()) => format!("{what} (saved)"),
                Err(e) => format!("{what} (not saved: {e})"),
            },
            None => what.to_owned(),
        };
        self.set_notice(note);
    }

    pub fn graphics(&self) -> Graphics {
        self.graphics
    }

    /// Paint scale: 1 for cells (2 x 4 device pixels per cell, one quadrant
    /// block); with Kitty graphics, the cell height in pixels over CELL_H,
    /// rounded, so pictures come out at about the terminal's resolution
    /// (3 on a 7 x 14 cell gives 6 x 12 pixels per cell, 4 on 8 x 16).
    pub fn scale(&self) -> u32 {
        if self.graphics != Graphics::Kitty {
            return 1;
        }
        let (_, cell_h) = self.size.cell_px();
        ((cell_h / CELL_H as f64).round() as u32).clamp(1, if self.page().image { self.image_max_scale } else { self.max_scale })
    }

    /// Device pixels per cell.
    pub fn cell_px(&self) -> (u32, u32) {
        (CELL_W * self.scale(), CELL_H * self.scale())
    }

    /// Page size in device pixels and the device pixel ratio for the engine.
    ///
    /// The page is rendered at cell_px() device pixels per cell and laid out
    /// as if a cell were as wide as a real terminal cell in CSS pixels. So
    /// text wraps where it would on a desktop browser window of the
    /// terminal's pixel size, whatever the scale. (The engine multiplies the
    /// ratio by the tab's zoom, see `zoom`.)
    pub fn viewport(&self) -> (u32, u32, f64) {
        let (cell_w, _) = self.size.cell_px();
        let (px_w, px_h) = self.cell_px();
        let ratio = px_w as f64 / cell_w;
        (self.size.cols * px_w, self.page_rows() * px_h, ratio)
    }

    pub fn take_messages(&mut self) -> Vec<Msg> {
        std::mem::take(&mut self.outbox)
    }

    fn send(&mut self, msg: Msg) {
        self.outbox.push(msg)
    }

    /// The queued messages without the address field's suggestion queries.
    #[cfg(test)]
    fn take_messages_but_suggest(&mut self) -> Vec<Msg> {
        self.take_messages().into_iter().filter(|m| m.kind != kind::SUGGEST).collect()
    }

    pub fn resize(&mut self, size: TermSize) {
        self.size = size;
        self.links = None;
        self.send(Msg { kind: kind::RESIZE, ..Default::default() });
    }

    pub fn set_frame(&mut self, tab: u32, frame: Frame) {
        if tab == self.active {
            self.frame = Some(frame)
        }
    }

    pub fn set_text(&mut self, tab: u32, text: Vec<TextChar>) {
        if tab == self.active {
            self.text = text
        }
    }

    pub fn set_media(&mut self, tab: u32, media: Vec<MediaRect>) {
        if tab == self.active {
            self.media = media
        }
    }

    pub fn set_page_state(&mut self, tab: u32, url: String, title: String, loading: bool, back: bool, forward: bool) {
        // Another page: the labels were for the one before.
        if tab == self.active && (self.page().url != url || (loading && !self.page().loading)) {
            self.links = None;
        }
        if let Some(page) = self.page_of(tab) {
            page.url = url;
            page.title = title;
            page.loading = loading;
            page.can_go_back = back;
            page.can_go_forward = forward;
        }
        // The start page is there: its search box gets the keys typed so far.
        if tab == self.active && !loading && self.page().url != "about:blank" {
            if let Some(keys) = self.held_keys.take() {
                if self.page().url == self.start_url {
                    self.send(Msg { kind: kind::FOCUS_START, ..Default::default() });
                }
                self.outbox.extend(keys);
            }
        }
    }

    /// The tab started or stopped using the camera or the microphone.
    pub fn set_capture(&mut self, tab: u32, camera: bool, microphone: bool, screen: bool) {
        if let Some(page) = self.page_of(tab) {
            page.camera = camera;
            page.microphone = microphone;
            page.screen = screen;
        }
    }

    /// What the tabs, also those in the background, capture now. None: nothing.
    fn capture_label(&self) -> Option<&'static str> {
        let camera = self.tabs.iter().any(|(_, p)| p.camera);
        let microphone = self.tabs.iter().any(|(_, p)| p.microphone);
        match (camera, microphone) {
            (true, true) => Some(" ● camera, mic "),
            (true, false) => Some(" ● camera "),
            (false, true) => Some(" ● mic "),
            (false, false) => None,
        }
    }

    /// A line of the shared desktop for the engine (true), or why it ended.
    pub fn screen_stream(&mut self, tab: u32, data: bool, text: Option<String>) {
        self.send(Msg { kind: kind::SCREEN, tab, a: data as i32, text, ..Default::default() });
    }

    pub fn set_hovered_link(&mut self, url: Option<String>) {
        let active = self.active;
        if let Some(page) = self.page_of(active) {
            page.hovered_link = url
        }
    }

    /// The page asked for a context menu at page device pixel (x, y).
    pub fn context_menu(&mut self, tab: u32, x: i32, y: i32, target: Target) {
        if tab != self.active {
            return;
        }
        let page = self.page();
        let mut items = Menu::build(&target, &page.url, page.can_go_back, page.can_go_forward);
        // On the page, a picture or a video (not a link): images or cells.
        if self.images_available && target.link.is_none() {
            let label = if self.graphics == Graphics::Kitty { "Show pictures as cells" } else { "Show pictures as images" };
            items.push((label.into(), Action::ToggleImages));
        }
        if items.is_empty() {
            return;
        }
        let (px_w, px_h) = self.cell_px();
        let col = (x.max(0) as u32) / px_w;
        let row = (y.max(0) as u32) / px_h + PAGE_TOP;
        self.close_menu();
        self.links = None;
        self.menu = Some(Menu::new(items, col + 1, row + 1, self.size.cols, self.size.rows - 1, PAGE_TOP));
    }

    /// A <select> on the page opened: its list as a menu below the box.
    pub fn select(&mut self, tab: u32, x: i32, y: i32, list: Vec<SelectItem>) {
        let (items, selected) = Menu::build_select(&list);
        if tab != self.active || items.is_empty() {
            self.send(Msg { kind: kind::SELECT, tab, a: -1, ..Default::default() });
            return;
        }
        self.close_menu();
        self.links = None;
        let (px_w, px_h) = self.cell_px();
        let col = (x.max(0) as u32) / px_w;
        let row = (y.max(0) as u32).div_ceil(px_h) + PAGE_TOP;
        let mut menu = Menu::new(items, col, row, self.size.cols, self.size.rows - 1, PAGE_TOP);
        menu.select(selected);
        menu.armed = false;
        self.menu = Some(menu);
        self.select_tab = Some(tab);
    }

    /// Close the menu; a <select> list closed without a choice says so.
    fn close_menu(&mut self) {
        self.menu = None;
        if let Some(tab) = self.select_tab.take() {
            self.send(Msg { kind: kind::SELECT, tab, a: -1, ..Default::default() });
        }
    }

    /// A page dialog for `tab` (alert, confirm, prompt). The page waits.
    pub fn dialog(&mut self, tab: u32, kind: u32, message: String, default: String) {
        self.dialogs.retain(|d| d.tab != tab);
        if kind == dialog::NONE {
            return;
        }
        // A permission prompt has no field: its default text is the token.
        let (default, token) = if !dialog::answers(kind).is_empty() { (String::new(), default) } else { (default, String::new()) };
        // A file path starts in the home folder, ready for more typing or Tab.
        let file = dialog::is_file(kind);
        let default = if file && default.is_empty() { "~/".to_owned() } else { default };
        let text: Vec<char> = default.chars().collect();
        let editor = Editor { cursor: text.len(), selected: !file && !text.is_empty(), text };
        self.dialogs.push(Dialog { tab, kind, message, editor, hint: String::new(), focus: 0, token });
        if tab == self.active {
            self.close_menu();
            self.links = None;
            self.editor = None;
            if let Some(find) = self.find.as_mut() {
                find.focused = false;
            }
        }
    }

    fn active_dialog(&mut self) -> Option<&mut Dialog> {
        let tab = self.active;
        self.dialogs.iter_mut().find(|d| d.tab == tab)
    }

    /// Answer the active tab's dialog: OK (with the prompt's text, or the
    /// files' paths, one per line) or Cancel. Paths that name no file keep
    /// the dialog open with the reason under the field.
    fn answer_dialog(&mut self, ok: bool) {
        let tab = self.active;
        let Some(i) = self.dialogs.iter().position(|d| d.tab == tab) else { return };
        if !dialog::answers(self.dialogs[i].kind).is_empty() {
            // Enter takes the button with the focus, Esc decides nothing.
            let answer = if ok { self.dialogs[i].focus } else { 0 };
            return self.answer_permission(answer);
        }
        let d = &mut self.dialogs[i];
        let mut text = None;
        if ok && d.kind == dialog::PROMPT {
            text = Some(d.editor.text());
        } else if ok && dialog::is_file(d.kind) {
            match files::resolve(&d.editor.text(), d.kind == dialog::FILES) {
                Ok(paths) => text = Some(paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n")),
                Err(error) => {
                    d.hint = error;
                    return;
                }
            }
        }
        self.dialogs.remove(i);
        self.send(Msg { kind: kind::DIALOG, tab, a: ok as i32, text, ..Default::default() });
    }

    /// Answer the active tab's permission prompt with a button of
    /// dialog::answers().
    fn answer_permission(&mut self, button: usize) {
        let tab = self.active;
        let Some(i) = self.dialogs.iter().position(|d| d.tab == tab) else { return };
        let Some(&(_, a)) = dialog::answers(self.dialogs[i].kind).get(button) else { return };
        let Dialog { kind, token, .. } = self.dialogs.remove(i);
        self.send(Msg { kind: kind::DIALOG, tab, a, b: kind as i32, text: Some(token), ..Default::default() });
    }

    /// Keys while the active tab has a dialog: Enter is OK, Esc Cancel, the
    /// field takes the editing keys, Tab completes a file path, and Tab and
    /// the arrows move between a permission prompt's buttons. False for other
    /// keys.
    fn dialog_key(&mut self, ch: char, key: Key, mods: u32) -> bool {
        let Some(dialog) = self.active_dialog() else { return false };
        match key {
            Key::Enter => self.answer_dialog(true),
            Key::Escape => self.answer_dialog(false),
            Key::Tab | Key::Left | Key::Right if !dialog::answers(dialog.kind).is_empty() => {
                let count = dialog::answers(dialog.kind).len();
                let back = key == Key::Left || (key == Key::Tab && mods & input::SHIFT != 0);
                dialog.focus = (dialog.focus + if back { count - 1 } else { 1 }) % count;
            }
            Key::Tab if dialog::is_file(dialog.kind) => {
                let (text, found) = files::complete(&dialog.editor.text(), dialog.kind == dialog::FILES);
                dialog.hint = if found.is_empty() { String::new() } else { found.join("  ") };
                dialog.editor.text = text.chars().collect();
                dialog.editor.cursor = dialog.editor.text.len();
                dialog.editor.selected = false;
            }
            _ if dialog::has_field(dialog.kind) => {
                let edited = dialog.editor.edit(ch, key, mods);
                if edited == Some(true) {
                    dialog.hint.clear();
                }
                return edited.is_some();
            }
            _ => return false,
        }
        true
    }

    fn run(&mut self, action: Action) {
        match action {
            Action::OpenTab(url) => self.send(Msg { kind: kind::NEW_TAB, text: Some(url), ..Default::default() }),
            Action::OpenImage(url) => self.send(Msg { kind: kind::NEW_TAB, a: 2, text: Some(url), ..Default::default() }),
            Action::OpenBackgroundTab(url) => self.send(Msg { kind: kind::NEW_TAB, a: 1, text: Some(url), ..Default::default() }),
            Action::Copy(text) => {
                self.terminal_output.push(menu::osc52(&text));
                #[cfg(not(test))]
                menu::desktop_clipboard(&text);
                self.set_notice("copied".into());
            }
            Action::Download(url) => {
                self.set_notice(format!("saving {url}"));
                self.send(Msg { kind: kind::DOWNLOAD, text: Some(url), ..Default::default() });
            }
            Action::OpenInApp(url) => match menu::open_in_app(&url) {
                Ok(()) => self.set_notice(format!("opened in default app: {url}")),
                Err(e) => self.set_notice(e),
            },
            Action::ToggleImages => self.toggle_images(),
            Action::PlayInPlayer(url) => match menu::play_in_player(&url) {
                Ok(()) => self.set_notice(format!("playing in video player: {url}")),
                Err(e) => self.set_notice(e),
            },
            Action::Back => self.press(Button::Back),
            Action::Forward => self.press(Button::Forward),
            Action::Reload => self.send(Msg { kind: kind::RELOAD, ..Default::default() }),
            Action::Media(a) => self.send(Msg { kind: kind::MEDIA, a, ..Default::default() }),
            Action::Bookmark => self.bookmark_page(),
            Action::Find => self.open_find(),
            Action::Zoom(step) => self.zoom(step),
            Action::ShowKeys => self.show_keys(),
            Action::Press(ch, key, mods) => self.key(ch, key, mods),
            Action::LinkLabels(background) => self.toggle_links(background),
            Action::Screenshot => {
                self.set_notice("taking a screenshot".into());
                self.send(Msg { kind: kind::SCREENSHOT, ..Default::default() });
            }
            Action::Search(query) => self.send(Msg { kind: kind::SEARCH, text: Some(query), ..Default::default() }),
            Action::ViewSource => {
                self.set_notice("getting the page source".into());
                self.send(Msg { kind: kind::SOURCE, ..Default::default() });
            }
            Action::Choose(id) => {
                if let Some(tab) = self.select_tab.take() {
                    self.send(Msg { kind: kind::SELECT, tab, a: id as i32, ..Default::default() });
                }
            }
            Action::Heading | Action::Disabled => (),
        }
    }

    fn bookmark_page(&mut self) {
        if !self.bookmarks.contains(&self.page().url) {
            self.toggle_bookmark();
        }
    }

    /// Mouse on an open menu: highlight on move, run on release over an
    /// item; a press outside closes it. True if the menu took the event.
    fn menu_mouse(&mut self, mouse: MouseKind, button: u32, col: u32, row: u32) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false };
        let item = menu.item_at(col, row);
        match mouse {
            MouseKind::Move => {
                if let Some(i) = item {
                    menu.selected = i;
                    menu.armed = true;
                }
            }
            MouseKind::Down if !menu.contains(col, row) => self.close_menu(),
            MouseKind::Down => menu.armed = true,
            // The release of the click that opened a <select> list.
            MouseKind::Up if !menu.armed => menu.armed = true,
            MouseKind::Up => {
                // The release of the right click that opened the menu lands on
                // its first item: only act on a left release, or a right one
                // after moving.
                if let Some(i) = item.filter(|_| button == input::LEFT || button == input::RIGHT) {
                    let action = menu.items[i].1.clone();
                    if button == input::LEFT || i != 0 {
                        self.menu = None;
                        self.run(action);
                        // A <select> list closed by its own choice is answered.
                        self.close_menu();
                    }
                }
            }
        }
        true
    }

    fn menu_key(&mut self, key: Key) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false };
        let page = menu.shown.saturating_sub(1).max(1) as i32;
        match key {
            Key::Up => menu.step(-1, true),
            Key::Down | Key::Tab => menu.step(1, true),
            Key::PageUp => menu.step(-page, false),
            Key::PageDown => menu.step(page, false),
            Key::Home => menu.step(-(menu.items.len() as i32), false),
            Key::End => menu.step(menu.items.len() as i32, false),
            Key::Enter => {
                let action = menu.items[menu.selected].1.clone();
                if action.active() {
                    self.menu = None;
                    self.run(action);
                }
                self.close_menu();
            }
            _ => self.close_menu(),
        }
        true
    }

    /// Text the page put on the clipboard: to the terminal's clipboard.
    /// The page source the engine sent (TETRON_MSG_SOURCE): shown in the
    /// pager by the UI loop, if its tab is still the active one.
    pub fn source(&mut self, tab: u32, text: String) {
        if tab == self.active {
            self.notice = None;
            self.pager = Some(text);
        }
    }

    /// Text waiting for the pager.
    pub fn take_pager(&mut self) -> Option<String> {
        self.pager.take()
    }

    pub fn copy(&mut self, text: String) {
        self.run(Action::Copy(text));
    }

    pub fn set_notice(&mut self, text: String) {
        self.notice = Some((text, Instant::now()))
    }

    /// Open the find bar, or focus it, with its query selected (typing
    /// replaces it; Enter finds it again).
    fn open_find(&mut self) {
        self.editor = None;
        match self.find.as_mut() {
            Some(find) => {
                find.focused = true;
                find.editor.selected = !find.editor.text.is_empty();
            }
            None => self.find = Some(FindBar { editor: Editor { text: Vec::new(), cursor: 0, selected: false }, focused: true, result: None }),
        }
    }

    /// Close the find bar; the engine leaves the current match selected.
    fn close_find(&mut self) {
        if self.find.take().is_some() {
            let tab = self.active;
            self.send(Msg { kind: kind::FIND, tab, a: find_step::END, ..Default::default() });
        }
    }

    /// The query changed: search again from the start.
    fn find_query_changed(&mut self) {
        let Some(find) = self.find.as_mut() else { return };
        find.result = None;
        let text = find.editor.text();
        self.send(Msg { kind: kind::FIND, a: find_step::SEARCH, text: Some(text), ..Default::default() });
    }

    /// Next (or previous) match; opens the bar when it is closed.
    fn find_step(&mut self, step: i32) {
        match &self.find {
            Some(find) if !find.editor.text.is_empty() => self.send(Msg { kind: kind::FIND, a: step, ..Default::default() }),
            _ => self.open_find(),
        }
    }

    /// The engine's answer to a search or step: the current match (from 0)
    /// and the count, or None while it is not known.
    pub fn set_find_result(&mut self, tab: u32, current: u32, total: Option<u32>) {
        if tab == self.active {
            if let Some(find) = self.find.as_mut() {
                find.result = Some((current, total));
            }
        }
    }

    /// Keys while the find bar has focus.
    fn find_key(&mut self, ch: char, key: Key, mods: u32) {
        let Some(find) = self.find.as_mut() else { return };
        match key {
            Key::Escape => self.close_find(),
            Key::Enter | Key::Down => self.find_step(if mods & SHIFT != 0 { find_step::PREVIOUS } else { find_step::NEXT }),
            Key::Up => self.find_step(find_step::PREVIOUS),
            Key::F(3) => self.find_step(if mods & SHIFT != 0 { find_step::PREVIOUS } else { find_step::NEXT }),
            Key::None if mods & CTRL != 0 && ch == 'f' => find.editor.selected = !find.editor.text.is_empty(),
            Key::None if mods & CTRL != 0 && ch == 'q' => self.quit(),
            _ => {
                if find.editor.edit(ch, key, mods) == Some(true) {
                    self.find_query_changed();
                }
            }
        }
    }

    /// Alt+J (Alt+K: `background`): ask the engine for what can be clicked on
    /// screen. The same key again closes the labels; the other one switches.
    fn toggle_links(&mut self, background: bool) {
        if self.links.take().is_some_and(|l| l.background == background) {
            return;
        }
        // The keys go to the labels, not to a field of ours.
        self.editor = None;
        self.suggest = None;
        if let Some(find) = self.find.as_mut() {
            find.focused = false;
        }
        self.links = Some(Links { background, asked: Instant::now(), typed: String::new(), shown: None });
        self.send(Msg { kind: kind::LINKS, ..Default::default() });
    }

    /// The engine's answer: what can be clicked on screen (tetron_ui_links).
    pub fn set_links(&mut self, tab: u32, targets: Vec<links::Target>) {
        if tab != self.active {
            return;
        }
        if self.links.as_ref().is_none_or(|l| l.shown.is_some()) {
            return;
        }
        let labels = links::labels(targets.len());
        let cells = links::place(&targets, &labels, &self.text, self.cell_px(), self.size.cols, self.page_rows());
        let Some(open) = self.links.as_mut() else { return };
        open.shown = Some((targets, labels, cells));
        // Letters typed before the answer came.
        for c in std::mem::take(&mut open.typed).chars() {
            self.type_label(c);
        }
    }

    /// One more letter of a label; the last one picks its target.
    fn type_label(&mut self, letter: char) {
        // The bar's labels are one letter and no start of a page's label: they
        // work before the page has answered, or if it never does.
        let button = self.bar_labels().into_iter().find(|b| b.2 == letter).map(|b| b.3);
        let Some(open) = self.links.as_mut() else { return };
        if let Some(button) = button.filter(|_| open.typed.is_empty()) {
            self.links = None;
            self.press(button);
            return;
        }
        open.typed.push(letter);
        let Some((_, labels, _)) = &open.shown else {
            if open.asked.elapsed() > LINKS_TIMEOUT {
                self.links = None;
                self.set_notice("no labels on the page: it does not answer".into());
            }
            return;
        };
        match links::find(labels, &open.typed) {
            links::Match::Partial => (),
            // A letter no label goes on with: as if not typed.
            links::Match::Nothing => {
                open.typed.pop();
            }
            links::Match::Picked(i) => self.pick_link(i),
        }
    }

    /// Open or focus target `i`, and close the labels. A background tab needs
    /// an address; a button or a field is clicked with either key.
    fn pick_link(&mut self, i: usize) {
        let Some(open) = self.links.take() else { return };
        let Some(target) = open.shown.and_then(|(targets, _, _)| targets.into_iter().nth(i)) else { return };
        self.send(match target.url.filter(|_| open.background) {
            Some(url) => Msg { kind: kind::NEW_TAB, a: 1, text: Some(url), ..Default::default() },
            None => Msg { kind: kind::LINK_CLICK, a: i as i32, ..Default::default() },
        });
    }

    /// Keys while labels are open (or asked for). False: not for the labels,
    /// which are then closed (a shortcut, or a key that scrolls the page).
    fn links_key(&mut self, ch: char, key: Key, mods: u32) -> bool {
        let Some(open) = self.links.as_mut() else { return false };
        match key {
            Key::Escape | Key::Enter => self.links = None,
            Key::Backspace => {
                open.typed.pop();
            }
            Key::None if mods & !SHIFT == 0 => self.type_label(ch.to_ascii_lowercase()),
            _ => {
                self.links = None;
                return false;
            }
        }
        true
    }

    /// The labels of the tab strip and the navigation row, while labels are
    /// open: column, row, the letter (always the same one, so it can be learned:
    /// Alt+J B is Back), and the button. Tabs have their number. They are drawn
    /// in the blank cell before the button's sign, from the hit areas of the
    /// last render.
    fn bar_labels(&self) -> Vec<(u32, u32, char, Button)> {
        if self.links.as_ref().is_none_or(|l| !l.typed.is_empty()) {
            return Vec::new();
        }
        let page = self.page();
        self.buttons
            .iter()
            .filter_map(|&(row, start, _, button)| {
                let (col, letter) = match button {
                    Button::Tab(tab) => {
                        let n = self.tabs.iter().position(|(id, _)| *id == tab)? as u32 + 1;
                        (start, char::from_digit(n, 10)?)
                    }
                    Button::CloseTab(tab) if tab == self.active => (start.saturating_sub(1), 'x'),
                    Button::NewTab => (start, 't'),
                    Button::Back if page.can_go_back => (start, 'b'),
                    Button::Forward if page.can_go_forward => (start, 'n'),
                    Button::ReloadOrStop => (start, 'r'),
                    Button::Home => (start, 'h'),
                    Button::Bookmark if page.url != "about:blank" && page.url != self.start_url => (start, 'm'),
                    Button::EditUrl => (start, 'u'),
                    _ => return None,
                };
                Some((col, row, letter, button))
            })
            .collect()
    }

    /// The list of keys (F1), in the middle of the page.
    fn show_keys(&mut self) {
        self.close_menu();
        self.links = None;
        let (cols, rows) = (self.size.cols, self.size.rows - 1);
        let mut menu = Menu::new(Menu::build_keys(), 0, PAGE_TOP, cols, rows, PAGE_TOP);
        menu.col = cols.saturating_sub(menu.size().0) / 2;
        self.menu = Some(menu);
    }

    /// The page's labels: target column, row (of the screen), text, its number,
    /// and whether the letters typed so far leave it possible.
    fn link_labels(&self) -> Vec<(u32, u32, &str, usize, bool)> {
        let Some(open) = &self.links else { return Vec::new() };
        let Some((_, labels, places)) = &open.shown else { return Vec::new() };
        let label = |(n, (&(col, row), label)): (usize, (&(u32, u32), &'_ String))| (col, row + PAGE_TOP, n, label.starts_with(&open.typed));
        places.iter().zip(labels).enumerate().map(label).map(|(col, row, n, possible)| (col, row, labels[n].as_str(), n, possible)).collect()
    }

    /// Draw the page's labels over the page text, in front of what they are
    /// for (see `links::make_room`). Labels ruled out by the letters typed
    /// leave their cells empty, so that the text does not move while typing.
    /// Returns the cells of each: column, row, width, number.
    fn draw_link_labels(&self, screen: &Screen, cells: &mut [crate::output::Cell]) -> Vec<(u32, u32, u32, usize)> {
        let typed = self.links.as_ref().map_or(0, |l| l.typed.len());
        let mut labels = self.link_labels();
        labels.sort_by_key(|&(col, row, ..)| (row, col));
        let mut drawn = Vec::new();
        for labels in labels.chunk_by(|a, b| a.1 == b.1) {
            let row = labels[0].1;
            let start = (row * self.size.cols) as usize;
            let cells_of_row = &mut cells[start..start + self.size.cols as usize];
            let kinds: Vec<links::Kind> = cells_of_row
                .iter()
                .map(|c| match c.grapheme.as_ref().and_then(|g| g.char.chars().next()) {
                    None | Some(' ') => links::Kind::Blank,
                    Some(c) if c.is_alphanumeric() => links::Kind::Word,
                    Some(_) => links::Kind::Other,
                })
                .collect();
            let widths: Vec<(usize, usize)> = labels.iter().map(|l| (l.0 as usize, l.2.len())).collect();
            let pieces = links::make_room(&kinds, &widths);
            // The cells in their new places; a label's get the background of
            // the next one for now.
            let old: Vec<_> = cells_of_row.iter_mut().map(|c| (c.grapheme.take(), c.quadrant)).collect();
            let mut background = old[old.len() - 1].1;
            for (col, piece) in pieces.iter().enumerate().rev() {
                if let links::Piece::Cell(from) = piece {
                    background = old[*from].1;
                    // (A wide character cut in half by the end of the row goes.)
                    let cut = |g: &crate::output::Grapheme| col - g.index.min(col) + g.width > pieces.len();
                    cells_of_row[col].grapheme = old[*from].0.clone().filter(|g| !cut(g));
                }
                cells_of_row[col].quadrant = background;
            }
            let mut before = (0, LABEL_BG);
            for (n, &(_, _, label, number, possible)) in labels.iter().enumerate() {
                let Some(col) = pieces.iter().position(|p| *p == links::Piece::Label(n)).map(|c| c as u32) else { continue };
                if !possible {
                    continue;
                }
                let text = label.to_uppercase();
                let bg = if col > 0 && before == (col, LABEL_BG) { LABEL_BG_NEXT } else { LABEL_BG };
                let width = screen.draw_text(cells, col, row, &text, LABEL_FG, bg, self.size.cols - col);
                screen.draw_text(cells, col, row, &text[..typed], LABEL_TYPED_FG, bg, self.size.cols - col);
                before = (col + width, bg);
                drawn.push((col, row, width, number));
            }
        }
        drawn
    }

    /// Page device pixel position of the middle of a terminal cell.
    fn page_px(&self, col: u32, row: u32) -> (i32, i32) {
        let row = row.saturating_sub(PAGE_TOP);
        let (px_w, px_h) = self.cell_px();
        ((col * px_w + px_w / 2) as i32, (row * px_h + px_h / 2) as i32)
    }

    fn in_page(&self, row: u32) -> bool {
        row >= PAGE_TOP && row < PAGE_TOP + self.page_rows()
    }

    pub fn handle(&mut self, event: Input) {
        match event {
            Input::Key { ch, key, mods } => self.key(ch, key, mods),
            Input::Paste(_) if self.links.is_some() => self.links = None,
            Input::Paste(text) if self.editor.is_none() && self.active_dialog().is_some() => {
                if let Some(dialog) = self.active_dialog().filter(|d| dialog::has_field(d.kind)) {
                    text.chars().filter(|c| !c.is_control()).for_each(|c| dialog.editor.insert(c));
                }
            }
            Input::Paste(text) => match (self.editor.as_mut(), self.find.as_mut().filter(|f| f.focused)) {
                (Some(editor), _) => text.chars().filter(|c| !c.is_control()).for_each(|c| editor.insert(c)),
                (None, Some(find)) => {
                    text.chars().filter(|c| !c.is_control()).for_each(|c| find.editor.insert(c));
                    self.find_query_changed();
                }
                (None, None) => self.send(Msg { kind: kind::PASTE, text: Some(text), ..Default::default() }),
            },
            Input::Mouse { kind: mouse, button, col, row, mods } => self.mouse(mouse, button, col, row, mods),
            Input::Wheel { col, row, dy, .. } if self.menu.as_ref().is_some_and(|m| m.contains(col, row)) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.scroll_by(dy * WHEEL_ROWS as i32);
                }
            }
            Input::Wheel { col, row, dx, dy, mods } => {
                // The page moves under an open menu (a <select> list) or
                // labels: close them.
                self.close_menu();
                self.links = None;
                if self.in_page(row) {
                    // Ladybird reads wheel deltas in CSS pixels: a cell row is
                    // px_h device pixels, px_h / ratio CSS pixels.
                    let (x, y) = self.page_px(col, row);
                    let (_, _, ratio) = self.viewport();
                    let (_, px_h) = self.cell_px();
                    let step = (WHEEL_ROWS * px_h as f64 / ratio).round() as i32;
                    self.send(Msg { kind: kind::WHEEL, x, y, a: dx * step, b: dy * step, modifiers: mods, ..Default::default() });
                }
            }
            Input::Focus(_) => (),
        }
    }

    fn press(&mut self, button: Button) {
        match button {
            Button::Back if self.page().can_go_back => self.send(Msg { kind: kind::HISTORY, a: -1, ..Default::default() }),
            Button::Forward if self.page().can_go_forward => self.send(Msg { kind: kind::HISTORY, a: 1, ..Default::default() }),
            Button::ReloadOrStop => {
                let kind = if self.page().loading { kind::STOP } else { kind::RELOAD };
                self.send(Msg { kind, ..Default::default() })
            }
            Button::EditUrl => self.edit_url(),
            Button::Home => {
                let url = self.start_url.clone();
                self.send(Msg { kind: kind::NAVIGATE, text: Some(url), ..Default::default() })
            }
            Button::Bookmark => self.toggle_bookmark(),
            Button::Tab(tab) => self.send(Msg { kind: kind::ACTIVATE_TAB, tab, ..Default::default() }),
            Button::CloseTab(tab) => self.close_tab(tab),
            Button::NewTab => self.new_tab(),
            Button::FindField => self.open_find(),
            Button::FindPrevious => self.find_step(find_step::PREVIOUS),
            Button::FindNext => self.find_step(find_step::NEXT),
            Button::FindClose => self.close_find(),
            Button::DialogOk => self.answer_dialog(true),
            Button::DialogCancel => self.answer_dialog(false),
            Button::ZoomReset => self.zoom(0),
            Button::StopSharing(tab) => self.send(Msg { kind: kind::SCREEN_STOP, tab, ..Default::default() }),
            Button::Permission(button) => self.answer_permission(button),
            _ => (),
        }
    }

    /// The copy menu of the address field, below the clicked cell. While
    /// the field is being edited it copies the typed text.
    fn address_menu(&mut self, col: u32, row: u32) {
        let page = self.page();
        let url = match &self.editor {
            Some(editor) if !editor.text.is_empty() => editor.text.iter().collect(),
            _ => page.url.clone(),
        };
        let items = Menu::build_address(&url, &page.title);
        if !items.is_empty() {
            self.close_menu();
            self.menu = Some(Menu::new(items, col, row + 1, self.size.cols, self.size.rows - 1, row + 1));
        }
    }

    /// Ask the engine for suggestions for what is typed in the address
    /// field; an empty field has none.
    fn query_suggestions(&mut self, text: String) {
        self.suggest_query = self.suggest_query.wrapping_add(1);
        if text.trim().is_empty() {
            self.suggest = None;
        }
        self.send(Msg { kind: kind::SUGGEST, a: self.suggest_query as i32, text: Some(text), ..Default::default() });
    }

    /// The engine's suggestions (tetron_ui_suggestions): shown under the
    /// field if they are for the text it has now. A row chosen with the
    /// keys stays chosen when the same row comes again.
    pub fn suggestions(&mut self, query: u32, rows: Vec<Suggestion>) {
        let Some(editor) = &self.editor else { return };
        if query != self.suggest_query || editor.text.is_empty() {
            return;
        }
        if rows.is_empty() {
            self.suggest = None;
            return;
        }
        let (typed, chosen) = match &self.suggest {
            Some(list) => (list.typed.clone(), list.selected.and_then(|i| list.rows.get(i)).map(|r| r.text.clone())),
            None => (editor.text(), None),
        };
        let (col, width) = self.field;
        let mut list = suggest::List::new(rows, typed, col, PAGE_TOP, width.max(20).min(self.size.cols.saturating_sub(col)));
        list.selected = chosen.and_then(|text| list.rows.iter().position(|r| r.text == text));
        self.suggest = Some(list);
    }

    /// Go to a suggestion: the field takes its text and the tab loads it.
    fn go_to_suggestion(&mut self, i: usize) {
        let Some(row) = self.suggest.as_ref().and_then(|l| l.rows.get(i)) else { return };
        let text = row.text.clone();
        self.editor = None;
        self.suggest = None;
        self.send(Msg { kind: kind::NAVIGATE, text: Some(text), ..Default::default() });
    }

    /// Focus the address field with the URL selected.
    fn edit_url(&mut self) {
        let url = &self.page().url;
        let text: Vec<char> = if url == "about:blank" || *url == self.start_url { Vec::new() } else { url.chars().collect() };
        let cursor = text.len();
        self.editor = Some(Editor { text, cursor, selected: true });
        self.suggest = None;
        if let Some(find) = self.find.as_mut() {
            find.focused = false;
        }
    }

    fn mouse(&mut self, mouse: MouseKind, button: u32, col: u32, row: u32, mods: u32) {
        if self.menu_mouse(mouse, button, col, row) {
            return;
        }
        // A press with labels open: on a label it picks that, elsewhere on the
        // page it only closes them. The text is not where it was, so the page
        // would get a click beside what the user sees.
        if self.press_taken && mouse != MouseKind::Down {
            self.press_taken = mouse != MouseKind::Up;
            return;
        }
        self.press_taken = false;
        if mouse == MouseKind::Down && self.links.is_some() {
            let label = self.label_cells.iter().find(|l| l.1 == row && col >= l.0 && col < l.0 + l.2).map(|l| l.3);
            if let Some(n) = label {
                self.pick_link(n);
            }
            self.links = None;
            if self.in_page(row) {
                self.press_taken = true;
                return;
            }
        }
        // Suggestions: a left click on one goes there.
        if self.editor.is_some() {
            let bottom = self.size.rows - 1;
            if let Some(i) = self.suggest.as_ref().and_then(|l| l.hit(col, row, bottom)) {
                if mouse == MouseKind::Up && button == input::LEFT {
                    self.go_to_suggestion(i);
                }
                return;
            }
        }
        // Tab strip and navigation row: buttons act on release of the left
        // button; a middle click on a tab closes it.
        if row < PAGE_TOP {
            let hit = self.buttons.iter().find(|(r, start, end, _)| *r == row && col >= *start && col < *end).map(|b| b.3);
            // A right click on the address field opens its copy menu (on the
            // press, as page menus do; the release then lands outside it).
            if mouse == MouseKind::Down && button == input::RIGHT && hit == Some(Button::EditUrl) {
                self.address_menu(col, row);
                return;
            }
            if mouse == MouseKind::Up {
                match (hit, button) {
                    (Some(b), input::LEFT) => self.press(b),
                    (Some(Button::Tab(tab)), input::MIDDLE) => self.close_tab(tab),
                    _ => (),
                }
            }
            return;
        }
        // Status line: the find bar's field and buttons, on release of the left button.
        if row == self.size.rows - 1 {
            let hit = self.buttons.iter().find(|(r, start, end, _)| *r == row && col >= *start && col < *end).map(|b| b.3);
            if let (MouseKind::Up, input::LEFT, Some(b)) = (mouse, button, hit) {
                self.press(b);
            }
            return;
        }
        // A dialog: its buttons, and nothing else on the page, take clicks.
        if self.active_dialog().is_some() {
            let hit = self.buttons.iter().find(|(r, start, end, _)| *r == row && col >= *start && col < *end).map(|b| b.3);
            if mouse == MouseKind::Down {
                self.editor = None;
            }
            if let (MouseKind::Up, input::LEFT, Some(b)) = (mouse, button, hit) {
                self.press(b);
            }
            return;
        }
        // Page: a click there ends URL editing, as in a desktop browser, and
        // gives keys back to the page (the find bar stays open).
        if mouse == MouseKind::Down {
            self.editor = None;
            if let Some(find) = self.find.as_mut() {
                find.focused = false;
            }
        }
        // A middle click on a link opens it in a background tab. The link is
        // the one under the mouse, which Ladybird reports on hover (its own
        // middle click auto-scrolls).
        if button == input::MIDDLE {
            if mouse == MouseKind::Up {
                if let Some(link) = self.page().hovered_link.clone() {
                    self.send(Msg { kind: kind::NEW_TAB, a: 1, text: Some(link), ..Default::default() });
                }
            }
            return;
        }
        let (mut x, y) = self.page_px(col, row);
        // A drag selects text up to the point sent. A character is one cell,
        // and its middle is as near the boundary after it as the one before,
        // so Ladybird would stop before the last character: a drag sends the
        // cell's far edge in its direction instead (right edge going forward,
        // left edge going back). A click keeps the middle.
        if mouse == MouseKind::Down && button == input::LEFT {
            self.drag_from = Some((col, row));
        } else if let Some(from) = self.drag_from.filter(|_| button == input::LEFT && mouse != MouseKind::Down) {
            if (row, col) != (from.1, from.0) {
                x = drag_edge_x(x, self.cell_px().0, (row, col) > (from.1, from.0));
            }
        }
        if mouse == MouseKind::Up && button == input::LEFT {
            self.drag_from = None;
        }
        let kind = match mouse {
            MouseKind::Down => kind::MOUSE_DOWN,
            MouseKind::Up => kind::MOUSE_UP,
            MouseKind::Move => kind::MOUSE_MOVE,
        };
        self.send(Msg { kind, x, y, a: button as i32, modifiers: mods, ..Default::default() });
    }

    fn key(&mut self, ch: char, key: Key, mods: u32) {
        if self.menu_key(key) {
            return;
        }
        // Link labels, also from a field of ours or the page's. Not over a
        // dialog: the page waits for its answer.
        // (The other two characters are what Option+J and Option+K type on a
        // Mac with a US keyboard, in terminals that do not send Option as Alt.)
        if key == Key::None && matches!((ch, mods), ('j' | 'k', ALT) | ('∆' | '˚', 0)) && self.active_dialog().is_none() {
            self.toggle_links(matches!(ch, 'k' | '˚'));
            return;
        }
        if self.links_key(ch, key, mods) {
            return;
        }
        if let Some(editor) = self.editor.as_mut() {
            match key {
                Key::Enter => {
                    let text: String = editor.text.iter().collect();
                    self.editor = None;
                    self.suggest = None;
                    if !text.trim().is_empty() {
                        self.send(Msg { kind: kind::NAVIGATE, text: Some(text.trim().to_owned()), ..Default::default() });
                    }
                }
                // Esc closes the suggestions first, then the field.
                Key::Escape if self.suggest.is_some() => self.suggest = None,
                Key::Escape => self.editor = None,
                Key::Up | Key::Down if self.suggest.is_some() => {
                    let list = self.suggest.as_mut().unwrap();
                    let text: Vec<char> = list.step(if key == Key::Up { -1 } else { 1 }).chars().collect();
                    editor.cursor = text.len();
                    editor.text = text;
                    editor.selected = false;
                }
                // Ctrl+C copies the field's text (all of it: the field selects
                // all or nothing); Ctrl+X also clears it when it is selected.
                Key::None if mods & CTRL != 0 && (ch == 'c' || ch == 'x') => {
                    let text: String = editor.text.iter().collect();
                    if ch == 'x' {
                        editor.replace_selection();
                    }
                    if !text.is_empty() {
                        self.run(Action::Copy(text));
                    }
                }
                Key::None if mods & CTRL != 0 && ch == 'q' => self.quit(),
                Key::None if mods & CTRL != 0 && ch == 'f' => self.open_find(),
                _ => {
                    if editor.edit(ch, key, mods) == Some(true) {
                        let text = editor.text();
                        self.query_suggestions(text);
                    }
                }
            }
            return;
        }
        if self.dialog_key(ch, key, mods) {
            return;
        }
        if self.find.as_ref().is_some_and(|f| f.focused) {
            self.find_key(ch, key, mods);
            return;
        }
        let waiting = self.active_dialog().is_some();

        // Browser shortcuts; everything else goes to the page.
        match (key, ch, mods) {
            (Key::None, 'q', CTRL) => self.quit(),
            (Key::None, 'l', CTRL) | (Key::None, 'd', ALT) | (Key::F(6), _, 0) => self.edit_url(),
            (Key::None, 'r', CTRL) => self.send(Msg { kind: kind::RELOAD, ..Default::default() }),
            (Key::None, 't', CTRL) => self.new_tab(),
            (Key::None, 'd', CTRL) => self.toggle_bookmark(),
            (Key::None, 'f', CTRL) => self.open_find(),
            (Key::F(3), _, 0) => self.find_step(find_step::NEXT),
            (Key::F(3), _, SHIFT) => self.find_step(find_step::PREVIOUS),
            (Key::None, 'w', CTRL) => self.close_tab(self.active),
            (Key::PageDown, _, CTRL) | (Key::Tab, _, CTRL) => self.cycle_tab(1),
            (Key::PageUp, _, CTRL) => self.cycle_tab(-1),
            (Key::Tab, _, m) if m == CTRL | SHIFT => self.cycle_tab(-1),
            // Terminals keep the keys above for their own tabs; not these.
            (Key::None, 'n', ALT) => self.cycle_tab(1),
            (Key::None, 'p', ALT) => self.cycle_tab(-1),
            (Key::None, 'o', ALT) => self.press(Button::Home),
            // (Ctrl with these is the font size in most terminals. '=' is '+'
            // without Shift on many keyboards.)
            (Key::None, '+' | '=', m) if m & !SHIFT == ALT => self.zoom(1),
            (Key::None, '-' | '_', m) if m & !SHIFT == ALT => self.zoom(-1),
            (Key::None, '0', ALT) => self.zoom(0),
            (Key::None, 'y', ALT) => {
                let url = self.page().url.clone();
                self.run(Action::Copy(url));
            }
            (Key::F(1), _, 0) => self.show_keys(),
            (Key::None, c @ '1'..='9', ALT) => {
                if let Some(&(tab, _)) = self.tabs.get(c as usize - '1' as usize) {
                    self.send(Msg { kind: kind::ACTIVATE_TAB, tab, ..Default::default() });
                }
            }
            // Alt+B and Alt+F are what Ghostty on a Mac sends for Alt+Left and
            // Alt+Right (word left and right, for shells).
            (Key::Left, _, ALT) | (Key::None, 'b', ALT) => self.press(Button::Back),
            (Key::Right, _, ALT) | (Key::None, 'f', ALT) => self.press(Button::Forward),
            // A page with a dialog open gets no keys until it is answered.
            _ if waiting => (),
            _ => {
                let msg = Msg { kind: kind::KEY, a: ch as i32, b: key.abi() as i32, modifiers: mods, ..Default::default() };
                match &mut self.held_keys {
                    Some(keys) => keys.push(msg),
                    None => self.send(msg),
                }
            }
        }
    }

    fn quit(&mut self) {
        self.quit = true;
        self.send(Msg { kind: kind::QUIT, ..Default::default() });
    }

    /// The active tab's dialog over the page, its buttons added to the hit
    /// areas. Some(the prompt's cursor) when it has a dialog.
    fn draw_dialog(&mut self, screen: &Screen, cells: &mut [crate::output::Cell]) -> Option<Option<Point>> {
        let d = self.dialogs.iter().find(|d| d.tab == self.active)?;
        let l = dialog::layout(d.kind, &d.message, self.size.cols, PAGE_TOP, self.page_rows());
        let inner = l.width.saturating_sub(2);
        let title = format!(" {} ", dialog::host(&self.page().url));
        let title = match d.kind {
            dialog::CRASHED => " tetron-ladybird ".to_owned(),
            _ if title.trim().is_empty() => " The page says ".to_owned(),
            _ => title,
        };
        let top: String = format!("┌─{title}").chars().chain(std::iter::repeat('─')).take(l.width as usize - 1).chain(['┐']).collect();
        screen.draw_text(cells, l.col, l.row, &top, DIALOG_BORDER, DIALOG_BG, l.width);
        for r in l.row + 1..l.row + l.height - 1 {
            screen.draw_text(cells, l.col, r, "│", DIALOG_BORDER, DIALOG_BG, 1);
            screen.fill(cells, l.col + 1, r, inner, DIALOG_BG);
            screen.draw_text(cells, l.col + l.width - 1, r, "│", DIALOG_BORDER, DIALOG_BG, 1);
        }
        let bottom: String = format!("└{}┘", "─".repeat(inner as usize));
        screen.draw_text(cells, l.col, l.row + l.height - 1, &bottom, DIALOG_BORDER, DIALOG_BG, l.width);
        for (i, line) in l.lines.iter().enumerate() {
            screen.draw_text(cells, l.col + 2, l.row + 1 + i as u32, line, BAR_FG, DIALOG_BG, inner.saturating_sub(2));
        }
        let mut cursor = None;
        if let Some(r) = l.field_row {
            let width = inner.saturating_sub(2);
            screen.fill(cells, l.col + 2, r, width, FIELD_BG);
            let room = width.saturating_sub(2);
            let editor = &d.editor;
            let start = editor.cursor.saturating_sub(room as usize);
            let shown: String = editor.text[start..].iter().collect();
            let (fg, bg) = if editor.selected && !editor.text.is_empty() { (SELECTION_FG, SELECTION_BG) } else { (FIELD_FG, FIELD_BG) };
            screen.draw_text(cells, l.col + 3, r, &shown, fg, bg, room);
            if self.editor.is_none() {
                cursor = Some(Point::new((l.col + 3 + (editor.cursor - start) as u32) as i32, r as i32));
            }
        }
        if let Some(r) = l.hint_row {
            screen.draw_text(cells, l.col + 2, r, &d.hint, NOTICE_FG, DIALOG_BG, inner.saturating_sub(2));
        }
        // Buttons at the right: OK (the default, highlighted), and Cancel
        // for confirm and prompt.
        let buttons = match d.kind {
            k if !dialog::answers(k).is_empty() => dialog::answers(k)
                .iter()
                .enumerate()
                .map(|(i, (label, _))| (*label, Button::Permission(i), i == d.focus))
                .collect(),
            dialog::ALERT => vec![(" OK ", Button::DialogOk, true)],
            _ => vec![(" OK ", Button::DialogOk, true), (" Cancel ", Button::DialogCancel, false)],
        };
        let total: u32 = buttons.iter().map(|(label, _, _)| label.chars().count() as u32 + 1).sum();
        let mut x = (l.col + l.width).saturating_sub(total + 2);
        for (label, button, default) in buttons {
            let (fg, bg) = if default { (SELECTION_FG, SELECTION_BG) } else { (BAR_FG, BAR_BG) };
            let width = screen.draw_text(cells, x, l.buttons_row, label, fg, bg, label.chars().count() as u32);
            self.buttons.push((l.buttons_row, x, x + width, button));
            x += width + 1;
        }
        Some(cursor)
    }

    /// Draw everything into `screen`.
    pub fn render(&mut self, screen: &mut Screen) -> std::io::Result<()> {
        if screen.cols() != self.size.cols || screen.rows() != self.size.rows {
            screen.resize(self.size.cols, self.size.rows);
        }
        if screen.scale() != self.scale() {
            screen.set_scale(self.scale());
        }
        let (term_w, term_h) = self.size.cell_px();
        screen.set_term_cell(term_w.round() as u32, term_h.round() as u32);
        let cols = self.size.cols;
        let mut cells = screen.blank(Color::new(255, 255, 255));

        if let Some(frame) = &self.frame {
            screen.draw_frame(&mut cells, frame, PAGE_TOP, self.page_rows());
        }
        let marks = self.find.as_ref().map_or(Vec::new(), |f| find::matches(&self.text, &f.editor.text()));
        let page_cursor = screen.draw_page_text(&mut cells, &self.text, PAGE_TOP, self.page_rows(), &marks);
        self.buttons.clear();
        self.label_cells = self.draw_link_labels(screen, &mut cells);
        // Pictures: only from a frame of the scale they were measured at
        // (a frame from before a resize or zoom has other pixels per cell).
        let (px_w, _) = self.cell_px();
        let frame_fits = self.frame.as_ref().map_or(false, |f| f.width == self.size.cols * px_w);
        match &self.frame {
            Some(frame) if self.graphics == Graphics::Kitty && frame_fits => {
                let mut covers: Vec<_> = self.menu.iter().map(|m| (m.col, m.row, m.size().0, m.size().1)).collect();
                if let Some(d) = self.dialogs.iter().find(|d| d.tab == self.active) {
                    let l = dialog::layout(d.kind, &d.message, self.size.cols, PAGE_TOP, self.page_rows());
                    covers.push((l.col, l.row, l.width, l.height));
                }
                if let (Some(_), Some(l)) = (&self.editor, &self.suggest) {
                    covers.push((l.col, l.row, l.width, l.height(self.size.rows - 1)));
                }
                // A picture under a label is drawn as cells, or it would hide it.
                covers.extend(self.label_cells.iter().map(|&(col, row, width, _)| (col, row, width, 1)));
                screen.draw_pictures(frame, &self.media, PAGE_TOP, self.page_rows(), &covers);
            }
            _ => screen.clear_pictures(),
        }

        // Tab strip: each tab its title and a ×, then +.
        screen.fill(&mut cells, 0, 0, cols, TABS_BG);
        // The profile at the right end, so the user always knows which one
        // this window has: private in its own color.
        let mut label_width = 0;
        if let Some(label) = &self.profile_label {
            let text = format!(" {label} ");
            label_width = (text.chars().count() as u32).min(cols / 3);
            let (fg, bg) = if self.private { (PRIVATE_FG, PRIVATE_BG) } else { (TAB_ACTIVE_FG, PROFILE_BG) };
            screen.draw_text(&mut cells, cols - label_width, 0, &text, fg, bg, label_width);
        }
        // Left of it, while any tab has the camera or the microphone on.
        if let Some(text) = self.capture_label() {
            let width = (text.chars().count() as u32).min(cols.saturating_sub(label_width));
            screen.draw_text(&mut cells, cols - label_width - width, 0, text, CAPTURE_FG, CAPTURE_BG, width);
            label_width += width;
        }
        // A shared desktop: the sign is also the button that ends it.
        if let Some(tab) = self.tabs.iter().find(|(_, p)| p.screen).map(|t| t.0) {
            let text = " ● screen [stop] ";
            let width = (text.chars().count() as u32).min(cols.saturating_sub(label_width));
            screen.draw_text(&mut cells, cols - label_width - width, 0, text, CAPTURE_FG, CAPTURE_BG, width);
            self.buttons.push((0, cols - label_width - width, cols - label_width, Button::StopSharing(tab)));
            label_width += width;
        }
        let room = cols.saturating_sub(4 + label_width);
        let tab_width = if self.tabs.is_empty() { 0 } else { (room / self.tabs.len() as u32).clamp(6, TAB_WIDTH) };
        let mut x = 0;
        for (id, page) in &self.tabs {
            if x + tab_width > room {
                break;
            }
            let (bg, fg) = if *id == self.active { (TAB_ACTIVE_BG, TAB_ACTIVE_FG) } else { (TAB_BG, TAB_FG) };
            screen.fill(&mut cells, x, 0, tab_width, bg);
            let title = if !page.title.is_empty() {
                page.title.as_str()
            } else if page.url == "about:blank" {
                "New tab"
            } else {
                page.url.as_str()
            };
            let title = if page.loading { format!("… {title}") } else { title.to_owned() };
            let title = if page.camera || page.microphone || page.screen { format!("● {title}") } else { title };
            screen.draw_text(&mut cells, x + 1, 0, &title, fg, bg, tab_width.saturating_sub(4));
            screen.draw_text(&mut cells, x + tab_width - 2, 0, "×", fg, bg, 1);
            self.buttons.push((0, x, x + tab_width - 2, Button::Tab(*id)));
            self.buttons.push((0, x + tab_width - 2, x + tab_width, Button::CloseTab(*id)));
            x += tab_width + 1;
        }
        screen.draw_text(&mut cells, x + 1, 0, "+", BAR_FG, TABS_BG, 1);
        self.buttons.push((0, x, x + 3, Button::NewTab));

        // Navigation row: buttons, then the address field.
        let nav = PAGE_TOP - 1;
        screen.fill(&mut cells, 0, nav, cols, BAR_BG);
        let mut x = 1;
        let page = self.page();
        let reload = if page.loading { " ✕ " } else { " ↻ " };
        let bookmarkable = page.url != "about:blank" && page.url != self.start_url;
        let star = if self.bookmarks.contains(&page.url) { " ★ " } else { " ☆ " };
        let buttons = [
            (" ← ", Button::Back, page.can_go_back),
            (" → ", Button::Forward, page.can_go_forward),
            (reload, Button::ReloadOrStop, true),
            (" ⌂ ", Button::Home, true),
            (star, Button::Bookmark, bookmarkable),
        ];
        for (label, button, enabled) in buttons {
            let fg = if enabled { BAR_FG } else { BUTTON_OFF };
            let width = screen.draw_text(&mut cells, x, nav, label, fg, BAR_BG, cols.saturating_sub(x));
            self.buttons.push((nav, x, x + width, button));
            x += width;
        }
        // Address field: the rest of the bar, the URL in it; while editing,
        // the typed text with the cursor, all of it highlighted when selected.
        x += 1;
        let field_end = cols.saturating_sub(1);
        let field_width = field_end.saturating_sub(x);
        screen.fill(&mut cells, x, nav, field_width, FIELD_BG);
        self.field = (x, field_width);
        self.buttons.push((nav, x, field_end.max(x + 1), Button::EditUrl));
        let text_x = x + 1;
        let room = field_width.saturating_sub(2);
        let mut cursor = None;
        if let Some(editor) = &self.editor {
            // Scroll the text so the cursor stays visible.
            let start = editor.cursor.saturating_sub(room as usize);
            let shown: String = editor.text[start..].iter().collect();
            let (fg, bg) = if editor.selected && !editor.text.is_empty() { (SELECTION_FG, SELECTION_BG) } else { (FIELD_FG, FIELD_BG) };
            screen.draw_text(&mut cells, text_x, nav, &shown, fg, bg, room);
            cursor = Some(Point::new((text_x + (editor.cursor - start) as u32) as i32, nav as i32));
        } else {
            let page = self.page();
            let url = if page.url == "about:blank" || page.url == self.start_url { "" } else { page.url.as_str() };
            if url.is_empty() {
                screen.draw_text(&mut cells, text_x, nav, "Type a URL or search", BUTTON_OFF, FIELD_BG, room);
            } else {
                screen.draw_text(&mut cells, text_x, nav, url, FIELD_FG, FIELD_BG, room);
            }
        }

        // The bar's link labels, one cell each in front of the button's sign.
        for (col, row, letter, _) in self.bar_labels() {
            screen.draw_text(&mut cells, col, row, &letter.to_uppercase().to_string(), LABEL_FG, LABEL_BG, 1);
        }

        // Status line: the find bar when open, then a recent notice, or the
        // link under the mouse, or the page title.
        let row = self.size.rows - 1;
        screen.fill(&mut cells, 0, row, cols, STATUS_BG);
        let mut x = 1;
        if let Some(find) = &self.find {
            x += screen.draw_text(&mut cells, x, row, "Find ", STATUS_FG, STATUS_BG, cols.saturating_sub(x));
            let width = FIND_FIELD_WIDTH.min(cols.saturating_sub(x + 12));
            screen.fill(&mut cells, x, row, width, FIELD_BG);
            self.buttons.push((row, x, x + width, Button::FindField));
            let room = width.saturating_sub(2);
            let editor = &find.editor;
            let start = editor.cursor.saturating_sub(room as usize);
            let shown: String = editor.text[start..].iter().collect();
            let (fg, bg) = if editor.selected && !editor.text.is_empty() { (SELECTION_FG, SELECTION_BG) } else { (FIELD_FG, FIELD_BG) };
            screen.draw_text(&mut cells, x + 1, row, &shown, fg, bg, room);
            if find.focused && cursor.is_none() {
                cursor = Some(Point::new((x + 1 + (editor.cursor - start) as u32) as i32, row as i32));
            }
            x += width + 1;
            let count = match find.result {
                _ if editor.text.is_empty() => String::new(),
                Some((_, Some(0))) => "No matches".into(),
                Some((current, Some(total))) => format!("{} of {total}", current + 1),
                _ => String::new(),
            };
            let no_match = matches!(find.result, Some((_, Some(0))));
            for (label, button) in [(" ↑ ", Button::FindPrevious), (" ↓ ", Button::FindNext), (" × ", Button::FindClose)] {
                let width = screen.draw_text(&mut cells, x, row, label, BAR_FG, STATUS_BG, cols.saturating_sub(x));
                self.buttons.push((row, x, x + width, button));
                x += width;
            }
            x += 1;
            if !count.is_empty() {
                x += screen.draw_text(&mut cells, x, row, &count, if no_match { NOTICE_FG } else { STATUS_FG }, STATUS_BG, cols.saturating_sub(x)) + 2;
            }
        }
        // A zoomed page says so at the right end; a click there is 100% again.
        let mut end = cols;
        if self.page().zoom() != 100 && !self.page().image {
            let label = format!(" {}% ", self.page().zoom());
            let width = label.len() as u32;
            if x + width < cols {
                end = cols - width;
                screen.draw_text(&mut cells, end, row, &label, BAR_FG, STATUS_BG, width);
                self.buttons.push((row, end, cols, Button::ZoomReset));
            }
        }
        let room = end.saturating_sub(x);
        if let Some(open) = &self.links {
            let what = if open.background { "Type a label: opens in a background tab, Esc closes" } else { "Type a label: opens here, Esc closes" };
            screen.draw_text(&mut cells, x, row, what, NOTICE_FG, STATUS_BG, room);
        } else if let Some((text, _)) = self.notice.as_ref().filter(|(_, at)| at.elapsed() < Duration::from_secs(5)) {
            screen.draw_text(&mut cells, x, row, text, NOTICE_FG, STATUS_BG, room);
        } else if let Some(link) = &self.page().hovered_link {
            screen.draw_text(&mut cells, x, row, link, STATUS_FG, STATUS_BG, room);
        } else {
            screen.draw_text(&mut cells, x, row, &self.page().title, STATUS_FG, STATUS_BG, room);
        }

        if let (Some(_), Some(list)) = (&self.editor, &self.suggest) {
            list.draw(screen, &mut cells, self.size.rows - 1);
        }
        if let Some(c) = self.draw_dialog(screen, &mut cells) {
            cursor = cursor.or(c);
        }
        // The page's text cursor, when keys go to the page.
        if cursor.is_none() && self.links.is_none() && self.active_dialog().is_none() {
            cursor = page_cursor.map(|(col, row)| Point::new(col as i32, row as i32));
        }
        if let Some(menu) = &self.menu {
            menu.draw(screen, &mut cells);
            cursor = None;
        }
        for text in std::mem::take(&mut self.terminal_output) {
            screen.write_raw(&text);
        }
        screen.present(cells, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, "https://example.org/");
        app.tab_opened(1, true);
        app.set_page_state(1, "https://example.org/".into(), "Example".into(), false, false, false);
        app
    }

    #[test]
    fn viewport_from_terminal() {
        let (w, h, ratio) = app().viewport();
        assert_eq!((w, h), (160, 84));
        assert!((ratio - 0.25).abs() < 1e-9, "8 px cells: a cell is 8 CSS px drawn as 2 device px");
    }

    #[test]
    fn kitty_scale_keeps_the_layout() {
        // 7 x 14 pixel cells (VTium at its default text size): scale 4 (14 / 4 rounded).
        let mut app = App::new(TermSize { cols: 100, rows: 30, width_px: 700, height_px: 420 }, "https://example.org/");
        let (_, _, cells_ratio) = app.viewport();
        app.set_graphics(Graphics::Kitty, 4, true);
        assert_eq!(app.scale(), 4);
        assert_eq!(app.cell_px(), (8, 16));
        let (w, h, ratio) = app.viewport();
        assert_eq!((w, h), (800, 27 * 16));
        // Same CSS width, so the page lays out the same: only paint resolution grows.
        assert!(((w as f64 / ratio) - (200.0 / cells_ratio)).abs() < 1e-6);
        app.set_graphics(Graphics::Kitty, 2, true);
        assert_eq!(app.scale(), 2, "capped");
        app.set_graphics(Graphics::Cells, 4, true);
        assert_eq!(app.scale(), 1);
    }

    #[test]
    fn page_zoom_in_steps_for_each_tab() {
        let mut app = app();
        app.tab_opened(2, false);
        app.take_messages();
        let mut press = |app: &mut App, ch, mods| {
            app.handle(Input::Key { ch, key: Key::None, mods });
            app.take_messages()
        };
        let zoom = |tab, a| vec![Msg { kind: kind::ZOOM, tab, a, ..Default::default() }];
        assert_eq!(press(&mut app, '+', ALT), zoom(1, 110));
        assert_eq!(press(&mut app, '=', ALT), zoom(1, 125));
        assert_eq!(press(&mut app, '-', ALT), zoom(1, 110));
        app.tab_activated(2);
        app.take_messages();
        assert_eq!(press(&mut app, '-', ALT), zoom(2, 90), "each tab has its own");
        app.tab_activated(1);
        app.take_messages();
        assert_eq!(press(&mut app, '0', ALT), zoom(1, 100));
        assert!(press(&mut app, '0', ALT).is_empty(), "no change, no message");
        for _ in 0..20 {
            press(&mut app, '+', ALT);
        }
        assert_eq!(app.page().zoom(), 500);
        // An image has a zoom of its own; the plain keys stay the page's.
        app.set_image_page(1, true);
        assert_eq!(press(&mut app, '+', ALT), press(&mut app, '+', 0));
    }

    #[test]
    fn an_image_tab_is_painted_in_the_terminals_pixels() {
        // 20 x 40 pixel cells: a page stays at 4, an image gets all 10.
        let mut app = App::new(TermSize { cols: 100, rows: 30, width_px: 2000, height_px: 1200 }, "https://example.org/");
        app.set_graphics(Graphics::Kitty, 4, true);
        app.tab_opened(1, true);
        app.tab_opened(2, false);
        app.sync_scale();
        app.take_messages();
        assert_eq!(app.scale(), 4);
        app.set_image_page(2, true);
        app.sync_scale();
        assert!(app.take_messages().is_empty(), "a tab in the background changes nothing");
        let resize = Msg { kind: kind::RESIZE, ..Default::default() };
        app.tab_activated(2);
        app.sync_scale();
        assert_eq!((app.scale(), app.cell_px(), app.take_messages()), (10, (20, 40), vec![resize.clone()]));
        assert_eq!(app.viewport().2, 1.0, "one CSS pixel is one terminal pixel");
        // Closed: the page next to it is told, though the image tab is gone.
        app.tab_closed(2);
        app.tab_activated(1);
        app.sync_scale();
        assert_eq!((app.scale(), app.take_messages()), (4, vec![resize]));
    }

    #[test]
    fn kitty_scale_maps_clicks() {
        let mut app = app();
        app.set_graphics(Graphics::Kitty, 4, true);
        // 8 x 16 cells: scale 4, 8 x 16 device pixels per cell.
        app.handle(Input::Mouse { kind: MouseKind::Down, button: 1, col: 10, row: 5, mods: 0 });
        let msg = app.take_messages().into_iter().find(|m| m.kind == kind::MOUSE_DOWN).unwrap();
        assert_eq!((msg.x, msg.y), (10 * 8 + 4, 3 * 16 + 8));
    }

    #[test]
    fn click_in_page_goes_to_engine() {
        let mut app = app();
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col: 10, row: 3, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::MOUSE_DOWN, x: 21, y: 6, a: 1, ..Default::default() }]);
    }

    #[test]
    fn typing_a_url() {
        let mut app = app();
        // Ctrl+L selects the URL; typing replaces it.
        app.handle(Input::Key { ch: 'l', key: Key::None, mods: CTRL });
        for c in "wikipedia.org".chars() {
            app.handle(Input::Key { ch: c, key: Key::None, mods: 0 });
        }
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert_eq!(app.take_messages_but_suggest(), [Msg { kind: kind::NAVIGATE, text: Some("wikipedia.org".into()), ..Default::default() }]);
    }

    #[test]
    fn a_drag_ends_at_the_far_edge_of_the_cell() {
        let mut app = app();
        let (w, _) = app.cell_px();
        let press = |app: &mut App, kind, col| app.handle(Input::Mouse { kind, button: input::LEFT, col, row: 5, mods: 0 });
        press(&mut app, MouseKind::Down, 10);
        press(&mut app, MouseKind::Move, 14);
        press(&mut app, MouseKind::Up, 14);
        let xs: Vec<i32> = app.take_messages().iter().map(|m| m.x).collect();
        let w = w as i32;
        assert_eq!(xs, [10 * w + w / 2, 14 * w + w - 1, 14 * w + w - 1], "press in the middle, then the right edge");
        press(&mut app, MouseKind::Down, 10);
        press(&mut app, MouseKind::Up, 6);
        let xs: Vec<i32> = app.take_messages().iter().map(|m| m.x).collect();
        assert_eq!(xs, [10 * w + w / 2, 6 * w], "backward: the left edge");
        press(&mut app, MouseKind::Down, 10);
        press(&mut app, MouseKind::Up, 10);
        assert!(app.take_messages().iter().all(|m| m.x == 10 * w + w / 2), "a click stays in the middle");
    }

    #[test]
    fn a_file_dialog_keeps_wrong_paths_and_sends_good_ones() {
        let mut app = app();
        app.dialog(1, dialog::FILE, "Choose a file".into(), String::new());
        assert_eq!(app.active_dialog().unwrap().editor.text(), "~/");
        app.handle(Input::Key { ch: '\0', key: Key::Escape, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::DIALOG, tab: 1, a: 0, ..Default::default() }]);
        app.dialog(1, dialog::FILE, "Choose a file".into(), String::new());
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        for c in "nope".chars() {
            app.handle(Input::Key { ch: c, key: Key::None, mods: 0 });
        }
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert!(app.take_messages().is_empty());
        assert!(app.active_dialog().unwrap().hint.contains("no such file"));
        app.handle(Input::Key { ch: 'u', key: Key::None, mods: CTRL });
        for c in manifest.chars() {
            app.handle(Input::Key { ch: c, key: Key::None, mods: 0 });
        }
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::DIALOG, tab: 1, a: 1, text: Some(manifest.into()), ..Default::default() }]);
    }

    #[test]
    fn link_labels_pick_a_link() {
        let mut app = app();
        let press = |app: &mut App, ch, mods| app.handle(Input::Key { ch, key: Key::None, mods });
        let asked = Msg { kind: kind::LINKS, ..Default::default() };
        let click = |a| Msg { kind: kind::LINK_CLICK, a, ..Default::default() };
        let links = |n: i32| (0..n).map(|i| links::Target { x: 8, y: 4 * i, w: 20, h: 4, url: (i != 1).then(|| format!("https://a/{i}")) }).collect::<Vec<_>>();
        // Alt+J, a letter: a click on that link. Nothing reaches the page.
        press(&mut app, 'j', ALT);
        assert_eq!(app.take_messages(), [asked.clone()]);
        app.set_links(1, links(3));
        assert_eq!(app.link_labels()[2], (4, 4, "d", 2, true));
        press(&mut app, 'z', 0);
        press(&mut app, 'D', SHIFT);
        assert_eq!(app.take_messages(), [click(2)]);
        assert!(app.links.is_none());
        // Alt+K: a background tab; a button has no address and is clicked.
        press(&mut app, 'k', ALT);
        app.set_links(1, links(3));
        press(&mut app, 'a', 0);
        press(&mut app, 'k', ALT);
        app.set_links(1, links(3));
        press(&mut app, 's', 0);
        assert_eq!(app.take_messages(), [asked.clone(), Msg { kind: kind::NEW_TAB, a: 1, text: Some("https://a/0".into()), ..Default::default() }, asked.clone(), click(1)]);
        // Typed before the engine answered: the pick waits for the labels.
        press(&mut app, 'j', ALT);
        press(&mut app, 's', 0);
        assert_eq!(app.take_messages(), [asked.clone()]);
        app.set_links(1, links(3));
        assert_eq!(app.take_messages(), [click(1)]);
        // Two letters: the first narrows, Backspace takes it back.
        press(&mut app, 'j', ALT);
        app.set_links(1, links(16));
        press(&mut app, 'a', 0);
        assert_eq!(app.link_labels().iter().filter(|l| l.4).count(), 3);
        app.handle(Input::Key { ch: '\0', key: Key::Backspace, mods: 0 });
        assert_eq!(app.link_labels().iter().filter(|l| l.4).count(), 16);
        // Esc closes them, as does the same key; the page gets neither.
        app.handle(Input::Key { ch: '\0', key: Key::Escape, mods: 0 });
        press(&mut app, 'j', ALT);
        press(&mut app, 'j', ALT);
        assert!(app.links.is_none());
        assert_eq!(app.take_messages(), [asked.clone(), asked.clone()]);
        // A late answer does not open them again; a wheel turn closes them.
        app.set_links(1, links(3));
        assert!(app.links.is_none());
        press(&mut app, 'j', ALT);
        app.set_links(1, links(3));
        app.handle(Input::Wheel { col: 5, row: 5, dx: 0, dy: 1, mods: 0 });
        assert!(app.links.is_none());
    }

    #[test]
    fn a_click_on_a_label_picks_it_and_elsewhere_only_closes() {
        let mut app = app();
        let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        for (on_label, want) in [(true, vec![Msg { kind: kind::LINK_CLICK, a: 0, ..Default::default() }]), (false, vec![])] {
            app.handle(Input::Key { ch: 'j', key: Key::None, mods: ALT });
            app.set_links(1, vec![links::Target { x: 20, y: 20, w: 20, h: 4, url: None }]);
            app.render(&mut screen).unwrap();
            app.take_messages();
            let (col, row, ..) = app.label_cells[0];
            let col = if on_label { col } else { col + 5 };
            for kind in [MouseKind::Down, MouseKind::Move, MouseKind::Up] {
                app.handle(Input::Mouse { kind, button: input::LEFT, col, row, mods: 0 });
            }
            assert!(app.links.is_none());
            assert_eq!(app.take_messages(), want);
            app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col, row, mods: 0 });
            app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col, row, mods: 0 });
            assert_eq!(app.take_messages().len(), 2, "the next click is the page's");
        }
    }

    #[test]
    fn labels_reach_the_bar_without_the_pages_answer() {
        let mut app = app();
        app.tab_opened(2, false);
        app.set_page_state(1, "https://example.org/".into(), "Example".into(), false, true, false);
        let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        app.render(&mut screen).unwrap();
        let mut pick = |label| {
            app.handle(Input::Key { ch: 'j', key: Key::None, mods: ALT });
            let letters: String = app.bar_labels().iter().map(|b| b.2).collect();
            assert_eq!(letters, "1x2tbrhmu", "no Forward: there is no page after this one");
            assert!(letters.chars().all(|c| !links::LETTERS.contains(c)));
            app.handle(Input::Key { ch: label, key: Key::None, mods: 0 });
            let closed = app.links.is_none();
            (app.take_messages().into_iter().filter(|m| m.kind != kind::LINKS).collect::<Vec<_>>(), closed)
        };
        assert_eq!(pick('b'), (vec![Msg { kind: kind::HISTORY, a: -1, ..Default::default() }], true));
        assert_eq!(pick('2'), (vec![Msg { kind: kind::ACTIVATE_TAB, tab: 2, ..Default::default() }], true));
        assert_eq!(pick('x'), (vec![Msg { kind: kind::CLOSE_TAB, tab: 1, ..Default::default() }], true));
        assert_eq!(pick('n'), (vec![], false));
        app.links = None;
        app.handle(Input::Key { ch: 'j', key: Key::None, mods: ALT });
        app.handle(Input::Key { ch: 'u', key: Key::None, mods: 0 });
        assert!(app.editor.is_some());
    }

    #[test]
    fn the_start_page_takes_keys_once_it_is_there() {
        let start = std::env::temp_dir().join(format!("tlb-start-{}.html", std::process::id()));
        let url = format!("file://{}", start.display());
        let begin = || {
            let mut app = App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, &url);
            app.set_bookmarks(Bookmarks::default(), None, Some(start.clone()));
            app.tab_opened(1, true);
            app.take_messages();
            for ch in "hi".chars() {
                app.handle(Input::Key { ch, key: Key::None, mods: 0 });
            }
            assert!(app.take_messages().is_empty(), "held");
            app
        };
        let key = |c: char| Msg { kind: kind::KEY, a: c as i32, ..Default::default() };
        let mut app = begin();
        app.set_page_state(1, "about:blank".into(), String::new(), false, false, false);
        app.set_page_state(1, url.clone(), "Start".into(), true, false, false);
        assert!(app.take_messages().is_empty());
        app.set_page_state(1, url.clone(), "Start".into(), false, false, false);
        assert_eq!(app.take_messages(), [Msg { kind: kind::FOCUS_START, ..Default::default() }, key('h'), key('i')]);
        app.handle(Input::Key { ch: '!', key: Key::None, mods: 0 });
        assert_eq!(app.take_messages(), [key('!')]);
        // No search engine, no search box: the address field has them.
        let mut app = begin();
        app.set_search_engine(None);
        assert_eq!(app.editor.as_ref().unwrap().text(), "hi");
        let _ = std::fs::remove_file(start);
    }

    #[test]
    fn every_listed_key_does_something() {
        for (label, action) in Menu::build_keys() {
            let Action::Press(ch, key, mods) = action else { continue };
            let mut app = app();
            app.tab_opened(2, false);
            app.set_page_state(1, "https://example.org/".into(), "Example".into(), false, true, true);
            app.handle(Input::Key { ch, key, mods });
            let sent = app.take_messages();
            let here = app.links.is_some() || app.editor.is_some() || app.find.is_some() || app.notice.is_some() || app.quit;
            assert!((here || !sent.is_empty()) && sent.iter().all(|m| m.kind != kind::KEY), "{label}: {sent:?}");
        }
    }

    #[test]
    fn the_list_of_keys_runs_the_chosen_one() {
        let mut app = app();
        app.tab_opened(2, false);
        app.handle(Input::Key { ch: '\0', key: Key::F(1), mods: 0 });
        let at = app.menu.as_ref().unwrap().items.iter().position(|(l, _)| l.contains("Next tab")).unwrap();
        app.menu.as_mut().unwrap().select(at);
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert!(app.menu.is_none());
        assert_eq!(app.take_messages(), [Msg { kind: kind::ACTIVATE_TAB, tab: 2, ..Default::default() }]);
    }

    #[test]
    fn a_prompt_takes_keys_and_answers_with_its_text() {
        let mut app = app();
        app.dialog(1, dialog::PROMPT, "Name?".into(), "ab".into());
        app.take_messages();
        // The default is selected: typing replaces it.
        for c in "xy".chars() {
            app.handle(Input::Key { ch: c, key: Key::None, mods: 0 });
        }
        assert!(app.take_messages().is_empty(), "keys go to the dialog, not the page");
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::DIALOG, tab: 1, a: 1, text: Some("xy".into()), ..Default::default() }]);
        app.handle(Input::Key { ch: 'z', key: Key::None, mods: 0 });
        assert_eq!(app.take_messages()[0].kind, kind::KEY, "answered: keys reach the page again");
    }

    #[test]
    fn a_permission_prompt_allows_only_what_is_chosen() {
        let mut app = app();
        let key = |key| Input::Key { ch: '\0', key, mods: 0 };
        let answer = |a| Msg { kind: kind::DIALOG, tab: 1, a, b: dialog::PERMISSION as i32, text: Some("7".into()), ..Default::default() };
        let ask = |app: &mut App| {
            app.dialog(1, dialog::PERMISSION, "Camera?".into(), "7".into());
            app.take_messages();
        };
        // Keys meant for the page, with the prompt just up: nothing allowed.
        ask(&mut app);
        for ch in ['y', ' ', 'a'] {
            app.handle(Input::Key { ch, key: Key::None, mods: 0 });
        }
        assert!(app.take_messages().is_empty(), "letters neither answer nor reach the page");
        app.handle(key(Key::Enter));
        assert_eq!(app.take_messages(), [answer(0)]);
        // Esc decides nothing, wherever the focus is.
        ask(&mut app);
        app.handle(key(Key::Tab));
        app.handle(key(Key::Escape));
        assert_eq!(app.take_messages(), [answer(0)]);
        // Tab and the arrows move, round the end too.
        for (keys, a) in [(vec![Key::Tab], 1), (vec![Key::Right, Key::Right], 2), (vec![Key::Left], 3), (vec![Key::Left, Key::Tab], 0)] {
            ask(&mut app);
            keys.into_iter().for_each(|k| app.handle(key(k)));
            app.handle(key(Key::Enter));
            assert_eq!(app.take_messages(), [answer(a)]);
        }
        // Each button, with the mouse.
        for (i, (_, a)) in dialog::PERMISSION_ANSWERS.iter().enumerate() {
            ask(&mut app);
            let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
            app.render(&mut screen).unwrap();
            let &(row, col, _, _) = app.buttons.iter().find(|b| b.3 == Button::Permission(i)).unwrap();
            app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col, row, mods: 0 });
            app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col, row, mods: 0 });
            assert_eq!(app.take_messages(), [answer(*a)]);
        }
        // Taken away by the engine: no answer.
        ask(&mut app);
        app.dialog(1, dialog::NONE, String::new(), String::new());
        assert!(app.active_dialog().is_none() && app.take_messages().is_empty());
    }

    #[test]
    fn sharing_the_desktop_is_asked_and_stopped_from_the_sign() {
        let mut app = app();
        let key = |key| Input::Key { ch: '\0', key, mods: 0 };
        let answer = |a| Msg { kind: kind::DIALOG, tab: 1, a, b: dialog::SHARE as i32, text: Some("9".into()), ..Default::default() };
        for (keys, a) in [(vec![], 0), (vec![Key::Tab], 2), (vec![Key::Tab, Key::Tab], 1), (vec![Key::Tab; 3], 0)] {
            app.dialog(1, dialog::SHARE, "Desktop?".into(), "9".into());
            app.take_messages();
            keys.into_iter().for_each(|k| app.handle(key(k)));
            app.handle(key(Key::Enter));
            assert_eq!(app.take_messages(), [answer(a)]);
        }
        app.set_capture(1, false, false, true);
        let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        app.render(&mut screen).unwrap();
        let &(row, col, _, _) = app.buttons.iter().find(|b| b.3 == Button::StopSharing(1)).unwrap();
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col, row, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col, row, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::SCREEN_STOP, tab: 1, ..Default::default() }]);
    }

    #[test]
    fn capture_shows_also_for_a_tab_in_the_background() {
        let mut app = app();
        assert_eq!(app.capture_label(), None);
        app.tab_opened(2, true);
        app.set_capture(1, true, false, false);
        assert_eq!(app.capture_label(), Some(" ● camera "));
        app.set_capture(2, false, true, false);
        assert_eq!(app.capture_label(), Some(" ● camera, mic "));
        app.tab_closed(1);
        assert_eq!(app.capture_label(), Some(" ● mic "));
    }

    #[test]
    fn a_confirm_is_cancelled_with_escape_or_its_button() {
        let mut app = app();
        app.dialog(1, dialog::CONFIRM, "Sure?".into(), String::new());
        app.handle(Input::Key { ch: 'q', key: Key::None, mods: 0 });
        app.handle(Input::Key { ch: '\0', key: Key::Escape, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::DIALOG, tab: 1, a: 0, ..Default::default() }]);
        app.dialog(1, dialog::CONFIRM, "Sure?".into(), String::new());
        let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        app.render(&mut screen).unwrap();
        let &(row, col, _, _) = app.buttons.iter().find(|b| b.3 == Button::DialogCancel).unwrap();
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col, row, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col, row, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::DIALOG, tab: 1, a: 0, ..Default::default() }]);
    }

    #[test]
    fn a_select_list_answers_its_choice_or_none() {
        let item = |label: &str, id| SelectItem { label: label.into(), id, flags: 0 };
        let mut app = app();
        app.select(1, 20, 20, vec![item("a", 7), item("b", 8)]);
        app.handle(Input::Key { ch: '\0', key: Key::Down, mods: 0 });
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::SELECT, tab: 1, a: 8, ..Default::default() }]);
        app.select(1, 20, 20, vec![item("a", 7)]);
        app.handle(Input::Key { ch: '\0', key: Key::Escape, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::SELECT, tab: 1, a: -1, ..Default::default() }]);
        // The release of the click that opened the list chooses nothing.
        app.select(1, 20, 20, vec![item("a", 7)]);
        let (col, row) = { let m = app.menu.as_ref().unwrap(); (m.col + 1, m.row + 1) };
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col, row, mods: 0 });
        assert!(app.take_messages().is_empty());
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col, row, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col, row, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::SELECT, tab: 1, a: 7, ..Default::default() }]);
    }

    #[test]
    fn keys_reach_the_page() {
        let mut app = app();
        app.handle(Input::Key { ch: 'x', key: Key::None, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::KEY, a: 'x' as i32, ..Default::default() }]);
    }
}

#[cfg(test)]
mod find_tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, "https://example.org/");
        app.tab_opened(1, true);
        app.set_page_state(1, "https://example.org/".into(), "Example".into(), false, false, false);
        app.take_messages();
        app
    }

    fn key(app: &mut App, ch: char, key: Key, mods: u32) {
        app.handle(Input::Key { ch, key, mods });
    }

    fn find(a: i32, text: Option<&str>) -> Msg {
        Msg { kind: kind::FIND, a, text: text.map(str::to_owned), ..Default::default() }
    }

    #[test]
    fn ctrl_f_typing_steps_and_escape() {
        let mut app = app();
        key(&mut app, 'f', Key::None, CTRL);
        key(&mut app, 'a', Key::None, 0);
        key(&mut app, 'b', Key::None, 0);
        assert_eq!(app.take_messages(), [find(find_step::SEARCH, Some("a")), find(find_step::SEARCH, Some("ab"))]);
        key(&mut app, '\0', Key::Enter, 0);
        key(&mut app, '\0', Key::Up, 0);
        key(&mut app, '\0', Key::Left, 0);
        assert_eq!(app.take_messages(), [find(find_step::NEXT, None), find(find_step::PREVIOUS, None)]);
        key(&mut app, '\0', Key::Escape, 0);
        assert_eq!(app.take_messages(), [Msg { kind: kind::FIND, tab: 1, a: find_step::END, ..Default::default() }]);
        assert!(app.find.is_none());
        // Keys go to the page again.
        key(&mut app, 'x', Key::None, 0);
        assert_eq!(app.take_messages()[0].kind, kind::KEY);
    }

    #[test]
    fn a_click_on_the_page_gives_keys_back_and_f3_steps() {
        let mut app = app();
        key(&mut app, 'f', Key::None, CTRL);
        key(&mut app, 'a', Key::None, 0);
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col: 5, row: 5, mods: 0 });
        app.take_messages();
        key(&mut app, 'x', Key::None, 0);
        key(&mut app, '\0', Key::F(3), 0);
        key(&mut app, '\0', Key::F(3), SHIFT);
        let sent = app.take_messages();
        assert_eq!(sent[0].kind, kind::KEY);
        assert_eq!(sent[1..], [find(find_step::NEXT, None), find(find_step::PREVIOUS, None)]);
    }

    #[test]
    fn the_bar_shows_the_count_and_its_buttons_work() {
        let mut app = app();
        let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        key(&mut app, 'f', Key::None, CTRL);
        key(&mut app, 'a', Key::None, 0);
        app.set_find_result(1, 2, Some(7));
        app.render(&mut screen).unwrap();
        app.take_messages();
        let (_, start, _, _) = *app.buttons.iter().find(|b| b.3 == Button::FindNext).expect("next button");
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col: start, row: 23, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col: start, row: 23, mods: 0 });
        assert_eq!(app.take_messages(), [find(find_step::NEXT, None)]);
        let (_, start, _, _) = *app.buttons.iter().find(|b| b.3 == Button::FindClose).expect("close button");
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col: start, row: 23, mods: 0 });
        assert!(app.find.is_none());
    }

    #[test]
    fn switching_tabs_ends_the_search() {
        let mut app = app();
        app.tab_opened(2, false);
        key(&mut app, 'f', Key::None, CTRL);
        app.take_messages();
        app.tab_activated(2);
        assert_eq!(app.take_messages(), [Msg { kind: kind::FIND, tab: 1, a: find_step::END, ..Default::default() }]);
    }
}

#[cfg(test)]
mod address_tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, "https://example.org/");
        app.tab_opened(1, true);
        app.set_page_state(1, "https://example.org/".into(), "Example".into(), false, false, false);
        app
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle(Input::Key { ch: c, key: Key::None, mods: 0 });
        }
    }

    fn enter(app: &mut App) -> Vec<Msg> {
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        app.take_messages_but_suggest()
    }

    #[test]
    fn click_on_address_field_then_type() {
        let mut app = app();
        let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        app.render(&mut screen).unwrap();
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col: 30, row: 1, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col: 30, row: 1, mods: 0 });
        typed(&mut app, "ladybird.org");
        assert_eq!(enter(&mut app), [Msg { kind: kind::NAVIGATE, text: Some("ladybird.org".into()), ..Default::default() }]);
    }

    #[test]
    fn end_key_keeps_url_for_editing() {
        let mut app = app();
        app.handle(Input::Key { ch: '\0', key: Key::F(6), mods: 0 });
        app.handle(Input::Key { ch: '\0', key: Key::End, mods: 0 });
        typed(&mut app, "about");
        assert_eq!(enter(&mut app)[0].text.as_deref(), Some("https://example.org/about"));
    }

    #[test]
    fn alt_d_and_paste_replace_selection() {
        let mut app = app();
        app.handle(Input::Key { ch: 'd', key: Key::None, mods: ALT });
        app.handle(Input::Paste("news.ycombinator.com".into()));
        assert_eq!(enter(&mut app)[0].text.as_deref(), Some("news.ycombinator.com"));
    }

    /// The page in these tests is not the start page, so the field shows it.
    fn on_page(app: &mut App) {
        app.set_page_state(1, "https://ladybird.org/why".into(), "Why Ladybird".into(), false, false, false);
    }

    #[test]
    fn ctrl_c_and_ctrl_x_copy_the_field() {
        let mut app = app();
        on_page(&mut app);
        app.handle(Input::Key { ch: 'l', key: Key::None, mods: CTRL });
        app.handle(Input::Key { ch: 'c', key: Key::None, mods: CTRL });
        assert_eq!(app.terminal_output, [menu::osc52("https://ladybird.org/why")]);
        assert!(app.editor.as_ref().is_some_and(|e| e.text.len() == 24), "Ctrl+C keeps the text");
        app.handle(Input::Key { ch: 'x', key: Key::None, mods: CTRL });
        assert!(app.editor.as_ref().is_some_and(|e| e.text.is_empty()), "Ctrl+X clears the selected text");
        assert_eq!(app.terminal_output.len(), 2);
    }

    #[test]
    fn page_copy_goes_to_the_terminal_clipboard() {
        let mut app = app();
        app.copy("selected words".into());
        assert_eq!(app.terminal_output, [menu::osc52("selected words")]);
    }

    #[test]
    fn right_click_on_address_field_copies() {
        let mut app = app();
        on_page(&mut app);
        let mut screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        app.render(&mut screen).unwrap();
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::RIGHT, col: 30, row: 1, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::RIGHT, col: 30, row: 1, mods: 0 });
        let menu = app.menu.as_ref().expect("address menu open");
        let labels: Vec<&str> = menu.items.iter().map(|i| i.0.as_str()).collect();
        assert_eq!(labels, ["Copy address", "Copy as Markdown link"]);
        // Second item: the Markdown link.
        let (col, row) = (menu.col + 1, menu.row + 2);
        app.handle(Input::Mouse { kind: MouseKind::Down, button: input::LEFT, col, row, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button: input::LEFT, col, row, mods: 0 });
        assert!(app.menu.is_none());
        assert_eq!(app.terminal_output, [menu::osc52("[Why Ladybird](https://ladybird.org/why)")]);
    }
}

#[cfg(test)]
mod suggest_tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, "https://example.org/");
        app.tab_opened(1, true);
        app.set_page_state(1, "https://example.org/".into(), "Example".into(), false, false, false);
        app
    }

    fn suggestion(text: &str) -> Suggestion {
        Suggestion { text: text.into(), line: text.into(), ..Default::default() }
    }

    #[test]
    fn typing_asks_for_suggestions_and_keys_choose_them() {
        let mut app = app();
        app.handle(Input::Key { ch: 'l', key: Key::None, mods: CTRL });
        app.handle(Input::Key { ch: 'e', key: Key::None, mods: 0 });
        app.handle(Input::Key { ch: 'x', key: Key::None, mods: 0 });
        let sent = app.take_messages();
        assert_eq!(sent.last(), Some(&Msg { kind: kind::SUGGEST, a: 2, text: Some("ex".into()), ..Default::default() }));
        // An answer for an older query is dropped.
        app.suggestions(1, vec![suggestion("old")]);
        assert!(app.suggest.is_none());
        app.suggestions(2, vec![suggestion("https://example.org/"), suggestion("ex")]);
        assert_eq!(app.suggest.as_ref().map(|l| l.rows.len()), Some(2));
        app.handle(Input::Key { ch: '\0', key: Key::Down, mods: 0 });
        assert_eq!(app.editor.as_ref().unwrap().text(), "https://example.org/");
        app.handle(Input::Key { ch: '\0', key: Key::Up, mods: 0 });
        assert_eq!(app.editor.as_ref().unwrap().text(), "ex");
        app.handle(Input::Key { ch: '\0', key: Key::Down, mods: 0 });
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert_eq!(app.take_messages(), [Msg { kind: kind::NAVIGATE, text: Some("https://example.org/".into()), ..Default::default() }]);
        assert!(app.suggest.is_none() && app.editor.is_none());
    }

    #[test]
    fn escape_closes_suggestions_then_the_field() {
        let mut app = app();
        app.handle(Input::Key { ch: 'l', key: Key::None, mods: CTRL });
        app.handle(Input::Key { ch: 'e', key: Key::None, mods: 0 });
        app.suggestions(1, vec![suggestion("https://example.org/")]);
        app.handle(Input::Key { ch: '\0', key: Key::Escape, mods: 0 });
        assert!(app.suggest.is_none() && app.editor.is_some());
        app.handle(Input::Key { ch: '\0', key: Key::Escape, mods: 0 });
        assert!(app.editor.is_none());
    }

}

#[cfg(test)]
mod tab_tests {
    use super::*;

    fn app() -> (App, Screen) {
        let mut app = App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, "https://example.org/");
        app.tab_opened(1, true);
        app.tab_opened(2, false);
        let screen = Screen::new(std::fs::File::create("/dev/null").unwrap()).unwrap();
        (app, screen)
    }

    fn click(app: &mut App, col: u32, row: u32, button: u32) {
        app.handle(Input::Mouse { kind: MouseKind::Down, button, col, row, mods: 0 });
        app.handle(Input::Mouse { kind: MouseKind::Up, button, col, row, mods: 0 });
    }

    #[test]
    fn tab_strip_clicks() {
        let (mut app, mut screen) = app();
        app.render(&mut screen).unwrap();
        // Tabs are 24 cells wide (80 columns, 2 tabs): the second starts at 25.
        click(&mut app, 30, 0, input::LEFT);
        assert_eq!(app.take_messages(), [Msg { kind: kind::ACTIVATE_TAB, tab: 2, ..Default::default() }]);
        click(&mut app, 30, 0, input::MIDDLE);
        assert_eq!(app.take_messages(), [Msg { kind: kind::CLOSE_TAB, tab: 2, ..Default::default() }]);
        click(&mut app, 22, 0, input::LEFT);
        assert_eq!(app.take_messages(), [Msg { kind: kind::CLOSE_TAB, tab: 1, ..Default::default() }]);
        click(&mut app, 51, 0, input::LEFT);
        assert_eq!(app.take_messages(), [Msg { kind: kind::NEW_TAB, ..Default::default() }]);
    }

    #[test]
    fn new_tab_focuses_address_field() {
        let (mut app, _) = app();
        app.handle(Input::Key { ch: 't', key: Key::None, mods: CTRL });
        assert_eq!(app.take_messages(), [Msg { kind: kind::NEW_TAB, ..Default::default() }]);
        app.tab_opened(3, true);
        for c in "hn".chars() {
            app.handle(Input::Key { ch: c, key: Key::None, mods: 0 });
        }
        app.handle(Input::Key { ch: '\0', key: Key::Enter, mods: 0 });
        assert_eq!(app.take_messages_but_suggest(), [Msg { kind: kind::NAVIGATE, text: Some("hn".into()), ..Default::default() }]);
    }

    #[test]
    fn middle_click_on_link_opens_background_tab() {
        let (mut app, _) = app();
        app.set_hovered_link(Some("https://ladybird.org/".into()));
        click(&mut app, 10, 5, input::MIDDLE);
        assert_eq!(app.take_messages(), [Msg { kind: kind::NEW_TAB, a: 1, text: Some("https://ladybird.org/".into()), ..Default::default() }]);
    }

    #[test]
    fn switching_tabs_drops_the_old_frame() {
        let (mut app, _) = app();
        app.set_frame(1, Frame { width: 1, height: 1, pixels: vec![0; 4], seq: 1 });
        app.tab_activated(2);
        assert!(app.frame.is_none());
        app.set_frame(1, Frame { width: 1, height: 1, pixels: vec![0; 4], seq: 1 });
        assert!(app.frame.is_none(), "frames of other tabs are ignored");
    }
}

#[cfg(test)]
mod images_switch_tests {
    use super::*;

    fn app(graphics: Graphics, available: bool) -> App {
        let mut app = App::new(TermSize { cols: 80, rows: 24, width_px: 640, height_px: 384 }, "https://example.org/");
        app.tab_opened(1, true);
        app.set_page_state(1, "https://example.org/".into(), "Example".into(), false, false, false);
        app.set_graphics(graphics, 4, available);
        app
    }

    fn switch_entry(app: &mut App) -> Option<String> {
        app.context_menu(1, 10, 10, Target::default());
        let menu = app.menu.take()?;
        menu.items.iter().find(|(_, a)| *a == Action::ToggleImages).map(|(l, _)| l.clone())
    }

    #[test]
    fn the_page_menu_switches_images_and_cells_and_saves_the_choice() {
        let mut app = app(Graphics::Kitty, true);
        assert_eq!(switch_entry(&mut app).as_deref(), Some("Show pictures as cells"));
        let dir = std::env::temp_dir().join(format!("tlb-images-{}", std::process::id()));
        app.set_images_choice_path(Some(dir.join("images")));
        app.take_messages();
        let kitty_viewport = app.viewport();
        app.run(Action::ToggleImages);
        assert_eq!(app.graphics(), Graphics::Cells);
        assert!(app.take_messages().iter().any(|m| m.kind == kind::RESIZE), "the engine reads the viewport again");
        assert_ne!(app.viewport(), kitty_viewport, "cells paint at scale 1");
        assert_eq!(std::fs::read_to_string(dir.join("images")).unwrap(), "cells\n");
        assert_eq!(switch_entry(&mut app).as_deref(), Some("Show pictures as images"));
        app.run(Action::ToggleImages);
        assert_eq!(std::fs::read_to_string(dir.join("images")).unwrap(), "kitty\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_switch_where_the_terminal_has_no_kitty_images() {
        let mut app = app(Graphics::Cells, false);
        assert_eq!(switch_entry(&mut app), None);
    }

}
