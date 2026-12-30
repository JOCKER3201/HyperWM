//! Editing keys and the redraw output. The expected escape sequences are
//! derived from ECMA-48 (CUU `CSI n A`, CUD `CSI n B`, CUF `CSI n C`, CUB
//! `CSI n D`, ED `CSI J`, EL `CSI K`, CR) and from the screen model: the
//! cursor starts at column 0 of the row the prompt is on, a character that
//! does not fit wraps, and a line that fills the last column is wrapped by
//! writing a space and a CR (the VT100 pending-wrap state).

mod common;

use common::{editor, line, run, run_width};
use hyperwm_lineedit::ReadResult;

fn run_history(keys: &[u8], entries: &[&str]) -> (ReadResult, String) {
    let (mut ed, sink) = editor(keys, 80);
    for entry in entries {
        ed.history_mut().add(entry);
    }
    let result = ed.read_line("> ").unwrap();
    (result, sink.text())
}

#[test]
fn enter_returns_the_line() {
    assert_eq!(run(b"abc\r", "> "), (line("abc"), "> abc\r\n".to_owned()));
    assert_eq!(run(b"abc\n", "> "), (line("abc"), "> abc\r\n".to_owned()));
    assert_eq!(run(b"\r", "> "), (line(""), "> \r\n".to_owned()));
}

#[test]
fn utf8_text_is_inserted_and_returned() {
    assert_eq!(
        run("café\r".as_bytes(), "> "),
        (line("café"), "> café\r\n".to_owned())
    );
}

#[test]
fn backspace_at_the_end_erases_in_place() {
    assert_eq!(
        run(b"abc\x7f\r", "> "),
        (line("ab"), "> abc\x1b[D\x1b[K\r\n".to_owned())
    );
    assert_eq!(
        run(b"abc\x08\r", "> "),
        (line("ab"), "> abc\x1b[D\x1b[K\r\n".to_owned())
    );
}

#[test]
fn backspace_on_an_empty_line_rings_the_bell() {
    assert_eq!(run(b"\x7f\r", "> "), (line(""), "> \x07\r\n".to_owned()));
}

#[test]
fn backspace_in_the_middle_redraws_the_line() {
    // "abc", Left (cursor between b and c), Backspace removes b.
    let (result, out) = run(b"abc\x1b[D\x7f\r", "> ");
    assert_eq!(result, line("ac"));
    assert_eq!(out, "> abc\x1b[D\r\x1b[J> ac\x1b[D\x1b[C\r\n");
}

#[test]
fn insert_in_the_middle_redraws_the_line() {
    let (result, out) = run(b"abc\x1b[DX\r", "> ");
    assert_eq!(result, line("abXc"));
    assert_eq!(out, "> abc\x1b[D\r\x1b[J> abXc\x1b[D\x1b[C\r\n");
}

#[test]
fn home_and_end_move_the_cursor() {
    assert_eq!(
        run(b"abc\x01\x05\r", "> "),
        (line("abc"), "> abc\x1b[3D\x1b[3C\r\n".to_owned())
    );
    for home in [&b"\x1b[H"[..], b"\x1bOH", b"\x1b[1~"] {
        let mut keys = b"abc".to_vec();
        keys.extend_from_slice(home);
        keys.extend_from_slice(b"X\r");
        assert_eq!(run(&keys, "> ").0, line("Xabc"));
    }
    for end in [&b"\x1b[F"[..], b"\x1bOF", b"\x1b[4~"] {
        let mut keys = b"abc\x01".to_vec();
        keys.extend_from_slice(end);
        keys.extend_from_slice(b"X\r");
        assert_eq!(run(&keys, "> ").0, line("abcX"));
    }
}

#[test]
fn left_and_right_stop_at_the_ends_with_a_bell() {
    assert_eq!(run(b"\x1b[D\r", "> "), (line(""), "> \x07\r\n".to_owned()));
    assert_eq!(
        run(b"a\x1b[C\r", "> "),
        (line("a"), "> a\x07\r\n".to_owned())
    );
}

#[test]
fn ctrl_b_and_ctrl_f_move_one_character() {
    assert_eq!(run(b"ab\x02X\x06Y\r", "> ").0, line("aXbY"));
}

