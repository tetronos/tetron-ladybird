//! Terminal input parser: bytes from the terminal to input events.
//!
//! Handles UTF-8 text, control keys (Ctrl+letter), Alt as an Escape prefix,
//! CSI and SS3 key sequences with modifiers (arrows, Home, End, Page Up/Down,
//! Delete), SGR mouse reports (mode 1006: buttons, motion, wheel), bracketed
//! paste (mode 2004) and focus reports (mode 1004).
//!
//! The parser keeps partial sequences between calls, because a read from the
//! terminal can end in the middle of one.

/// Non-character keys, same values as `enum tetron_key` in tetron_ui.h.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    None,
    Up,
    Down,
    Left,
    Right,
    Backspace,
    Enter,
    Tab,
    Escape,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    /// F1..F12: `Key::F1 as u32 + n - 1` on the ABI.
    F(u8),
}

impl Key {
    /// The value of `enum tetron_key` in tetron_ui.h.
    pub fn abi(self) -> u32 {
        match self {
            Key::None => 0,
            Key::Up => 1,
            Key::Down => 2,
            Key::Left => 3,
            Key::Right => 4,
            Key::Backspace => 5,
            Key::Enter => 6,
            Key::Tab => 7,
            Key::Escape => 8,
            Key::Delete => 9,
            Key::Home => 10,
            Key::End => 11,
            Key::PageUp => 12,
            Key::PageDown => 13,
            Key::F(n) => 14 + n as u32 - 1,
        }
    }
}

/// Modifier bits, same values as `enum tetron_modifier` in tetron_ui.h.
pub const SHIFT: u32 = 1;
pub const ALT: u32 = 2;
pub const CTRL: u32 = 4;
pub const SUPER: u32 = 8;

/// Mouse buttons, same values as `enum tetron_button` in tetron_ui.h.
pub const LEFT: u32 = 1;
pub const RIGHT: u32 = 2;
pub const MIDDLE: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Down,
    Up,
    Move,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// `ch` is the typed character (0 for a non-character key).
    Key { ch: char, key: Key, mods: u32 },
    /// Zero based cell position. `button` is 0 for motion without a button.
    Mouse { kind: MouseKind, button: u32, col: u32, row: u32, mods: u32 },
    /// Wheel notches: positive `dy` is down, positive `dx` is right.
    Wheel { col: u32, row: u32, dx: i32, dy: i32, mods: u32 },
    Paste(String),
    Focus(bool),
}

#[derive(Default)]
pub struct Parser {
    pending: Vec<u8>,
    paste: Option<Vec<u8>>,
}

impl Parser {
    pub fn new() -> Parser {
        Parser::default()
    }

    /// Parse `bytes` (with anything left from the last call) into events.
    /// A lone Escape at the end of a read is taken as the Escape key, since
    /// terminals send a whole sequence in one write.
    pub fn parse(&mut self, bytes: &[u8]) -> Vec<Input> {
        let mut buf = std::mem::take(&mut self.pending);
        buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut i = 0;

        while i < buf.len() {
            // Inside a bracketed paste everything is text until ESC [ 201 ~.
            if let Some(paste) = self.paste.as_mut() {
                const END: &[u8] = b"\x1b[201~";
                if buf[i..].starts_with(END) {
                    let text = String::from_utf8_lossy(&std::mem::take(paste)).into_owned();
                    self.paste = None;
                    out.push(Input::Paste(text));
                    i += END.len();
                } else if END.starts_with(&buf[i..]) {
                    break; // maybe the start of the end marker: wait for more
                } else {
                    paste.push(buf[i]);
                    i += 1;
                }
                continue;
            }

            match parse_one(&buf[i..], i + 1 == buf.len()) {
                Step::Need => break,
                Step::Skip(n) => i += n,
                Step::Event(n, event) => {
                    i += n;
                    out.push(event);
                }
                Step::PasteStart(n) => {
                    i += n;
                    self.paste = Some(Vec::new());
                }
            }
        }

        self.pending = buf[i..].to_vec();
        out
    }
}

enum Step {
    /// The bytes are the start of a sequence: wait for more.
    Need,
    /// Consumed n bytes, nothing to report.
    Skip(usize),
    Event(usize, Input),
    PasteStart(usize),
}

