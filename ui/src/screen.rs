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
use crate::images::{Area, CellRect, Images, MediaRect};
use crate::output::{Cell, Grapheme, Painter};

/// Device pixels per cell at scale 1: page frames are rendered at 2 x 4
/// pixels per cell, one quadrant block (2 x 2 samples, each the average of 2
/// rows) per cell. With Kitty graphics the frame is `scale` times larger in
/// each direction, so pictures have the terminal's resolution; each quadrant
/// sample is then the average of a scale x 2 * scale block.
pub const CELL_W: u32 = 2;
pub const CELL_H: u32 = 4;

/// A page frame, BGRA8888 rows packed without padding.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// Counts frames from the engine, so a render without a new frame can
    /// skip the pictures (renders also come from text and the media list).
    pub seq: u64,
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
    /// Same for the characters of one line of one text node.
    pub run: u32,
}

/// Luma difference (0..255) within a glyph's cells that counts as ink: below
/// it the cells are one flat color and the glyph is not visible there.
const INK_THRESHOLD: i32 = 12;

/// TextChar::flags bit (TETRON_TEXT_FIELD): the text of a form field, whose
/// colors the UI picks from the pixels.
pub const TEXT_FIELD: u32 = 16;
/// TextChar::flags bit (TETRON_TEXT_DIM): hint text, drawn halfway between
/// its color and the background.
pub const TEXT_DIM: u32 = 32;
/// TextChar::flags bit (TETRON_TEXT_TOGGLE): a radio button or checkbox,
/// drawn as its glyph in place of its square box of pixels.
pub const TEXT_TOGGLE: u32 = 64;
/// TextChar::flags bit (TETRON_TEXT_CARET): the page's text cursor is here.
pub const TEXT_CARET: u32 = 128;

/// How far right a run may move to avoid text already drawn in its row.
const MAX_SHIFT: u32 = 2;

/// Find in page: the background the engine paints its current match with
/// (the find stylesheet in frontend/TetronView.cpp), a color pages rarely
/// use, so the UI can tell which match on screen is the current one.
pub const FIND_MARK: Color = Color::new(255, 0, 255);
/// How the UI shows matches: the current one, and the others.
const FIND_CURRENT_BG: Color = Color::new(255, 150, 50);
const FIND_OTHER_BG: Color = Color::new(255, 235, 60);
const FIND_FG: Color = Color::new(0, 0, 0);

fn is_find_mark(c: Color) -> bool {
    distance(c, FIND_MARK) < 3 * 40 * 40
}

/// The engine paints selected text and its background in this color (see
/// TetronView::apply_mark_styles); the UI draws those characters selected.
pub const SELECT_MARK: Color = Color::new(0, 255, 128);
const SELECT_BG: Color = Color::new(51, 102, 204);
const SELECT_FG: Color = Color::new(255, 255, 255);

fn is_select_mark(c: Color) -> bool {
    distance(c, SELECT_MARK) < 3 * 40 * 40
}

/// A sampled color that is a mark of the engine's, not the page's own.
fn is_mark(c: Color) -> bool {
    is_find_mark(c) || is_select_mark(c)
}

/// Squared distance between two colors.
fn distance(a: Color, b: Color) -> i32 {
    let (dr, dg, db) = (a.r as i32 - b.r as i32, a.g as i32 - b.g as i32, a.b as i32 - b.b as i32);
    dr * dr + dg * dg + db * db
}

pub struct Screen {
    cols: u32,
    rows: u32,
    /// Frame pixels per cell are CELL_W * scale by CELL_H * scale.
    scale: u32,
    shown: Vec<Option<Cell>>,
    painter: Painter,
    out: File,
    images: Images,
    /// Kitty commands for the next present.
    graphics: Vec<u8>,
    /// The terminal's cell in its pixels (0 = unknown).
    term_cell: (u32, u32),
    /// Quadrant colours of the last frame drawn, and what they were made from
    /// (frame seq, top, rows, cols, scale): a render without a new frame
    /// (text, the media list) reuses them.
    quads: Vec<(Color, Color, Color, Color)>,
    quads_of: Option<(u64, u32, u32, u32, u32)>,
}

impl Screen {
    pub fn new(out: File) -> io::Result<Screen> {
        Ok(Screen {
            cols: 0,
            rows: 0,
            scale: 1,
            shown: Vec::new(),
            painter: Painter::new(out.try_clone()?),
            out,
            images: Images::default(),
            graphics: Vec::new(),
            term_cell: (0, 0),
            quads: Vec::new(),
            quads_of: None,
        })
    }

