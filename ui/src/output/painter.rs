use std::fs::File;
use std::io::{self, Write};

use crate::gfx::{Color, Point};

use super::{binarize_quandrant, Cell};

pub struct Painter {
    // The terminal (a duplicate of its fd): stdout itself goes to the log file,
    // so helper processes can never draw over the page.
    output: File,
    buffer: Vec<u8>,
    cursor: Option<Point<u32>>,
    true_color: bool,
    background: Option<Color>,
    foreground: Option<Color>,
    background_code: Option<u8>,
    foreground_code: Option<u8>,
}

impl Painter {
    pub fn new(output: File) -> Painter {
        Painter {
            buffer: Vec::new(),
            cursor: None,
            output,
            background: None,
            foreground: None,
            background_code: None,
            foreground_code: None,
            true_color: match std::env::var("COLORTERM").unwrap_or_default().as_str() {
                "truecolor" | "24bit" => true,
                _ => false,
            },
        }
    }

    pub fn true_color(&self) -> bool {
        self.true_color
    }

    pub fn set_true_color(&mut self, true_color: bool) {
        self.true_color = true_color
    }

    /// Start a frame. Mode 2026 (synchronized output) makes terminals that
    /// support it show the frame only when it is complete, so a scroll that
    /// rewrites every cell does not tear; other terminals ignore it.
    pub fn begin(&mut self) -> io::Result<()> {
        write!(self.buffer, "\x1b[?2026h\x1b[?25l\x1b[?12l")
    }

    /// Forget what the terminal shows, so the next paint sets colors and the
    /// cursor position again (after a resize or another program drew).
    pub fn reset(&mut self) {
        self.cursor = None;
        self.background = None;
        self.foreground = None;
        self.background_code = None;
        self.foreground_code = None;
    }

    /// Append raw escape sequences (Kitty graphics); they move the cursor.
    pub fn raw(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
        self.cursor = None;
    }

    pub fn end(&mut self, cursor: Option<Point>) -> io::Result<()> {
        if let Some(cursor) = cursor {
            write!(
                self.buffer,
                "\x1b[{};{}H\x1b[?25h\x1b[?12h",
                cursor.y + 1,
                cursor.x + 1
            )?;
        }

        write!(self.buffer, "\x1b[?2026l")?;
        self.output.write_all(self.buffer.as_slice())?;
        self.output.flush()?;
        self.buffer.clear();
        self.cursor = None;

        Ok(())
    }

    pub fn paint(&mut self, cell: &Cell) -> io::Result<()> {
        let &Cell {
            cursor,
            quadrant,
            ref grapheme,
        } = cell;

        let (char, background, foreground, width) = if let Some(grapheme) = grapheme {
            if grapheme.index > 0 {
                return Ok(());
            }

            (
                grapheme.char.as_str(),
                quadrant
                    .0
                    .avg_with(quadrant.1)
                    .avg_with(quadrant.2)
                    .avg_with(quadrant.3),
                grapheme.color,
                grapheme.width as u32,
            )
        } else {
            let (char, background, foreground) = binarize_quandrant(quadrant);

            // A flat cell (both halves the same color, or nearly) is a space
            // on their average color, not a half block: what the terminal
            // copies from the screen then has real spaces, not "▄" between
            // words. The foreground stays as it was, so no color code is sent.
            if is_flat(background, foreground) {
                (" ", background.avg_with(foreground), self.foreground.unwrap_or(foreground), 1)
            } else {
                (char, background, foreground, 1)
            }
        };

        if self.cursor != Some(cursor) {
            write!(self.buffer, "\x1b[{};{}H", cursor.y + 1, cursor.x + 1)?;
        };

        self.cursor = Some(cursor + Point::new(width, 0));

        if self.background != Some(background) {
            self.background = Some(background);

            if self.true_color {
                write!(
                    self.buffer,
                    "\x1b[48;2;{};{};{}m",
                    background.r, background.g, background.b,
                )?
            } else {
                let code = background.to_xterm();

                if self.background_code != Some(code) {
                    self.background_code = Some(code);

                    write!(self.buffer, "\x1b[48;5;{code}m")?
                }
            }
        }

        if self.foreground != Some(foreground) {
            self.foreground = Some(foreground);

            if self.true_color {
                write!(
                    self.buffer,
                    "\x1b[38;2;{};{};{}m",
                    foreground.r, foreground.g, foreground.b,
                )?
            } else {
                let code = foreground.to_xterm();

                if self.foreground_code != Some(code) {
                    self.foreground_code = Some(code);

                    write!(self.buffer, "\x1b[38;5;{code}m")?
                }
            }
        }

        self.buffer.write_all(char.as_bytes())?;

        Ok(())
    }
}

/// Two colors no one can tell apart in one cell: every channel within 6.
/// Such a cell prints as a space; the half block would look the same.
fn is_flat(a: Color, b: Color) -> bool {
    a.r.abs_diff(b.r) <= 6 && a.g.abs_diff(b.g) <= 6 && a.b.abs_diff(b.b) <= 6
}
