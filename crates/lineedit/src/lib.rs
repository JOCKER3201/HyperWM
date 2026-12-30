// HyperWM: the line editor that
// replaces GNU readline (GPL, never read) in hyperctl's interactive REPL
// (which needs `readline` and `add_history`).
// Written from the terminal interfaces it uses: termios raw mode, the
// ECMA-48 / VT100 control sequences for cursor movement and line erase,
// and the common emacs-style editing keys.

//! A small line editor with history.
//!
//! [`readline`] and [`add_history`] mirror the two readline calls hyperctl
//! makes. [`LineEditor`] is the editor behind them, with input and output
//! injectable for tests (no terminal is touched). On a non-terminal input
//! the editor reads plain lines.
//!
//! # Editing keys
//!
//! | Keys | Action |
//! |---|---|
//! | printable characters | insert at the cursor |
//! | Enter | accept the line |
//! | Backspace, Ctrl-H | delete the character before the cursor |
//! | Delete, Ctrl-D | delete the character at the cursor; Ctrl-D on an empty line ends the input |
//! | Left, Ctrl-B / Right, Ctrl-F | move one character |
//! | Home, Ctrl-A / End, Ctrl-E | start / end of the line |
//! | Ctrl-Left, Alt-B / Ctrl-Right, Alt-F | move one word |
//! | Ctrl-K / Ctrl-U | kill to the end / start of the line |
//! | Ctrl-W / Alt-Backspace | kill the word before the cursor (blank-delimited / alphanumeric) |
//! | Alt-D, Ctrl-Delete | kill the word after the cursor |
//! | Ctrl-Y | yank the last kill |
//! | Ctrl-T | transpose the characters around the cursor |
//! | Ctrl-_ | undo |
//! | Up, Ctrl-P / Down, Ctrl-N | previous / next history entry |
//! | Alt-<, PageUp / Alt->, PageDown | oldest history entry / the line being typed |
//! | Ctrl-R | incremental reverse history search (Ctrl-R again: older match, Ctrl-G: abort) |
//! | Tab | complete (twice: list the candidates) |
//! | Ctrl-L | clear the screen |
//! | Ctrl-C | abandon the line |
//! | Ctrl-Z | suspend the process |

pub mod completion;
pub mod editor;
pub mod history;
pub mod keys;
pub mod signals;
pub mod terminal;
pub mod width;

use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub use completion::{Completer, Completion, filename_completer, filename_completer_in};
pub use editor::{LineEditor, ReadResult};
pub use history::History;
pub use keys::{Key, KeyDecoder};
pub use terminal::{ByteRead, Console, StdioConsole, StreamConsole, Tty};

static HISTORY: Mutex<History> = Mutex::new(History::new_const());
static READLINE: Mutex<()> = Mutex::new(());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `readline(prompt)`: reads one line from the terminal (or stdin), `None`
/// at end of input.
///
/// On a terminal the line is edited in raw mode (see the module
/// documentation for the keys) and the terminal is restored before this
/// returns, also if the editing panics. Ctrl-C restores the terminal and
/// then raises `SIGINT` on the process, as readline does (the default action
/// ends the process); if the signal is handled or ignored the abandoned line
/// is returned empty. Without a terminal on standard input one plain line is
/// read and the prompt is not written.
pub fn readline(prompt: &str) -> Option<String> {
    // PORT: GNU readline completes file names with Tab by default; so does this editor (`filename_completer`).
    // PORT: without a terminal readline still prints the prompt; here the prompt is written only for a terminal (a dumb one included), so piped input gives clean output.
    // PORT: readline restores the terminal on SIGINT/SIGTERM/SIGHUP/SIGQUIT through signal handlers; so does `Tty::stdio` (module `signals`): for the duration of the editing it replaces the default action of those four signals with a handler that restores the terminal, sets the default action back and raises the signal again, so the process still dies of it. The C library's `signal` is looked up with libloading (`dlopen(NULL)`) because rustix offers no `sigaction` without its libc-implementer `runtime` module; a static executable without a dynamic loader gets no handlers (the terminal is then still restored on return, error, panic, Ctrl-C and Ctrl-Z). A signal the program ignores or handles itself is left alone, and SIGTSTP from outside is not handled (Ctrl-Z, the key, is: `Console::suspend`).
    let _serialized = lock(&READLINE);
    let mut editor = LineEditor::stdio();
    editor.set_history(lock(&HISTORY).clone());
    let result = editor.read_line(prompt);
    drop(editor);
    match result {
        Ok(ReadResult::Line(line)) => Some(line),
        Ok(ReadResult::Eof) | Err(_) => None,
        Ok(ReadResult::Interrupted) => {
            let _ = rustix::process::kill_process(
                rustix::process::getpid(),
                rustix::process::Signal::INT,
            );
            Some(String::new())
        }
    }
}

/// `add_history(line)`: adds a line to the process-wide history used by
/// [`readline`].
pub fn add_history(line: &str) {
    lock(&HISTORY).add(line);
}

/// Removes every entry of the process-wide history (readline's
/// `clear_history`).
pub fn clear_history() {
    lock(&HISTORY).clear();
}

/// Limits the process-wide history to `max_len` entries (`None` removes the
/// limit); readline's `stifle_history` / `unstifle_history`.
pub fn stifle_history(max_len: Option<usize>) {
    lock(&HISTORY).set_max_len(max_len);
}

/// Replaces the process-wide history with the contents of the history file
/// at `path` (readline's `read_history`).
pub fn read_history(path: &Path) -> io::Result<()> {
    lock(&HISTORY).load_from(path)
}

/// Writes the process-wide history to the history file at `path`
/// (readline's `write_history`).
pub fn write_history(path: &Path) -> io::Result<()> {
    lock(&HISTORY).save_to(path)
}