#[test]
fn ctrl_k_kills_to_the_end_of_the_line() {
    let (result, out) = run(b"abcdef\x01\x1b[C\x1b[C\x0b\r", "> ");
    assert_eq!(result, line("ab"));
    assert_eq!(out, "> abcdef\x1b[6D\x1b[C\x1b[C\r\x1b[J> ab\r\n");
}

#[test]
fn ctrl_k_at_the_end_rings_the_bell() {
    assert_eq!(
        run(b"ab\x0b\r", "> "),
        (line("ab"), "> ab\x07\r\n".to_owned())
    );
}

#[test]
fn ctrl_u_kills_to_the_start_and_ctrl_y_yanks() {
    assert_eq!(run(b"abc def\x15\r", "> ").0, line(""));
    assert_eq!(run(b"abc def\x15\x19\r", "> ").0, line("abc def"));
    // Kill the start of the line, then yank it at the end.
    assert_eq!(
        run(b"abc def\x1b[D\x1b[D\x1b[D\x15\x05\x19\r", "> ").0,
        line("defabc ")
    );
}

#[test]
fn ctrl_y_with_nothing_killed_rings_the_bell() {
    assert_eq!(run(b"a\x19\r", "> "), (line("a"), "> a\x07\r\n".to_owned()));
}

#[test]
fn ctrl_w_kills_the_blank_delimited_word() {
    assert_eq!(run(b"foo bar\x17\r", "> ").0, line("foo "));
    assert_eq!(run(b"foo  bar  \x17\r", "> ").0, line("foo  "));
    assert_eq!(run(b"/usr/local/bin\x17\r", "> ").0, line(""));
    assert_eq!(run(b"\x17\r", "> "), (line(""), "> \x07\r\n".to_owned()));
}

#[test]
fn consecutive_backward_kills_prepend_to_the_kill_buffer() {
    assert_eq!(
        run(b"foo bar baz\x17\x17\x19\r", "> ").0,
        line("foo bar baz")
    );
}

#[test]
fn consecutive_forward_kills_append_to_the_kill_buffer() {
    // Alt-D twice kills "foo" then " bar".
    assert_eq!(
        run(b"foo bar baz\x01\x1bd\x1bd\x05\x19\r", "> ").0,
        line(" bazfoo bar")
    );
}

#[test]
fn a_kill_after_other_editing_replaces_the_kill_buffer() {
    assert_eq!(run(b"aa bb\x17cc\x17\x19\r", "> ").0, line("aa cc"));
}

#[test]
fn the_kill_buffer_survives_across_lines() {
    let (mut ed, _sink) = editor(b"abc\x15\r\x19\r", 80);
    assert_eq!(ed.read_line("> ").unwrap(), line(""));
    assert_eq!(ed.read_line("> ").unwrap(), line("abc"));
}

#[test]
fn word_movement_and_kill() {
    assert_eq!(
        run(b"foo bar baz\x1bb\x1bb\x1bd\r", "> ").0,
        line("foo  baz")
    );
    assert_eq!(run(b"foo bar\x1b[1;5D!\r", "> ").0, line("foo !bar"));
    assert_eq!(run(b"foo bar\x01\x1bf!\r", "> ").0, line("foo! bar"));
    assert_eq!(
        run(b"foo bar\x01\x1b[1;5C\x1b[1;5C!\r", "> ").0,
        line("foo bar!")
    );
    assert_eq!(run(b"foo bar\x1b\x7f\r", "> ").0, line("foo "));
    assert_eq!(run(b"foo.bar\x1b\x7f\r", "> ").0, line("foo."));
    assert_eq!(run(b"foo bar\x01\x1b[3;5~\r", "> ").0, line(" bar"));
}

#[test]
fn ctrl_t_transposes() {
    assert_eq!(run(b"ab\x14\r", "> ").0, line("ba"));
    assert_eq!(run(b"abc\x1b[D\x14\r", "> ").0, line("acb"));
    assert_eq!(run(b"abc\x1b[D\x1b[D\x14\x14\r", "> ").0, line("bca"));
    assert_eq!(
        run(b"ab\x01\x14\r", "> "),
        (line("ab"), "> ab\x1b[2D\x07\x1b[2C\r\n".to_owned())
    );
    assert_eq!(run(b"a\x14\r", "> "), (line("a"), "> a\x07\r\n".to_owned()));
}

