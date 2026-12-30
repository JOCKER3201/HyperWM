// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The test shell's journal: what every shell object saw, in order.
//!
//! The journal lives in a thread-local of the compositor's thread, so it
//! survives the shell objects (a restarted shell is a new object and appends
//! to the same journal). Every line is also appended to a file in the
//! instance's scratch directory (`$HYPERWM_ACCEPTANCE_SCRATCH`), named after
//! the compositor's pid, so that what the shell saw while the compositor shut
//! down can be read after the process is gone.
//!
//! Line formats (`<n>` is the shell object's number, counted from 0):
//!
//! - `created <n>`: the factory created a shell object;
//! - `registered <n> name=<name> contract=<maj>.<min> host_contract=<maj>.<min>
//!   restarts=<r> outputs=<names> windows=<classes> workspaces=<ids>
//!   signature=<instance signature>`: [`hyperwm_embed::Shell::registered`]
//!   with the summary of its snapshot (lists comma-separated, `-` when empty);
//! - `event <n> <kind> <details>`: an event ([`crate::shell::event_line`]);
//! - `input <n> key <evdev keycode> pressed|released consumed|passed`: an
//!   offered key;
//! - `input <n> button <code> pressed|released consumed|passed floor=<layer>
//!   [element=<name>]`: an offered pointer button, with the lowest scene
//!   layer that takes input at the cursor (`Host::input_layer_at`, `none`
//!   when no shell element takes input there) and, for a consumed button,
//!   the element that took it (`desktop` or `panel`);
//! - `dispatch <n> <dispatcher> <argument>`: a dispatcher of the shell ran;
//! - `host <n> <query> <json>`: the answer of a host query the shell made;
//! - `effect <n> <kind> windows=<ids>`: a window effect was offered;
//! - `unregistering <n>`, `dropped <n>`: the end of a shell object.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

/// The most lines kept in memory; older lines are dropped (the file keeps
/// everything).
const MAX_LINES: usize = 20_000;

/// The journal and the state the test shell keeps across shell objects.
#[derive(Default)]
pub struct Journal {
    /// The lines, oldest first.
    pub lines: Vec<String>,
    /// Lines dropped from the front because of [`MAX_LINES`].
    pub dropped_lines: usize,
    /// Shell objects the factory created.
    pub created: u32,
    /// Shell objects that were registered.
    pub registered: u32,
    /// Frames presented (counted, not journaled: one per frame).
    pub presented: u64,
    /// Frames the shell was asked to render (counted, not journaled).
    pub rendered: u64,
    /// The sequence number of the last frame the shell rendered.
    pub last_frame: u64,
    /// Scene commits the shell made (counted, and journaled as `scene`
    /// lines that `clear` forgets).
    pub scenes: u64,
    /// While set and in the future, the shell asks for another frame with
    /// every render (`testshell:animate`).
    pub animate_until: Option<Instant>,
    /// Renders per output (by output id) that asked for another frame since
    /// the animation started.
    pub animation_renders: BTreeMap<i64, u64>,
    /// Evdev keycodes the shell consumes when they are offered.
    pub consume_keys: BTreeSet<u32>,
    /// The classes of the windows the shell knows, by window id, so that a
    /// closed window can be named.
    pub window_classes: BTreeMap<u64, String>,
    /// The file the lines are appended to (resolved on the first line).
    file: Option<Option<PathBuf>>,
}

thread_local! {
    static JOURNAL: RefCell<Journal> = RefCell::new(Journal::default());
}

/// Runs `f` on the journal. `f` must not call back into this module.
pub fn with<R>(f: impl FnOnce(&mut Journal) -> R) -> R {
    JOURNAL.with(|journal| f(&mut journal.borrow_mut()))
}

/// The file in the scratch directory the journal is appended to, if the
/// scratch directory is known.
pub fn file_path() -> Option<PathBuf> {
    let dir = std::env::var_os("HYPERWM_ACCEPTANCE_SCRATCH")?;
    if dir.is_empty() {
        return None;
    }
    Some(PathBuf::from(dir).join(file_name(std::process::id())))
}

/// The journal file's name for a compositor with process id `pid`.
pub fn file_name(pid: u32) -> String {
    format!("testshell-journal-{pid}.log")
}

/// Appends a line to the journal and its file.
pub fn push(line: String) {
    with(|journal| {
        let path = journal.file.get_or_insert_with(file_path).clone();
        if let Some(path) = path
            && let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
        {
            let _ = writeln!(file, "{line}");
        }
        journal.lines.push(line);
        if journal.lines.len() > MAX_LINES {
            let excess = journal.lines.len() - MAX_LINES;
            journal.lines.drain(..excess);
            journal.dropped_lines += excess;
        }
    });
}

/// The journal's lines that start with `prefix` (all lines for an empty
/// prefix).
pub fn lines(prefix: &str) -> Vec<String> {
    with(|journal| {
        journal
            .lines
            .iter()
            .filter(|line| line.starts_with(prefix))
            .cloned()
            .collect()
    })
}

/// Forgets the lines and the consumed keys (the counters and the known
/// windows stay).
pub fn clear() {
    with(|journal| {
        journal.lines.clear();
        journal.dropped_lines = 0;
        journal.consume_keys.clear();
    });
}

/// Whether the shell consumes `keycode`.
pub fn consumes(keycode: u32) -> bool {
    with(|journal| journal.consume_keys.contains(&keycode))
}
