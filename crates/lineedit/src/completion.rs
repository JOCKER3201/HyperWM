// HyperWM (lineedit). hyperctl sets no
// completion function, so GNU readline's default would apply: Tab completes
// file names. `filename_completer` provides that behaviour, written from the
// documented behaviour (word break characters, hidden files only on a leading
// dot, directories completed with a trailing slash).

//! Tab completion.

use std::fs;
use std::path::{Path, PathBuf};

/// The result of a completion request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// Byte offset in the line where the text being completed starts; the
    /// text from here to the cursor is replaced by the chosen candidate.
    pub start: usize,
    /// The full replacement texts, in any order (the editor sorts them).
    pub candidates: Vec<String>,
    /// What to show when listing the candidates, parallel to `candidates`
    /// (for file names: the last path component). Empty means "show the
    /// candidates themselves".
    pub labels: Vec<String>,
}

/// A completion function: gets the line and the cursor's byte offset.
pub type Completer = Box<dyn FnMut(&str, usize) -> Completion>;

/// Characters that end a word for completion, as in readline's default.
const WORD_BREAKS: &str = " \t\n\"\\'`@$><=;|&{(";

/// Completes the file name around the cursor: `~/` is expanded through
/// `$HOME`, hidden entries are offered only for a prefix starting with a dot,
/// and directories get a trailing slash.
pub fn filename_completer(line: &str, cursor: usize) -> Completion {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    filename_completer_in(home.as_deref(), line, cursor)
}

/// [`filename_completer`] with the home directory given explicitly
/// (`None`: `~/` is not expanded).
pub fn filename_completer_in(home: Option<&Path>, line: &str, cursor: usize) -> Completion {
    let cursor = cursor.min(line.len());
    let before = &line[..cursor];
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| WORD_BREAKS.contains(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let word = &before[start..];
    let (dir_part, prefix) = match word.rfind('/') {
        Some(i) => (&word[..=i], &word[i + 1..]),
        None => ("", word),
    };
    let dir_path = if dir_part.is_empty() {
        PathBuf::from(".")
    } else if let Some(rest) = dir_part.strip_prefix("~/") {
        match home {
            Some(home) => home.join(rest),
            None => PathBuf::from(dir_part),
        }
    } else {
        PathBuf::from(dir_part)
    };

    let mut found: Vec<(String, bool)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir_path) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
                continue;
            }
            let is_dir = fs::metadata(entry.path())
                .map(|m| m.is_dir())
                .unwrap_or(false);
            found.push((name, is_dir));
        }
    }
    found.sort();

    let mut completion = Completion {
        start,
        ..Completion::default()
    };
    for (name, is_dir) in found {
        let suffix = if is_dir { "/" } else { "" };
        completion
            .candidates
            .push(format!("{dir_part}{name}{suffix}"));
        completion.labels.push(format!("{name}{suffix}"));
    }
    completion
}
