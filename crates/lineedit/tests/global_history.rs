//! The process-wide history calls (`add_history` and the history file
//! functions). One test function: the history is global to the process.

use std::fs;
use std::path::PathBuf;

use hyperwm_lineedit::{add_history, clear_history, read_history, stifle_history, write_history};

#[test]
fn the_process_wide_history_round_trips_through_a_file() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("lineedit-global-history");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("history");

    clear_history();
    add_history("first");
    add_history("second\nline");
    write_history(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "first\nsecond\\nline\n");

    clear_history();
    write_history(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "");

    fs::write(&path, "a\nb\nc\n").unwrap();
    read_history(&path).unwrap();
    add_history("d");
    write_history(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb\nc\nd\n");

    stifle_history(Some(2));
    write_history(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "c\nd\n");
    add_history("e");
    write_history(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "d\ne\n");

    stifle_history(None);
    add_history("f");
    write_history(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "d\ne\nf\n");

    let missing = read_history(&dir.join("missing")).unwrap_err();
    assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    clear_history();
}
