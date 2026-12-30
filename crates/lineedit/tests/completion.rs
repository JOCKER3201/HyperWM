//! Tab completion: the editor's behaviour with a completion function and the
//! file name completer.

mod common;

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;

use common::{editor, line};
use hyperwm_lineedit::{Completion, ReadResult, filename_completer, filename_completer_in};

fn with_completer(keys: &[u8], width: usize, completion: Completion) -> (ReadResult, String) {
    let (mut ed, sink) = editor(keys, width);
    ed.set_completer(Some(Box::new(move |_, _| completion.clone())));
    let result = ed.read_line("> ").unwrap();
    (result, sink.text())
}

fn candidates(start: usize, items: &[&str]) -> Completion {
    Completion {
        start,
        candidates: items.iter().map(|s| (*s).to_owned()).collect(),
        labels: Vec::new(),
    }
}

#[test]
fn without_a_completer_tab_rings_the_bell() {
    let (mut ed, sink) = editor(b"a\t\r", 80);
    assert_eq!(ed.read_line("> ").unwrap(), line("a"));
    assert_eq!(sink.text(), "> a\x07\r\n");
}

#[test]
fn no_candidates_ring_the_bell() {
    assert_eq!(
        with_completer(b"a\t\r", 80, candidates(0, &[])),
        (line("a"), "> a\x07\r\n".to_owned())
    );
}

#[test]
fn a_single_candidate_is_inserted_with_a_space() {
    let (result, out) = with_completer(b"he\t\r", 80, candidates(0, &["hello"]));
    assert_eq!(result, line("hello "));
    assert_eq!(out, "> he\r\x1b[J> hello \r\n");
}

#[test]
fn a_directory_candidate_gets_no_space() {
    assert_eq!(
        with_completer(b"/u\t\r", 80, candidates(0, &["/usr/"])).0,
        line("/usr/")
    );
}

#[test]
fn the_start_offset_selects_the_text_to_replace() {
    assert_eq!(
        with_completer(b"ls he\t\r", 80, candidates(3, &["hello"])).0,
        line("ls hello ")
    );
}

#[test]
fn text_after_the_cursor_is_kept() {
    // "he tail" with the cursor after "he".
    let keys = b"he tail\x01\x1b[C\x1b[C\t\r";
    assert_eq!(
        with_completer(keys, 80, candidates(0, &["hello"])).0,
        line("hello  tail")
    );
}

#[test]
fn several_candidates_extend_to_the_common_prefix_then_list() {
    let (result, out) = with_completer(b"he\t\t\r", 80, candidates(0, &["help", "hello"]));
    assert_eq!(result, line("hel"));
    assert_eq!(out, "> he\r\x1b[J> hel\r\nhello  help\r\n> hel\r\n");
}

#[test]
fn without_progress_the_first_tab_rings_the_bell_and_the_second_lists() {
    assert_eq!(
        with_completer(b"fo\t\r", 80, candidates(0, &["foo", "fob"])),
        (line("fo"), "> fo\x07\r\n".to_owned())
    );
    let (result, out) = with_completer(b"fo\t\t\r", 80, candidates(0, &["foo", "fob"]));
    assert_eq!(result, line("fo"));
    assert_eq!(out, "> fo\x07\r\nfob  foo\r\n> fo\r\n");
}

#[test]
fn another_key_between_the_tabs_resets_the_listing() {
    let (_, out) = with_completer(b"fo\tx\x7f\t\r", 80, candidates(0, &["foo", "fob"]));
    assert!(!out.contains("fob  foo"), "{out:?}");
    assert_eq!(out.matches('\x07').count(), 2);
}

#[test]
fn labels_are_listed_instead_of_the_candidates() {
    let completion = Completion {
        start: 0,
        candidates: vec!["/a/y".to_owned(), "/a/x".to_owned()],
        labels: vec!["y".to_owned(), "x".to_owned()],
    };
    let (result, out) = with_completer(b"/a/\t\t\r", 80, completion);
    assert_eq!(result, line("/a/"));
    assert_eq!(out, "> /a/\x07\r\nx  y\r\n> /a/\r\n");
}

#[test]
fn candidates_are_listed_in_columns_sorted_down_the_columns() {
    // Width 20, labels of 5 columns plus 2 spacing: two columns, three rows.
    let items = ["item5", "item1", "item3", "item2", "item4", "item2"];
    let (result, out) = with_completer(b"item\t\t\r", 20, candidates(0, &items));
    assert_eq!(result, line("item"));
    assert_eq!(
        out,
        "> item\x07\r\nitem1  item4\r\nitem2  item5\r\nitem3\r\n> item\r\n"
    );
}

#[test]
fn a_very_narrow_terminal_lists_one_column() {
    let (_, out) = with_completer(b"a\t\t\r", 4, candidates(0, &["ab", "ac"]));
    assert!(out.contains("\r\nab\r\nac\r\n"), "{out:?}");
}

#[test]
fn the_completer_gets_the_line_and_the_cursor_as_a_byte_offset() {
    let calls: Rc<RefCell<Vec<(String, usize)>>> = Rc::default();
    let record = Rc::clone(&calls);
    let (mut ed, _sink) = editor("é x\t\x1b[D\t\r".as_bytes(), 80);
    ed.set_completer(Some(Box::new(move |line, cursor| {
        record.borrow_mut().push((line.to_owned(), cursor));
        Completion::default()
    })));
    ed.read_line("> ").unwrap();
    // "é" is two bytes: the cursor is at byte 4 and then, after Left, at 3.
    assert_eq!(
        *calls.borrow(),
        [("é x".to_owned(), 4), ("é x".to_owned(), 3)]
    );
}