    /// New terminal size: forget what is shown and clear, so everything repaints.
    pub fn resize(&mut self, cols: u32, rows: u32) {
        self.cols = cols;
        self.rows = rows;
        self.shown = (0..cols * rows).map(|_| None).collect();
        self.painter.reset();
        // Clearing the screen also removes Kitty placements; free the images.
        self.images.clear(&mut self.graphics);
        let _ = self.out.write_all(&std::mem::take(&mut self.graphics));
        let _ = write!(self.out, "\x1b[0m\x1b[2J");
    }

    pub fn scale(&self) -> u32 {
        self.scale
    }

    pub fn set_scale(&mut self, scale: u32) {
        self.scale = scale.max(1);
    }

    /// The terminal's cell in its own pixels; pictures are sent at that size.
    pub fn set_term_cell(&mut self, w: u32, h: u32) {
        self.term_cell = (w, h);
    }

    /// Frame pixels per cell.
    pub fn cell_px(&self) -> (u32, u32) {
        (CELL_W * self.scale, CELL_H * self.scale)
    }

    /// Show `media` from `frame` as Kitty images over rows `top..top + rows`,
    /// except where a block in `covers` is; sent with the next present.
    pub fn draw_pictures(&mut self, frame: &Frame, media: &[MediaRect], top: u32, rows: u32, covers: &[CellRect]) {
        let (cell_w, cell_h) = self.cell_px();
        let (out_w, out_h) = self.term_cell;
        let area = Area { top, rows: rows.min(self.rows.saturating_sub(top)), cols: self.cols, cell_w, cell_h, out_w, out_h };
        self.images.update(&mut self.graphics, frame, media, &area, covers);
    }

    /// Remove all pictures with the next present.
    pub fn clear_pictures(&mut self) {
        self.images.clear(&mut self.graphics);
    }

    pub fn set_max_fps(&mut self, fps: u32) {
        self.images.max_fps = fps;
    }