#[test]
fn ctrl_d_deletes_or_ends_the_input() {
    assert_eq!(run(b"abc\x01\x04\r", "> ").0, line("bc"));
    assert_eq!(run(b"\x04", "> "), (ReadResult::Eof, "> \r\n".to_owned()));
    assert_eq!(
        run(b"abc\x04\r", "> "),
        (line("abc"), "> abc\x07\r\n".to_owned())
    );
}

#[test]
fn delete_key_deletes_at_the_cursor() {
    assert_eq!(run(b"abc\x01\x1b[3~\r", "> ").0, line("bc"));
    assert_eq!(
        run(b"abc\x1b[3~\r", "> "),
        (line("abc"), "> abc\x07\r\n".to_owned())
    );
}

#[test]
fn ctrl_c_abandons_the_line() {
    assert_eq!(
        run(b"abc\x03", "> "),
        (ReadResult::Interrupted, "> abc^C\r\n".to_owned())
    );
    // With the cursor inside the line the cursor first goes to the end.
    assert_eq!(
        run(b"abc\x01\x03", "> "),
        (
            ReadResult::Interrupted,
            "> abc\x1b[3D\x1b[3C^C\r\n".to_owned()
        )
    );
}

#[test]
fn end_of_input() {
    assert_eq!(run(b"", "> "), (ReadResult::Eof, "> \r\n".to_owned()));
    // An unfinished line is accepted.
    assert_eq!(run(b"abc", "> "), (line("abc"), "> abc\r\n".to_owned()));
}

#[test]
fn ctrl_l_clears_the_screen_and_redraws() {
    assert_eq!(
        run(b"abc\x0c\r", "> "),
        (line("abc"), "> abc\x1b[H\x1b[2J> abc\r\n".to_owned())
    );
    assert_eq!(
        run(b"abc\x01\x0c\r", "> ").1,
        "> abc\x1b[3D\x1b[H\x1b[2J> abc\x1b[3D\x1b[3C\r\n"
    );
}

#[test]
fn unknown_keys_are_ignored() {
    assert_eq!(
        run(b"a\x1b[15~b\x1b[2~c\x16d\x1b[Z\r", "> ").0,
        line("abcd")
    );
    // Ctrl-Z does nothing when the console cannot suspend.
    assert_eq!(run(b"a\x1ab\r", "> ").0, line("ab"));
}

#[test]
fn a_lone_escape_at_the_end_is_ignored() {
    assert_eq!(run(b"ab\x1b", "> ").0, line("ab"));
}

#[test]
fn type_ahead_belongs_to_the_next_line() {
    let (mut ed, _sink) = editor(b"one\rtwo\r", 80);
    assert_eq!(ed.read_line("> ").unwrap(), line("one"));
    assert_eq!(ed.read_line("> ").unwrap(), line("two"));
    assert_eq!(ed.read_line("> ").unwrap(), ReadResult::Eof);
}

// --- history ---------------------------------------------------------------

#[test]
fn up_recalls_the_newest_entry_first() {
    let (result, out) = run_history(b"\x1b[A\x1b[A\r", &["one", "two"]);
    assert_eq!(result, line("one"));
    assert_eq!(out, "> \r\x1b[J> two\r\x1b[J> one\r\n");
}

#[test]
fn down_returns_to_the_line_being_typed() {
    let (result, out) = run_history(b"x\x1b[A\x1b[B\r", &["one", "two"]);
    assert_eq!(result, line("x"));
    assert_eq!(out, "> x\r\x1b[J> two\r\x1b[J> x\r\n");
}

#[test]
fn history_ends_ring_the_bell() {
    assert_eq!(
        run_history(b"\x1b[A\x1b[A\r", &["one"]),
        (line("one"), "> \r\x1b[J> one\x07\r\n".to_owned())
    );
    assert_eq!(
        run_history(b"\x1b[B\r", &["one"]),
        (line(""), "> \x07\r\n".to_owned())
    );
    assert_eq!(
        run_history(b"\x1b[A\r", &[]),
        (line(""), "> \x07\r\n".to_owned())
    );
}

