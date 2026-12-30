//! The history list: `add`, navigation, search and the history file.

use std::fs;
use std::path::PathBuf;

use hyperwm_lineedit::History;

fn tmp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("lineedit-history");
    fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn add_keeps_every_line_in_order() {
    let mut h = History::new();
    assert!(h.is_empty());
    h.add("one");
    h.add("two");
    h.add("two");
    h.add("");
    assert_eq!(h.len(), 4);
    assert_eq!(h.entries(), ["one", "two", "two", ""]);
    assert_eq!(h.get(0), Some("one"));
    assert_eq!(h.get(4), None);
}

#[test]
fn consecutive_duplicates_can_be_skipped() {
    let mut h = History::new();
    h.set_ignore_consecutive_duplicates(true);
    h.add("a");
    h.add("a");
    h.add("b");
    h.add("a");
    assert_eq!(h.entries(), ["a", "b", "a"]);
}

#[test]
fn max_len_drops_the_oldest() {
    let mut h = History::with_max_len(2);
    h.add("a");
    h.add("b");
    h.add("c");
    assert_eq!(h.entries(), ["b", "c"]);
    h.set_max_len(Some(1));
    assert_eq!(h.entries(), ["c"]);
    h.set_max_len(None);
    h.add("d");
    h.add("e");
    assert_eq!(h.entries(), ["c", "d", "e"]);
    assert_eq!(History::with_max_len(0).max_len(), Some(0));
    let mut none = History::with_max_len(0);
    none.add("x");
    assert!(none.is_empty());
}

#[test]
fn navigation_walks_back_and_forth() {
    let mut h = History::new();
    h.add("one");
    h.add("two");
    h.add("three");
    assert!(h.is_at_end());
    assert_eq!(h.position(), 3);
    assert_eq!(h.older(), Some("three"));
    assert_eq!(h.older(), Some("two"));
    assert_eq!(h.older(), Some("one"));
    assert_eq!(h.older(), None, "stays at the oldest");
    assert_eq!(h.position(), 0);
    assert_eq!(h.newer(), Some("two"));
    assert_eq!(h.newer(), Some("three"));
    assert_eq!(h.newer(), None, "past the newest is the line being typed");
    assert!(h.is_at_end());
    assert_eq!(h.newer(), None);
}

#[test]
fn first_and_reset_position() {
    let mut h = History::new();
    assert_eq!(h.first(), None);
    assert_eq!(h.older(), None);
    h.add("one");
    h.add("two");
    assert_eq!(h.first(), Some("one"));
    assert_eq!(h.position(), 0);
    h.reset_position();
    assert!(h.is_at_end());
}

#[test]
fn add_resets_the_position() {
    let mut h = History::new();
    h.add("one");
    assert_eq!(h.older(), Some("one"));
    h.add("two");
    assert!(h.is_at_end());
    assert_eq!(h.older(), Some("two"));
}

#[test]
fn clear_empties_everything() {
    let mut h = History::new();
    h.add("one");
    h.clear();
    assert!(h.is_empty());
    assert!(h.is_at_end());
}

#[test]
fn search_backward_finds_the_newest_match_first() {
    let mut h = History::new();
    h.add("echo one");
    h.add("ls");
    h.add("echo two");
    assert_eq!(h.search_backward("echo", 3), Some((2, 0)));
    assert_eq!(h.search_backward("echo", 2), Some((0, 0)));
    assert_eq!(h.search_backward("echo", 0), None);
    assert_eq!(h.search_backward("o t", 3), Some((2, 3)));
    assert_eq!(h.search_backward("zzz", 3), None);
    // The offset counts characters, not bytes.
    h.add("é=wide");
    assert_eq!(h.search_backward("wide", 4), Some((3, 2)));
    // An end past the list is clamped.
    assert_eq!(h.search_backward("ls", 99), Some((1, 0)));
}

#[test]
fn file_round_trip_with_special_characters() {
    let path = tmp("roundtrip");
    let mut h = History::new();
    h.add("plain");
    h.add("two\nlines");
    h.add("back\\slash and \\n literal");
    h.add("");
    h.add("tab\tand ünïcode あ");
    h.add("cr\rhere");
    h.save_to(&path).unwrap();

    let raw = fs::read_to_string(&path).unwrap();
    assert_eq!(
        raw,
        "plain\ntwo\\nlines\nback\\\\slash and \\\\n literal\n\ntab\tand ünïcode あ\ncr\\rhere\n"
    );

    let mut loaded = History::new();
    loaded.add("replaced");
    loaded.load_from(&path).unwrap();
    assert_eq!(loaded.entries(), h.entries());
    assert!(loaded.is_at_end());
}

#[test]
fn load_applies_the_limit_and_reports_missing_files() {
    let path = tmp("limited");
    fs::write(&path, "a\nb\nc\n").unwrap();
    let mut h = History::with_max_len(2);
    h.load_from(&path).unwrap();
    assert_eq!(h.entries(), ["b", "c"]);
    let err = h.load_from(&tmp("does-not-exist")).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(h.entries(), ["b", "c"], "a failed load changes nothing");
}

#[test]
fn load_is_lenient_with_odd_escapes_and_bytes() {
    let path = tmp("odd");
    fs::write(&path, b"a\\qb\ntrailing\\\nbad\xffbyte\n").unwrap();
    let mut h = History::new();
    h.load_from(&path).unwrap();
    assert_eq!(h.entries(), ["a\\qb", "trailing\\", "bad\u{fffd}byte"]);
}

#[test]
fn saved_file_is_private_and_atomic() {
    use std::os::unix::fs::PermissionsExt;
    let path = tmp("private");
    let mut h = History::new();
    h.add("secret");
    h.save_to(&path).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut leftover = path.as_os_str().to_owned();
    leftover.push(".tmp");
    assert!(
        !PathBuf::from(leftover).exists(),
        "the temporary file is renamed away"
    );
}

#[test]
fn save_to_an_unwritable_place_fails_cleanly() {
    let h = History::new();
    assert!(
        h.save_to(&tmp("no-such-dir").join("x").join("history"))
            .is_err()
    );
}
