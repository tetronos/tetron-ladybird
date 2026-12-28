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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::app::{App, Msg};
use crate::share::Share;
use crate::input::{Input, Parser};
use crate::gfx::Color;
use crate::screen::{Frame, Screen, TextChar};
use crate::profile::{self, Profile};
use crate::term::{Graphics, Term};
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

#[repr(C)]
pub struct CMediaRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    kind: u32,
    id: u32,
}

fn rgb(value: u32) -> Color {
    Color::new((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

enum Event {
    Input(Vec<Input>),
    Frame(u32, Frame),
    Text(u32, Vec<TextChar>),
    Media(u32, Vec<crate::images::MediaRect>),
    PageState { tab: u32, url: String, title: String, loading: bool, back: bool, forward: bool },
    /// The tab shows one image, or a page.
    ImagePage(u32, bool),
    /// What a tab captures right now: tab, camera, microphone, desktop.
    Capture(u32, bool, bool, bool),
    /// The shared desktop: tab, whether the text is a line of it or its end.
    Screen(u32, bool, Option<String>),
    TabOpened(u32, bool),
    TabActivated(u32),
    TabClosed(u32),
    ContextMenu(u32, i32, i32, crate::menu::Target),
    Hover(Option<String>),
    /// What can be clicked on screen, for link labels: tab, targets.
    Links(u32, Vec<crate::links::Target>),
    Notice(String),
    /// Text the page copied (Ctrl+C, a script): onto the clipboard by OSC 52.
    Copy(String),
    /// Find in page: tab, current match (from 0), count (None: not known).
    Find(u32, u32, Option<u32>),
    /// A page dialog: tab, tetron_dialog_kind, message, the prompt's default.
    Dialog(u32, u32, String, String),
    /// A <select> list: tab, page device pixel below the box, its items.
    Select(u32, i32, i32, Vec<crate::menu::SelectItem>),
    /// The page source for the pager: tab, text.
    Source(u32, String),
    /// The chosen search engine: name and query URL, or None.
    SearchEngine(Option<(String, String)>),
    /// Address field suggestions: query id, rows.
    Suggestions(u32, Vec<crate::suggest::Suggestion>),
    Stop,
}

/// State shared between the UI thread and the engine's calls.
struct Shared {
    outbox: Mutex<Vec<Msg>>,
    viewport: Mutex<(u32, u32, f64)>,
    /// Device pixels per cell, for the engine's cell font stylesheet.
    cell_px: Mutex<(u32, u32)>,
}

pub struct TetronUi {
    events: Mutex<Sender<Event>>,
    shared: Arc<Shared>,
    ui_thread: Option<JoinHandle<()>>,
    start_url: CString,
    cell_fonts: bool,
    /// Kitty graphics: the engine sends picture rects.
    images: bool,
    /// Text of the message last returned by tetron_ui_poll, kept alive until the next poll.
    last_text: Option<CString>,
    /// The engine's profile name, None for private mode (see profile.rs).
    engine_profile: Option<CString>,
    /// The desktop being shared with a tab (share.rs).
    share: Option<Share>,
    /// Held while running: tells a second window on the same profile.
    _profile_lock: Option<std::fs::File>,
}

fn str_arg(s: *const c_char) -> Option<String> {
    if s.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned())
}

/// `--name=VALUE` from the arguments.
fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().find_map(|a| a.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')))
}

/// The first argument that is not an option (nor an option's value) is the
/// URL to open; none means the start page (or a blank page without one).
fn start_url(args: &[String], start_page: Option<&std::path::Path>) -> String {
    let mut skip = false;
    args.iter()
        .skip(1)
        .find(|a| {
            let value = std::mem::replace(&mut skip, profile::VALUE_OPTIONS.contains(&a.as_str()));
            !value && !a.starts_with('-')
        })
        .cloned()
        .unwrap_or_else(|| start_page.map_or("about:blank".to_owned(), |p| format!("file://{}", p.display())))
}

fn profile_of(args: &[String]) -> Result<Profile, String> {
    Profile::from_args(args, std::env::var("TETRON_LADYBIRD_PROFILE").ok())
}

/// The profile's bookmarks: its file, or on the default profile's first run
/// a new one with tetron-browser's bookmarks imported. A new named profile
/// starts empty.
fn load_bookmarks(profile: &Profile) -> crate::bookmarks::Bookmarks {
    use crate::bookmarks::{tetron_browser_path, Bookmarks};
    let path = profile.bookmarks_path();
    if let Some(b) = path.as_ref().and_then(|p| Bookmarks::load(p).ok()) {
        return b;
    }
    let mut b = Bookmarks::default();
    if *profile == Profile::Default {
        if let Some(old) = tetron_browser_path().and_then(|p| Bookmarks::load(&p).ok()) {
            b.merge(old);
        }
    }
    if let Some(p) = path.as_ref().filter(|_| profile.saves_bookmarks()) {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) = b.save(p) {
            log::error!("cannot write {}: {error}", p.display());
        }
    }
    b
}

/// A lock on the profile while this window runs: the open lock file (kept
/// until exit) and whether another window holds the profile already. Both
/// windows still run; settings saved last win.
fn lock_profile(profile: &Profile) -> (Option<std::fs::File>, bool) {
    use std::os::fd::AsRawFd;
    let Some(name) = profile.engine_name() else { return (None, false) };
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(file) = std::fs::OpenOptions::new().create(true).write(true).truncate(false).mode(0o600).open(dir.join(format!("{name}.lock"))) else {
        return (None, false);
    };
    let shared = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0;
    (Some(file), shared)
}

/// Options that do their work and exit, before any terminal or engine setup.
/// Returns the exit status, or -1 to start the browser.
#[no_mangle]
pub extern "C" fn tetron_ui_cli(argc: c_int, argv: *const *const c_char) -> c_int {
    use crate::bookmarks::Bookmarks;
    let args: Vec<String> = (0..argc as isize).filter_map(|i| str_arg(unsafe { *argv.offset(i) })).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    // --version: also the package smoke test, since it loads every library
    // the program links and exits before any terminal or engine setup.
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("tetron-ladybird {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: tetron-ladybird [URL] [options]\n\n\
             A web browser for the terminal, built on the Ladybird engine.\n\n\
             Options:\n  \
             --no-cell-fonts            keep the pages' own fonts (text then fits the cells less well)\n  \
             --images=auto|kitty|cells  page pictures and video as real pixels (Kitty graphics: VTium,\n                             \
                                        kitty, Ghostty, WezTerm) or as cells; auto asks the terminal\n  \
             --profile NAME             cookies, history, settings and bookmarks of their own\n                             \
                                        (also $TETRON_LADYBIRD_PROFILE); default: default\n  \
             --private                  keep nothing after this window closes\n  \
             --list-profiles            print the profiles made so far\n  \
             --import-bookmarks FILE    add the bookmarks of a bookmarks.html (any browser's export)\n  \
             --export-bookmarks FILE    write the bookmarks as bookmarks.html\n  \
             --dump URL                 print the page as text, after its scripts have run, and exit;\n                             \
                                        with it: --width N (0: no wrapping), --no-links,\n                             \
                                        --wait MS (unchanged this long, default 750), --timeout S (30),\n                             \
                                        --profile NAME (default: a temporary profile)\n  \
             --search WORDS             print DuckDuckGo results with their links, and exit\n  \
             -V, --version              print the version\n  \
             -h, --help                 this help\n\n\
             Keys: Ctrl+L address, Ctrl+T new tab, Ctrl+W close tab,\n\
             Ctrl+D bookmark, Alt+Left/Right back/forward, Ctrl+R reload, Ctrl+Q quit.\n\
             Alt+J labels everything on screen (links, buttons, fields, tabs): type a label to open it;\n\
             Alt+K the same, links in a background tab. Alt+N/Alt+P next/previous tab, Alt+O home,\n\
             Alt+Y copy the address, Alt++/Alt+-/Alt+0 zoom, F1 all keys.\n\
             Mouse: everything has a button; right click for the menu (on the address field: copy the\n\
             address, plain or as a Markdown link), middle click opens a link in a new tab.\n\
             In the address field Ctrl+C copies and Ctrl+X cuts."
        );
        return 0;
    }
    let profile = match profile_of(&args) {
        Ok(profile) => profile,
        Err(e) => {
            eprintln!("tetron-ladybird: {e}");
            return 2;
        }
    };
    if args.iter().any(|a| a == "--list-profiles") {
        for name in profile::list() {
            println!("{name}");
        }
        return 0;
    }
    if !profile.saves_bookmarks() && value("--import-bookmarks").is_some() {
        eprintln!("tetron-ladybird: --private keeps no bookmarks to import into");
        return 2;
    }
    let Some(path) = profile.bookmarks_path() else {
        if value("--import-bookmarks").is_some() || value("--export-bookmarks").is_some() {
            eprintln!("no config directory ($XDG_CONFIG_HOME or $HOME)");
            return 1;
        }
        return -1;
    };
    if let Some(file) = value("--import-bookmarks") {
        let mut b = load_bookmarks(&profile);
        match Bookmarks::load(std::path::Path::new(&file)) {
            Ok(other) => b.merge(other),
            Err(e) => {
                eprintln!("{file}: {e}");
                return 1;
            }
        }
        return match b.save(&path) {
            Ok(()) => {
                println!("bookmarks imported into {}", path.display());
                0
            }
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                1
            }
        };
    }
    if let Some(file) = value("--export-bookmarks") {
        return match load_bookmarks(&profile).save(std::path::Path::new(&file)) {
            Ok(()) => {
                println!("bookmarks written to {file}");
                0
            }
            Err(e) => {
                eprintln!("{file}: {e}");
                1
            }
        };
    }
    -1
}