fn key(key: Key, mods: u32) -> Input {
    Input::Key { ch: '\0', key, mods }
}

/// Parse one event at the start of `b`. `last` is true when `b` is a single
/// byte at the end of the read (for the lone Escape rule).
fn parse_one(b: &[u8], last: bool) -> Step {
    match b[0] {
        0x1b => {
            if b.len() == 1 {
                return if last { Step::Event(1, key(Key::Escape, 0)) } else { Step::Need };
            }
            match b[1] {
                b'[' => parse_csi(b),
                b'O' => match b.get(2) {
                    None => Step::Need,
                    Some(&c) => match ss3_key(c) {
                        Some(k) => Step::Event(3, key(k, 0)),
                        None => Step::Skip(3),
                    },
                },
                // Escape followed by another key is Alt+key.
                _ => match parse_one(&b[1..], false) {
                    Step::Event(n, Input::Key { ch, key, mods }) => Step::Event(n + 1, Input::Key { ch, key, mods: mods | ALT }),
                    Step::Need => Step::Need,
                    _ => Step::Event(1, key(Key::Escape, 0)),
                },
            }
        }
        b'\r' | b'\n' => Step::Event(1, key(Key::Enter, 0)),
        b'\t' => Step::Event(1, key(Key::Tab, 0)),
        0x7f | 0x08 => Step::Event(1, key(Key::Backspace, 0)),
        // Ctrl+Space and Ctrl+A..Z arrive as 0x00 and 0x01..0x1a.
        0x00 => Step::Event(1, Input::Key { ch: ' ', key: Key::None, mods: CTRL }),
        c @ 0x01..=0x1a => Step::Event(1, Input::Key { ch: (b'a' + c - 1) as char, key: Key::None, mods: CTRL }),
        0x1c..=0x1f => Step::Skip(1),
        c => {
            // UTF-8: the length comes from the first byte.
            let len = match c {
                0x00..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => return Step::Skip(1),
            };
            if b.len() < len {
                return Step::Need;
            }
            match std::str::from_utf8(&b[..len]).ok().and_then(|s| s.chars().next()) {
                Some(ch) => Step::Event(len, Input::Key { ch, key: Key::None, mods: 0 }),
                None => Step::Skip(1),
            }
        }
    }
}

fn ss3_key(c: u8) -> Option<Key> {
    Some(match c {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        b'P' => Key::F(1),
        b'Q' => Key::F(2),
        b'R' => Key::F(3),
        b'S' => Key::F(4),
        _ => return None,
    })
}

/// xterm modifier parameter (1 + bits: 1 Shift, 2 Alt, 4 Ctrl, 8 Super) to ours.
fn xterm_mods(param: u32) -> u32 {
    let bits = param.saturating_sub(1);
    let mut mods = 0;
    if bits & 1 != 0 {
        mods |= SHIFT;
    }
    if bits & 2 != 0 {
        mods |= ALT;
    }
    if bits & 4 != 0 {
        mods |= CTRL;
    }
    if bits & 8 != 0 {
        mods |= SUPER;
    }
    mods
}

/// A key given by its code point, with modifiers.
fn coded_key(code: u32, mods: u32) -> Option<Input> {
    Some(match code {
        9 => key(Key::Tab, mods),
        13 => key(Key::Enter, mods),
        27 => key(Key::Escape, mods),
        8 | 127 => key(Key::Backspace, mods),
        _ => Input::Key { ch: char::from_u32(code).filter(|c| !c.is_control())?, key: Key::None, mods },
    })
}

