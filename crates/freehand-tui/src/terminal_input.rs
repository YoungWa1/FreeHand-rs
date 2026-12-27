//! The pure input layer: terminal bytes in, interface events out.
//!
//! Layering: platform read (`freehand-cli/src/tui/platform.rs`: raw mode, stdin bytes) → byte stream → [`Parser`]
//! (this module: no IO, no platform calls, injectable clock) → [`Incoming`] events → the CLI driver's `dispatch` →
//! [`crate::app::App`]. The parser is hand-written on purpose: the keyboard stream also carries the terminal's
//! appearance reports (`OSC 11` background replies, `CSI ?997;Nn` after mode 2031), which upstream keeps out of key
//! bindings in `terminal_theme.ColorParser` and which `crossterm::event::Event` has no shape for; it also owns the Esc
//! timeout, the kitty/legacy modified-Enter spellings and the SGR mouse button bits the interface reads. Keeping it
//! here, with `feed`/`drain` over plain bytes and an `Instant` passed in, lets the whole parser be tested without a
//! terminal.

use std::time::{Duration, Instant};

use crate::input::Key;
use crate::theme::background_theme;

/// How long a lone Esc waits for a sequence to follow (`ttimeoutlen=0.1`, `tui.InputBuffer.delete`).
pub const ESC_DELAY: Duration = Duration::from_millis(120);

/// One key from the terminal, or a whole bracketed paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// A single key press, in the spelling [`crate::input::Key`] uses (`"up"`, `"ctrl+o"`, `"中"`, ...).
    Key(Key),
    /// Text between `CSI 200 ~` and `CSI 201 ~`, with line endings normalised to `\n`.
    Paste(String),
    /// An SGR mouse report (`CSI < b ; x ; y M|m`): a press, a drag with the button held, a release, or a wheel.
    Mouse {
        /// `M` (true) for a press or drag, `m` (false) for a release.
        press: bool,
        /// Button bit 32: the pointer moved with a button held.
        drag: bool,
        /// The raw SGR button byte (low bits: button, 64/65: wheel up/down, 32: drag).
        button: u8,
        /// Zero-based row (the report's `y` minus one).
        row: usize,
        /// Zero-based column (the report's `x` minus one).
        col: usize,
    },
    /// The terminal's own appearance: an OSC 11 background reply, or the `CSI ?997` change notification.
    Theme(&'static str),
}

/// A key parser over the terminal's byte stream.
///
/// The terminal reports key presses either as control bytes (Ctrl-O is 0x0f), as UTF-8, or as CSI/SS3 sequences. This
/// parser turns those into [`Incoming`]; it owns no policy and touches no IO.
///
/// Feed it whatever the reader returned with [`feed`](Parser::feed), then collect the complete events with
/// [`drain`](Parser::drain) and the current time. `drain` is safe to call after every read (and on every tick): an
/// incomplete sequence or a paste that has not ended yet simply stays buffered, and a lone Esc becomes a key once
/// `ESC_DELAY` has passed since it arrived.
#[derive(Default)]
pub struct Parser {
    buffer: Vec<u8>,
    /// Set between `CSI 200 ~` and `CSI 201 ~`; the bytes between them are one paste.
    paste: Option<String>,
    /// When a lone Esc arrived, for the `ttimeoutlen` wait.
    esc_since: Option<Instant>,
}

enum Step {
    Done(usize, Option<Incoming>),
    Need,
}

enum Decoded {
    Char(char, usize),
    Incomplete,
    Invalid,
}

impl Parser {
    /// Append the bytes of one read to the pending input.
    pub fn feed(&mut self, chunk: &[u8]) {
        self.buffer.extend_from_slice(chunk);
    }

    /// Take every event that is complete at `now`, leaving any unfinished sequence buffered.
    pub fn drain(&mut self, now: Instant) -> Vec<Incoming> {
        let mut out = Vec::new();
        loop {
            if self.buffer.is_empty() {
                self.esc_since = None;
                break;
            }
            if self.paste.is_some() {
                match find(&self.buffer, b"\x1b[201~") {
                    Some(at) => {
                        let text: Vec<u8> = self.buffer.drain(..at).collect();
                        self.buffer.drain(..6);
                        let text = String::from_utf8_lossy(&text).replace("\r\n", "\n").replace('\r', "\n");
                        self.paste = None;
                        out.push(Incoming::Paste(text));
                        continue;
                    }
                    None => {
                        // Bound an unterminated paste (X E12): terminal noise or a lost terminator must not grow the
                        // buffer without limit or swallow every later key.
                        const MAX_PASTE: usize = 10 * 1024 * 1024;
                        if self.buffer.len() > MAX_PASTE {
                            let text: Vec<u8> = self.buffer.drain(..MAX_PASTE).collect();
                            self.paste = None;
                            out.push(Incoming::Paste(String::from_utf8_lossy(&text).into_owned()));
                            continue;
                        }
                        break;
                    }
                }
            }
            match self.parse_one() {
                Step::Done(consumed, item) => {
                    self.buffer.drain(..consumed);
                    if let Some(item) = item {
                        out.push(item);
                    }
                    self.esc_since = None;
                }
                Step::Need => {
                    // A single Esc that is not followed by anything is a real Esc after the wait.
                    if self.buffer[0] == 0x1b && self.buffer.len() == 1 {
                        let since = *self.esc_since.get_or_insert(now);
                        if now.duration_since(since) < ESC_DELAY {
                            break;
                        }
                        self.buffer.drain(..1);
                        self.esc_since = None;
                        out.push(Incoming::Key(Key::new("esc")));
                        continue;
                    }
                    break;
                }
            }
        }
        out
    }

