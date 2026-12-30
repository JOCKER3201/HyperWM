//! Key decoding. Expected keys come from the xterm control sequence
//! definitions (cursor keys `CSI A..D` / `SS3 A..D`, `CSI n ~` editing keys,
//! the modifier parameter `1 + bitmask`), ECMA-48 and RFC 3629.

use hyperwm_lineedit::{Key, KeyDecoder};

fn decode(bytes: &[u8]) -> Vec<Key> {
    let mut decoder = KeyDecoder::new();
    let mut keys = Vec::new();
    for &b in bytes {
        decoder.feed(b, &mut keys);
    }
    decoder.flush(&mut keys);
    keys
}

#[test]
fn printable_ascii() {
    assert_eq!(
        decode(b"aZ ~"),
        [
            Key::Char('a'),
            Key::Char('Z'),
            Key::Char(' '),
            Key::Char('~')
        ]
    );
}

#[test]
fn control_letters_and_specials() {
    assert_eq!(decode(&[0x01]), [Key::Ctrl('a')]);
    assert_eq!(decode(&[0x1a]), [Key::Ctrl('z')]);
    assert_eq!(decode(&[0x00]), [Key::Ctrl('@')]);
    assert_eq!(decode(&[0x1c]), [Key::Ctrl('\\')]);
    assert_eq!(decode(&[0x1d]), [Key::Ctrl(']')]);
    assert_eq!(decode(&[0x1e]), [Key::Ctrl('^')]);
    assert_eq!(decode(&[0x1f]), [Key::Ctrl('_')]);
    assert_eq!(decode(&[0x0d]), [Key::Enter]);
    assert_eq!(decode(&[0x0a]), [Key::Enter]);
    assert_eq!(decode(&[0x09]), [Key::Tab]);
    assert_eq!(decode(&[0x08]), [Key::Backspace]);
    assert_eq!(decode(&[0x7f]), [Key::Backspace]);
}

#[test]
fn cursor_keys_csi_and_ss3() {
    assert_eq!(decode(b"\x1b[A"), [Key::Up]);
    assert_eq!(decode(b"\x1b[B"), [Key::Down]);
    assert_eq!(decode(b"\x1b[C"), [Key::Right]);
    assert_eq!(decode(b"\x1b[D"), [Key::Left]);
    assert_eq!(decode(b"\x1bOA"), [Key::Up]);
    assert_eq!(decode(b"\x1bOB"), [Key::Down]);
    assert_eq!(decode(b"\x1bOC"), [Key::Right]);
    assert_eq!(decode(b"\x1bOD"), [Key::Left]);
}

#[test]
fn home_end_and_editing_keys() {
    assert_eq!(decode(b"\x1b[H"), [Key::Home]);
    assert_eq!(decode(b"\x1b[F"), [Key::End]);
    assert_eq!(decode(b"\x1bOH"), [Key::Home]);
    assert_eq!(decode(b"\x1bOF"), [Key::End]);
    assert_eq!(decode(b"\x1b[1~"), [Key::Home]);
    assert_eq!(decode(b"\x1b[7~"), [Key::Home]);
    assert_eq!(decode(b"\x1b[4~"), [Key::End]);
    assert_eq!(decode(b"\x1b[8~"), [Key::End]);
    assert_eq!(decode(b"\x1b[2~"), [Key::Insert]);
    assert_eq!(decode(b"\x1b[3~"), [Key::Delete]);
    assert_eq!(decode(b"\x1b[5~"), [Key::PageUp]);
    assert_eq!(decode(b"\x1b[6~"), [Key::PageDown]);
    assert_eq!(decode(b"\x1b[Z"), [Key::BackTab]);
}

#[test]
fn modifier_parameters() {
    // 1 + 4 = Ctrl, 1 + 2 = Alt, 1 + 1 = Shift (no word movement).
    assert_eq!(decode(b"\x1b[1;5C"), [Key::CtrlRight]);
    assert_eq!(decode(b"\x1b[1;5D"), [Key::CtrlLeft]);
    assert_eq!(decode(b"\x1b[1;3C"), [Key::CtrlRight]);
    assert_eq!(decode(b"\x1b[1;3D"), [Key::CtrlLeft]);
    assert_eq!(decode(b"\x1b[1;2C"), [Key::Right]);
    assert_eq!(decode(b"\x1b[1;2D"), [Key::Left]);
    assert_eq!(decode(b"\x1b[3;5~"), [Key::CtrlDelete]);
    assert_eq!(decode(b"\x1b[3;3~"), [Key::CtrlDelete]);
    assert_eq!(decode(b"\x1b[3;2~"), [Key::Delete]);
}