#[test]
fn a_recalled_line_can_be_edited() {
    let (result, out) = run_history(b"\x1b[A!\r", &["two"]);
    assert_eq!(result, line("two!"));
    assert_eq!(out, "> \r\x1b[J> two!\r\n");
}

#[test]
fn ctrl_p_and_ctrl_n_navigate_like_the_arrows() {
    assert_eq!(
        run_history(b"\x10\x10\x0e\r", &["a", "b", "c"]).0,
        line("c")
    );
}

#[test]
fn alt_less_and_alt_greater_jump_to_the_ends() {
    assert_eq!(run_history(b"x\x1b<\r", &["a", "b", "c"]).0, line("a"));
    assert_eq!(run_history(b"x\x1b<\x1b>\r", &["a", "b", "c"]).0, line("x"));
    assert_eq!(run_history(b"\x1b[5~\r", &["a", "b", "c"]).0, line("a"));
    assert_eq!(
        run_history(b"\x1b[5~\x1b[6~\r", &["a", "b", "c"]).0,
        line("")
    );
}

#[test]
fn the_history_position_restarts_for_every_line() {
    let (mut ed, _sink) = editor(b"\x1b[A\x1b[A\r\x1b[A\r", 80);
    ed.history_mut().add("a");
    ed.history_mut().add("b");
    assert_eq!(ed.read_line("> ").unwrap(), line("a"));
    assert_eq!(ed.read_line("> ").unwrap(), line("b"));
}

#[test]
fn read_line_does_not_add_to_the_history() {
    let (mut ed, _sink) = editor(b"abc\r", 80);
    assert_eq!(ed.read_line("> ").unwrap(), line("abc"));
    assert!(ed.history().is_empty());
    ed.history_mut().add("abc");
    assert_eq!(ed.take_history().entries(), ["abc"]);
    assert!(ed.history().is_empty());
}

#[test]
fn control_characters_in_history_entries_are_shown_as_carets() {
    let (result, out) = run_history(b"\x1b[A\r", &["a\nb"]);
    assert_eq!(result, line("a\nb"));
    assert_eq!(out, "> \r\x1b[J> a^Jb\r\n");
}

// --- undo ------------------------------------------------------------------

#[test]
fn undo_reverts_the_last_edit_group() {
    assert_eq!(run(b"abc\x1f\r", "> ").0, line(""));
    assert_eq!(run(b"abc\x15\x1f\r", "> ").0, line("abc"));
    assert_eq!(run(b"ab\x7f\x1f\r", "> ").0, line("ab"));
    assert_eq!(run(b"ab\x1b[Dc\x1f\r", "> ").0, line("ab"));
    assert_eq!(run(b"ab\x1b[Dc\x1f\x1f\r", "> ").0, line(""));
    assert_eq!(run(b"\x1f\r", "> "), (line(""), "> \x07\r\n".to_owned()));
}

// --- prompts -----------------------------------------------------------------

#[test]
fn escape_sequences_in_the_prompt_take_no_width() {
    let prompt = "\x1b[1m> \x1b[0m";
    let (result, out) = run(b"a\x1b[D\r", prompt);
    assert_eq!(result, line("a"));
    assert_eq!(out, "\x1b[1m> \x1b[0ma\x1b[D\x1b[C\r\n");
}

#[test]
fn non_printing_markers_are_removed_and_their_content_takes_no_width() {
    let prompt = "\x01\x1b[1m\x02> \x01\x1b[0m\x02";
    let (result, out) = run(b"a\x1b[D\r", prompt);
    assert_eq!(result, line("a"));
    assert_eq!(out, "\x1b[1m> \x1b[0ma\x1b[D\x1b[C\r\n");
    // Hidden text that is not an escape sequence.
    let (_, out) = run(b"a\x01\r", "\x01hidden\x02> ");
    assert_eq!(out, "hidden> a\x1b[D\x1b[C\r\n");
}

#[test]
fn only_the_last_prompt_line_is_redrawn() {
    let (result, out) = run(b"x\r", "line1\nline2> ");
    assert_eq!(result, line("x"));
    assert_eq!(out, "line1\r\nline2> x\r\n");
    let (_, out) = run(b"xy\x7f\x7f!\r", "head\n> ");
    assert_eq!(out, "head\r\n> xy\x1b[D\x1b[K\x1b[D\x1b[K!\r\n");
}

