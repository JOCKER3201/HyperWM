// HyperWM (lineedit). Written from
// ECMA-48 (control sequences), the xterm/VT100 key encodings (CSI and SS3
// cursor keys, `CSI n ~` editing keys, modifier parameters) and RFC 3629
// (UTF-8).

//! Decoding key presses from terminal input bytes.
//!
//! [`KeyDecoder`] is a byte-driven state machine: feed it the bytes read
//! from the terminal one at a time and it appends the keys they complete.
//! A lone ESC is ambiguous (it is both a key and the start of a sequence);
//! the caller reads with a timeout while [`KeyDecoder::is_escape_pending`]
//! is true and calls [`KeyDecoder::flush`] when the timeout expires.

/// One decoded key press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A printable character (any Unicode scalar value).
    Char(char),
    /// Control plus a letter (`'a'..='z'`) or one of `'@'`, `'\\'`, `']'`,
    /// `'^'`, `'_'`. Tab, Backspace, Enter and Escape have their own
    /// variants and never appear here.
    Ctrl(char),
    /// Meta/Alt plus a character (ESC followed by the character).
    Alt(char),
    /// Meta/Alt plus Backspace.
    AltBackspace,
    /// Enter (CR or LF).
    Enter,
    /// Tab (HT).
    Tab,
    /// Shift-Tab (`CSI Z`).
    BackTab,
    /// Backspace (BS or DEL).
    Backspace,
    /// Delete (`CSI 3 ~`).
    Delete,
    /// Ctrl or Alt plus Delete.
    CtrlDelete,
    /// Insert (`CSI 2 ~`).
    Insert,
    /// Cursor left.
    Left,
    /// Cursor right.
    Right,
    /// Cursor up.
    Up,
    /// Cursor down.
    Down,
    /// Ctrl or Alt plus cursor left.
    CtrlLeft,
    /// Ctrl or Alt plus cursor right.
    CtrlRight,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up.
    PageUp,
    /// Page down.
    PageDown,
    /// A lone ESC.
    Escape,
    /// A complete but unrecognised sequence, or invalid input.
    Unknown,
}

#[derive(Clone, Debug)]
enum State {
    Ground,
    Esc,
    /// Inside `ESC [`: the parameter and intermediate bytes so far.
    Csi(Vec<u8>),
    /// After `ESC [ [` (Linux console function keys): one more byte follows.
    Swallow,
    Ss3,
    /// Inside a multi-byte UTF-8 sequence.
    Utf8 {
        bytes: [u8; 4],
        len: usize,
        need: usize,
        alt: bool,
    },
}

/// Incremental decoder from terminal input bytes to [`Key`]s.
#[derive(Clone, Debug)]
pub struct KeyDecoder {
    state: State,
}

impl Default for KeyDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyDecoder {
    /// A decoder in the ground state.
    pub fn new() -> Self {
        Self {
            state: State::Ground,
        }
    }

    /// True while the decoder has seen a lone ESC and cannot yet tell
    /// whether it is a key or the start of a sequence.
    pub fn is_escape_pending(&self) -> bool {
        matches!(self.state, State::Esc)
    }

    /// True while the decoder is inside any incomplete sequence.
    pub fn is_pending(&self) -> bool {
        !matches!(self.state, State::Ground)
    }

    /// Ends an incomplete sequence (the read timed out or the input ended):
    /// a lone ESC becomes [`Key::Escape`], anything else [`Key::Unknown`].
    pub fn flush(&mut self, out: &mut Vec<Key>) {
        match std::mem::replace(&mut self.state, State::Ground) {
            State::Ground => {}
            State::Esc => out.push(Key::Escape),
            _ => out.push(Key::Unknown),
        }
    }

