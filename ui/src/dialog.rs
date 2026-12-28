//! Page dialogs (alert, confirm, prompt, file upload): where the box goes and how its
//! message wraps. The page waits until the dialog is answered; app.rs keeps
//! the state, draws the box from this layout and sends the answer.

pub const ALERT: u32 = 0;
pub const CONFIRM: u32 = 1;
pub const PROMPT: u32 = 2;
/// File upload: a path typed in the field (see files.rs), one file or several.
pub const FILE: u32 = 3;
pub const FILES: u32 = 4;
/// A site asks for the camera or the microphone.
pub const PERMISSION: u32 = 5;
/// Not a dialog: the tab's dialog goes away without an answer.
pub const NONE: u32 = 6;

/// A site asks to see the screen: the whole one or the tetron-wm desktop, or
/// only one of them where the other can not be shared.
pub const SHARE: u32 = 7;
pub const SHARE_TETRON_WM: u32 = 8;
pub const SHARE_SCREEN: u32 = 9;
/// Not from the page: its process ended, OK loads it again.
pub const CRASHED: u32 = 10;
/// Its buttons and answers (tetron_screen_source): asked each time, so there is
/// no "always".
pub const SHARE_ANSWERS: [(&str, i32); 3] = [(" Not now ", 0), (" Whole screen ", 2), (" tetron-wm only ", 1)];

/// The buttons of a dialog that asks for a permission; none for the others.
pub fn answers(kind: u32) -> &'static [(&'static str, i32)] {
    match kind {
        PERMISSION => &PERMISSION_ANSWERS,
        SHARE => &SHARE_ANSWERS,
        SHARE_SCREEN => &SHARE_ANSWERS[..2],
        SHARE_TETRON_WM => &[(" Not now ", 0), (" Share tetron-wm ", 1)],
        _ => &[],
    }
}

/// The buttons of a permission prompt and the answers they send
/// (tetron_permission_answer). The first one has the focus when the prompt
/// comes up, so an Enter meant for the page never allows anything.
pub const PERMISSION_ANSWERS: [(&str, i32); 4] = [(" Not now ", 0), (" Allow once ", 1), (" Always ", 2), (" Block ", 3)];

/// Whether the dialog has a text field.
pub fn has_field(kind: u32) -> bool {
    matches!(kind, PROMPT | FILE | FILES)
}

pub fn is_file(kind: u32) -> bool {
    matches!(kind, FILE | FILES)
}

/// Widest the box gets, in cells.
const MAX_WIDTH: u32 = 72;
/// Narrowest: room for the title and both buttons.
const MIN_WIDTH: u32 = 32;
/// Narrowest for a permission prompt: room for its four buttons.
const PERMISSION_WIDTH: u32 = 46;

/// Where the parts of a dialog box are, in cells.
#[derive(Debug, PartialEq)]
pub struct Layout {
    pub col: u32,
    pub row: u32,
    pub width: u32,
    pub height: u32,
    /// The message, one entry per row.
    pub lines: Vec<String>,
    /// The prompt's text field row, None for alert and confirm.
    pub field_row: Option<u32>,
    /// File upload: the row under the field for completions and errors.
    pub hint_row: Option<u32>,
    pub buttons_row: u32,
}

/// `text` broken into lines of at most `width` characters, at spaces where
/// possible; at most `max_lines`, the last ending in … when cut short.
pub fn wrap(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut len = 0;
        for word in paragraph.split(' ') {
            let mut word: Vec<char> = word.chars().filter(|c| !c.is_control()).collect();
            // A word too long for a line is broken where the line ends.
            while len + usize::from(len > 0) + word.len() > width {
                if len == 0 {
                    line.extend(word.drain(..width));
                }
                lines.push(std::mem::take(&mut line));
                len = 0;
            }
            if len > 0 {
                line.push(' ');
                len += 1;
            }
            line.extend(word.iter());
            len += word.len();
        }
        lines.push(line);
    }
    while lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines.max(1));
        let last = lines.last_mut().unwrap();
        let mut chars: Vec<char> = last.chars().collect();
        chars.truncate(width - 1);
        *last = chars.into_iter().chain(['…']).collect();
    }
    lines
}

