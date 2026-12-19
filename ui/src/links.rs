//! Link labels (Alt+J, Alt+K): every link, button and field on screen gets a
//! short label, and typing the label opens or focuses it.
//!
//! The engine lists what can be clicked (tetron_ui_links); this module makes
//! the labels, matches what is typed, and finds cells to draw them in. The
//! state (open or not, what was typed) is in `app`.

use crate::screen::{TextChar, TEXT_TOGGLE};

/// One thing on the page that can be clicked: its box in page device pixels,
/// and its address when it is a web link (for a background tab).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub url: Option<String>,
}

/// Letters of the page's labels: the home row first, then other easy keys. 14
/// letters label 196 links with two of them. The others, and the digits, are
/// for the program's own buttons and tabs, which always have the same one
/// (`App::bar_labels`): no label here may start with those.
pub const LETTERS: &str = "asdfgjkleiowcv";

/// `n` labels of which none is the start of another, so the last letter picks
/// at once, with no Enter. The shortest come first.
///
/// How: a queue of labels, the shortest at the front. While there are too few,
/// the front one is taken out and put back once per letter, that letter added.
pub fn labels(n: usize) -> Vec<String> {
    let mut queue = vec![String::new()];
    let mut front = 0;
    while queue.len() - front < n || front == 0 {
        let prefix = queue[front].clone();
        front += 1;
        queue.extend(LETTERS.chars().map(|c| format!("{prefix}{c}")));
    }
    queue[front..].iter().take(n).cloned().collect()
}

/// What the letters typed so far mean.
#[derive(Debug, PartialEq)]
pub enum Match {
    /// The whole label of this target.
    Picked(usize),
    /// The start of one or more labels.
    Partial,
    /// The start of none.
    Nothing,
}

pub fn find(labels: &[String], typed: &str) -> Match {
    if let Some(i) = labels.iter().position(|l| l == typed) {
        return Match::Picked(i);
    }
    if labels.iter().any(|l| l.starts_with(typed)) { Match::Partial } else { Match::Nothing }
}

/// The cell (column, page row) each label belongs to: the first character
/// of its target's text, as the screen draws that (a character is in the cell
/// its middle is in). Without text, as for a picture, at the left end of the
/// box: in its middle row, or the first row of a tall one. The glyph of a
/// checkbox is no text here: its label goes by its box. `make_room` then finds
/// the cells in front of that for the label.
pub fn place(targets: &[Target], labels: &[String], text: &[TextChar], cell: (u32, u32), cols: u32, rows: u32) -> Vec<(u32, u32)> {
    let (cell_w, cell_h) = (cell.0.max(1) as i32, cell.1.max(1) as i32);
    let first_character = |t: &Target| {
        text.iter()
            .filter(|c| c.text.trim() != "" && c.flags & TEXT_TOGGLE == 0)
            .map(|c| (c.y + c.height / 2, c.x))
            // The engine rounds a box and a character's place each its own way:
            // one pixel left of the box is in it. At the right end, at least
            // half of the character has to be in it, or it is the next one's.
            .filter(|&(y, x)| x + 1 >= t.x && x + cell_w / 2 < t.x + t.w && y >= t.y && y < t.y + t.h)
            .map(|(y, x)| (y / cell_h, x))
            .min()
    };
    targets
        .iter()
        .zip(labels)
        .map(|(t, label)| {
            let width = label.len() as u32;
            let (row, x) = first_character(t).unwrap_or_else(|| {
                let y = if t.h > 3 * cell_h { t.y + cell_h / 2 } else { t.y + t.h / 2 };
                (y / cell_h, t.x)
            });
            let row = (row.max(0) as u32).min(rows.saturating_sub(1));
            let col = ((x / cell_w).max(0) as u32).min(cols.saturating_sub(width));
            (col, row)
        })
        .collect()
}

/// What a cell of the page shows, as far as labels care.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Blank,
    /// A letter or digit.
    Word,
    /// Any other character.
    Other,
}