/// CSI: ESC [ then parameter bytes 0x30..0x3f, intermediates, a final byte 0x40..0x7e.
fn parse_csi(b: &[u8]) -> Step {
    let Some(end) = b[2..].iter().position(|&c| (0x40..=0x7e).contains(&c)) else {
        // No final byte yet; give up on runaway garbage.
        return if b.len() > 64 { Step::Skip(b.len()) } else { Step::Need };
    };
    let end = end + 2;
    let len = end + 1;
    let fin = b[end];
    let params_raw = &b[2..end];

    // SGR mouse: ESC [ < button ; col ; row (M press/motion, m release)
    if params_raw.first() == Some(&b'<') {
        return match parse_sgr_mouse(&params_raw[1..], fin) {
            Some(event) => Step::Event(len, event),
            None => Step::Skip(len),
        };
    }

    let params: Vec<u32> = std::str::from_utf8(params_raw)
        .unwrap_or("")
        .split(';')
        // (A parameter may have parts after a colon; the first is the value.)
        .map(|p| p.split(':').next().unwrap_or("").parse().unwrap_or(0))
        .collect();
    let mods = xterm_mods(params.get(1).copied().unwrap_or(1));

    let k = match fin {
        b'A' | b'B' | b'C' | b'D' | b'H' | b'F' | b'P' | b'Q' | b'R' | b'S' => ss3_key(fin),
        b'Z' => return Step::Event(len, key(Key::Tab, SHIFT)),
        b'I' => return Step::Event(len, Input::Focus(true)),
        b'O' => return Step::Event(len, Input::Focus(false)),
        // ESC [ code ; modifiers u: keys that have no older sequence, such as
        // Ctrl+Tab (kitty, Ghostty and others).
        b'u' => return coded_key(params.first().copied().unwrap_or(0), mods).map_or(Step::Skip(len), |event| Step::Event(len, event)),
        b'~' => match params.first().copied().unwrap_or(0) {
            1 | 7 => Some(Key::Home),
            4 | 8 => Some(Key::End),
            3 => Some(Key::Delete),
            5 => Some(Key::PageUp),
            6 => Some(Key::PageDown),
            // F5..F12 (xterm numbering skips 16 and 22).
            15 => Some(Key::F(5)),
            17 => Some(Key::F(6)),
            18 => Some(Key::F(7)),
            19 => Some(Key::F(8)),
            20 => Some(Key::F(9)),
            21 => Some(Key::F(10)),
            23 => Some(Key::F(11)),
            24 => Some(Key::F(12)),
            11 => Some(Key::F(1)),
            12 => Some(Key::F(2)),
            13 => Some(Key::F(3)),
            14 => Some(Key::F(4)),
            200 => return Step::PasteStart(len),
            // xterm's modifyOtherKeys: ESC [ 27 ; modifiers ; code ~
            27 => return coded_key(params.get(2).copied().unwrap_or(0), mods).map_or(Step::Skip(len), |event| Step::Event(len, event)),
            _ => None,
        },
        _ => None,
    };

    match k {
        Some(k) => Step::Event(len, key(k, mods)),
        None => Step::Skip(len),
    }
}