#[test]
fn alt_keys() {
    assert_eq!(decode(b"\x1bb"), [Key::Alt('b')]);
    assert_eq!(decode(b"\x1bf"), [Key::Alt('f')]);
    assert_eq!(decode(b"\x1b<"), [Key::Alt('<')]);
    assert_eq!(decode(b"\x1b\x7f"), [Key::AltBackspace]);
    assert_eq!(decode(b"\x1b\x08"), [Key::AltBackspace]);
    // ESC followed by a multi-byte character.
    assert_eq!(decode("\u{1b}é".as_bytes()), [Key::Alt('é')]);
}

#[test]
fn lone_escape_is_resolved_by_flush() {
    let mut decoder = KeyDecoder::new();
    let mut keys = Vec::new();
    decoder.feed(0x1b, &mut keys);
    assert!(keys.is_empty());
    assert!(decoder.is_escape_pending());
    decoder.flush(&mut keys);
    assert_eq!(keys, [Key::Escape]);
    assert!(!decoder.is_pending());
}

#[test]
fn double_escape_gives_escape_and_stays_pending() {
    let mut decoder = KeyDecoder::new();
    let mut keys = Vec::new();
    decoder.feed(0x1b, &mut keys);
    decoder.feed(0x1b, &mut keys);
    assert_eq!(keys, [Key::Escape]);
    assert!(decoder.is_escape_pending());
    decoder.feed(b'[', &mut keys);
    decoder.feed(b'A', &mut keys);
    assert_eq!(keys, [Key::Escape, Key::Up]);
}

#[test]
fn utf8_characters() {
    assert_eq!(decode("é".as_bytes()), [Key::Char('é')]);
    assert_eq!(decode("あ".as_bytes()), [Key::Char('あ')]);
    assert_eq!(decode("😀".as_bytes()), [Key::Char('😀')]);
    assert_eq!(
        decode("aあb".as_bytes()),
        [Key::Char('a'), Key::Char('あ'), Key::Char('b')]
    );
}

#[test]
fn utf8_split_across_feeds() {
    let mut decoder = KeyDecoder::new();
    let mut keys = Vec::new();
    for &b in "€".as_bytes() {
        assert!(keys.is_empty());
        decoder.feed(b, &mut keys);
    }
    assert_eq!(keys, [Key::Char('€')]);
}

#[test]
fn invalid_utf8_is_unknown_and_does_not_swallow_the_next_byte() {
    // A lone continuation byte, a lead byte that is never valid, and a lead
    // byte interrupted by an ASCII byte.
    assert_eq!(decode(&[0x80]), [Key::Unknown]);
    assert_eq!(decode(&[0xff]), [Key::Unknown]);
    assert_eq!(decode(&[0xc0, 0xaf]), [Key::Unknown, Key::Unknown]);
    assert_eq!(decode(&[0xe3, 0x81, b'x']), [Key::Unknown, Key::Char('x')]);
    // An overlong encoding of '/' (RFC 3629 forbids it).
    assert_eq!(decode(&[0xe0, 0x80, 0xaf]), [Key::Unknown]);
    // A UTF-16 surrogate (U+D800) encoded as UTF-8.
    assert_eq!(decode(&[0xed, 0xa0, 0x80]), [Key::Unknown]);
}

#[test]
fn unknown_and_aborted_sequences() {
    // F5 and a private-mode final byte.
    assert_eq!(decode(b"\x1b[15~"), [Key::Unknown]);
    assert_eq!(decode(b"\x1b[?25h"), [Key::Unknown]);
    // A sequence cut short by a control byte: the byte is still processed.
    assert_eq!(decode(b"\x1b[1\r"), [Key::Unknown, Key::Enter]);
    assert_eq!(decode(b"\x1bOP"), [Key::Unknown]);
    // Linux console function key `ESC [ [ A`: all four bytes are one key.
    assert_eq!(decode(b"\x1b[[Ax"), [Key::Unknown, Key::Char('x')]);
}

#[test]
fn incomplete_sequence_flushes_to_unknown() {
    assert_eq!(decode(b"\x1b["), [Key::Unknown]);
    assert_eq!(decode(b"\x1b[1;"), [Key::Unknown]);
    assert_eq!(decode(b"\x1bO"), [Key::Unknown]);
    assert_eq!(decode(&[0xe3, 0x81]), [Key::Unknown]);
}

#[test]
fn sequences_back_to_back() {
    assert_eq!(
        decode(b"a\x1b[Db\x1b[3~\r"),
        [
            Key::Char('a'),
            Key::Left,
            Key::Char('b'),
            Key::Delete,
            Key::Enter
        ]
    );
}