/// One cell of a row with labels: a cell of the row without them, or a cell of
/// label number n.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Piece {
    Cell(usize),
    Label(usize),
}

/// Puts labels (column of the target's first character, width; sorted by
/// column) in a row, in front of their targets, so that no letter is covered.
///
/// How: a label takes blank cells in front of its target, but leaves one after
/// the text before. Where there are too few, the rest of the row moves right,
/// until a gap of two or more blanks, which gets shorter by as much: text in
/// the next column of the page stays where it is. A label on no text (a
/// picture) covers the cells there.
///
/// Letters moved past the end of the row are not shown. If a label would be
/// among them, the labels of this row cover what is there instead.
pub fn make_room(row: &[Kind], labels: &[(usize, usize)]) -> Vec<Piece> {
    let mut pieces = lay_out(row, labels, true);
    if pieces.iter().rposition(|p| matches!(p, Piece::Label(_))).is_some_and(|last| last >= row.len()) {
        pieces = lay_out(row, labels, false);
    }
    pieces.truncate(row.len());
    pieces
}

fn lay_out(row: &[Kind], labels: &[(usize, usize)], insert: bool) -> Vec<Piece> {
    let blank = |p: &Piece| matches!(p, Piece::Cell(i) if row[*i] == Kind::Blank);
    let mut out: Vec<Piece> = Vec::with_capacity(row.len());
    // How many cells the row is to the right of its place.
    let mut moved = 0;
    let mut cell = 0;
    let mut next = 0;
    while cell < row.len() || next < labels.len() {
        while next < labels.len() && (label_cell(row, labels[next].0) <= cell || cell >= row.len()) {
            let width = labels[next].1;
            if insert && row.get(cell).is_some_and(|k| *k != Kind::Blank) {
                let free = out.iter().rev().take_while(|p| blank(p)).count();
                let keep = usize::from(free < out.len());
                let used = free.saturating_sub(keep).min(width);
                out.truncate(out.len() - used);
                moved += width - used;
            } else {
                for _ in 0..width {
                    if row.get(cell).is_some_and(|k| !insert || *k == Kind::Blank) {
                        cell += 1;
                    } else {
                        moved += 1;
                    }
                }
            }
            out.extend((0..width).map(|_| Piece::Label(next)));
            next += 1;
        }
        if cell < row.len() {
            if moved > 0 && row[cell] == Kind::Blank && out.last().is_some_and(blank) {
                moved -= 1;
            } else {
                out.push(Piece::Cell(cell));
            }
            cell += 1;
        }
    }
    out
}