#[no_mangle]
pub extern "C" fn tetron_ui_start(terminal_fd: c_int, wake_fd: c_int, argc: c_int, argv: *const *const c_char) -> *mut TetronUi {
    let args: Vec<String> = (0..argc as isize).filter_map(|i| str_arg(unsafe { *argv.offset(i) })).collect();
    // tetron_ui_cli checked the profile already.
    let profile = profile_of(&args).unwrap_or(Profile::Default);
    let start_page = crate::bookmarks::start_page_path(&profile.start_page_name());
    let url = start_url(&args, start_page.as_deref());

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

    // Graphics: TETRON_LADYBIRD_IMAGES, else --images=, else auto.
    let env = |name| std::env::var(name).ok();
    // Then the choice saved from the menu (cells, or images where possible).
    let forced = env("TETRON_LADYBIRD_IMAGES").or_else(|| option(&args, "--images").map(str::to_owned)).and_then(|v| Graphics::parse(&v));
    let available = term.graphics(None) == Graphics::Kitty;
    let graphics = match (forced, crate::term::saved_images_choice()) {
        (Some(mode), _) => term.graphics(Some(mode)),
        (None, Some(Graphics::Cells)) => Graphics::Cells,
        _ => if available { Graphics::Kitty } else { Graphics::Cells },
    };
    let max_scale: Option<u32> = env("TETRON_LADYBIRD_MAX_SCALE").and_then(|v| v.parse().ok());
    log::warning!("graphics: {graphics:?}, cell {:?} px", term.size().cell_px());

    let mut app = App::new(term.size(), &url);
    app.set_graphics(graphics, max_scale.unwrap_or(4), available || graphics == Graphics::Kitty);
    // A cap the user chose is for images too.
    if let Some(max_scale) = max_scale {
        app.set_image_max_scale(max_scale);
    }
    app.set_images_choice_path(crate::term::images_choice_path());
    let bookmarks_path = profile.bookmarks_path().filter(|_| profile.saves_bookmarks());
    app.set_bookmarks(load_bookmarks(&profile), bookmarks_path, start_page);
    app.set_profile(profile.label(), !profile.saves_bookmarks());
    let (profile_lock, shared) = lock_profile(&profile);
    if shared {
        let name = profile.label().unwrap_or_else(|| "default".into());
        app.set_notice(format!("profile {name} is also open in another tetron-ladybird; settings saved last win"));
    }
    let shared =
        Arc::new(Shared { outbox: Mutex::new(Vec::new()), viewport: Mutex::new(app.viewport()), cell_px: Mutex::new(app.cell_px()) });
    let mut screen = screen;
    if let Some(fps) = env("TETRON_LADYBIRD_VIDEO_FPS").and_then(|v| v.parse().ok()) {
        screen.set_max_fps(fps);
    }
    if let Some(mb) = env("TETRON_LADYBIRD_VIDEO_MBPS").and_then(|v| v.parse::<f64>().ok()) {
        screen.set_video_budget((mb.max(0.0) * 1_000_000.0) as usize);
    }
    let (sender, receiver) = channel::<Event>();

    // Input thread: blocking reads of the terminal. It stays blocked in read()
    // at exit; the process ends anyway, so it is not joined.
    let input_sender = sender.clone();
    // While the pager has the terminal, its keys are not ours: the input
    // thread polls instead of blocking in read(), and reads nothing then.
    let input_paused = Arc::new(AtomicBool::new(false));
    let paused = input_paused.clone();
    let typed_ahead = term.take_typed_ahead();
    thread::spawn(move || {
        let mut parser = Parser::new();
        if !typed_ahead.is_empty() {
            let _ = input_sender.send(Event::Input(parser.parse(&typed_ahead)));
        }
        let mut buf = [0u8; 4096];
        let mut stdin = std::io::stdin();
        loop {
            if paused.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            let mut fd = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut fd, 1, 100) } <= 0 || paused.load(Ordering::Acquire) {
                continue;
            }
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
                    Event::Media(tab, media) => app.set_media(tab, media),
                    Event::PageState { tab, url, title, loading, back, forward } => app.set_page_state(tab, url, title, loading, back, forward),
                    Event::ImagePage(tab, image) => app.set_image_page(tab, image),
                    Event::Capture(tab, camera, microphone, screen) => app.set_capture(tab, camera, microphone, screen),
                    Event::Screen(tab, data, text) => app.screen_stream(tab, data, text),
                    Event::TabOpened(tab, active) => app.tab_opened(tab, active),
                    Event::TabActivated(tab) => app.tab_activated(tab),
                    Event::TabClosed(tab) => app.tab_closed(tab),
                    Event::ContextMenu(tab, x, y, target) => app.context_menu(tab, x, y, target),
                    Event::Hover(url) => app.set_hovered_link(url),
                    Event::Links(tab, targets) => app.set_links(tab, targets),
                    Event::Notice(text) => app.set_notice(text),
                    Event::Copy(text) => app.copy(text),
                    Event::Find(tab, current, total) => app.set_find_result(tab, current, total),
                    Event::Dialog(tab, kind, message, default) => app.dialog(tab, kind, message, default),
                    Event::Select(tab, x, y, items) => app.select(tab, x, y, items),
                    Event::Source(tab, text) => app.source(tab, text),
                    Event::Suggestions(query, rows) => app.suggestions(query, rows),
                    Event::SearchEngine(engine) => app.set_search_engine(engine),
                    Event::Stop => stop = true,
                }
            }
            if stop {
                break;
            }
            if let Some(text) = app.take_pager() {
                input_paused.store(true, Ordering::Release);
                // The pictures go before the alternate screen does.
                screen.clear_pictures();
                let _ = screen.present(Vec::new(), None);
                if let Err(error) = crate::pager::show(&term, "source.html", &text) {
                    app.set_notice(error);
                }
                input_paused.store(false, Ordering::Release);
                // Back on a cleared alternate screen: everything repaints.
                screen.resize(size.cols, size.rows);
            }
            let new_size = term.size();
            if new_size != size {
                size = new_size;
                app.resize(size);
            }
            app.sync_scale();
            // Before the messages go out: the engine reads these on a resize
            // message, which also comes from the images/cells switch.
            *ui_shared.viewport.lock().unwrap() = app.viewport();
            *ui_shared.cell_px.lock().unwrap() = app.cell_px();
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
        images: graphics == Graphics::Kitty,
        last_text: None,
        engine_profile: profile.engine_name().and_then(|n| CString::new(n).ok()),
        share: None,
        _profile_lock: profile_lock,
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
    if let Some(share) = ui.share.take() {
        share.finish();
    }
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
pub extern "C" fn tetron_ui_cell_pixels(ptr: *mut TetronUi, width: *mut u32, height: *mut u32) {
    let Some(ui) = ui(ptr) else { return };
    let (w, h) = *ui.shared.cell_px.lock().unwrap();
    unsafe {
        *width = w;
        *height = h;
    }
}