#[test]
fn an_empty_prompt_works() {
    assert_eq!(run(b"ab\r", ""), (line("ab"), "ab\r\n".to_owned()));
}

// --- wide characters, wrapping ---------------------------------------------

#[test]
fn wide_characters_take_two_columns() {
    let (result, out) = run("あい\x1b[D\r".as_bytes(), "> ");
    assert_eq!(result, line("あい"));
    assert_eq!(out, "> あい\x1b[2D\x1b[2C\r\n");
}

#[test]
fn backspace_over_a_wide_character_erases_two_columns() {
    let (result, out) = run("あい\x7f\r".as_bytes(), "> ");
    assert_eq!(result, line("あ"));
    assert_eq!(out, "> あい\x1b[2D\x1b[K\r\n");
}

#[test]
fn combining_characters_take_no_column() {
    // "e" + COMBINING ACUTE ACCENT + "x": three characters in two columns.
    let (result, out) = run("e\u{301}x\x01\x05\r".as_bytes(), "> ");
    assert_eq!(result, line("e\u{301}x"));
    assert_eq!(out, "> e\u{301}x\x1b[2D\x1b[2C\r\n");
}

#[test]
fn a_line_that_fills_the_last_column_is_wrapped_explicitly() {
    // Width 10: "> " plus eight characters fills the row; the ninth starts the
    // next one.
    let (result, out) = run_width(b"abcdefghi\r", "> ", 10);
    assert_eq!(result, line("abcdefghi"));
    assert_eq!(out, "> abcdefg\r\x1b[J> abcdefgh \ri\r\n");
}

#[test]
fn backspace_across_a_wrapped_row() {
    let (result, out) = run_width(b"abcdefghi\x7f\x7f\r", "> ", 10);
    assert_eq!(result, line("abcdefg"));
    assert_eq!(
        out,
        "> abcdefg\r\x1b[J> abcdefgh \ri\x1b[D\x1b[K\x1b[A\r\x1b[J> abcdefg\r\n"
    );
}

#[test]
fn the_cursor_moves_between_rows() {
    let (result, out) = run_width(b"abcdefghijkl\x01\x05\r", "> ", 10);
    assert_eq!(result, line("abcdefghijkl"));
    assert_eq!(
        out,
        "> abcdefg\r\x1b[J> abcdefgh \rijkl\x1b[A\r\x1b[2C\x1b[B\r\x1b[4C\r\n"
    );
}

#[test]
fn wide_characters_wrap_as_a_whole() {
    // Four wide characters fill the 8 columns after the prompt exactly.
    let (result, out) = run_width("ああああ\r".as_bytes(), "> ", 10);
    assert_eq!(result, line("ああああ"));
    assert_eq!(out, "> あああ\r\x1b[J> ああああ \r\r\n");
    // A wide character that does not fit in the last column moves to the
    // next row; the terminal does that itself, so nothing extra is written.
    let (result, out) = run_width("abcdefgあ\r".as_bytes(), "> ", 10);
    assert_eq!(result, line("abcdefgあ"));
    assert_eq!(out, "> abcdefg\r\x1b[J> abcdefgあ\r\n");
}

#[test]
fn a_prompt_longer_than_the_terminal_is_wrapped() {
    let (result, out) = run_width(b"ab\x1b[D!\r", "123456789012", 10);
    assert_eq!(result, line("a!b"));
    assert_eq!(
        out,
        "123456789012ab\x1b[D\x1b[A\r\x1b[J123456789012a!b\x1b[D\x1b[C\r\n"
    );
}

#[test]
fn a_prompt_that_fills_the_row_is_wrapped_before_typing() {
    // Width 10 and a 10-column prompt: the cursor is on the next row.
    let (result, out) = run_width(b"a\r", "123456789>", 10);
    assert_eq!(result, line("a"));
    assert_eq!(out, "123456789> \ra\r\n");
}

#[test]
fn the_width_defaults_to_80_columns() {
    let (mut ed, sink) = editor(&[b'x'; 80], 80);
    assert_eq!(ed.read_line("> ").unwrap(), line(&"x".repeat(80)));
    // The line wrapped once: "> " + 78 characters fill the row.
    assert!(sink.text().contains(" \r"));
    assert!(!sink.text().is_empty());
}