    /// Bytes a second changing pictures may send (0 = no cap).
    pub fn set_video_budget(&mut self, bytes: usize) {
        self.images.budget = bytes;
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
    pub fn draw_frame(&mut self, cells: &mut [Cell], frame: &Frame, top: u32, rows: u32) {
        let rows = rows.min(self.rows.saturating_sub(top));
        let key = (frame.seq, top, rows, self.cols, self.scale);
        if self.quads_of != Some(key) || frame.seq == 0 {
            self.quads = self.frame_quads(frame, rows);
            self.quads_of = Some(key);
        }
        for row in 0..rows {
            for col in 0..self.cols {
                let cell = &mut cells[((top + row) * self.cols + col) as usize];
                cell.quadrant = self.quads[(row * self.cols + col) as usize];
                cell.grapheme = None;
            }
        }
    }

    /// Quadrant colours of `rows` rows of cells from `frame`.
    fn frame_quads(&self, frame: &Frame, rows: u32) -> Vec<(Color, Color, Color, Color)> {
        let (fw, fh) = (frame.width as usize, frame.height as usize);
        let (cw, ch) = (CELL_W * self.scale, CELL_H * self.scale);
        // Quadrant sample: the average of a (cw / 2) x (ch / 2) block; pixels
        // past the frame (a frame from before a resize) are white.
        let (qw, qh) = ((cw / 2) as usize, (ch / 2) as usize);
        let sample = |x0: usize, y0: usize| -> Color {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for y in y0..y0 + qh {
                for x in x0..x0 + qw {
                    if x >= fw || y >= fh {
                        r += 255;
                        g += 255;
                        b += 255;
                        continue;
                    }
                    let i = (y * fw + x) * 4;
                    r += frame.pixels[i + 2] as u32;
                    g += frame.pixels[i + 1] as u32;
                    b += frame.pixels[i] as u32;
                }
            }
            let n = (qw * qh) as u32;
            Color::new((r / n) as u8, (g / n) as u8, (b / n) as u8)
        };

        let mut quads = Vec::with_capacity((rows * self.cols) as usize);
        for row in 0..rows {
            for col in 0..self.cols {
                let (x, y) = ((col * cw) as usize, (row * ch) as usize);
                quads.push((sample(x, y), sample(x + qw, y), sample(x + qw, y + qh), sample(x, y + qh)));
            }
        }
        quads
    }

    /// Draw page text over the page cells of rows `top..top + rows`.
    ///
    /// For each character:
    /// 1. Where the page drew it: the cells under its glyph (from its position,
    ///    to the next character of its run, over its line height).
    /// 2. Ink test, per run: if the page pixels under a run's glyphs are all
    ///    one color, the text is not visible (covered by a popover or a menu,
    ///    or text the tree still has but the page no longer shows), so it is
    ///    not drawn.
    /// 3. The glyph cells are painted with the background, so the blurred
    ///    glyph pixels do not show beside the character.
    /// 4. Placement: the first character of a run goes to the cell under its
    ///    glyph, or up to MAX_SHIFT cells right of it when that cell already
    ///    has text; the others follow in consecutive cells, so large text is
    ///    not spread out with gaps and small text keeps its letters. With the
    ///    cell font stylesheet every character is one cell, so this is exact.
    ///    A run stops where another run starts in the same row: text the page
    ///    clips (a table cell, an ellipsis) then ends where the next column
    ///    begins, as on screen, instead of running into it.
    ///
    /// `marks`: find in page matches (indices into `text`), drawn black on
    /// yellow; the one with the engine's FIND_MARK pixels under it on orange.
    ///
    /// Returns the cell of the page's text cursor (TEXT_CARET), if there is one:
    /// where its character went, which the characters before it decide.
    pub fn draw_page_text(&self, cells: &mut [Cell], text: &[TextChar], top: u32, rows: u32, marks: &[Vec<usize>]) -> Option<(u32, u32)> {
        let rows = rows.min(self.rows.saturating_sub(top));
        let (px_w, px_h) = (CELL_W * self.scale, CELL_H * self.scale);
        let at = |col: u32, row: u32| ((top + row) * self.cols + col) as usize;

        // Find in page and selection: each marked character's colors.
        let mut marked: std::collections::HashMap<usize, (Color, Color)> = std::collections::HashMap::new();
        if !marks.is_empty() {
            let cell_of = |ch: &TextChar| {
                let (col, row) = (ch.x as u32 / px_w, (ch.y + ch.height / 2) as u32 / px_h);
                (ch.x >= 0 && ch.y >= 0 && col < self.cols && row < rows).then(|| &cells[at(col, row)])
            };
            let score = |m: &Vec<usize>| {
                m.iter().filter_map(|&i| cell_of(&text[i])).map(|c| [c.quadrant.0, c.quadrant.1, c.quadrant.2, c.quadrant.3].into_iter().filter(|&q| is_find_mark(q)).count()).sum::<usize>()
            };
            let current = marks.iter().enumerate().map(|(n, m)| (score(m), n)).filter(|&(s, _)| s > 0).max().map(|(_, n)| n);
            for (n, m) in marks.iter().enumerate() {
                let bg = if Some(n) == current { FIND_CURRENT_BG } else { FIND_OTHER_BG };
                marked.extend(m.iter().map(|&i| (i, (FIND_FG, bg))));
            }
        }
        // Selection: characters with the engine's selection mark at their
        // middle. Only the half of the cell holding the middle counts: a line
        // that does not sit on whole rows paints its selection over half of
        // the next row, where another line's text is. Their runs count as
        // visible: the mark hides their ink.
        let mut selected_runs = std::collections::HashSet::new();
        for (i, ch) in text.iter().enumerate() {
            let middle = ch.y + ch.height / 2;
            let (col, row) = (ch.x.max(0) as u32 / px_w, middle.max(0) as u32 / px_h);
            if ch.x < 0 || middle < 0 || col >= self.cols || row >= rows {
                continue;
            }
            // Quadrants: top left, top right, bottom right, bottom left.
            let (a, b, c, d) = cells[at(col, row)].quadrant;
            let half = if (middle as u32 % px_h) < px_h / 2 { [a, b] } else { [c, d] };
            if half.into_iter().any(is_select_mark) {
                marked.entry(i).or_insert((SELECT_FG, SELECT_BG));
                selected_runs.insert(ch.run);
            }
        }
        // Cells taken by text drawn so far (page area only).
        let mut taken = vec![false; (rows * self.cols) as usize];
        // Where each run starts: (row, col) -> run. A run that reaches the
        // start of another run in its row stops there.
        let mut run_starts: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
        {
            let mut seen = std::collections::HashSet::new();
            for ch in text {
                if ch.text == " " || ch.flags & TEXT_TOGGLE != 0 || ch.x < 0 || ch.y + ch.height / 2 < 0 || !seen.insert(ch.run) {
                    continue;
                }
                let (col, row) = (ch.x as u32 / px_w, (ch.y + ch.height / 2) as u32 / px_h);
                run_starts.entry((row, col)).or_insert(ch.run);
            }
        }
        let mut stopped = std::collections::HashSet::new();

        // Run, end column, row and glyph x of the last placed character.
        let mut last: Option<(u32, u32, u32, i32)> = None;
        let mut placed = Vec::with_capacity(text.len());
        let mut placed_spaces = Vec::new();
        let mut caret = None;
        let mut space_boxes = Vec::new();
        let luma = |c: Color| (c.r as i32 * 299 + c.g as i32 * 587 + c.b as i32 * 114) / 1000;

        // Ink per run: the luma range over the cells under all of a run's
        // glyphs. Per character it would miss round letters, which blur
        // evenly over a cell; a word or line always shows some contrast
        // unless it is covered.
        let mut run_luma: std::collections::HashMap<u32, (i32, i32)> = std::collections::HashMap::new();
        // Background per run: the sampled color most unlike the text color
        // over all of the run's cells (spaces included). Per cell it would
        // turn gray under dense letters, which leave no clean sample there.
        let mut run_bg: std::collections::HashMap<u32, (i32, Color)> = std::collections::HashMap::new();
        // Form field text has no color from the engine. Its background is
        // the median (by luma) of the samples under it: the field's own
        // color, since the typed letters cover less than half of the cells.
        let mut field_samples: std::collections::HashMap<u32, Vec<Color>> = std::collections::HashMap::new();
        for ch in text {
            if ch.x < 0 || ch.y < 0 || ch.flags & TEXT_TOGGLE != 0 {
                continue;
            }
            let (col, row) = (ch.x as u32 / px_w, (ch.y + ch.height / 2) as u32 / px_h);
            if col >= self.cols || row >= rows {
                continue;
            }
            let (a, b, c, d) = cells[at(col, row)].quadrant;
            if ch.flags & TEXT_FIELD != 0 {
                field_samples.entry(ch.run).or_default().extend([a, b, c, d]);
                continue;
            }
            // The engine's marks are not the page's background.
            let samples = || [a, b, c, d].into_iter().filter(|&q| !is_mark(q));
            let bg = run_bg.entry(ch.run).or_insert((-1, Color::new(255, 255, 255)));
            for q in samples() {
                let far = distance(q, ch.fg);
                if far > bg.0 {
                    *bg = (far, q);
                }
            }
            if ch.text == " " {
                continue;
            }
            // A letter seldom starts at a cell's edge: the rest of it is in the
            // next cell. For a word that makes no difference, but a lone thin
            // digit (a day in a calendar) can have all its ink there.
            let next = ((ch.x as u32 + px_w - 1) / px_w).min(self.cols - 1);
            let (e, f, g, h) = cells[at(next, row)].quadrant;
            let entry = run_luma.entry(ch.run).or_insert((i32::MAX, i32::MIN));
            for q in samples().chain([e, f, g, h].into_iter().filter(|&q| !is_mark(q))) {
                let l = luma(q);
                entry.0 = entry.0.min(l);
                entry.1 = entry.1.max(l);
            }
        }

        for run in selected_runs {
            run_luma.insert(run, (0, 255));
        }

        // Field runs: background from the median, text black or white on
        // it, and always visible (the field holds this text, so no ink test).
        let mut field_colors: std::collections::HashMap<u32, (Color, Color)> = std::collections::HashMap::new();
        for (run, mut samples) in field_samples {
            samples.sort_by_key(|&c| luma(c));
            let bg = samples[samples.len() / 2];
            let fg = if luma(bg) < 128 { Color::new(255, 255, 255) } else { Color::new(0, 0, 0) };
            run_luma.insert(run, (0, 255));
            run_bg.insert(run, (0, bg));
            field_colors.insert(run, (fg, bg));
        }

        for (i, ch) in text.iter().enumerate() {
            let middle = ch.y + ch.height / 2;
            if ch.flags & TEXT_TOGGLE != 0 || ch.x < 0 || middle < 0 || (middle as u32 / px_h) >= rows {
                continue;
            }

            // 1. Glyph cells: columns to the next character of the run.
            let first_col = (ch.x as u32 / px_w).min(self.cols - 1);
            let next_x = text.get(i + 1).filter(|n| n.run == ch.run && n.y == ch.y).map(|n| n.x).unwrap_or(ch.x + px_w as i32);
            let last_col = ((next_x.max(ch.x + 1) - 1) as u32 / px_w).clamp(first_col, self.cols - 1);
            let first_row = (ch.y.max(0) as u32 / px_h).min(rows - 1);
            let last_row = ((ch.y + ch.height - 1).max(0) as u32 / px_h).min(rows - 1);

            // 4 (first part). Placement column, so a run keeps going even
            // past a character that is not drawn.
            let row = middle as u32 / px_h;
            // Right-to-left text (glyph x going down) keeps its own positions.
            let col = match last {
                Some((run, end, r, prev_x)) if run == ch.run && r == row && ch.x >= prev_x => end,
                _ => {
                    let free = (first_col..(first_col + MAX_SHIFT + 1).min(self.cols)).find(|&c| !taken[(row * self.cols + c) as usize]);
                    free.unwrap_or(first_col)
                }
            };
            if stopped.contains(&ch.run) {
                continue;
            }
            let continues = matches!(last, Some((run, ..)) if run == ch.run);
            if continues && run_starts.get(&(row, col)).map_or(false, |&other| other != ch.run) {
                stopped.insert(ch.run);
                continue;
            }
            if ch.flags & TEXT_CARET != 0 && col < self.cols {
                caret = Some((col, top + row));
            }
            let width = if ch.text == " " { 1 } else { ch.text.width().max(1) as u32 };
            last = Some((ch.run, col + width, row, ch.x));
            for c in col..(col + width).min(self.cols) {
                taken[(row * self.cols + c) as usize] = true;
            }
            if ch.text == " " {
                // The gap between two words of a visible run: clear it.
                if run_luma.get(&ch.run).map_or(false, |(lo, hi)| hi - lo > INK_THRESHOLD) {
                    let bg = ch.bg.unwrap_or_else(|| run_bg.get(&ch.run).map_or(Color::new(255, 255, 255), |(_, c)| *c));
                    placed_spaces.push((col, row, marked.get(&i).map_or(bg, |m| m.1)));
                    space_boxes.push((ch, row, bg, first_col, last_col, first_row, last_row));
                }
                continue;
            }

            // 2. Ink test for the run; and the background: the sampled color
            // under the glyph most unlike the text color.
            if !run_luma.get(&ch.run).map_or(false, |(lo, hi)| hi - lo > INK_THRESHOLD) {
                continue;
            }
            let bg = ch.bg.unwrap_or_else(|| run_bg.get(&ch.run).map_or(Color::new(255, 255, 255), |(_, c)| *c));
            let fg = field_colors.get(&ch.run).map_or(ch.fg, |&(fg, _)| fg);
            let fg = if ch.flags & TEXT_DIM != 0 { fg.avg_with(bg) } else { fg };
            // A find match colors the character's own cells; the rest of its
            // glyph cells (a tall line reaches into the row above) keep the page's.
            let (fg, mark_bg) = marked.get(&i).copied().unwrap_or((fg, bg));
            placed.push((ch, fg, col, row, width, bg, first_col, last_col, first_row, last_row, mark_bg));
        }

        // 3. Clear every drawn character's glyph cells first, then 4. draw,
        // so clearing one glyph never wipes a character already drawn.
        // Outside the text's own row only the quadrant halves the line box
        // touches are cleared, and beside the spaces too: a line that does not
        // sit on whole rows then colors an even band above and below it, not
        // the whole rows with gaps at the spaces (a button's notched edge).
        let glyphs = placed.iter().map(|&(ch, _, _, row, _, bg, c0, c1, r0, r1, _)| (ch, row, bg, c0, c1, r0, r1));
        for (ch, row, bg, c0, c1, r0, r1) in glyphs.chain(space_boxes.iter().copied()) {
            for r in r0..=r1 {
                let touched = |half: u32| {
                    let top = (r * px_h + half * px_h / 2) as i32;
                    r == row || (ch.y < top + px_h as i32 / 2 && ch.y + ch.height > top)
                };
                let (upper, lower) = (touched(0), touched(1));
                for c in c0..=c1 {
                    let cell = &mut cells[at(c, r)];
                    if cell.grapheme.is_some() {
                        continue;
                    }
                    if upper {
                        (cell.quadrant.0, cell.quadrant.1) = (bg, bg);
                    }
                    if lower {
                        (cell.quadrant.2, cell.quadrant.3) = (bg, bg);
                    }
                }
            }
        }
        for &(col, row, bg) in &placed_spaces {
            if col < self.cols {
                let cell = &mut cells[at(col, row)];
                if cell.grapheme.is_none() {
                    cell.quadrant = (bg, bg, bg, bg);
                }
            }
        }
        for &(ch, fg, col, row, width, .., bg) in &placed {
            if col + width > self.cols {
                continue;
            }
            for i in 0..width {
                let cell = &mut cells[at(col + i, row)];
                cell.quadrant = (bg, bg, bg, bg);
                cell.grapheme = Some(Arc::new(Grapheme { char: ch.text.clone(), index: i as usize, width: width as usize, color: fg }));
            }
        }

        // Radio buttons and checkboxes: the box's cells take the color of
        // the page left of it, and the glyph goes in the cell at its middle.
        for ch in text.iter().filter(|c| c.flags & TEXT_TOGGLE != 0 && c.x >= 0 && c.y >= 0) {
            let middle = ch.y + ch.height / 2;
            // The row of the label beside it, when there is one: the box's own
            // middle can round to the row above.
            let label_middle = text
                .iter()
                .filter(|t| t.flags & TEXT_TOGGLE == 0 && t.x >= ch.x + ch.height && t.x < ch.x + ch.height + 3 * px_w as i32)
                .map(|t| t.y + t.height / 2)
                .filter(|m| (m - middle).abs() <= px_h as i32)
                .min_by_key(|m| (m - middle).abs());
            let (col, row) = ((ch.x + ch.height / 2) as u32 / px_w, label_middle.unwrap_or(middle) as u32 / px_h);
            if col >= self.cols || row >= rows || cells[at(col, row)].grapheme.is_some() {
                continue;
            }
            let (c0, c1) = (ch.x as u32 / px_w, ((ch.x + ch.height - 1) as u32 / px_w).min(self.cols - 1));
            let bg = if c0 > 0 { cells[at(c0 - 1, row)].quadrant.1 } else { Color::new(255, 255, 255) };
            let fg = if luma(bg) < 128 { Color::new(255, 255, 255) } else { Color::new(0, 0, 0) };
            for r in ch.y as u32 / px_h..=((ch.y + ch.height - 1) as u32 / px_h).min(rows - 1) {
                for c in c0..=c1 {
                    let cell = &mut cells[at(c, r)];
                    if cell.grapheme.is_none() {
                        cell.quadrant = (bg, bg, bg, bg);
                    }
                }
            }
            cells[at(col, row)].grapheme = Some(Arc::new(Grapheme { char: ch.text.clone(), index: 0, width: 1, color: fg }));
        }

        // 5. Selection mark left in cells with no text (the rest of a line
        // box, half rows): the page's color there, from the same cell or the
        // cell to the left.
        for row in 0..rows {
            let mut left = Color::new(255, 255, 255);
            for col in 0..self.cols {
                let cell = &mut cells[at(col, row)];
                if cell.grapheme.is_none() {
                    let q = [cell.quadrant.0, cell.quadrant.1, cell.quadrant.2, cell.quadrant.3];
                    let fill = q.into_iter().find(|&c| !is_select_mark(c)).unwrap_or(left);
                    let fix = |c: Color| if is_select_mark(c) { fill } else { c };
                    cell.quadrant = (fix(q[0]), fix(q[1]), fix(q[2]), fix(q[3]));
                }
                left = cell.quadrant.0;
            }
        }
        caret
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

    /// Write raw bytes to the terminal (OSC 52 clipboard, for one).
    pub fn write_raw(&mut self, text: &str) {
        let _ = self.out.write_all(text.as_bytes());
        let _ = self.out.flush();
    }

    /// Paint the cells that differ from what the terminal shows. `cursor`
    /// shows the text cursor there (URL editing), or hides it.
    pub fn present(&mut self, cells: Vec<Cell>, cursor: Option<Point>) -> io::Result<()> {
        self.painter.begin()?;
        let graphics = std::mem::take(&mut self.graphics);
        for (i, cell) in cells.into_iter().enumerate() {
            if self.shown.get(i).map_or(false, |shown| shown.as_ref() == Some(&cell)) {
                continue;
            }
            self.painter.paint(&cell)?;
            if let Some(slot) = self.shown.get_mut(i) {
                *slot = Some(cell);
            }
        }
        if !graphics.is_empty() {
            self.painter.raw(&graphics);
        }
        self.painter.end(cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(x: i32, y: i32, text: &str) -> TextChar {
        TextChar { x, y, height: 4, text: text.into(), fg: Color::new(0, 0, 0), bg: None, flags: 0, run: y as u32 }
    }

    fn row_text(screen: &Screen, cells: &[Cell], row: u32) -> String {
        (0..screen.cols)
            .map(|x| cells[(row * screen.cols + x) as usize].grapheme.as_ref().map_or(" ".to_owned(), |g| g.char.clone()))
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    /// A grid with "ink" (a dark sample) in every page cell, so text is visible.
    fn inked(screen: &Screen) -> Vec<Cell> {
        let mut cells = screen.blank(Color::new(255, 255, 255));
        for cell in cells.iter_mut() {
            cell.quadrant.0 = Color::new(0, 0, 0);
        }
        cells
    }

    #[test]
    fn text_lands_in_cells_and_squeezes() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(10, 3);
        let mut cells = inked(&screen);
        // "ab c" with glyphs narrower than a cell (1 device px apart): no letter lost.
        let text = [ch(0, 0, "a"), ch(1, 0, "b"), ch(2, 0, " "), ch(3, 0, "c"), ch(8, 4, "x")];
        screen.draw_page_text(&mut cells, &text, 1, 2, &[]);
        assert_eq!(row_text(&screen, &cells, 1), "ab c");
        assert_eq!(row_text(&screen, &cells, 2), "    x");
    }

    #[test]
    fn a_lone_digit_with_its_ink_in_the_next_cell_is_shown() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(10, 1);
        let draw = |x: i32| {
            let mut cells = screen.blank(Color::new(255, 255, 255));
            cells[3].quadrant.0 = Color::new(0, 0, 0);
            screen.draw_page_text(&mut cells, &[ch(x, 0, "3")], 0, 1, &[]);
            row_text(&screen, &cells, 0)
        };
        assert_eq!(draw(5), "  3", "starts in the last pixel of the cell before its ink");
        assert_eq!(draw(4), "", "wholly in a cell without ink: something covers it");
    }

    #[test]
    fn large_text_is_not_spread_out() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(20, 3);
        let mut cells = inked(&screen);
        // Glyphs two cells apart (a large font): consecutive cells.
        let text = [ch(0, 0, "B"), ch(4, 0, "i"), ch(8, 0, "g")];
        screen.draw_page_text(&mut cells, &text, 1, 2, &[]);
        assert_eq!(row_text(&screen, &cells, 1), "Big");
    }

    #[test]
    fn text_listed_later_but_further_left_keeps_its_place() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(12, 3);
        let mut cells = inked(&screen);
        // A sidebar on the right comes first in the tree, the article after.
        let mut right = ch(16, 0, "R");
        right.run = 1;
        let mut left = ch(0, 0, "L");
        left.run = 2;
        screen.draw_page_text(&mut cells, &[right, left], 1, 2, &[]);
        assert_eq!(row_text(&screen, &cells, 1), "L       R");
    }

    #[test]
    fn right_to_left_text_keeps_its_positions() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(10, 3);
        let mut cells = inked(&screen);
        // Logical order, drawn right to left: c at 0, b at 1, a at 2 (cells).
        let text = [ch(4, 0, "a"), ch(2, 0, "b"), ch(0, 0, "c")];
        screen.draw_page_text(&mut cells, &text, 1, 2, &[]);
        assert_eq!(row_text(&screen, &cells, 1), "cba");
    }