#[test]
fn an_invalid_start_offset_rings_the_bell() {
    // Offset 1 is inside the two-byte "é"; offset 9 is past the cursor.
    assert_eq!(
        with_completer("é\t\r".as_bytes(), 80, candidates(1, &["x"])).1,
        "> é\x07\r\n"
    );
    assert_eq!(
        with_completer(b"a\t\r", 80, candidates(9, &["x"])).1,
        "> a\x07\r\n"
    );
}

#[test]
fn a_completion_can_be_undone() {
    assert_eq!(
        with_completer(b"he\t\x1f\r", 80, candidates(0, &["hello"])).0,
        line("he")
    );
}

#[test]
fn removing_the_completer_makes_tab_ring_the_bell_again() {
    let (mut ed, sink) = editor(b"a\t\r", 80);
    ed.set_completer(Some(Box::new(|_, _| candidates(0, &["abc"]))));
    ed.set_completer(None);
    assert_eq!(ed.read_line("> ").unwrap(), line("a"));
    assert_eq!(sink.text(), "> a\x07\r\n");
}

// --- file names -------------------------------------------------------------

/// The tree is built once; the tests only read it.
fn tree() -> PathBuf {
    static TREE: OnceLock<PathBuf> = OnceLock::new();
    TREE.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("lineedit-complete");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("alpine")).unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        for file in ["alpha.txt", "beta", ".hidden", "my file", "sub/inner.txt"] {
            fs::write(dir.join(file), b"").unwrap();
        }
        std::os::unix::fs::symlink("sub", dir.join("link")).unwrap();
        dir
    })
    .clone()
}

#[test]
fn file_names_are_completed_after_the_last_blank() {
    let dir = tree();
    let d = dir.display();
    let line = format!("ls {d}/al");
    let completion = filename_completer(&line, line.len());
    assert_eq!(completion.start, 3);
    assert_eq!(
        completion.candidates,
        [format!("{d}/alpha.txt"), format!("{d}/alpine/")]
    );
    assert_eq!(completion.labels, ["alpha.txt", "alpine/"]);
}

#[test]
fn hidden_files_need_a_leading_dot() {
    let dir = tree();
    let d = dir.display();
    let all = filename_completer(&format!("{d}/"), d.to_string().len() + 1);
    assert_eq!(
        all.labels,
        ["alpha.txt", "alpine/", "beta", "link/", "my file", "sub/"]
    );
    let dotted = format!("cat {d}/.h");
    let hidden = filename_completer(&dotted, dotted.len());
    assert_eq!(hidden.labels, [".hidden"]);
}

#[test]
fn only_the_text_before_the_cursor_counts() {
    let dir = tree();
    let d = dir.display();
    let text = format!("{d}/alpha.txt");
    let cursor = d.to_string().len() + 3;
    let completion = filename_completer(&text, cursor);
    assert_eq!(completion.labels, ["alpha.txt", "alpine/"]);
}

#[test]
fn quotes_and_redirections_end_a_word() {
    let dir = tree();
    let d = dir.display();
    for prefix in ["echo \"", "echo '", "cat <", "echo x>", "a=", "a|"] {
        let text = format!("{prefix}{d}/be");
        let completion = filename_completer(&text, text.len());
        assert_eq!(completion.start, prefix.len(), "{prefix:?}");
        assert_eq!(completion.labels, ["beta"]);
    }
}

#[test]
fn a_symlink_to_a_directory_is_a_directory() {
    let dir = tree();
    let text = format!("{}/li", dir.display());
    assert_eq!(filename_completer(&text, text.len()).labels, ["link/"]);
}

#[test]
fn a_missing_directory_has_no_candidates() {
    let dir = tree();
    let text = format!("{}/nowhere/x", dir.display());
    assert!(filename_completer(&text, text.len()).candidates.is_empty());
}

#[test]
fn relative_names_use_the_current_directory() {
    // `cargo test` runs in the package directory.
    let completion = filename_completer("cat ./Cargo.t", 13);
    assert_eq!(completion.start, 4);
    assert_eq!(completion.candidates, ["./Cargo.toml"]);
}

#[test]
fn a_tilde_is_expanded_through_the_home_directory_given() {
    let dir = tree();
    let completion = filename_completer_in(Some(&dir), "cat ~/al", 8);
    assert_eq!(completion.start, 4);
    assert_eq!(completion.candidates, ["~/alpha.txt", "~/alpine/"]);
    assert!(
        filename_completer_in(None, "cat ~/al", 8)
            .candidates
            .is_empty()
    );
}

#[test]
fn the_editor_completes_a_file_name() {
    let dir = tree();
    let d = dir.display();
    let (mut ed, _sink) = editor(format!("{d}/be\t\r").as_bytes(), 80);
    ed.set_completer(Some(Box::new(filename_completer)));
    assert_eq!(ed.read_line("> ").unwrap(), line(&format!("{d}/beta ")));
    let (mut ed, _sink) = editor(format!("{d}/su\t\r").as_bytes(), 80);
    ed.set_completer(Some(Box::new(filename_completer)));
    assert_eq!(ed.read_line("> ").unwrap(), line(&format!("{d}/sub/")));
}
