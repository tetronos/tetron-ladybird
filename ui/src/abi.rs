//! The C ABI of tetron_ui.h: the engine adapter calls these functions.
//!
//! Threads:
//! - input thread: reads the terminal (stdin), parses, sends `Event::Input`;
//! - UI thread: owns `App` and `Screen`, handles events, renders, and queues
//!   messages for the engine, then writes a byte to the wake fd;
//! - engine main thread: calls `tetron_ui_*`, which only send events to the UI
//!   thread or read shared state, so nothing here blocks the engine.

use std::ffi::{c_char, c_int, CStr, CString};
use std::io::Read;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::app::{App, Msg};
use crate::input::{Input, Parser};
use crate::gfx::Color;
use crate::screen::{Frame, Screen, TextChar};
use crate::term::Term;
use crate::utils::log;

#[repr(C)]
pub struct CMsg {
    kind: u32,
    tab: u32,
    x: i32,
    y: i32,
    a: i32,
    b: i32,
    modifiers: u32,
    text: *const c_char,
}

#[repr(C)]
pub struct CTextChar {
    x: i32,
    y: i32,
    height: i32,
    text: [c_char; 16],
    fg: u32,
    bg: u32,
    flags: u32,
    run: u32,
}

const NO_BG: u32 = 0xFF00_0000;

fn rgb(value: u32) -> Color {
    Color::new((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

enum Event {
    Input(Vec<Input>),
    Frame(u32, Frame),
    Text(u32, Vec<TextChar>),
    PageState { tab: u32, url: String, title: String, loading: bool, back: bool, forward: bool },
    TabOpened(u32, bool),
    TabActivated(u32),
    TabClosed(u32),
    ContextMenu(u32, i32, i32, crate::menu::Target),
    Hover(Option<String>),
    Notice(String),
    Stop,
}

/// State shared between the UI thread and the engine's calls.
struct Shared {
    outbox: Mutex<Vec<Msg>>,
    viewport: Mutex<(u32, u32, f64)>,
}

pub struct TetronUi {
    events: Mutex<Sender<Event>>,
    shared: Arc<Shared>,
    ui_thread: Option<JoinHandle<()>>,
    start_url: CString,
    cell_fonts: bool,
    /// Text of the message last returned by tetron_ui_poll, kept alive until the next poll.
    last_text: Option<CString>,
}

fn str_arg(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned())
}

/// The first argument that is not an option is the URL to open; none means a
/// blank page with the URL editor open.
fn start_url(args: &[String]) -> String {
    args.iter().skip(1).find(|a| !a.starts_with('-')).cloned().unwrap_or_else(|| "about:blank".to_owned())
}

#[no_mangle]
pub extern "C" fn tetron_ui_start(terminal_fd: c_int, wake_fd: c_int, argc: c_int, argv: *const *const c_char) -> *mut TetronUi {
    let args: Vec<String> = (0..argc as isize).filter_map(|i| str_arg(unsafe { *argv.offset(i) })).collect();
    let url = start_url(&args);

    let term = match Term::open(terminal_fd) {
        Ok(term) => term,
        Err(error) => {
            log::error!("cannot take over the terminal: {error}");
            return std::ptr::null_mut();
        }
    };
    let screen = match Screen::new(term.writer()) {
        Ok(screen) => screen,
        Err(error) => {
            log::error!("cannot write to the terminal: {error}");
            return std::ptr::null_mut();
        }
    };

    let mut app = App::new(term.size(), &url);
    let shared = Arc::new(Shared { outbox: Mutex::new(Vec::new()), viewport: Mutex::new(app.viewport()) });
    let (sender, receiver) = channel::<Event>();

    // Input thread: blocking reads of the terminal. It stays blocked in read()
    // at exit; the process ends anyway, so it is not joined.
    let input_sender = sender.clone();
    thread::spawn(move || {
        let mut parser = Parser::new();
        let mut buf = [0u8; 4096];
        let mut stdin = std::io::stdin();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let events = parser.parse(&buf[..n]);
                    if !events.is_empty() && input_sender.send(Event::Input(events)).is_err() {
                        break;
                    }
                }
            }
        }
    });

    // UI thread. Wakes for events, and at least every 200 ms to notice a
    // terminal resize (no SIGWINCH handler: the engine owns signals) and to
    // let notices expire.
    let ui_shared = shared.clone();
    let ui_thread = thread::spawn(move || {
        let mut screen = screen;
        let mut term = term;
        let mut size = term.size();
        let wake = |shared: &Shared, app: &mut App| {
            let messages = app.take_messages();
            if messages.is_empty() {
                return;
            }
            shared.outbox.lock().unwrap().extend(messages);
            let byte = 1u8;
            unsafe { libc::write(wake_fd, &byte as *const u8 as *const libc::c_void, 1) };
        };
        let _ = app.render(&mut screen);

        loop {
            let first = match receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            // Handle everything queued before drawing once.
            let mut stop = false;
            for event in first.into_iter().chain(receiver.try_iter()) {
                match event {
                    Event::Input(inputs) => inputs.into_iter().for_each(|input| app.handle(input)),
                    Event::Frame(tab, frame) => app.set_frame(tab, frame),
                    Event::Text(tab, text) => app.set_text(tab, text),
                    Event::PageState { tab, url, title, loading, back, forward } => app.set_page_state(tab, url, title, loading, back, forward),
                    Event::TabOpened(tab, active) => app.tab_opened(tab, active),
                    Event::TabActivated(tab) => app.tab_activated(tab),
                    Event::TabClosed(tab) => app.tab_closed(tab),
                    Event::ContextMenu(tab, x, y, target) => app.context_menu(tab, x, y, target),
                    Event::Hover(url) => app.set_hovered_link(url),
                    Event::Notice(text) => app.set_notice(text),
                    Event::Stop => stop = true,
                }
            }
            if stop {
                break;
            }
            let new_size = term.size();
            if new_size != size {
                size = new_size;
                app.resize(size);
                *ui_shared.viewport.lock().unwrap() = app.viewport();
            }
            if let Err(error) = app.render(&mut screen) {
                log::error!("render: {error}");
            }
            wake(&ui_shared, &mut app);
            if app.quit {
                break;
            }
        }
        term.restore();
    });

    Box::into_raw(Box::new(TetronUi {
        events: Mutex::new(sender),
        shared,
        ui_thread: Some(ui_thread),
        start_url: CString::new(url).unwrap_or_default(),
        cell_fonts: !args.iter().any(|a| a == "--no-cell-fonts"),
        last_text: None,
    }))
}