    fn parse_one(&mut self) -> Step {
        // OSC replies (`ESC ] ... BEL` or `ESC ] ... ESC \`): only the theme's background is read here.
        if self.buffer.len() >= 3 && self.buffer[0] == 0x1b && self.buffer[1] == b']' {
            let mut end = None;
            let mut terminator = 1;
            let mut index = 2;
            while index < self.buffer.len() {
                if self.buffer[index] == 0x07 {
                    end = Some(index);
                    terminator = 1;
                    break;
                }
                if self.buffer[index] == 0x1b && self.buffer.get(index + 1) == Some(&b'\\') {
                    end = Some(index);
                    terminator = 2;
                    break;
                }
                index += 1;
            }
            if let Some(end) = end {
                let payload = String::from_utf8_lossy(&self.buffer[2..end]).to_string();
                let consumed = end + terminator;
                if let Some(reply) = payload.strip_prefix("11;") {
                    if let Some(theme) = background_theme(reply) {
                        return Step::Done(consumed, Some(Incoming::Theme(theme)));
                    }
                }
                return Step::Done(consumed, None);
            }
            return Step::Need;
        }
        match self.buffer[0] {
            0x1b => {
                if self.buffer.len() < 2 {
                    return Step::Need;
                }
                match self.buffer[1] {
                    b'[' => self.parse_csi(),
                    b'O' => {
                        if self.buffer.len() < 3 {
                            return Step::Need;
                        }
                        let name = match self.buffer[2] {
                            b'A' => "up",
                            b'B' => "down",
                            b'C' => "right",
                            b'D' => "left",
                            b'H' => "home",
                            b'F' => "end",
                            _ => return Step::Done(3, None),
                        };
                        Step::Done(3, Some(Incoming::Key(Key::new(name))))
                    }
                    // `ESC CR` is xterm's Alt-Enter (which inserts a line, `tui.InputArea._bindings._`).
                    b'\r' => Step::Done(2, Some(Incoming::Key(modified("enter", 3)))),
                    _ => match decode(&self.buffer[1..]) {
                        Decoded::Incomplete => Step::Need,
                        Decoded::Invalid => Step::Done(2, None),
                        Decoded::Char(ch, used) => {
                            let mut key = Key::new(ch.to_string());
                            key.alt = true;
                            Step::Done(1 + used, Some(Incoming::Key(key)))
                        }
                    },
                }
            }
            b'\r' => Step::Done(1, Some(Incoming::Key(Key::new("enter")))),
            // A raw line feed means Ctrl-J, which inserts a line (`tui.OSC`).
            b'\n' => Step::Done(1, Some(Incoming::Key(Key::with_ctrl("j")))),
            0x09 => Step::Done(1, Some(Incoming::Key(Key::new("tab")))),
            0x7f | 0x08 => Step::Done(1, Some(Incoming::Key(Key::new("backspace")))),
            byte @ 0x00..=0x1f => {
                let letter = (byte + b'a' - 1) as char;
                Step::Done(1, Some(Incoming::Key(Key::with_ctrl(letter.to_string()))))
            }
            _ => match decode(&self.buffer) {
                Decoded::Incomplete => Step::Need,
                Decoded::Invalid => Step::Done(1, None),
                Decoded::Char(ch, used) => Step::Done(used, Some(Incoming::Key(Key::new(ch.to_string())))),
            },
        }
    }

