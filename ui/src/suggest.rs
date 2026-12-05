//! Suggestions under the address field while typing: pages from history,
//! browser pages and searches, as the engine ranks them (tetron_ui_suggestions).
//! Up and Down choose a row and put it in the field; Enter goes there.

use crate::gfx::Color;
use crate::output::Cell;
use crate::screen::Screen;

/// Most rows shown.
pub const MAX_ROWS: usize = 8;

const BG: Color = Color::new(250, 250, 250);
const FG: Color = Color::new(25, 25, 25);
const DETAIL_FG: Color = Color::new(120, 120, 120);
const SELECTED_BG: Color = Color::new(51, 103, 214);
const SELECTED_FG: Color = Color::new(255, 255, 255);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suggestion {
    /// What the field takes and navigates to.
    pub text: String,
    /// Shown: a title, an address or the search.
    pub line: String,
    /// Shown muted after the line.
    pub detail: String,
    pub search: bool,
}

/// The list shown: its rows, the chosen one, and the text typed before a
/// row was chosen (Up past the first row puts it back).
pub struct List {
    pub rows: Vec<Suggestion>,
    pub selected: Option<usize>,
    pub typed: String,
    /// Where it is drawn: column, first row, width.
    pub col: u32,
    pub row: u32,
    pub width: u32,
}

impl List {
    pub fn new(mut rows: Vec<Suggestion>, typed: String, col: u32, row: u32, width: u32) -> List {
        rows.truncate(MAX_ROWS);
        List { rows, selected: None, typed, col, row, width }
    }

    /// Rows that fit above `bottom` (exclusive).
    pub fn height(&self, bottom: u32) -> u32 {
        (self.rows.len() as u32).min(bottom.saturating_sub(self.row))
    }

    /// Move the choice by `delta`; the text the field shows now.
    pub fn step(&mut self, delta: i32) -> String {
        let n = self.rows.len() as i32;
        // None is position -1: the typed text.
        let at = self.selected.map_or(-1, |i| i as i32) + delta;
        self.selected = if at < 0 || n == 0 { None } else { Some(at.min(n - 1) as usize) };
        self.selected.map_or_else(|| self.typed.clone(), |i| self.rows[i].text.clone())
    }

    /// The row at screen row `row`, column `col`, if any.
    pub fn hit(&self, col: u32, row: u32, bottom: u32) -> Option<usize> {
        let inside = col >= self.col && col < self.col + self.width && row >= self.row && row < self.row + self.height(bottom);
        inside.then(|| (row - self.row) as usize)
    }

    pub fn draw(&self, screen: &Screen, cells: &mut [Cell], bottom: u32) {
        for i in 0..self.height(bottom) {
            let y = self.row + i;
            let s = &self.rows[i as usize];
            let selected = self.selected == Some(i as usize);
            let (fg, detail_fg, bg) = if selected { (SELECTED_FG, SELECTED_FG, SELECTED_BG) } else { (FG, DETAIL_FG, BG) };
            screen.fill(cells, self.col, y, self.width, bg);
            let room = self.width.saturating_sub(2);
            let mut x = self.col + 1;
            let mark = if s.search { "⌕ " } else { "  " };
            x += screen.draw_text(cells, x, y, mark, detail_fg, bg, room);
            let used = screen.draw_text(cells, x, y, &s.line, fg, bg, (self.col + 1 + room).saturating_sub(x));
            x += used;
            if !s.detail.is_empty() && x + 3 < self.col + 1 + room {
                x += 2;
                screen.draw_text(cells, x, y, &s.detail, detail_fg, bg, (self.col + 1 + room).saturating_sub(x));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize) -> Vec<Suggestion> {
        (0..n).map(|i| Suggestion { text: format!("https://{i}.example/"), line: format!("{i}"), ..Default::default() }).collect()
    }

    #[test]
    fn step_through_and_back_to_typed() {
        let mut list = List::new(rows(2), "ex".into(), 10, 2, 40);
        assert_eq!(list.step(1), "https://0.example/");
        assert_eq!(list.step(1), "https://1.example/");
        assert_eq!(list.step(1), "https://1.example/", "stays on the last row");
        assert_eq!(list.step(-1), "https://0.example/");
        assert_eq!(list.step(-1), "ex");
        assert_eq!(list.selected, None);
    }

    #[test]
    fn rows_are_capped_and_clipped() {
        let list = List::new(rows(20), String::new(), 0, 2, 40);
        assert_eq!(list.rows.len(), MAX_ROWS);
        assert_eq!(list.height(6), 4, "rows 2..6 only");
        assert_eq!(list.hit(5, 3, 6), Some(1));
        assert_eq!(list.hit(5, 6, 6), None);
        assert_eq!(list.hit(45, 3, 6), None);
    }
}