fn parse_sgr_mouse(params: &[u8], fin: u8) -> Option<Input> {
    let text = std::str::from_utf8(params).ok()?;
    let mut it = text.split(';').map(|p| p.parse::<u32>().ok());
    let (code, col, row) = (it.next()??, it.next()??, it.next()??);
    let (col, row) = (col.saturating_sub(1), row.saturating_sub(1));

    // Modifier bits in the button code: 4 Shift, 8 Alt (Meta), 16 Ctrl.
    let mut mods = 0;
    if code & 4 != 0 {
        mods |= SHIFT;
    }
    if code & 8 != 0 {
        mods |= ALT;
    }
    if code & 16 != 0 {
        mods |= CTRL;
    }

    let button = match code & 3 {
        0 => LEFT,
        1 => MIDDLE,
        2 => RIGHT,
        _ => 0,
    };

    // 64..67: wheel up, down, left, right.
    if code & 64 != 0 {
        let (dx, dy) = match code & 3 {
            0 => (0, -1),
            1 => (0, 1),
            2 => (-1, 0),
            _ => (1, 0),
        };
        // Shift+wheel scrolls sideways, as in desktop browsers.
        let (dx, dy) = if mods & SHIFT != 0 && dx == 0 { (dy, 0) } else { (dx, dy) };
        return Some(Input::Wheel { col, row, dx, dy, mods });
    }

    let kind = if code & 32 != 0 {
        MouseKind::Move
    } else if fin == b'm' {
        MouseKind::Up
    } else {
        MouseKind::Down
    };
    let button = if kind == MouseKind::Move && code & 3 == 3 { 0 } else { button };

    Some(Input::Mouse { kind, button, col, row, mods })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(bytes: &[u8]) -> Vec<Input> {
        Parser::new().parse(bytes)
    }

    fn ch(c: char, mods: u32) -> Input {
        Input::Key { ch: c, key: Key::None, mods }
    }

    #[test]
    fn text_and_utf8() {
        assert_eq!(p(b"a"), [ch('a', 0)]);
        assert_eq!(p("é€".as_bytes()), [ch('é', 0), ch('€', 0)]);
    }

    #[test]
    fn utf8_split_across_reads() {
        let mut parser = Parser::new();
        let bytes = "€".as_bytes();
        assert_eq!(parser.parse(&bytes[..1]), []);
        assert_eq!(parser.parse(&bytes[1..]), [ch('€', 0)]);
    }

    #[test]
    fn control_and_alt() {
        assert_eq!(p(b"\x03"), [ch('c', CTRL)], "Ctrl+C is a key, not an exit");
        assert_eq!(p(b"\x1bw"), [ch('w', ALT)]);
        assert_eq!(p(b"\x1b"), [key(Key::Escape, 0)]);
        assert_eq!(p(b"\r\t\x7f"), [key(Key::Enter, 0), key(Key::Tab, 0), key(Key::Backspace, 0)]);
    }

    #[test]
    fn special_keys() {
        assert_eq!(p(b"\x1b[A\x1bOB"), [key(Key::Up, 0), key(Key::Down, 0)]);
        assert_eq!(p(b"\x1b[1;5D"), [key(Key::Left, CTRL)]);
        assert_eq!(p(b"\x1b[3~\x1b[5~\x1b[6~\x1b[H\x1b[4~"), [
            key(Key::Delete, 0),
            key(Key::PageUp, 0),
            key(Key::PageDown, 0),
            key(Key::Home, 0),
            key(Key::End, 0)
        ]);
        assert_eq!(p(b"\x1b[Z"), [key(Key::Tab, SHIFT)]);
        assert_eq!(p(b"\x1bOP\x1b[17~\x1b[24~"), [key(Key::F(1), 0), key(Key::F(6), 0), key(Key::F(12), 0)]);
    }

    #[test]
    fn keys_given_by_their_code() {
        assert_eq!(p(b"\x1b[9;5u\x1b[9;6u"), [key(Key::Tab, CTRL), key(Key::Tab, CTRL | SHIFT)]);
        assert_eq!(p(b"\x1b[27;5;9~"), [key(Key::Tab, CTRL)]);
        assert_eq!(p(b"\x1b[106;3u\x1b[106:74;3:1u"), [ch('j', ALT), ch('j', ALT)]);
        assert_eq!(p(b"\x1b[0u"), []);
    }

    #[test]
    fn mouse() {
        assert_eq!(p(b"\x1b[<0;10;5M"), [Input::Mouse { kind: MouseKind::Down, button: LEFT, col: 9, row: 4, mods: 0 }]);
        assert_eq!(p(b"\x1b[<2;1;1m"), [Input::Mouse { kind: MouseKind::Up, button: RIGHT, col: 0, row: 0, mods: 0 }]);
        assert_eq!(p(b"\x1b[<35;3;4M"), [Input::Mouse { kind: MouseKind::Move, button: 0, col: 2, row: 3, mods: 0 }]);
        assert_eq!(p(b"\x1b[<65;3;4M"), [Input::Wheel { col: 2, row: 3, dx: 0, dy: 1, mods: 0 }]);
        assert_eq!(p(b"\x1b[<68;3;4M"), [Input::Wheel { col: 2, row: 3, dx: -1, dy: 0, mods: SHIFT }]);
    }

    #[test]
    fn mouse_split_across_reads() {
        let mut parser = Parser::new();
        assert_eq!(parser.parse(b"\x1b[<0;1"), []);
        assert_eq!(parser.parse(b"0;5M"), [Input::Mouse { kind: MouseKind::Down, button: LEFT, col: 9, row: 4, mods: 0 }]);
    }

    #[test]
    fn paste_and_focus() {
        assert_eq!(p(b"\x1b[200~hi\x1b[Athere\x1b[201~x"), [Input::Paste("hi\x1b[Athere".into()), ch('x', 0)]);
        assert_eq!(p(b"\x1b[I\x1b[O"), [Input::Focus(true), Input::Focus(false)]);
    }
}
