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

impl Term {
    /// Raw mode plus our modes. The input side is the same terminal: stdin.
    pub fn open(fd: RawFd) -> io::Result<Term> {
        let mut term = Term { fd, saved: None };
        let mut attrs = MaybeUninit::uninit();

        // Save the settings to restore, then switch to raw input. Output flags
        // are kept so newlines in log-free output still behave.
        unsafe {
            if libc::tcgetattr(libc::STDIN_FILENO, attrs.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            let saved = attrs.assume_init();
            let mut raw = saved;
            libc::cfmakeraw(&mut raw);
            raw.c_oflag = saved.c_oflag;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw) != 0 {
                return Err(io::Error::last_os_error());
            }
            term.saved = Some(saved);
        }

        let mut out = term.writer();
        for mode in MODES {
            write!(out, "\x1b[?{mode}h")?;
        }
        // Hide the cursor; the UI shows it only while editing the URL.
        write!(out, "\x1b[?25l")?;
        out.flush()?;

        Ok(term)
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

    /// Reset the modes in reverse order and restore the saved settings.
    pub fn restore(&mut self) {
        let Some(saved) = self.saved.take() else { return };
        let mut out = self.writer();
        let _ = write!(out, "\x1b[0m\x1b[?25h");
        for mode in MODES.iter().rev() {
            let _ = write!(out, "\x1b[?{mode}l");
        }
        let _ = out.flush();
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &saved) };
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        self.restore()
    }
}