#[no_mangle]
pub extern "C" fn tetron_ui_images(ptr: *mut TetronUi) -> bool {
    ui(ptr).map_or(false, |ui| ui.images)
}

#[no_mangle]
pub extern "C" fn tetron_ui_page_media(ptr: *mut TetronUi, tab: u32, rects: *const CMediaRect, count: u32) {
    let Some(ui) = ui(ptr) else { return };
    let rects = if rects.is_null() || count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(rects, count as usize) } };
    let media = rects.iter().map(|r| crate::images::MediaRect { id: r.id, kind: r.kind, x: r.x, y: r.y, w: r.w, h: r.h }).collect();
    send(ui, Event::Media(tab, media));
}

#[repr(C)]
pub struct CLink {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    url: *const c_char,
}

#[no_mangle]
pub extern "C" fn tetron_ui_links(ptr: *mut TetronUi, tab: u32, links: *const CLink, count: u32) {
    let Some(ui) = ui(ptr) else { return };
    let links = if links.is_null() || count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(links, count as usize) } };
    let targets = links.iter().map(|l| crate::links::Target { x: l.x, y: l.y, w: l.w, h: l.h, url: str_arg(l.url) }).collect();
    send(ui, Event::Links(tab, targets));
}

#[no_mangle]
pub extern "C" fn tetron_ui_cell_fonts(ptr: *mut TetronUi) -> bool {
    ui(ptr).map_or(true, |ui| ui.cell_fonts)
}