/// The box for a dialog of `kind` with `message`, centred across `cols`,
/// near the top of the page rows `top`..`top + rows`.
pub fn layout(kind: u32, message: &str, cols: u32, top: u32, rows: u32) -> Layout {
    // Paths are long: a file dialog is as wide as it gets.
    let wanted = if is_file(kind) { MAX_WIDTH } else { message.chars().count() as u32 + 4 };
    let narrowest = if !answers(kind).is_empty() { PERMISSION_WIDTH } else { MIN_WIDTH };
    let width = wanted.clamp(narrowest, MAX_WIDTH).min(cols);
    // Border, message, a blank row, the field, the hint, the buttons, border.
    let fixed = 4 + u32::from(has_field(kind)) + u32::from(is_file(kind));
    let max_lines = rows.saturating_sub(fixed).max(1) as usize;
    let lines = wrap(message, width.saturating_sub(4) as usize, max_lines);
    let height = fixed + lines.len() as u32;
    let col = (cols - width) / 2;
    let row = top + rows.saturating_sub(height) / 4;
    let field_row = has_field(kind).then(|| row + 1 + lines.len() as u32 + 1);
    let hint_row = field_row.filter(|_| is_file(kind)).map(|r| r + 1);
    let buttons_row = row + height - 2;
    Layout { col, row, width, height, lines, field_row, hint_row, buttons_row }
}

/// The site part of a URL, for the dialog's title.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    host.rsplit_once('@').map_or(host, |(_, h)| h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_at_spaces_and_breaks_long_words() {
        assert_eq!(wrap("one two three", 7, 9), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4, 9), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\nb", 10, 9), ["a", "b"]);
        assert_eq!(wrap("", 10, 9), [""]);
    }

    #[test]
    fn cuts_long_messages_with_an_ellipsis() {
        assert_eq!(wrap("aa bb cc dd", 2, 2), ["aa", "b…"]);
    }

    #[test]
    fn prompt_has_a_field_row_between_message_and_buttons() {
        let l = layout(PROMPT, "Name?", 80, 2, 20);
        assert_eq!(l.width, MIN_WIDTH);
        assert_eq!(l.col, (80 - MIN_WIDTH) / 2);
        assert_eq!(l.field_row, Some(l.row + 3));
        assert_eq!(l.buttons_row, l.row + l.height - 2);
        assert!(l.field_row.unwrap() < l.buttons_row);
        assert_eq!(layout(CONFIRM, "Sure?", 80, 2, 20).field_row, None);
    }

    #[test]
    fn file_dialog_has_a_hint_row_under_the_field() {
        let l = layout(FILE, "Choose a file", 100, 2, 20);
        assert_eq!(l.width, MAX_WIDTH);
        assert_eq!(l.hint_row, l.field_row.map(|r| r + 1));
        assert!(l.hint_row.unwrap() < l.buttons_row);
        assert_eq!(layout(PROMPT, "Name?", 80, 2, 20).hint_row, None);
    }

    #[test]
    fn a_permission_prompt_has_room_for_its_buttons() {
        let l = layout(PERMISSION, "Camera?", 80, 2, 20);
        // As drawn: each button and a space after it, two cells from the border.
        for kind in [PERMISSION, SHARE, SHARE_TETRON_WM, SHARE_SCREEN] {
            let buttons: usize = answers(kind).iter().map(|(label, _)| label.chars().count() + 1).sum();
            assert!(l.width as usize >= buttons + 3, "{} < {}", l.width, buttons + 3);
        }
    }

    #[test]
    fn fits_a_small_terminal() {
        let l = layout(ALERT, &"word ".repeat(200), 20, 2, 8);
        assert!(l.width <= 20 && l.row + l.height <= 10);
    }

    #[test]
    fn hosts() {
        assert_eq!(host("https://user@example.org:8080/a?b"), "example.org:8080");
        assert_eq!(host("file:///home/x"), "");
        assert_eq!(host("about:blank"), "about:blank");
    }
}