    /// Feeds one input byte; completed keys are appended to `out`.
    pub fn feed(&mut self, byte: u8, out: &mut Vec<Key>) {
        match std::mem::replace(&mut self.state, State::Ground) {
            State::Ground => self.ground(byte, out),
            State::Esc => self.after_esc(byte, out),
            State::Csi(mut params) => match byte {
                0x20..=0x3F => {
                    if params.len() < 32 {
                        params.push(byte);
                    }
                    self.state = State::Csi(params);
                }
                b'[' if params.is_empty() => self.state = State::Swallow,
                0x40..=0x7E => out.push(csi_key(&params, byte)),
                _ => {
                    // Aborted by a control byte or a byte outside ECMA-48.
                    out.push(Key::Unknown);
                    self.ground(byte, out);
                }
            },
            State::Swallow => out.push(Key::Unknown),
            State::Ss3 => match byte {
                b'A' => out.push(Key::Up),
                b'B' => out.push(Key::Down),
                b'C' => out.push(Key::Right),
                b'D' => out.push(Key::Left),
                b'H' => out.push(Key::Home),
                b'F' => out.push(Key::End),
                0x00..=0x1F | 0x7F..=0xFF => {
                    out.push(Key::Unknown);
                    self.ground(byte, out);
                }
                _ => out.push(Key::Unknown),
            },
            State::Utf8 {
                mut bytes,
                mut len,
                need,
                alt,
            } => {
                if byte & 0xC0 == 0x80 {
                    bytes[len] = byte;
                    len += 1;
                    if len == need {
                        match std::str::from_utf8(&bytes[..len])
                            .ok()
                            .and_then(|s| s.chars().next())
                        {
                            Some(c) if alt => out.push(Key::Alt(c)),
                            Some(c) => out.push(Key::Char(c)),
                            None => out.push(Key::Unknown),
                        }
                    } else {
                        self.state = State::Utf8 {
                            bytes,
                            len,
                            need,
                            alt,
                        };
                    }
                } else {
                    out.push(Key::Unknown);
                    self.ground(byte, out);
                }
            }
        }
    }

    fn after_esc(&mut self, byte: u8, out: &mut Vec<Key>) {
        match byte {
            b'[' => self.state = State::Csi(Vec::new()),
            b'O' => self.state = State::Ss3,
            0x1B => {
                out.push(Key::Escape);
                self.state = State::Esc;
            }
            0x08 | 0x7F => out.push(Key::AltBackspace),
            0x00..=0x1F => out.push(Key::Unknown),
            0x20..=0x7E => out.push(Key::Alt(byte as char)),
            _ => self.start_utf8(byte, true, out),
        }
    }

    fn ground(&mut self, byte: u8, out: &mut Vec<Key>) {
        match byte {
            0x1B => self.state = State::Esc,
            0x0D | 0x0A => out.push(Key::Enter),
            0x09 => out.push(Key::Tab),
            0x08 | 0x7F => out.push(Key::Backspace),
            0x00 => out.push(Key::Ctrl('@')),
            0x01..=0x1A => out.push(Key::Ctrl((b'a' + byte - 1) as char)),
            0x1C => out.push(Key::Ctrl('\\')),
            0x1D => out.push(Key::Ctrl(']')),
            0x1E => out.push(Key::Ctrl('^')),
            0x1F => out.push(Key::Ctrl('_')),
            0x20..=0x7E => out.push(Key::Char(byte as char)),
            _ => self.start_utf8(byte, false, out),
        }
    }

    fn start_utf8(&mut self, lead: u8, alt: bool, out: &mut Vec<Key>) {
        let need = match lead {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => {
                out.push(Key::Unknown);
                return;
            }
        };
        let mut bytes = [0u8; 4];
        bytes[0] = lead;
        self.state = State::Utf8 {
            bytes,
            len: 1,
            need,
            alt,
        };
    }
}

/// The modifier parameter of a CSI sequence (`CSI 1 ; m X`): true when it
/// includes Alt, Ctrl or Meta (xterm encodes `m - 1` as a bit mask: 1 Shift,
/// 2 Alt, 4 Ctrl, 8 Meta).
fn has_word_modifier(numbers: &[Option<u32>]) -> bool {
    match numbers.get(1) {
        Some(Some(m)) if *m >= 1 => (m - 1) & (2 | 4 | 8) != 0,
        _ => false,
    }
}

fn csi_key(params: &[u8], final_byte: u8) -> Key {
    if params
        .iter()
        .any(|b| (0x20..=0x2F).contains(b) || (0x3C..=0x3F).contains(b))
    {
        return Key::Unknown;
    }
    let numbers: Vec<Option<u32>> = params
        .split(|&b| b == b';')
        .map(|part| {
            if part.is_empty() {
                None
            } else {
                std::str::from_utf8(part).ok().and_then(|s| s.parse().ok())
            }
        })
        .collect();
    let word = has_word_modifier(&numbers);
    match final_byte {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' if word => Key::CtrlRight,
        b'C' => Key::Right,
        b'D' if word => Key::CtrlLeft,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' => Key::End,
        b'Z' => Key::BackTab,
        b'~' => match numbers.first() {
            Some(Some(1 | 7)) => Key::Home,
            Some(Some(2)) => Key::Insert,
            Some(Some(3)) if word => Key::CtrlDelete,
            Some(Some(3)) => Key::Delete,
            Some(Some(4 | 8)) => Key::End,
            Some(Some(5)) => Key::PageUp,
            Some(Some(6)) => Key::PageDown,
            _ => Key::Unknown,
        },
        _ => Key::Unknown,
    }
}