/// The engine's named profile, or NULL for its temporary one (--private).
#[no_mangle]
pub extern "C" fn tetron_ui_engine_profile(ptr: *mut TetronUi) -> *const c_char {
    ui(ptr).and_then(|ui| ui.engine_profile.as_ref()).map_or(std::ptr::null(), |n| n.as_ptr())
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
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    send(ui, Event::Frame(tab, Frame { width, height, pixels, seq }));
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
pub extern "C" fn tetron_ui_image_page(ptr: *mut TetronUi, tab: u32, image: bool) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::ImagePage(tab, image));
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
pub extern "C" fn tetron_ui_search_engine(ptr: *mut TetronUi, name: *const c_char, query_url: *const c_char) {
    let Some(ui) = ui(ptr) else { return };
    let engine = str_arg(name).zip(str_arg(query_url)).filter(|(_, url)| url.contains("%s"));
    send(ui, Event::SearchEngine(engine));
}

#[repr(C)]
pub struct CSuggestion {
    text: *const c_char,
    line: *const c_char,
    detail: *const c_char,
    flags: u32,
}

const SUGGESTION_SEARCH: u32 = 1;

#[no_mangle]
pub extern "C" fn tetron_ui_suggestions(ptr: *mut TetronUi, query: u32, items: *const CSuggestion, count: u32) {
    let Some(ui) = ui(ptr) else { return };
    let items = if items.is_null() || count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(items, count as usize) } };
    let rows = items
        .iter()
        .filter_map(|item| {
            Some(crate::suggest::Suggestion {
                text: str_arg(item.text).filter(|t| !t.is_empty())?,
                line: str_arg(item.line).unwrap_or_default(),
                detail: str_arg(item.detail).unwrap_or_default(),
                search: item.flags & SUGGESTION_SEARCH != 0,
            })
        })
        .collect();
    send(ui, Event::Suggestions(query, rows));
}

