//! The cell grid shown in the terminal: page cells sampled from the engine's
//! frame, plus the UI lines (top bar, status line) drawn as text over them.
//!
//! Each render builds the whole grid, compares it with what the terminal shows
//! and paints only the cells that changed, so a frame that moves a few pixels
//! writes a few escape sequences, not the whole screen.

use std::fs::File;
use std::io::{self, Write};
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::gfx::{Color, Point};
use crate::output::{Cell, Grapheme, Painter};

/// Device pixels per cell: page frames are rendered at 2 x 4 pixels per cell,
/// one quadrant block (2 x 2 samples, each the average of 2 rows) per cell.
pub const CELL_W: u32 = 2;
pub const CELL_H: u32 = 4;

/// A page frame, BGRA8888 rows packed without padding.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub struct Screen {
    cols: u32,
    rows: u32,
    shown: Vec<Option<Cell>>,
    painter: Painter,
    out: File,
}

impl Screen {
    pub fn new(out: File) -> io::Result<Screen> {
        Ok(Screen { cols: 0, rows: 0, shown: Vec::new(), painter: Painter::new(out.try_clone()?), out })
    }

    /// New terminal size: forget what is shown and clear, so everything repaints.
    pub fn resize(&mut self, cols: u32, rows: u32) {
        self.cols = cols;
        self.rows = rows;
        self.shown = (0..cols * rows).map(|_| None).collect();
        self.painter.reset();
        let _ = write!(self.out, "\x1b[0m\x1b[2J");
    }

    pub fn cols(&self) -> u32 {
        self.cols
    }

    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// A grid for the next render, all cells blank in `background`.
    pub fn blank(&self, background: Color) -> Vec<Cell> {
        let mut cells = Vec::with_capacity((self.cols * self.rows) as usize);
        for y in 0..self.rows {
            for x in 0..self.cols {
                let mut cell = Cell::new(x, y);
                cell.quadrant = (background, background, background, background);
                cells.push(cell);
            }
        }
        cells
    }

    /// Sample `frame` into the cells of rows `top..top + rows` (page area).
    pub fn draw_frame(&self, cells: &mut [Cell], frame: &Frame, top: u32, rows: u32) {
        let (fw, fh) = (frame.width as usize, frame.height as usize);
        // Clamped pixel read: a frame from before a resize can be smaller.
        let pixel = |x: usize, y: usize| -> Color {
            if x >= fw || y >= fh {
                return Color::new(255, 255, 255);
            }
            let i = (y * fw + x) * 4;
            Color::new(frame.pixels[i + 2], frame.pixels[i + 1], frame.pixels[i])
        };
        // Each quadrant sample is the average of two pixel rows.
        let pair = |x: usize, y: usize| pixel(x, y).avg_with(pixel(x, y + 1));

        for row in 0..rows.min(self.rows.saturating_sub(top)) {
            for col in 0..self.cols {
                let (x, y) = ((col * CELL_W) as usize, (row * CELL_H) as usize);
                let cell = &mut cells[((top + row) * self.cols + col) as usize];
                cell.quadrant = (pair(x, y), pair(x + 1, y), pair(x + 1, y + 2), pair(x, y + 2));
                cell.grapheme = None;
            }
        }
    }

    /// Write `text` at (`x`, `y`) in `fg` on `bg`, clipped to `max_width` cells.
    /// Returns the number of cells used.
    pub fn draw_text(&self, cells: &mut [Cell], x: u32, y: u32, text: &str, fg: Color, bg: Color, max_width: u32) -> u32 {
        let mut col = x;
        let end = (x + max_width).min(self.cols);
        if y >= self.rows {
            return 0;
        }
        for g in text.graphemes(true) {
            let width = g.width().max(1) as u32;
            if col + width > end {
                break;
            }
            for i in 0..width {
                let cell = &mut cells[(y * self.cols + col + i) as usize];
                cell.quadrant = (bg, bg, bg, bg);
                cell.grapheme = Some(Arc::new(Grapheme { char: g.to_owned(), index: i as usize, width: width as usize, color: fg }));
            }
            col += width;
        }
        col - x
    }

    /// Fill cells `x..x + width` of row `y` with `bg`, no text.
    pub fn fill(&self, cells: &mut [Cell], x: u32, y: u32, width: u32, bg: Color) {
        if y >= self.rows {
            return;
        }
        for col in x..(x + width).min(self.cols) {
            let cell = &mut cells[(y * self.cols + col) as usize];
            cell.quadrant = (bg, bg, bg, bg);
            cell.grapheme = None;
        }
    }

    /// Paint the cells that differ from what the terminal shows. `cursor`
    /// shows the text cursor there (URL editing), or hides it.
    pub fn present(&mut self, cells: Vec<Cell>, cursor: Option<Point>) -> io::Result<()> {
        self.painter.begin()?;
        for (i, cell) in cells.into_iter().enumerate() {
            if self.shown.get(i).map_or(false, |shown| shown.as_ref() == Some(&cell)) {
                continue;
            }
            self.painter.paint(&cell)?;
            if let Some(slot) = self.shown.get_mut(i) {
                *slot = Some(cell);
            }
        }
        self.painter.end(cursor)
    }
}