    #[test]
    fn clipped_text_stops_at_the_next_column() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(12, 3);
        let mut cells = inked(&screen);
        // "abcdef" overflows its cell; "XY" starts at column 3.
        let mut text: Vec<TextChar> = "abcdef".chars().enumerate().map(|(i, c)| ch(i as i32 * 2, 0, &c.to_string())).collect();
        let mut x = ch(6, 0, "X");
        x.run = 9;
        let mut y = ch(8, 0, "Y");
        y.run = 9;
        text.extend([x, y]);
        screen.draw_page_text(&mut cells, &text, 1, 2, &[]);
        assert_eq!(row_text(&screen, &cells, 1), "abcXY");
    }

    #[test]
    fn covered_text_is_not_drawn() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(10, 3);
        // Flat page pixels: a popover covers the text.
        let mut cells = screen.blank(Color::new(255, 255, 255));
        screen.draw_page_text(&mut cells, &[ch(0, 0, "a")], 1, 2, &[]);
        assert_eq!(row_text(&screen, &cells, 1), "");
    }

    #[test]
    fn text_background_is_the_color_unlike_the_text() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(2, 2);
        let mut cells = screen.blank(Color::new(250, 250, 250));
        cells[2].quadrant.0 = Color::new(20, 20, 20); // a dark glyph sample
        screen.draw_page_text(&mut cells, &[ch(0, 0, "a")], 1, 1, &[]);
        assert_eq!(cells[2].quadrant.1, Color::new(250, 250, 250));
    }

    #[test]
    fn selected_characters_are_highlighted() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(8, 2);
        let mut cells = inked(&screen);
        // "ab cd": the engine painted its selection mark over "cd" only.
        for col in 3..5 {
            cells[8 + col].quadrant = (SELECT_MARK, SELECT_MARK, SELECT_MARK, SELECT_MARK);
        }
        let text: Vec<TextChar> = "ab cd".chars().enumerate().map(|(i, c)| ch(i as i32 * 2, 0, &c.to_string())).collect();
        screen.draw_page_text(&mut cells, &text, 1, 1, &[]);
        let bg = |col: usize| cells[8 + col].quadrant.0;
        assert_eq!((bg(3), bg(4)), (SELECT_BG, SELECT_BG));
        assert_eq!(cells[8 + 3].grapheme.as_ref().unwrap().color, SELECT_FG);
        assert_ne!(bg(0), SELECT_BG);
        assert!(!is_mark(bg(0)), "the mark is not the background of the rest of the line");
    }

    #[test]
    fn selection_of_the_next_line_reaching_into_this_row_is_not_this_lines() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(4, 3);
        let mut cells = inked(&screen);
        // Row 0's characters are at its top half; the selected line below
        // starts half a row down, so only row 0's bottom half has the mark.
        let p = (SELECT_MARK, SELECT_MARK);
        cells[4].quadrant = (Color::new(255, 255, 255), Color::new(255, 255, 255), p.0, p.1);
        let mut c = ch(0, 0, "a");
        c.height = 2;
        screen.draw_page_text(&mut cells, &[c], 1, 2, &[]);
        assert_ne!(cells[4].quadrant.0, SELECT_BG);
        assert!(!is_select_mark(cells[4].quadrant.2), "no mark is left on screen");
    }

    #[test]
    fn find_matches_are_marked_and_the_engine_mark_picks_the_current_one() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(8, 2);
        let mut cells = inked(&screen);
        // "ab xab": the engine painted its mark under the second "ab".
        cells[(8 + 4) as usize].quadrant.1 = FIND_MARK;
        let text: Vec<TextChar> = "ab xab".chars().enumerate().map(|(i, c)| ch(i as i32 * 2, 0, &c.to_string())).collect();
        screen.draw_page_text(&mut cells, &text, 1, 1, &[vec![0, 1], vec![4, 5]]);
        let bg = |col: usize| cells[8 + col].quadrant.0;
        assert_eq!((bg(0), bg(1)), (FIND_OTHER_BG, FIND_OTHER_BG));
        assert_eq!((bg(4), bg(5)), (FIND_CURRENT_BG, FIND_CURRENT_BG));
        assert_eq!(cells[8 + 4].grapheme.as_ref().unwrap().color, FIND_FG);
        // The mark is not taken for the background of the rest of the line.
        assert_ne!(bg(3), FIND_MARK);
    }

    /// A line box half a row down, under a box edge of the page half a row
    /// above it: the text and its space clear the halves they touch only.
    #[test]
    fn text_off_the_row_grid_clears_an_even_band() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(4, 3);
        let (white, green) = (Color::new(255, 255, 255), Color::new(20, 110, 70));
        let mut cells = screen.blank(green);
        // Row 0 is above the text's own row (1); the line box starts in the
        // lower half of row 0. The page there is white, over the button.
        for col in 0..2 {
            cells[col].quadrant = (white, white, white, white);
        }
        let ch = |x, text: &str| TextChar { x, y: 3, height: 4, text: text.into(), fg: white, bg: Some(green), flags: 0, run: 1 };
        cells[4].quadrant.0 = Color::new(200, 200, 200); // ink, so the run shows
        screen.draw_page_text(&mut cells, &[ch(0, "a"), ch(2, " ")], 0, 3, &[]);
        for col in 0..2 {
            assert_eq!(cells[col].quadrant, (white, white, green, green), "column {col}");
        }
    }

    /// A radio button's pixels give way to its glyph, on the page's color.
    #[test]
    fn the_text_cursor_is_where_its_character_is_drawn() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(20, 4);
        let mut cells = inked(&screen);
        // Characters a little narrower than a cell: each goes next to the one
        // before, so the fourth is not in the cell its own x is in (6 / 2).
        let mut text = vec![ch(2, 4, "a"), ch(3, 4, "b"), ch(5, 4, "c"), ch(6, 4, " ")];
        assert_eq!(screen.draw_page_text(&mut cells, &text, 0, 4, &[]), None);
        text[3].flags |= TEXT_CARET;
        assert_eq!(screen.draw_page_text(&mut cells, &text, 0, 4, &[]), Some((4, 1)));
    }

    #[test]
    fn a_toggle_replaces_its_box_with_its_glyph() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(5, 2);
        let (white, blue) = (Color::new(255, 255, 255), Color::new(50, 100, 200));
        let mut cells = screen.blank(white);
        cells[1].quadrant = (blue, blue, blue, blue);
        cells[2].quadrant = (blue, white, white, blue);
        let toggle = TextChar { x: 2, y: 0, height: 4, text: "\u{25c9}".into(), fg: white, bg: None, flags: TEXT_TOGGLE, run: 1 };
        screen.draw_page_text(&mut cells, &[toggle], 0, 2, &[]);
        assert_eq!(cells[1].quadrant, (white, white, white, white));
        assert_eq!(cells[2].quadrant, (white, white, white, white));
        assert_eq!(cells[2].grapheme.as_ref().unwrap().char, "\u{25c9}");
    }

    /// The glyph goes on its label's row, also when the box's middle is above it.
    #[test]
    fn a_toggle_takes_its_labels_row() {
        let mut screen = Screen::new(File::create("/dev/null").unwrap()).unwrap();
        screen.resize(8, 3);
        let mut cells = screen.blank(Color::new(255, 255, 255));
        cells[8 + 3].quadrant.0 = Color::new(0, 0, 0); // the label's ink
        let ch = |x, y, text: &str, flags| TextChar { x, y, height: 4, text: text.into(), fg: Color::new(0, 0, 0), bg: None, flags, run: flags };
        let text = [ch(0, 1, "\u{25cb}", TEXT_TOGGLE), ch(6, 3, "a", 0)];
        screen.draw_page_text(&mut cells, &text, 0, 3, &[]);
        assert_eq!(cells[8 + 1].grapheme.as_ref().unwrap().char, "\u{25cb}");
        assert_eq!(cells[8 + 3].grapheme.as_ref().unwrap().char, "a");
    }
}
