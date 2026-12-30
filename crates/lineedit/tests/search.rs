//! Incremental reverse history search (Ctrl-R).

mod common;

use common::{editor, line};
use hyperwm_lineedit::ReadResult;

fn run_search(keys: &[u8], entries: &[&str]) -> (ReadResult, String) {
    let (mut ed, sink) = editor(keys, 80);
    for entry in entries {
        ed.history_mut().add(entry);
    }
    let result = ed.read_line("> ").unwrap();
    (result, sink.text())
}

#[test]
fn search_shows_the_match_and_accepts_it_with_enter() {
    let (result, out) = run_search(b"\x12ec\r", &["ls", "echo hi", "cat x"]);
    assert_eq!(result, line("echo hi"));
    assert_eq!(
        out,
        "> \r\x1b[J(reverse-i-search)`': \
         \r\x1b[J(reverse-i-search)`e': echo hi\x1b[7D\
         \r\x1b[J(reverse-i-search)`ec': echo hi\x1b[7D\
         \r\x1b[J> echo hi\x1b[7D\x1b[7C\r\n"
    );
}

#[test]
fn ctrl_r_again_finds_older_matches() {
    assert_eq!(
        run_search(b"\x12echo\r", &["echo a", "echo b"]).0,
        line("echo b")
    );
    assert_eq!(
        run_search(b"\x12echo\x12\r", &["echo a", "echo b"]).0,
        line("echo a")
    );
}

#[test]
fn a_search_without_older_matches_fails_and_keeps_the_last_match() {
    let (result, out) = run_search(b"\x12echo\x12\x12\r", &["echo a", "echo b"]);
    assert_eq!(result, line("echo a"));
    assert!(
        out.contains("(failed reverse-i-search)`echo': echo a"),
        "{out:?}"
    );
}

#[test]
fn an_unmatched_character_fails_the_search() {
    let (result, out) = run_search(b"\x12lz\r", &["ls"]);
    assert_eq!(result, line("ls"));
    assert!(out.contains("(failed reverse-i-search)`lz': ls"), "{out:?}");
    let (result, out) = run_search(b"\x12z\r", &["ls"]);
    assert_eq!(result, line(""));
    assert!(out.contains("(failed reverse-i-search)`z': "), "{out:?}");
}

#[test]
fn search_in_an_empty_history_fails() {
    let (result, out) = run_search(b"abc\x12x\x07\r", &[]);
    assert_eq!(result, line("abc"));
    assert!(out.contains("(failed reverse-i-search)`x': abc"), "{out:?}");
}

#[test]
fn ctrl_g_restores_the_line() {
    assert_eq!(run_search(b"abc\x12e\x07\r", &["echo"]).0, line("abc"));
    assert_eq!(run_search(b"abc\x12e\x07X\r", &["echo"]).0, line("abcX"));
}

#[test]
fn backspace_shortens_the_query() {
    assert_eq!(run_search(b"\x12ec\x7f\x7f\r", &["ls", "echo"]).0, line(""));
    // Shortening keeps the match when it still matches.
    assert_eq!(run_search(b"\x12ec\x7f\r", &["ls", "echo"]).0, line("echo"));
    // An older entry comes into view when the newer one stops matching.
    assert_eq!(
        run_search(b"\x12ech\x7f\x7f\x7fl\r", &["ls", "echo"]).0,
        line("ls")
    );
}

#[test]
fn the_cursor_stands_at_the_match() {
    assert_eq!(
        run_search(b"\x12hi\x1b[D!\r", &["echo hi"]).0,
        line("echo! hi")
    );
    assert_eq!(
        run_search(b"\x12hi!\r", &["echo hi"]).0,
        line("echo hi"),
        "typing '!' extends the query"
    );
}

#[test]
fn other_keys_leave_the_search_and_act_on_the_match() {
    assert_eq!(
        run_search(b"\x12ec\x05!\r", &["echo hi"]).0,
        line("echo hi!")
    );
    assert_eq!(run_search(b"\x12ec\x0b\r", &["echo hi"]).0, line(""));
}

#[test]
fn escape_leaves_the_search_keeping_the_match() {
    // The ESC ends the input, which resolves it to a lone Escape.
    assert_eq!(run_search(b"\x12ls\x1b", &["ls"]).0, line("ls"));
}

#[test]
fn ctrl_c_in_a_search_interrupts() {
    let (result, out) = run_search(b"\x12ec\x03", &["echo hi"]);
    assert_eq!(result, ReadResult::Interrupted);
    assert!(out.ends_with("^C\r\n"), "{out:?}");
}

#[test]
fn an_empty_query_reuses_the_previous_search() {
    let (mut ed, _sink) = editor(b"\x12echo\r\x12\x12\r", 80);
    ed.history_mut().add("echo a");
    ed.history_mut().add("echo b");
    assert_eq!(ed.read_line("> ").unwrap(), line("echo b"));
    assert_eq!(ed.read_line("> ").unwrap(), line("echo b"));
}

#[test]
fn matches_are_found_in_the_middle_of_entries_and_with_wide_characters() {
    assert_eq!(run_search(b"\x12o h\r", &["echo hi"]).0, line("echo hi"));
    // The match "い" starts at character 1, so Left puts the cursor at 0.
    assert_eq!(
        run_search("\x12い\x1b[D!\r".as_bytes(), &["あいう"]).0,
        line("!あいう")
    );
}
