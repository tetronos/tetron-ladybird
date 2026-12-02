//! Find in page: the matches of the find bar's query in the page text the UI
//! shows. The engine searches the whole page, counts and scrolls to the
//! current match; the UI marks the matches on screen itself, because page
//! text is drawn as cells over the engine's pixels.

use unicode_segmentation::UnicodeSegmentation;

use crate::screen::TextChar;

/// Matches of `query` in `text`, case-insensitive, each within one run (one
/// line of one text node): the indices into `text` of each match's
/// characters. Matches do not overlap.
pub fn matches(text: &[TextChar], query: &str) -> Vec<Vec<usize>> {
    let query: Vec<String> = query.to_lowercase().graphemes(true).map(str::to_owned).collect();
    let mut found = Vec::new();
    if query.is_empty() {
        return found;
    }
    let lower: Vec<String> = text.iter().map(|c| c.text.to_lowercase()).collect();
    let mut start = 0;
    while start < text.len() {
        let mut end = start + 1;
        while end < text.len() && text[end].run == text[start].run {
            end += 1;
        }
        let mut i = start;
        while i + query.len() <= end {
            if lower[i..i + query.len()] == query[..] {
                found.push((i..i + query.len()).collect());
                i += query.len();
            } else {
                i += 1;
            }
        }
        start = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Color;

    fn line(run: u32, s: &str) -> Vec<TextChar> {
        s.chars()
            .enumerate()
            .map(|(i, c)| TextChar { x: i as i32 * 2, y: 0, height: 4, text: c.to_string(), fg: Color::new(0, 0, 0), bg: None, flags: 0, run })
            .collect()
    }

    #[test]
    fn finds_case_insensitive_matches_per_run() {
        let mut text = line(1, "Foo food");
        text.extend(line(2, "fo"));
        text.extend(line(3, "o"));
        assert_eq!(matches(&text, "foo"), [vec![0, 1, 2], vec![4, 5, 6]]);
        assert!(matches(&text, "").is_empty());
        assert!(matches(&text, "xyz").is_empty());
    }

    #[test]
    fn matches_do_not_overlap() {
        assert_eq!(matches(&line(1, "aaaa"), "aa"), [vec![0, 1], vec![2, 3]]);
    }
}
