//! The terminal: raw mode, the modes we turn on (alternate screen, mouse,
//! paste, focus), its size in cells and pixels, and restoring it on exit.
//!
//! Works on a file descriptor handed in by the engine adapter, a duplicate of
//! the original stdout, because stdout and stderr themselves are redirected to
//! a log file so Ladybird's helper processes never print over the page.

use std::fs::File;
use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::os::fd::{FromRawFd, RawFd};

/// Private modes set on start and reset on exit, in this order:
/// 1049 alternate screen, 1003 all mouse motion, 1006 SGR mouse coordinates,
/// 2004 bracketed paste (a paste arrives as one block), 1004 focus in and out.
const MODES: [u32; 5] = [1049, 1003, 1006, 2004, 1004];

pub struct Term {
    fd: RawFd,
    saved: Option<libc::termios>,
    /// What the user typed while the probe waited for its answer.
    typed_ahead: std::cell::RefCell<Vec<u8>>,
}

/// Terminal size: cells, and pixels when the terminal reports them (0 if not).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TermSize {
    pub cols: u32,
    pub rows: u32,
    pub width_px: u32,
    pub height_px: u32,
}

impl TermSize {
    /// Pixels of one cell: reported by the terminal, or 8 x 16 when it does not
    /// say (a common size; only the page scale depends on it).
    pub fn cell_px(&self) -> (f64, f64) {
        if self.width_px > 0 && self.height_px > 0 && self.cols > 0 && self.rows > 0 {
            (self.width_px as f64 / self.cols as f64, self.height_px as f64 / self.rows as f64)
        } else {
            (8.0, 16.0)
        }
    }
}

/// How page pictures reach the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Graphics {
    /// Quadrant cells only (kmscon, the Linux console, terminals without graphics).
    Cells,
    /// Real pixels through the Kitty graphics protocol (VTium, kitty, Ghostty, WezTerm).
    Kitty,
}

impl Graphics {
    /// `--images` / `TETRON_LADYBIRD_IMAGES` value: auto, kitty or cells.
    /// None for auto or anything unknown.
    pub fn parse(value: &str) -> Option<Graphics> {
        match value {
            "kitty" => Some(Graphics::Kitty),
            "cells" | "off" | "none" => Some(Graphics::Cells),
            _ => None,
        }
    }
}

/// Where the menu's images/cells choice is kept: one word, kitty or cells.
pub fn images_choice_path() -> Option<std::path::PathBuf> {
    crate::bookmarks::config_dir().map(|dir| dir.join("tetron-ladybird").join("images"))
}

/// The saved images/cells choice, if any.
pub fn saved_images_choice() -> Option<Graphics> {
    Graphics::parse(std::fs::read_to_string(images_choice_path()?).ok()?.trim())
}

pub fn save_images_choice(path: &std::path::Path, word: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, format!("{word}\n")).map_err(|e| e.to_string())
}

/// Whether `TERM_PROGRAM` or `TERM` names a terminal with Kitty graphics
/// (the same list as tetron-wm `known_graphics_terminal`).
pub fn known_graphics_terminal(term_program: &str, term: &str) -> bool {
    matches!(term_program, "kitty" | "WezTerm" | "ghostty" | "vtium")
        || ["ghostty", "kitty", "wezterm", "vtium"].iter().any(|t| term.contains(t))
}

/// Whether a reply to the probe in `Term::probe_kitty` says yes: a graphics
/// answer with OK, before or with the device attributes reply.
fn kitty_reply_ok(reply: &[u8]) -> bool {
    let has = |n: &[u8]| reply.windows(n.len()).any(|w| w == n);
    has(b"\x1b_G") && has(b";OK")
}

/// What is left of the probe's input without the terminal's answers (a Kitty
/// graphics reply, ESC _G to ESC \, and device attributes, ESC [ ? to c): keys.
fn typed_in(reply: &[u8]) -> Vec<u8> {
    let mut typed = Vec::new();
    let mut rest = reply;
    while !rest.is_empty() {
        let end = |start: &[u8], end: &[u8]| {
            rest.starts_with(start).then(|| rest.windows(end.len()).position(|w| w == end).map_or(rest.len(), |at| at + end.len()))
        };
        if let Some(n) = end(b"\x1b_G", b"\x1b\\").or_else(|| end(b"\x1b[?", b"c")) {
            rest = &rest[n..];
        } else {
            typed.push(rest[0]);
            rest = &rest[1..];
        }
    }
    typed
}

impl Term {
    /// Keys typed during the probe, for the input parser to start with.
    pub fn take_typed_ahead(&self) -> Vec<u8> {
        self.typed_ahead.take()
    }

    /// Raw mode plus our modes. The input side is the same terminal: stdin.
    pub fn open(fd: RawFd) -> io::Result<Term> {
        let mut term = Term { fd, saved: None, typed_ahead: Default::default() };
        let mut attrs = MaybeUninit::uninit();
        // Save the settings to restore, then switch to raw input.
        unsafe {
            if libc::tcgetattr(libc::STDIN_FILENO, attrs.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            term.saved = Some(attrs.assume_init());
        }
        term.resume()?;
        Ok(term)
    }

    /// Raw input and our modes: on start, and again after `suspend`. Output
    /// flags are kept so newlines in log-free output still behave.
    pub fn resume(&self) -> io::Result<()> {
        let Some(saved) = self.saved else { return Ok(()) };
        let mut raw = saved;
        unsafe {
            libc::cfmakeraw(&mut raw);
            raw.c_oflag = saved.c_oflag;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        let mut out = self.writer();
        for mode in MODES {
            write!(out, "\x1b[?{mode}h")?;
        }
        // Hide the cursor; the UI shows it only while editing the URL.
        write!(out, "\x1b[?25l")?;
        out.flush()
    }

    /// The terminal as it was before us, for a while (a pager): the modes
    /// reset in reverse order and the saved settings back.
    pub fn suspend(&self) {
        let Some(saved) = self.saved else { return };
        let mut out = self.writer();
        let _ = write!(out, "\x1b[0m\x1b[?25h");
        for mode in MODES.iter().rev() {
            let _ = write!(out, "\x1b[?{mode}l");
        }
        let _ = out.flush();
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &saved) };
    }