    fn parse_csi(&mut self) -> Step {
        let mut end = None;
        for (index, &byte) in self.buffer.iter().enumerate().skip(2) {
            if (0x40..=0x7e).contains(&byte) {
                end = Some(index);
                break;
            }
            if index > 64 {
                // Consume only the malformed sequence, not every byte that arrived after it (X E12).
                return Step::Done(index + 1, None);
            }
        }
        let Some(end) = end else { return Step::Need };
        let params_text = std::str::from_utf8(&self.buffer[2..end]).unwrap_or("");
        let consumed = end + 1;
        // The terminal's appearance changed (`CSI ?997;1n` dark, `;2n` light) after `?2031h`/`?996n`.
        if let Some(value) = params_text.strip_prefix("?997;") {
            let theme = match value {
                "1" => Some("dark"),
                "2" => Some("light"),
                _ => None,
            };
            if let Some(theme) = theme {
                return Step::Done(consumed, Some(Incoming::Theme(theme)));
            }
        }
        // SGR mouse: `CSI < b ; x ; y M` (press or drag) and `... m` (release), 1-based cells (`\x1b[?1006h`).
        if let Some(rest) = params_text.strip_prefix('<') {
            if matches!(self.buffer[end], b'M' | b'm') {
                let mut parts = rest.split(';');
                let button = parts.next().and_then(|value| value.parse::<u32>().ok());
                let x = parts.next().and_then(|value| value.parse::<usize>().ok());
                let y = parts.next().and_then(|value| value.parse::<usize>().ok());
                if let (Some(button), Some(x), Some(y)) = (button, x, y) {
                    let drag = button & 32 != 0;
                    let press = self.buffer[end] == b'M';
                    return Step::Done(
                        consumed,
                        Some(Incoming::Mouse {
                            press,
                            drag,
                            button: button as u8,
                            row: y.saturating_sub(1),
                            col: x.saturating_sub(1),
                        }),
                    );
                }
            }
        }
        match self.buffer[end] {
            b'A' | b'B' | b'C' | b'D' => {
                let name = match self.buffer[end] {
                    b'A' => "up",
                    b'B' => "down",
                    b'C' => "right",
                    _ => "left",
                };
                let modifier = param(params_text, 1).unwrap_or(1);
                Step::Done(consumed, Some(Incoming::Key(modified(name, modifier))))
            }
            b'H' => Step::Done(consumed, Some(Incoming::Key(Key::new("home")))),
            b'F' => Step::Done(consumed, Some(Incoming::Key(Key::new("end")))),
            b'Z' => {
                let mut key = Key::new("tab");
                key.shift = true;
                Step::Done(consumed, Some(Incoming::Key(key)))
            }
            b'~' => match param(params_text, 0).unwrap_or(0) {
                1 | 7 => Step::Done(consumed, Some(Incoming::Key(Key::new("home")))),
                2 => Step::Done(consumed, Some(Incoming::Key(Key::new("insert")))),
                3 => Step::Done(consumed, Some(Incoming::Key(Key::new("delete")))),
                4 | 8 => Step::Done(consumed, Some(Incoming::Key(Key::new("end")))),
                5 => Step::Done(consumed, Some(Incoming::Key(Key::new("pageup")))),
                6 => Step::Done(consumed, Some(Incoming::Key(Key::new("pagedown")))),
                // F2 opens and closes a pending question's answer box, F3 skips the request (`tui.InputArea._bindings`).
                12 => Step::Done(consumed, Some(Incoming::Key(Key::new("f2")))),
                13 => Step::Done(consumed, Some(Incoming::Key(Key::new("f3")))),
                200 => {
                    self.paste = Some(String::new());
                    Step::Done(consumed, None)
                }
                201 => Step::Done(consumed, None),
                27 => {
                    // `CSI 27;N;13~`: Shift/Alt/Ctrl-Enter, which must insert a line (`tui.OSC`).
                    let modifier = param(params_text, 1).unwrap_or(1);
                    if param(params_text, 2) == Some(13) {
                        Step::Done(consumed, Some(Incoming::Key(modified("enter", modifier))))
                    } else {
                        Step::Done(consumed, None)
                    }
                }
                _ => Step::Done(consumed, None),
            },
            // `CSI 13;N u`: the kitty keyboard protocol's Enter with modifiers.
            b'u' => {
                let code = param(params_text, 0).unwrap_or(0);
                let modifier = param(params_text, 1).unwrap_or(1);
                if code == 13 {
                    Step::Done(consumed, Some(Incoming::Key(modified("enter", modifier))))
                } else {
                    Step::Done(consumed, None)
                }
            }
            _ => Step::Done(consumed, None),
        }
    }
}

/// The `index`-th `;`-separated parameter as a number.
fn param(text: &str, index: usize) -> Option<usize> {
    text.split(';').filter(|part| !part.is_empty()).nth(index)?.parse().ok()
}

/// A key with the xterm modifier number applied: 2 shift, 3 alt, 5 ctrl, 6 shift+ctrl, ... (`m - 1` is a bitfield).
fn modified(name: &str, modifier: usize) -> Key {
    let mut key = Key::new(name);
    if modifier >= 2 {
        let bits = modifier - 1;
        key.shift = bits & 1 != 0;
        key.alt = bits & 2 != 0;
        key.ctrl = bits & 4 != 0;
    }
    key
}