#[no_mangle]
pub extern "C" fn tetron_ui_source(ptr: *mut TetronUi, tab: u32, text: *const c_char) {
    let Some(ui) = ui(ptr) else { return };
    match str_arg(text) {
        Some(text) => send(ui, Event::Source(tab, text)),
        None => send(ui, Event::Notice("no page source".into())),
    }
}

#[no_mangle]
pub extern "C" fn tetron_ui_copy(ptr: *mut TetronUi, text: *const c_char) {
    let Some(ui) = ui(ptr) else { return };
    if let Some(text) = str_arg(text).filter(|t| !t.is_empty()) {
        send(ui, Event::Copy(text));
    }
}

#[no_mangle]
pub extern "C" fn tetron_ui_find_result(ptr: *mut TetronUi, tab: u32, current: u32, total: i32) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::Find(tab, current, u32::try_from(total).ok()));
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
    if let Some(share) = ui.share.as_ref().filter(|s| s.tab == tab) {
        share.end();
    }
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

#[no_mangle]
pub extern "C" fn tetron_ui_capture(ptr: *mut TetronUi, tab: u32, camera: bool, microphone: bool, screen: bool) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::Capture(tab, camera, microphone, screen));
}

#[no_mangle]
pub extern "C" fn tetron_ui_screen_available() -> u32 {
    crate::share::available()
}