    /// Ask the terminal whether it does Kitty graphics: a query (`a=q`, no
    /// image shown) followed by a device attributes request as a sentinel.
    /// Terminals with Kitty graphics answer the query first; all answer the
    /// second. Waits at most 300 ms. Inside a tetron-wm window, tetron-wm
    /// answers when it passes graphics through. Must run before the input
    /// thread reads stdin.
    pub fn probe_kitty(&self) -> bool {
        use std::io::Read;
        let mut out = self.writer();
        if out.write_all(b"\x1b_Gi=4294967290,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c").and_then(|_| out.flush()).is_err() {
            return false;
        }
        let start = std::time::Instant::now();
        let budget = std::time::Duration::from_millis(300);
        let mut reply = Vec::new();
        let mut buf = [0u8; 256];
        while let Some(left) = budget.checked_sub(start.elapsed()) {
            let mut pfd = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut pfd, 1, left.as_millis() as libc::c_int) } <= 0 {
                break;
            }
            match io::stdin().lock().read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => reply.extend_from_slice(&buf[..n]),
            }
            // The device attributes reply ends the answer: ESC [ ? ... c.
            if let Some(at) = reply.windows(3).position(|w| w == b"\x1b[?") {
                if reply[at..].contains(&b'c') {
                    break;
                }
            }
        }
        self.typed_ahead.borrow_mut().extend(typed_in(&reply));
        kitty_reply_ok(&reply)
    }

    /// The graphics mode to use: `forced` (option or environment) if given,
    /// else Kitty when the terminal names itself or answers the probe, else
    /// cells. Kitty also needs the cell size in pixels.
    pub fn graphics(&self, forced: Option<Graphics>) -> Graphics {
        let size = self.size();
        if size.width_px == 0 || size.height_px == 0 {
            return Graphics::Cells;
        }
        if let Some(mode) = forced {
            return mode;
        }
        let var = |name| std::env::var(name).unwrap_or_default();
        if known_graphics_terminal(&var("TERM_PROGRAM"), &var("TERM")) || self.probe_kitty() {
            Graphics::Kitty
        } else {
            Graphics::Cells
        }
    }

    /// A writer on a duplicate of the terminal fd: dropping it closes only the duplicate.
    pub fn writer(&self) -> File {
        unsafe { File::from_raw_fd(libc::dup(self.fd)) }
    }

    pub fn size(&self) -> TermSize {
        let mut ws = MaybeUninit::<libc::winsize>::zeroed();

        unsafe {
            if libc::ioctl(self.fd, libc::TIOCGWINSZ, ws.as_mut_ptr()) != 0 {
                return TermSize { cols: 80, rows: 24, ..Default::default() };
            }
            let ws = ws.assume_init();

            TermSize {
                cols: ws.ws_col.max(1) as u32,
                rows: ws.ws_row.max(3) as u32,
                width_px: ws.ws_xpixel as u32,
                height_px: ws.ws_ypixel as u32,
            }
        }
    }

    /// Restore the terminal for good (exit).
    pub fn restore(&mut self) {
        self.suspend();
        self.saved = None;
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        self.restore()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_terminals() {
        assert!(known_graphics_terminal("vtium", ""));
        assert!(known_graphics_terminal("", "xterm-vtium"));
        assert!(known_graphics_terminal("ghostty", "xterm-ghostty"));
        assert!(known_graphics_terminal("", "xterm-kitty"));
        assert!(!known_graphics_terminal("", "xterm-256color"));
        assert!(!known_graphics_terminal("", "linux"));
    }

    #[test]
    fn keys_typed_during_the_probe_are_kept() {
        assert_eq!(typed_in(b"ca\x1b_Gi=4294967290;OK\x1b\\ts\x1b[?62;22c!"), b"cats!");
        assert_eq!(typed_in(b"\x1b[A\x1bj"), b"\x1b[A\x1bj", "keys that are sequences too");
        assert_eq!(typed_in(b"\x1b[?62;22c"), b"");
    }

    #[test]
    fn probe_replies() {
        assert!(kitty_reply_ok(b"\x1b_Gi=4294967290;OK\x1b\\\x1b[?62;22c"));
        assert!(!kitty_reply_ok(b"\x1b[?62;4;22c"));
        assert!(!kitty_reply_ok(b"\x1b_Gi=4294967290;ENOTSUPPORTED:x\x1b\\\x1b[?62c"));
    }

    #[test]
    fn mode_names() {
        assert_eq!(Graphics::parse("kitty"), Some(Graphics::Kitty));
        assert_eq!(Graphics::parse("cells"), Some(Graphics::Cells));
        assert_eq!(Graphics::parse("auto"), None);
    }
}
