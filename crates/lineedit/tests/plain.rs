//! Plain line input: what the editor does on input that is not a terminal.

mod common;

use std::io::Cursor;

use common::{Sink, line};
use hyperwm_lineedit::{LineEditor, ReadResult};

fn plain(input: &[u8]) -> (LineEditor, Sink) {
    let sink = Sink::default();
    (
        LineEditor::plain(Cursor::new(input.to_vec()), sink.clone()),
        sink,
    )
}

#[test]
fn reads_lines_with_either_line_ending() {
    let (mut ed, sink) = plain(b"one\ntwo\r\nthree");
    assert_eq!(ed.read_line("> ").unwrap(), line("one"));
    assert_eq!(ed.read_line("> ").unwrap(), line("two"));
    assert_eq!(ed.read_line("> ").unwrap(), line("three"));
    assert_eq!(ed.read_line("> ").unwrap(), ReadResult::Eof);
    assert_eq!(
        sink.text(),
        "",
        "no prompt and no escape sequences without a terminal"
    );
}

#[test]
fn empty_lines_are_lines() {
    let (mut ed, _sink) = plain(b"\n\nx\n");
    assert_eq!(ed.read_line("> ").unwrap(), line(""));
    assert_eq!(ed.read_line("> ").unwrap(), line(""));
    assert_eq!(ed.read_line("> ").unwrap(), line("x"));
    assert_eq!(ed.read_line("> ").unwrap(), ReadResult::Eof);
}

#[test]
fn empty_input_is_end_of_input() {
    let (mut ed, _sink) = plain(b"");
    assert_eq!(ed.read_line("> ").unwrap(), ReadResult::Eof);
    assert_eq!(ed.read_line("> ").unwrap(), ReadResult::Eof);
}

#[test]
fn keys_are_not_interpreted() {
    let (mut ed, _sink) = plain(b"\x1b[A\x01abc\x7f\n");
    assert_eq!(ed.read_line("> ").unwrap(), line("\x1b[A\x01abc\x7f"));
}

#[test]
fn only_one_carriage_return_is_stripped() {
    let (mut ed, _sink) = plain(b"a\r\r\nb\r");
    assert_eq!(ed.read_line("> ").unwrap(), line("a\r"));
    assert_eq!(ed.read_line("> ").unwrap(), line("b\r"));
}

#[test]
fn invalid_utf8_is_replaced() {
    let (mut ed, _sink) = plain(b"ok \xff\xfe end\n");
    assert_eq!(ed.read_line("> ").unwrap(), line("ok \u{fffd}\u{fffd} end"));
}

#[test]
fn long_lines_are_read_whole() {
    let long = "x".repeat(100_000);
    let mut input = long.clone().into_bytes();
    input.push(b'\n');
    let (mut ed, _sink) = plain(&input);
    assert_eq!(ed.read_line("> ").unwrap(), line(&long));
}

#[test]
fn multi_byte_text_survives() {
    let (mut ed, _sink) =
        plain("\u{e9}\u{f1}\u{fc} \u{3042}\u{3044} \u{20ac}\u{2192}\n".as_bytes());
    assert_eq!(
        ed.read_line("> ").unwrap(),
        line("\u{e9}\u{f1}\u{fc} \u{3042}\u{3044} \u{20ac}\u{2192}")
    );
}

#[test]
fn plain_editors_keep_their_history() {
    let (mut ed, _sink) = plain(b"a\n");
    ed.history_mut().add("earlier");
    assert_eq!(ed.read_line("> ").unwrap(), line("a"));
    assert_eq!(ed.history().entries(), ["earlier"]);
}