fn ui<'a>(ui: *mut TetronUi) -> Option<&'a mut TetronUi> {
    unsafe { ui.as_mut() }
}

fn send(ui: &TetronUi, event: Event) {
    let _ = ui.events.lock().unwrap().send(event);
}

#[no_mangle]
pub extern "C" fn tetron_ui_stop(ptr: *mut TetronUi) {
    if ptr.is_null() {
        return;
    }
    let mut ui = unsafe { Box::from_raw(ptr) };
    send(&ui, Event::Stop);
    if let Some(thread) = ui.ui_thread.take() {
        let _ = thread.join();
    }
}

#[no_mangle]
pub extern "C" fn tetron_ui_poll(ptr: *mut TetronUi, out: *mut CMsg) -> c_int {
    let Some(ui) = ui(ptr) else { return 0 };
    let msg = {
        let mut outbox = ui.shared.outbox.lock().unwrap();
        if outbox.is_empty() {
            return 0;
        }
        outbox.remove(0)
    };
    ui.last_text = msg.text.map(|t| CString::new(t.replace('\0', "")).unwrap_or_default());
    unsafe {
        *out = CMsg {
            kind: msg.kind,
            tab: msg.tab,
            x: msg.x,
            y: msg.y,
            a: msg.a,
            b: msg.b,
            modifiers: msg.modifiers,
            text: ui.last_text.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()),
        };
    }
    1
}

#[no_mangle]
pub extern "C" fn tetron_ui_viewport(ptr: *mut TetronUi, width: *mut u32, height: *mut u32, ratio: *mut f64) {
    let Some(ui) = ui(ptr) else { return };
    let (w, h, r) = *ui.shared.viewport.lock().unwrap();
    unsafe {
        *width = w;
        *height = h;
        *ratio = r;
    }
}

#[no_mangle]
pub extern "C" fn tetron_ui_cell_fonts(ptr: *mut TetronUi) -> bool {
    ui(ptr).map_or(true, |ui| ui.cell_fonts)
}

#[no_mangle]
pub extern "C" fn tetron_ui_start_url(ptr: *mut TetronUi) -> *const c_char {
    ui(ptr).map_or(std::ptr::null(), |ui| ui.start_url.as_ptr())
}

