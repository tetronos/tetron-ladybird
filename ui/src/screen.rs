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

/// One character of page text from the engine, positioned in page device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct TextChar {
    pub x: i32,
    pub y: i32,
    pub height: i32,
    pub text: String,
    pub fg: Color,
    /// None: the page pixels decide the background.
    pub bg: Option<Color>,
    pub flags: u32,
}

/// Squared distance between two colors.
fn distance(a: Color, b: Color) -> i32 {
    let (dr, dg, db) = (a.r as i32 - b.r as i32, a.g as i32 - b.g as i32, a.b as i32 - b.b as i32);
    dr * dr + dg * dg + db * db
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

    /// Draw page text over the page cells of rows `top..top + rows`.
    ///
    /// A character goes to the cell under the middle of its line. Pages use
    /// fonts about one cell wide (the layout width is the terminal's), but not
    /// exactly: when a character lands on a cell already taken in its row, it
    /// moves to the next free cell, so words stay whole instead of losing
    /// letters. The cell background is the page's text background when known,
    /// else the sampled page color most unlike the text color (the samples
    /// under a glyph mix glyph and background pixels).
    pub fn draw_page_text(&self, cells: &mut [Cell], text: &[TextChar], top: u32, rows: u32) {
        let rows = rows.min(self.rows.saturating_sub(top));
        let mut next_free = vec![0u32; rows as usize];
        for ch in text {
            let middle = ch.y + ch.height / 2;
            if ch.x < 0 || middle < 0 {
                continue;
            }
            let row = middle as u32 / CELL_H;
            if row >= rows {
                continue;
            }
            let col = (ch.x as u32 / CELL_W).max(next_free[row as usize]);
            // A space keeps its cell between two words but draws nothing, so
            // the page pixels stay visible there.
            if ch.text == " " {
                next_free[row as usize] = col + 1;
                continue;
            }
            let width = ch.text.width().max(1) as u32;
            if col + width > self.cols {
                continue;
            }
            for i in 0..width {
                let cell = &mut cells[((top + row) * self.cols + col + i) as usize];
                let (a, b, c, d) = cell.quadrant;
                let bg = ch.bg.unwrap_or_else(|| *[a, b, c, d].iter().max_by_key(|q| distance(**q, ch.fg)).unwrap());
                cell.quadrant = (bg, bg, bg, bg);
                cell.grapheme = Some(Arc::new(Grapheme { char: ch.text.clone(), index: i as usize, width: width as usize, color: ch.fg }));
            }
            next_free[row as usize] = col + width;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(x: i32, y: i32, text: &str) -> TextChar {
        TextChar { x, y, height: 4, text: text.into(), fg: Color::new(0, 0, 0), bg: None, flags: 0 }
    }

    fn row_text(screen: &Screen, cells: &[Cell], row: u32) -> String {
        (0..screen.cols)
            .map(|x| cells[(row * screen.cols + x) as usize].grapheme.as_ref().map_or(" ".to_owned(), |g| g.char.clone()))
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    #[test]
    fn text_lands_in_cells_and_squeezes() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(10, 3);
        let mut cells = screen.blank(Color::new(255, 255, 255));
        // "abc" with glyphs narrower than a cell (1 device px apart): no letter lost.
        let text = [ch(0, 0, "a"), ch(1, 0, "b"), ch(2, 0, " "), ch(3, 0, "c"), ch(8, 4, "x")];
        screen.draw_page_text(&mut cells, &text, 1, 2);
        assert_eq!(row_text(&screen, &cells, 1), "ab c");
        assert_eq!(row_text(&screen, &cells, 2), "    x");
    }

    #[test]
    fn text_background_is_the_color_unlike_the_text() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(2, 2);
        let mut cells = screen.blank(Color::new(250, 250, 250));
        cells[2].quadrant.0 = Color::new(20, 20, 20); // a dark glyph sample
        screen.draw_page_text(&mut cells, &[ch(0, 0, "a")], 1, 1);
        assert_eq!(cells[2].quadrant.1, Color::new(250, 250, 250));
    }
}