#[no_mangle]
pub extern "C" fn tetron_ui_screen_start(ptr: *mut TetronUi, tab: u32, source: u32) -> bool {
    let Some(ui) = ui(ptr) else { return false };
    if ui.share.as_ref().is_some_and(|s| s.running()) {
        return false;
    }
    let events = Mutex::new(ui.events.lock().unwrap().clone());
    ui.share = Some(Share::start(tab, source, move |line| {
        let event = match line {
            Ok(line) => Event::Screen(tab, true, Some(line)),
            Err(error) => Event::Screen(tab, false, error),
        };
        let _ = events.lock().unwrap().send(event);
    }));
    true
}

#[no_mangle]
pub extern "C" fn tetron_ui_screen_stop(ptr: *mut TetronUi, tab: u32) {
    let Some(ui) = ui(ptr) else { return };
    // Its thread tells tetron-wm, then sends the end. The share stays until
    // then, so that a new one does not start before the old one is gone.
    if let Some(share) = ui.share.as_ref().filter(|s| s.tab == tab) {
        share.end();
    }
}

#[no_mangle]
pub extern "C" fn tetron_ui_dialog(ptr: *mut TetronUi, tab: u32, kind: u32, message: *const c_char, default_text: *const c_char) {
    let Some(ui) = ui(ptr) else { return };
    send(ui, Event::Dialog(tab, kind, str_arg(message).unwrap_or_default(), str_arg(default_text).unwrap_or_default()));
}

#[repr(C)]
pub struct CSelectItem {
    label: *const c_char,
    id: u32,
    flags: u32,
}

#[no_mangle]
pub extern "C" fn tetron_ui_select(ptr: *mut TetronUi, tab: u32, x: i32, y: i32, items: *const CSelectItem, count: u32) {
    let Some(ui) = ui(ptr) else { return };
    let items = if items.is_null() || count == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(items, count as usize) } };
    let items = items.iter().map(|i| crate::menu::SelectItem { label: str_arg(i.label).unwrap_or_default(), id: i.id, flags: i.flags }).collect();
    send(ui, Event::Select(tab, x, y, items));
}