#[no_mangle]
pub extern "C" fn tetron_ui_frame(ptr: *mut TetronUi, tab: u32, bgra: *const u8, width: u32, height: u32, stride: u32) {
    let Some(ui) = ui(ptr) else { return };
    if bgra.is_null() || width == 0 || height == 0 || stride < width * 4 {
        return;
    }
    // Copy the rows without their padding: the engine reuses its buffer.
    let row = (width * 4) as usize;
    let mut pixels = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        let src = unsafe { std::slice::from_raw_parts(bgra.add(y * stride as usize), row) };
        pixels.extend_from_slice(src);
    }
    // Debugging aid: TETRON_DUMP_FRAME=path.ppm writes each frame as seen by the UI.
    if let Ok(path) = std::env::var("TETRON_DUMP_FRAME") {
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        for px in pixels.chunks_exact(4) {
            ppm.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        let _ = std::fs::write(path, ppm);
    }
    send(ui, Event::Frame(tab, Frame { width, height, pixels }));
}

#[no_mangle]
pub extern "C" fn tetron_ui_page_state(ptr: *mut TetronUi, tab: u32, url: *const c_char, title: *const c_char, loading: bool, back: bool, forward: bool) {
    let Some(ui) = ui(ptr) else { return };
    send(
        ui,
        Event::PageState { tab, url: str_arg(url).unwrap_or_default(), title: str_arg(title).unwrap_or_default(), loading, back, forward },
    );
}

#[no_mangle]
pub extern "C" fn tetron_ui_hovered_link(ptr: *mut TetronUi, _tab: u32, url: *const c_char) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::Hover(str_arg(url)));
}

#[no_mangle]
pub extern "C" fn tetron_ui_notice(ptr: *mut TetronUi, text: *const c_char) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::Notice(str_arg(text).unwrap_or_default()));
}

#[no_mangle]
pub extern "C" fn tetron_ui_page_text(ptr: *mut TetronUi, tab: u32, chars: *const CTextChar, count: u32) {
    let Some(ui) = ui(ptr) else { return };
    let chars = if chars.is_null() || count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(chars, count as usize) } };
    let text: Vec<TextChar> = chars
        .iter()
        .map(|c| TextChar {
            x: c.x,
            y: c.y,
            height: c.height,
            text: unsafe { CStr::from_ptr(c.text.as_ptr()) }.to_string_lossy().into_owned(),
            fg: rgb(c.fg),
            bg: if c.bg == NO_BG { None } else { Some(rgb(c.bg)) },
            flags: c.flags,
            run: c.run,
        })
        .filter(|c| !c.text.is_empty())
        .collect();
    // Debugging aid: TETRON_DUMP_TEXT=path writes the text as the UI gets it.
    if let Ok(path) = std::env::var("TETRON_DUMP_TEXT") {
        let dump: String = text.iter().map(|c: &TextChar| format!("{} {} {} {} {:?}\n", c.x, c.y, c.height, c.run, c.text)).collect();
        let _ = std::fs::write(path, dump);
    }
    send(ui, Event::Text(tab, text));
}

#[no_mangle]
pub extern "C" fn tetron_ui_tab_opened(ptr: *mut TetronUi, tab: u32, active: bool) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::TabOpened(tab, active));
}

#[no_mangle]
pub extern "C" fn tetron_ui_tab_activated(ptr: *mut TetronUi, tab: u32) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::TabActivated(tab));
}

#[no_mangle]
pub extern "C" fn tetron_ui_tab_closed(ptr: *mut TetronUi, tab: u32) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::TabClosed(tab));
}

#[repr(C)]
pub struct CContextMenu {
    x: i32,
    y: i32,
    kind: u32,
    link_url: *const c_char,
    image_url: *const c_char,
    selected_text: *const c_char,
    editable: bool,
    media_flags: u32,
}

#[no_mangle]
pub extern "C" fn tetron_ui_context_menu(ptr: *mut TetronUi, tab: u32, menu: *const CContextMenu) {
    let (Some(ui), Some(menu)) = (ui(ptr), unsafe { menu.as_ref() }) else { return };
    let target = crate::menu::Target {
        kind: menu.kind,
        link: str_arg(menu.link_url),
        image: str_arg(menu.image_url),
        selection: str_arg(menu.selected_text),
        editable: menu.editable,
        media_flags: menu.media_flags,
    };
    send(ui, Event::ContextMenu(tab, menu.x, menu.y, target));
}
