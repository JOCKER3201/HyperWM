// HyperWM (lineedit). The history
// list and its text file format are our own design: the list keeps every
// line given to `add` (like the readline `add_history` call),
// and the file holds one entry per line with `\` and newline escaped.

//! Line history.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// Entered lines, oldest first, with a navigation position.
///
/// The position `len()` is the "current line" past the newest entry, where a
/// new line is being typed; [`History::older`] and [`History::newer`] move
/// it through the entries.
#[derive(Clone, Debug, Default)]
pub struct History {
    entries: Vec<String>,
    max_len: Option<usize>,
    ignore_consecutive_duplicates: bool,
    pos: usize,
}

impl History {
    /// An empty, unbounded history.
    pub fn new() -> Self {
        Self::new_const()
    }

    /// [`History::new`] usable in a `static`.
    pub const fn new_const() -> Self {
        Self {
            entries: Vec::new(),
            max_len: None,
            ignore_consecutive_duplicates: false,
            pos: 0,
        }
    }

    /// An empty history that keeps at most `max_len` entries (the oldest are
    /// dropped first). Zero keeps nothing.
    pub fn with_max_len(max_len: usize) -> Self {
        Self {
            max_len: Some(max_len),
            ..Self::default()
        }
    }

    /// Limits the number of entries (`None` removes the limit); drops the
    /// oldest entries when the history is already longer.
    pub fn set_max_len(&mut self, max_len: Option<usize>) {
        self.max_len = max_len;
        self.enforce_max_len();
        self.pos = self.entries.len();
    }

    /// The entry limit.
    pub fn max_len(&self) -> Option<usize> {
        self.max_len
    }

    /// When set, `add` skips a line equal to the newest entry.
    pub fn set_ignore_consecutive_duplicates(&mut self, ignore: bool) {
        self.ignore_consecutive_duplicates = ignore;
    }

    fn enforce_max_len(&mut self) {
        if let Some(max) = self.max_len
            && self.entries.len() > max
        {
            let excess = self.entries.len() - max;
            self.entries.drain(..excess);
        }
    }

    /// Appends a line (readline's `add_history`). Every line is kept as
    /// given, including empty ones and duplicates, unless
    /// [`History::set_ignore_consecutive_duplicates`] is set. Resets the
    /// navigation position to the end.
    pub fn add(&mut self, line: &str) {
        let skip =
            self.ignore_consecutive_duplicates && self.entries.last().is_some_and(|l| l == line);
        if !skip {
            self.entries.push(line.to_owned());
            self.enforce_max_len();
        }
        self.pos = self.entries.len();
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// All entries, oldest first.
    pub fn entries(&self) -> &[String] {
        &self.entries
    }

    /// The entry at `index` (0 is the oldest).
    pub fn get(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.pos = 0;
    }

    /// The navigation position: an entry index, or `len()` at the end.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// True when the position is past the newest entry (the line being
    /// typed).
    pub fn is_at_end(&self) -> bool {
        self.pos >= self.entries.len()
    }

    /// Moves the position to the end.
    pub fn reset_position(&mut self) {
        self.pos = self.entries.len();
    }

    /// Moves to the next older entry and returns it, or `None` (position
    /// unchanged) at the oldest entry or when the history is empty.
    pub fn older(&mut self) -> Option<&str> {
        if self.pos == 0 || self.entries.is_empty() {
            return None;
        }
        self.pos = self.pos.min(self.entries.len()) - 1;
        Some(&self.entries[self.pos])
    }

    /// Moves to the next newer entry and returns it. Returns `None` when the
    /// position moves past the newest entry (it is then at the end, where the
    /// caller restores the line being typed) or was already there.
    pub fn newer(&mut self) -> Option<&str> {
        if self.is_at_end() {
            return None;
        }
        self.pos += 1;
        self.entries.get(self.pos).map(String::as_str)
    }

    /// Moves to the oldest entry.
    pub fn first(&mut self) -> Option<&str> {
        if self.entries.is_empty() {
            return None;
        }
        self.pos = 0;
        Some(&self.entries[0])
    }

    /// Searches the entries `[..end]` from the newest to the oldest for one
    /// that contains `needle`. Returns the entry index and the character
    /// offset of the match inside it.
    pub fn search_backward(&self, needle: &str, end: usize) -> Option<(usize, usize)> {
        let end = end.min(self.entries.len());
        (0..end).rev().find_map(|i| {
            self.entries[i]
                .find(needle)
                .map(|byte_offset| (i, self.entries[i][..byte_offset].chars().count()))
        })
    }

    /// Replaces the entries with those of the history file at `path`.
    /// A missing file is an error of kind `NotFound`. Invalid UTF-8 is
    /// replaced lossily.
    pub fn load_from(&mut self, path: &Path) -> io::Result<()> {
        let bytes = fs::read(path)?;
        let text = String::from_utf8_lossy(&bytes);
        self.entries = text.lines().map(unescape).collect();
        self.enforce_max_len();
        self.pos = self.entries.len();
        Ok(())
    }

    /// Writes the entries to the history file at `path` (mode 0600 where the
    /// platform supports it), one per line with `\` written as `\\` and a
    /// newline inside an entry as `\n`. The file is replaced atomically.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut tmp_name = path.as_os_str().to_owned();
        tmp_name.push(".tmp");
        let tmp = Path::new(&tmp_name);
        let mut text = String::new();
        for entry in &self.entries {
            text.push_str(&escape(entry));
            text.push('\n');
        }
        let result = (|| {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::rename(tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

fn escape(entry: &str) -> String {
    let mut out = String::with_capacity(entry.len());
    for c in entry.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}