/// The first UTF-8 character in `bytes`, or why it is not there yet.
fn decode(bytes: &[u8]) -> Decoded {
    let first = bytes[0];
    let length = if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else if first >> 3 == 0b11110 {
        4
    } else {
        return Decoded::Invalid;
    };
    if bytes.len() < length {
        return Decoded::Incomplete;
    }
    match std::str::from_utf8(&bytes[..length]) {
        Ok(text) => match text.chars().next() {
            Some(ch) => Decoded::Char(ch, length),
            None => Decoded::Invalid,
        },
        Err(_) => Decoded::Invalid,
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed `bytes` and collect what a terminal would have delivered after the Esc wait.
    fn events(bytes: &[u8]) -> Vec<Incoming> {
        let mut parser = Parser::default();
        parser.feed(bytes);
        parser.drain(Instant::now() + ESC_DELAY)
    }

    #[test]
    fn terminal_reports_that_are_not_keys_produce_no_events() {
        // `CSI 6n` cursor-position reply: a report, not a key press.
        assert_eq!(events(b"\x1b[12;40R"), Vec::<Incoming>::new());
        // An OSC reply this interface does not read (only OSC 11 is the background).
        assert_eq!(events(b"\x1b]10;rgb:ffff/ffff/ffff\x07"), Vec::<Incoming>::new());
        // An unknown private CSI and a `CSI ?997` with a value that names no theme.
        assert_eq!(events(b"\x1b[?999;1n"), Vec::<Incoming>::new());
        assert_eq!(events(b"\x1b[?997;9n"), Vec::<Incoming>::new());
        // None of those report bytes may leak into the input buffer as characters.
        assert_eq!(
            events(b"a\x1b[6nb"),
            vec![Incoming::Key(Key::parse("a")), Incoming::Key(Key::parse("b"))]
        );
    }

    #[test]
    fn plain_characters_enter_and_ctrl_c_are_one_event_each() {
        assert_eq!(
            events(b"ab\r\x03"),
            vec![
                Incoming::Key(Key::parse("a")),
                Incoming::Key(Key::parse("b")),
                Incoming::Key(Key::parse("enter")),
                Incoming::Key(Key::with_ctrl("c")),
            ]
        );
        // Tab, backspace and a raw line feed (Ctrl-J) are single control bytes.
        assert_eq!(
            events(b"\t\x7f\n"),
            vec![
                Incoming::Key(Key::parse("tab")),
                Incoming::Key(Key::parse("backspace")),
                Incoming::Key(Key::with_ctrl("j")),
            ]
        );
    }

    #[test]
    fn sgr_mouse_reports_are_decoded_from_the_byte_stream() {
        // Press, drag (button bit 32), release (`m`) and the wheel (buttons 64/65), 1-based cells made 0-based.
        assert_eq!(
            events(b"\x1b[<0;12;5M"),
            vec![Incoming::Mouse {
                press: true,
                drag: false,
                button: 0,
                row: 4,
                col: 11
            }]
        );
        assert_eq!(
            events(b"\x1b[<32;12;5M"),
            vec![Incoming::Mouse {
                press: true,
                drag: true,
                button: 32,
                row: 4,
                col: 11
            }]
        );
        assert_eq!(
            events(b"\x1b[<0;12;5m"),
            vec![Incoming::Mouse {
                press: false,
                drag: false,
                button: 0,
                row: 4,
                col: 11
            }]
        );
        assert_eq!(
            events(b"\x1b[<64;3;2M"),
            vec![Incoming::Mouse {
                press: true,
                drag: false,
                button: 64,
                row: 1,
                col: 2
            }]
        );
    }

    #[test]
    fn a_sequence_split_across_reads_waits_and_esc_needs_the_injected_clock() {
        // `ESC [ A` arriving in three reads is one Up, not an Esc plus characters.
        let mut parser = Parser::default();
        parser.feed(b"\x1b");
        assert!(parser.drain(Instant::now()).is_empty());
        parser.feed(b"[");
        assert!(parser.drain(Instant::now()).is_empty());
        parser.feed(b"A");
        assert_eq!(parser.drain(Instant::now()), vec![Incoming::Key(Key::parse("up"))]);

        // A lone Esc is held until the caller's clock has moved past the timeout; the parser reads no clock itself.
        let mut parser = Parser::default();
        parser.feed(b"\x1b");
        let now = Instant::now();
        assert!(parser.drain(now).is_empty());
        assert!(parser.drain(now + ESC_DELAY - Duration::from_millis(1)).is_empty());
        assert_eq!(parser.drain(now + ESC_DELAY), vec![Incoming::Key(Key::parse("esc"))]);
    }
}