/// A label's column, one to the left if that is where the word starts: the
/// screen may draw a character a cell from where the engine's numbers put it.
fn label_cell(row: &[Kind], col: usize) -> usize {
    let word = |c: usize| row.get(c) == Some(&Kind::Word);
    if col > 0 && word(col) && word(col - 1) && (col == 1 || !word(col - 2)) { col - 1 } else { col }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_label_starts_another() {
        for n in [0, 1, 2, 14, 15, 30, 196, 197, 700] {
            let l = labels(n);
            assert_eq!(l.len(), n);
            for (i, a) in l.iter().enumerate() {
                assert!(!a.is_empty());
                assert!(l.iter().enumerate().all(|(j, b)| i == j || !b.starts_with(a.as_str())), "{a} of {n}");
            }
        }
        assert!(labels(14).iter().all(|l| l.len() == 1));
        assert!(labels(196).iter().all(|l| l.len() <= 2));
    }

    #[test]
    fn typing_narrows_and_picks() {
        let l = labels(20);
        let long = l.iter().position(|l| l.len() == 2).unwrap();
        assert_eq!(find(&l, &l[0]), Match::Picked(0));
        assert_eq!(find(&l, &l[long][..1]), Match::Partial);
        assert_eq!(find(&l, &l[long]), Match::Picked(long));
        assert_eq!(find(&l, "zz"), Match::Nothing);
    }

    #[test]
    fn labels_belong_to_a_cell_of_their_target() {
        let at = |x, y, w, h| Target { x, y, w, h, url: None };
        // Cells of 2 x 4 pixels, 80 x 20 of them.
        let targets = [at(20, 8, 20, 4), at(20, 8, 4, 4), at(158, 40, 2, 4), at(0, 40, 60, 40), at(10, 78, 8, 12)];
        let labels: Vec<String> = ["aa", "as", "ad", "af", "ag"].map(String::from).to_vec();
        let p = place(&targets, &labels, &[], (2, 4), 80, 20);
        assert_eq!(p[0], (10, 2));
        assert_eq!(p[1], (10, 2));
        assert_eq!(p[2], (78, 10), "kept on the screen");
        assert_eq!(p[3], (0, 10), "a tall box: its first row");
        assert_eq!(p[4].1, 19, "kept on the page");
    }

    #[test]
    fn labels_go_to_the_text_of_their_target() {
        use crate::gfx::Color;
        let ch = |x, y, flags| TextChar { x, y, height: 4, text: "x".into(), fg: Color::new(0, 0, 0), bg: None, flags, run: 1 };
        // A box with a wide padding above and left of its text; a checkbox.
        let targets = [Target { x: 20, y: 8, w: 40, h: 24, url: None }, Target { x: 80, y: 8, w: 4, h: 4, url: None }];
        let labels: Vec<String> = ["a", "s"].map(String::from).to_vec();
        let text = [ch(0, 8, 0), ch(34, 24, 0), ch(30, 24, 0), ch(59, 8, 0), ch(22, 28, 0), ch(82, 8, TEXT_TOGGLE)];
        assert_eq!(place(&targets, &labels, &text, (2, 4), 80, 20), [(15, 6), (40, 2)]);
        // The text starts a pixel before the box.
        assert_eq!(place(&[Target { x: 31, y: 24, w: 9, h: 4, url: None }], &labels, &text, (2, 4), 80, 20), [(15, 6)]);
    }

    /// The row with labels put in, as text: label n as its digit.
    fn with_labels(row: &str, labels: &[(usize, usize)]) -> String {
        let chars: Vec<char> = row.chars().collect();
        let kinds: Vec<Kind> = chars.iter().map(|c| if *c == ' ' { Kind::Blank } else if c.is_alphanumeric() { Kind::Word } else { Kind::Other }).collect();
        let pieces = make_room(&kinds, labels);
        assert_eq!(pieces.len(), chars.len());
        pieces.iter().map(|p| match p { Piece::Cell(i) => chars[*i], Piece::Label(n) => char::from_digit(*n as u32, 10).unwrap() }).collect()
    }

    #[test]
    fn labels_go_in_front_and_cover_no_letter() {
        // Free cells in front: nothing moves.
        assert_eq!(with_labels("by    name  end", &[(6, 2)]), "by  00name  end");
        assert_eq!(with_labels("  name", &[(2, 2)]), "00name", "at the start of the row all are free");
        // None: the text moves, and the next gap takes it up.
        assert_eq!(with_labels("by name 3 hours    next", &[(3, 2)]), "by 00name 3 hours  next");
        assert_eq!(with_labels("new|past|ask     login", &[(0, 1), (4, 1), (9, 1)]), "0new|1past|2ask  login");
        // Two at the same place (an arrow without text, then a title).
        assert_eq!(with_labels("1. title      ", &[(3, 2), (3, 2)]), "1. 0011title  ");
        // No gap: the end of the row goes, never a label.
        assert_eq!(with_labels("one two three", &[(4, 2)]), "one 00two thr");
        assert_eq!(with_labels("one two three", &[(0, 2), (4, 2), (8, 2)]), "00e 11o 22ree");
        // A picture has no letters to keep.
        assert_eq!(with_labels("a      b", &[(3, 2)]), "a  00  b");
        // A cell off: still in front of the word.
        assert_eq!(with_labels("see github   x", &[(5, 2)]), "see 00github x");
    }
}
