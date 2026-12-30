// HyperWM (lineedit). The editing
// keys follow the common emacs-style bindings (Ctrl-A/E/B/F/K/U/W/Y/T/D/L/R,
// Alt-B/F/D, history with Ctrl-P/N and the arrow keys, Tab completion); the
// output is built from ECMA-48 sequences: CUU/CUD/CUF/CUB (`CSI n A..D`),
// ED (`CSI J`) and EL (`CSI K`), CR, and the pending-wrap rule of VT100
// terminals for lines that fill the last column.

//! The editing state machine: buffer, cursor, keys, history navigation and
//! redraw.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::time::Duration;

use crate::completion::{Completer, Completion, filename_completer};
use crate::history::History;
use crate::keys::{Key, KeyDecoder};
use crate::terminal::{ByteRead, Console, StdioConsole, StreamConsole, Tty};
use crate::width::char_width;

/// What one read produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadResult {
    /// A line was entered (without the newline).
    Line(String),
    /// End of input (Ctrl-D on an empty line, or EOF).
    Eof,
    /// Ctrl-C: the line was abandoned.
    Interrupted,
}

/// How long a lone ESC waits for the rest of a sequence.
const ESCAPE_TIMEOUT: Duration = Duration::from_millis(250);
/// The number of undo snapshots kept per line.
const UNDO_LIMIT: usize = 256;

/// A line editor over an input and an output.
pub struct LineEditor {
    console: Box<dyn Console>,
    history: History,
    completer: Option<Completer>,
    decoder: KeyDecoder,
    pending: VecDeque<Key>,
    kill_buffer: Vec<char>,
    last_search: String,
    width: Option<usize>,
}

impl LineEditor {
    /// An editor on injected input and output. The input bytes are decoded as
    /// key presses (as a terminal in raw mode would deliver them) and the
    /// output receives the editing escape sequences; no terminal is touched.
    /// The width is 80 columns until [`LineEditor::set_width`].
    pub fn new<R: Read + 'static, W: Write + 'static>(input: R, output: W) -> Self {
        Self::with_console(Box::new(StreamConsole::interactive(input, output)))
    }

    /// An editor on injected input and output that reads plain lines: no
    /// key decoding, no escape sequences, no prompt (what [`LineEditor::stdio`]
    /// does when standard input is not a terminal).
    pub fn plain<R: Read + 'static, W: Write + 'static>(input: R, output: W) -> Self {
        Self::with_console(Box::new(StreamConsole::plain(input, output)))
    }

    /// An editor on a terminal, with file name completion.
    pub fn from_tty(tty: Tty) -> Self {
        let mut editor = Self::with_console(Box::new(tty));
        editor.completer = Some(Box::new(filename_completer));
        editor
    }

    /// An editor on any [`Console`].
    pub fn with_console(console: Box<dyn Console>) -> Self {
        Self {
            console,
            history: History::new(),
            completer: None,
            decoder: KeyDecoder::new(),
            pending: VecDeque::new(),
            kill_buffer: Vec::new(),
            last_search: String::new(),
            width: None,
        }
    }

    /// The editor behind `readline`: a raw-mode terminal editor with file
    /// name completion when standard input is a terminal (and `TERM` is not
    /// `dumb` or unset), plain line input otherwise.
    pub fn stdio() -> Self {
        let smart_term = std::env::var_os("TERM").is_some_and(|t| !t.is_empty() && t != "dumb");
        match Tty::stdio() {
            Some(tty) if smart_term => Self::from_tty(tty),
            Some(_) => Self::with_console(Box::new(StdioConsole::new(true))),
            None => Self::with_console(Box::new(StdioConsole::new(false))),
        }
    }

    /// Fixes the width in columns instead of asking the terminal (`None`
    /// asks again).
    pub fn set_width(&mut self, width: Option<usize>) {
        self.width = width;
    }

    /// The history.
    pub fn history(&self) -> &History {
        &self.history
    }

    /// The history, mutable (`add` is readline's `add_history`).
    pub fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }

    /// Replaces the history.
    pub fn set_history(&mut self, history: History) {
        self.history = history;
    }

    /// Takes the history out of the editor, leaving an empty one.
    pub fn take_history(&mut self) -> History {
        std::mem::take(&mut self.history)
    }

    /// Installs the function Tab calls; `None` removes it (Tab then rings the
    /// bell).
    pub fn set_completer(&mut self, completer: Option<Completer>) {
        self.completer = completer;
    }

    /// Reads one line. On a terminal the line is edited with the keys of the
    /// module documentation and the terminal is returned to its previous
    /// mode on every path out of this call; otherwise a plain line is read.
    /// Terminal and I/O failures are errors.
    pub fn read_line(&mut self, prompt: &str) -> io::Result<ReadResult> {
        if !self.console.is_interactive() {
            return self.read_plain(prompt);
        }
        self.console.enter_raw()?;
        self.history.reset_position();
        // The terminal is restored on every way out: normal return, error and
        // panic (the panic is resumed after the restore).
        let outcome = catch_unwind(AssertUnwindSafe(|| self.edit(prompt)));
        self.console.leave_raw();
        match outcome {
            Ok(result) => result,
            Err(panic) => resume_unwind(panic),
        }
    }

    fn read_plain(&mut self, prompt: &str) -> io::Result<ReadResult> {
        if self.console.prompt_in_plain_mode() {
            let prompt = Prompt::parse(prompt);
            let mut text = prompt.head.clone();
            text.push_str(&prompt.tail);
            self.console.write_all(text.as_bytes())?;
            self.console.flush()?;
        }
        let mut bytes = Vec::new();
        if self.console.read_plain_line(&mut bytes)? == 0 {
            return Ok(ReadResult::Eof);
        }
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
        }
        Ok(ReadResult::Line(
            String::from_utf8_lossy(&bytes).into_owned(),
        ))
    }

    fn current_width(&mut self) -> usize {
        self.width.unwrap_or_else(|| self.console.width()).max(2)
    }

    fn next_key(&mut self) -> io::Result<Option<Key>> {
        loop {
            if let Some(key) = self.pending.pop_front() {
                return Ok(Some(key));
            }
            let timeout = self.decoder.is_escape_pending().then_some(ESCAPE_TIMEOUT);
            let mut keys = Vec::new();
            match self.console.read_byte(timeout)? {
                ByteRead::Byte(b) => self.decoder.feed(b, &mut keys),
                ByteRead::Timeout => self.decoder.flush(&mut keys),
                ByteRead::Eof => {
                    self.decoder.flush(&mut keys);
                    if keys.is_empty() {
                        return Ok(None);
                    }
                }
            }
            self.pending.extend(keys);
        }
    }

    fn flush_out(&mut self, st: &mut State) -> io::Result<()> {
        if !st.out.is_empty() {
            self.console.write_all(&st.out)?;
            st.out.clear();
        }
        self.console.flush()
    }

    fn edit(&mut self, prompt: &str) -> io::Result<ReadResult> {
        let width = self.current_width();
        let mut st = State::new(Prompt::parse(prompt), width);
        st.out.extend_from_slice(st.prompt.head.as_bytes());
        render(&mut st, Redraw::Fresh);
        self.flush_out(&mut st)?;
        loop {
            let Some(key) = self.next_key()? else {
                // End of input: an unfinished line is accepted, like a
                // newline, and an empty one ends the input.
                self.leave_search(&mut st);
                let result = if st.buf.is_empty() {
                    ReadResult::Eof
                } else {
                    ReadResult::Line(st.line())
                };
                finish_line(&mut st, b"\r\n");
                self.flush_out(&mut st)?;
                return Ok(result);
            };
            st.width = self.current_width();
            let prev = std::mem::replace(&mut st.last, Last::Other);
            let done = self.handle_key(&mut st, key, prev)?;
            self.flush_out(&mut st)?;
            if let Some(result) = done {
                return Ok(result);
            }
        }
    }

    fn handle_key(
        &mut self,
        st: &mut State,
        key: Key,
        prev: Last,
    ) -> io::Result<Option<ReadResult>> {
        if st.search.is_some() && self.search_key(st, key) {
            return Ok(None);
        }
        match key {
            Key::Char(c) => self.insert_char(st, c, prev),
            Key::Enter => {
                let line = st.line();
                finish_line(st, b"\r\n");
                self.history.reset_position();
                return Ok(Some(ReadResult::Line(line)));
            }
            Key::Ctrl('c') => {
                finish_line(st, b"^C\r\n");
                self.history.reset_position();
                return Ok(Some(ReadResult::Interrupted));
            }
            Key::Ctrl('d') if st.buf.is_empty() => {
                finish_line(st, b"\r\n");
                return Ok(Some(ReadResult::Eof));
            }
            Key::Ctrl('d') | Key::Delete => {
                if st.cur < st.buf.len() {
                    push_undo(st);
                    st.buf.remove(st.cur);
                    render(st, Redraw::Relative);
                } else {
                    beep(st);
                }
            }
            Key::Backspace => self.backspace(st),
            Key::Left | Key::Ctrl('b') => {
                if st.cur > 0 {
                    move_to(st, st.cur - 1);
                } else {
                    beep(st);
                }
            }
            Key::Right | Key::Ctrl('f') => {
                if st.cur < st.buf.len() {
                    move_to(st, st.cur + 1);
                } else {
                    beep(st);
                }
            }
            Key::Home | Key::Ctrl('a') => move_to(st, 0),
            Key::End | Key::Ctrl('e') => move_to(st, st.buf.len()),
            Key::CtrlLeft | Key::Alt('b') => move_to(st, backward_word(&st.buf, st.cur)),
            Key::CtrlRight | Key::Alt('f') => move_to(st, forward_word(&st.buf, st.cur)),
            Key::Ctrl('k') => self.kill(st, st.cur, st.buf.len(), false, prev),
            Key::Ctrl('u') => self.kill(st, 0, st.cur, true, prev),
            Key::Ctrl('w') => self.kill(st, unix_word_start(&st.buf, st.cur), st.cur, true, prev),
            Key::Alt('d') | Key::CtrlDelete => {
                self.kill(st, st.cur, forward_word(&st.buf, st.cur), false, prev)
            }
            Key::AltBackspace => self.kill(st, backward_word(&st.buf, st.cur), st.cur, true, prev),
            Key::Ctrl('y') => self.yank(st),
            Key::Ctrl('t') => transpose(st),
            Key::Ctrl('_') => undo(st),
            Key::Ctrl('l') => {
                st.out.extend_from_slice(b"\x1b[H\x1b[2J");
                render(st, Redraw::Fresh);
            }
            Key::Ctrl('z') => {
                if self.console.suspend()? {
                    render(st, Redraw::Fresh);
                }
            }
            Key::Up | Key::Ctrl('p') => self.history_previous(st),
            Key::Down | Key::Ctrl('n') => self.history_next(st),
            Key::Alt('<') | Key::PageUp => self.history_first(st),
            Key::Alt('>') | Key::PageDown => self.history_last(st),
            Key::Tab => self.complete(st, prev),
            Key::Ctrl('r') => self.start_search(st),
            _ => {}
        }
        Ok(None)
    }

    // --- editing --------------------------------------------------------

    fn insert_char(&mut self, st: &mut State, c: char, prev: Last) {
        if c.is_control() {
            return;
        }
        if prev != Last::Insert {
            push_undo(st);
        }
        st.last = Last::Insert;
        st.buf.insert(st.cur, c);
        st.cur += 1;
        if st.cur == st.buf.len() {
            // Appending without a wrap: just print the character.
            let w = glyph_width(c);
            let end = layout_to(st, st.buf.len());
            if end.col < st.width
                && end
                    == (Pos {
                        row: st.row,
                        col: st.col + w,
                    })
            {
                push_display(&mut st.out, c);
                st.col += w;
                return;
            }
        }
        render(st, Redraw::Relative);
    }

    fn backspace(&mut self, st: &mut State) {
        if st.cur == 0 {
            beep(st);
            return;
        }
        push_undo(st);
        let removed = st.buf.remove(st.cur - 1);
        st.cur -= 1;
        let w = glyph_width(removed);
        if st.cur == st.buf.len()
            && w > 0
            && st.col >= w
            && end_pos(st)
                == (Pos {
                    row: st.row,
                    col: st.col - w,
                })
        {
            // Deleting the last character on its row: back up and erase.
            csi(&mut st.out, w, b'D');
            st.out.extend_from_slice(b"\x1b[K");
            st.col -= w;
        } else {
            render(st, Redraw::Relative);
        }
    }

    fn kill(&mut self, st: &mut State, start: usize, end: usize, backward: bool, prev: Last) {
        if start >= end {
            beep(st);
            return;
        }
        push_undo(st);
        let killed: Vec<char> = st.buf.drain(start..end).collect();
        if prev == Last::Kill {
            if backward {
                let mut joined = killed;
                joined.extend_from_slice(&self.kill_buffer);
                self.kill_buffer = joined;
            } else {
                self.kill_buffer.extend(killed);
            }
        } else {
            self.kill_buffer = killed;
        }
        st.cur = start;
        st.last = Last::Kill;
        render(st, Redraw::Relative);
    }

    fn yank(&mut self, st: &mut State) {
        if self.kill_buffer.is_empty() {
            beep(st);
            return;
        }
        push_undo(st);
        let at = st.cur;
        st.buf.splice(at..at, self.kill_buffer.iter().copied());
        st.cur += self.kill_buffer.len();
        render(st, Redraw::Relative);
    }

    // --- history --------------------------------------------------------

    fn show_history_line(&mut self, st: &mut State, text: &str) {
        st.buf = text.chars().collect();
        st.cur = st.buf.len();
        st.undo.clear();
        render(st, Redraw::Relative);
    }

    fn history_previous(&mut self, st: &mut State) {
        let was_at_end = self.history.is_at_end();
        match self.history.older().map(str::to_owned) {
            Some(entry) => {
                if was_at_end {
                    st.draft = Some(st.buf.clone());
                }
                self.show_history_line(st, &entry);
            }
            None => beep(st),
        }
    }

    fn history_next(&mut self, st: &mut State) {
        if self.history.is_at_end() {
            beep(st);
            return;
        }
        match self.history.newer().map(str::to_owned) {
            Some(entry) => self.show_history_line(st, &entry),
            None => {
                let draft: String = st.draft.take().unwrap_or_default().into_iter().collect();
                self.show_history_line(st, &draft);
            }
        }
    }

    fn history_first(&mut self, st: &mut State) {
        let was_at_end = self.history.is_at_end();
        match self.history.first().map(str::to_owned) {
            Some(entry) => {
                if was_at_end {
                    st.draft = Some(st.buf.clone());
                }
                self.show_history_line(st, &entry);
            }
            None => beep(st),
        }
    }

    fn history_last(&mut self, st: &mut State) {
        if self.history.is_at_end() {
            beep(st);
            return;
        }
        self.history.reset_position();
        let draft: String = st.draft.take().unwrap_or_default().into_iter().collect();
        self.show_history_line(st, &draft);
    }

    // --- incremental search -----------------------------------------------

    fn start_search(&mut self, st: &mut State) {
        let search = Search {
            query: String::new(),
            index: None,
            failed: false,
            saved_buf: st.buf.clone(),
            saved_cur: st.cur,
            saved_prompt: st.prompt.clone(),
        };
        st.prompt = search.prompt();
        st.search = Some(search);
        render(st, Redraw::Relative);
    }

    /// Leaves the search mode keeping the matched line. Returns true when it
    /// was active.
    fn leave_search(&mut self, st: &mut State) -> bool {
        let Some(search) = st.search.take() else {
            return false;
        };
        if !search.query.is_empty() {
            self.last_search = search.query;
        }
        st.prompt = search.saved_prompt;
        st.undo.clear();
        render(st, Redraw::Relative);
        true
    }

    fn run_search(&mut self, st: &mut State, end: usize) {
        let Some(search) = st.search.as_mut() else {
            return;
        };
        if search.query.is_empty() {
            search.index = None;
            search.failed = false;
            st.buf = search.saved_buf.clone();
            st.cur = search.saved_cur;
        } else if let Some((index, offset)) = self.history.search_backward(&search.query, end) {
            search.index = Some(index);
            search.failed = false;
            st.buf = self
                .history
                .get(index)
                .unwrap_or_default()
                .chars()
                .collect();
            st.cur = offset;
        } else {
            search.failed = true;
        }
        st.prompt = search.prompt();
        render(st, Redraw::Relative);
    }

    /// Handles a key while searching. True when the key was consumed; false
    /// when the search ended and the key must be handled normally.
    fn search_key(&mut self, st: &mut State, key: Key) -> bool {
        let history_len = self.history.len();
        let (current_end, older_end) = match st.search.as_ref() {
            Some(search) => (
                search.index.map_or(history_len, |i| i + 1),
                search.index.unwrap_or(history_len),
            ),
            None => return false,
        };
        match key {
            Key::Char(c) if !c.is_control() => {
                if let Some(search) = st.search.as_mut() {
                    search.query.push(c);
                }
                self.run_search(st, current_end);
            }
            Key::Backspace => {
                if let Some(search) = st.search.as_mut() {
                    search.query.pop();
                }
                self.run_search(st, current_end);
            }
            Key::Ctrl('r') => {
                let mut end = older_end;
                if let Some(search) = st.search.as_mut()
                    && search.query.is_empty()
                {
                    search.query.clone_from(&self.last_search);
                    end = history_len;
                }
                self.run_search(st, end);
            }
            Key::Ctrl('g') => {
                let saved = st
                    .search
                    .as_ref()
                    .map(|s| (s.saved_buf.clone(), s.saved_cur));
                self.leave_search(st);
                if let Some((buf, cur)) = saved {
                    st.buf = buf;
                    st.cur = cur;
                    render(st, Redraw::Relative);
                }
            }
            Key::Escape => {
                self.leave_search(st);
            }
            _ => {
                self.leave_search(st);
                return false;
            }
        }
        true
    }

    // --- completion -----------------------------------------------------

    fn complete(&mut self, st: &mut State, prev: Last) {
        let Some(completer) = self.completer.as_mut() else {
            beep(st);
            return;
        };
        let line = st.line();
        let cursor_byte: usize = st.buf[..st.cur].iter().map(|c| c.len_utf8()).sum();
        let Completion {
            start,
            candidates,
            labels,
        } = completer(&line, cursor_byte);
        let use_labels = labels.len() == candidates.len();
        let mut pairs: Vec<(String, String)> = candidates
            .into_iter()
            .enumerate()
            .map(|(i, cand)| {
                let label = if use_labels {
                    labels[i].clone()
                } else {
                    cand.clone()
                };
                (cand, label)
            })
            .collect();
        pairs.sort();
        pairs.dedup_by(|a, b| a.0 == b.0);
        if pairs.is_empty() || start > cursor_byte || !line.is_char_boundary(start) {
            beep(st);
            return;
        }
        let start_char = line[..start].chars().count();
        let typed: Vec<char> = st.buf[start_char..st.cur].to_vec();

        if pairs.len() == 1 {
            let mut text = pairs[0].0.clone();
            if !text.ends_with('/') {
                text.push(' ');
            }
            replace_range(st, start_char, &text);
            return;
        }
        let prefix = common_prefix(pairs.iter().map(|p| p.0.as_str()));
        let prefix_chars: Vec<char> = prefix.chars().collect();
        if prefix_chars != typed && prefix_chars.len() >= typed.len() {
            replace_range(st, start_char, &prefix);
            st.last = Last::Tab;
        } else if prev == Last::Tab {
            list_candidates(st, &pairs);
        } else {
            beep(st);
            st.last = Last::Tab;
        }
    }
}

// --- state ---------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Last {
    Other,
    Insert,
    Kill,
    Tab,
}

#[derive(Clone, Debug)]
struct Prompt {
    /// Everything before the last newline, written once.
    head: String,
    /// The last line of the prompt, redrawn with the buffer, with the
    /// non-printing markers removed.
    tail: String,
    /// The cell widths of the printable characters of `tail`.
    widths: Vec<usize>,
}

impl Prompt {
    /// Splits the prompt at its last newline and measures the last line:
    /// ESC sequences and the span between `\x01` and `\x02` (readline's
    /// non-printing markers, removed from the output) take no width.
    fn parse(prompt: &str) -> Self {
        let (head, tail_raw) = match prompt.rfind('\n') {
            Some(i) => (&prompt[..=i], &prompt[i + 1..]),
            None => ("", prompt),
        };
        let strip = |s: &str| s.replace(['\x01', '\x02'], "");
        let head = strip(head).replace('\n', "\r\n");
        let mut tail = String::new();
        let mut widths = Vec::new();
        let mut hidden = false;
        let mut chars = tail_raw.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\x01' => hidden = true,
                '\x02' => hidden = false,
                '\x1b' => {
                    tail.push(c);
                    if chars.peek() == Some(&'[') {
                        tail.extend(chars.next());
                        while let Some(&p) = chars.peek() {
                            tail.push(p);
                            chars.next();
                            if ('\x40'..='\x7e').contains(&p) {
                                break;
                            }
                        }
                    }
                }
                _ => {
                    tail.push(c);
                    if !hidden && !c.is_control() {
                        let w = char_width(c);
                        if w > 0 {
                            widths.push(w);
                        }
                    }
                }
            }
        }
        Self { head, tail, widths }
    }
}

struct Search {
    query: String,
    index: Option<usize>,
    failed: bool,
    saved_buf: Vec<char>,
    saved_cur: usize,
    saved_prompt: Prompt,
}

impl Search {
    fn prompt(&self) -> Prompt {
        let label = if self.failed {
            "(failed reverse-i-search)"
        } else {
            "(reverse-i-search)"
        };
        Prompt::parse(&format!("{label}`{}': ", self.query))
    }
}

struct State {
    prompt: Prompt,
    buf: Vec<char>,
    cur: usize,
    /// The physical cursor position relative to the first row of the prompt.
    row: usize,
    col: usize,
    width: usize,
    /// The line being typed when history navigation began.
    draft: Option<Vec<char>>,
    undo: Vec<(Vec<char>, usize)>,
    last: Last,
    search: Option<Search>,
    out: Vec<u8>,
}

impl State {
    fn new(prompt: Prompt, width: usize) -> Self {
        Self {
            prompt,
            buf: Vec::new(),
            cur: 0,
            row: 0,
            col: 0,
            width,
            draft: None,
            undo: Vec::new(),
            last: Last::Other,
            search: None,
            out: Vec::new(),
        }
    }

    fn line(&self) -> String {
        self.buf.iter().collect()
    }
}

fn push_undo(st: &mut State) {
    if st.undo.len() == UNDO_LIMIT {
        st.undo.remove(0);
    }
    st.undo.push((st.buf.clone(), st.cur));
}

fn undo(st: &mut State) {
    match st.undo.pop() {
        Some((buf, cur)) => {
            st.buf = buf;
            st.cur = cur;
            render(st, Redraw::Relative);
        }
        None => beep(st),
    }
}

fn beep(st: &mut State) {
    st.out.push(0x07);
}

fn transpose(st: &mut State) {
    let len = st.buf.len();
    if st.cur == 0 || len < 2 {
        beep(st);
        return;
    }
    push_undo(st);
    if st.cur == len {
        st.buf.swap(len - 2, len - 1);
    } else {
        st.buf.swap(st.cur - 1, st.cur);
        st.cur += 1;
    }
    render(st, Redraw::Relative);
}

/// Replaces the text from character `start` to the cursor with `text`.
fn replace_range(st: &mut State, start: usize, text: &str) {
    push_undo(st);
    let replacement: Vec<char> = text.chars().collect();
    let len = replacement.len();
    st.buf.splice(start..st.cur, replacement);
    st.cur = start + len;
    render(st, Redraw::Relative);
}

fn common_prefix<'a>(mut items: impl Iterator<Item = &'a str>) -> String {
    let Some(first) = items.next() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for item in items {
        let common = prefix
            .iter()
            .zip(item.chars())
            .take_while(|(a, b)| **a == *b)
            .count();
        prefix.truncate(common);
    }
    prefix.into_iter().collect()
}

/// Prints the candidates in columns (sorted down the columns) below the line
/// and redraws the prompt after them.
fn list_candidates(st: &mut State, pairs: &[(String, String)]) {
    let end = end_pos(st);
    let from = Pos {
        row: st.row,
        col: st.col,
    };
    move_cursor(&mut st.out, from, end);
    st.out.extend_from_slice(b"\r\n");
    let label_width = |s: &str| s.chars().map(|c| cells(c).1).sum::<usize>();
    let widest = pairs.iter().map(|p| label_width(&p.1)).max().unwrap_or(0);
    let column_width = widest + 2;
    let columns = (st.width / column_width).max(1);
    let rows = pairs.len().div_ceil(columns);
    for r in 0..rows {
        for c in 0..columns {
            let i = c * rows + r;
            let Some(pair) = pairs.get(i) else {
                break;
            };
            st.out.extend_from_slice(pair.1.as_bytes());
            if (c + 1) * rows + r < pairs.len() {
                let pad = column_width - label_width(&pair.1);
                st.out.extend(std::iter::repeat_n(b' ', pad));
            }
        }
        st.out.extend_from_slice(b"\r\n");
    }
    render(st, Redraw::Fresh);
}

// --- words ---------------------------------------------------------------

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

fn backward_word(buf: &[char], cur: usize) -> usize {
    let mut i = cur;
    while i > 0 && !is_word(buf[i - 1]) {
        i -= 1;
    }
    while i > 0 && is_word(buf[i - 1]) {
        i -= 1;
    }
    i
}

fn forward_word(buf: &[char], cur: usize) -> usize {
    let mut i = cur;
    while i < buf.len() && !is_word(buf[i]) {
        i += 1;
    }
    while i < buf.len() && is_word(buf[i]) {
        i += 1;
    }
    i
}

fn unix_word_start(buf: &[char], cur: usize) -> usize {
    let mut i = cur;
    while i > 0 && buf[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !buf[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

// --- screen layout and drawing ---------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pos {
    row: usize,
    col: usize,
}

/// How a character is shown: control characters as `^X` (two cells), others
/// as themselves with their cell width.
fn cells(c: char) -> ([(char, usize); 2], usize) {
    match c {
        '\0'..='\x1f' => ([('^', 1), (char::from(c as u8 + 64), 1)], 2),
        '\x7f' => ([('^', 1), ('?', 1)], 2),
        '\u{80}'..='\u{9f}' => ([('?', 1), ('\0', 0)], 1),
        _ => ([(c, char_width(c)), ('\0', 0)], 1),
    }
}

fn glyph_width(c: char) -> usize {
    let (cs, n) = cells(c);
    cs[..n].iter().map(|cell| cell.1).sum()
}

fn push_display(out: &mut Vec<u8>, c: char) {
    let (cs, n) = cells(c);
    let mut utf8 = [0u8; 4];
    for cell in &cs[..n] {
        out.extend_from_slice(cell.0.encode_utf8(&mut utf8).as_bytes());
    }
}

/// Advances the position past a cell of width `w`, wrapping first when the
/// cell does not fit. The column may become `width` (the pending-wrap state).
fn advance(mut p: Pos, w: usize, width: usize) -> Pos {
    if w == 0 {
        return p;
    }
    if p.col + w > width {
        p.row += 1;
        p.col = 0;
    }
    p.col += w;
    p
}

/// Resolves the pending-wrap state: the position where the next cell goes.
fn settle(p: Pos, width: usize) -> Pos {
    if p.col >= width {
        Pos {
            row: p.row + 1,
            col: 0,
        }
    } else {
        p
    }
}

/// The unsettled position after the prompt and the first `n` buffer
/// characters.
fn layout_to(st: &State, n: usize) -> Pos {
    let mut p = Pos { row: 0, col: 0 };
    for &w in &st.prompt.widths {
        p = advance(p, w, st.width);
    }
    for &c in &st.buf[..n] {
        let (cs, k) = cells(c);
        for cell in &cs[..k] {
            p = advance(p, cell.1, st.width);
        }
    }
    p
}

fn end_pos(st: &State) -> Pos {
    settle(layout_to(st, st.buf.len()), st.width)
}

/// Where the cursor belongs for `st.cur`.
fn cursor_pos(st: &State) -> Pos {
    let mut p = layout_to(st, st.cur);
    if let Some(&next) = st.buf.get(st.cur) {
        let first = cells(next).0[0].1;
        if first > 0 && p.col + first > st.width {
            p = Pos {
                row: p.row + 1,
                col: 0,
            };
        }
    }
    settle(p, st.width)
}

/// Appends `CSI n final` (the parameter is left out for 1).
fn csi(out: &mut Vec<u8>, n: usize, final_byte: u8) {
    out.extend_from_slice(b"\x1b[");
    if n != 1 {
        out.extend_from_slice(n.to_string().as_bytes());
    }
    out.push(final_byte);
}

/// Moves the cursor from `from` to `to` on screen.
fn move_cursor(out: &mut Vec<u8>, from: Pos, to: Pos) {
    if from == to {
        return;
    }
    if from.row == to.row {
        if to.col > from.col {
            csi(out, to.col - from.col, b'C');
        } else {
            csi(out, from.col - to.col, b'D');
        }
        return;
    }
    if to.row < from.row {
        csi(out, from.row - to.row, b'A');
    } else {
        csi(out, to.row - from.row, b'B');
    }
    out.push(b'\r');
    if to.col > 0 {
        csi(out, to.col, b'C');
    }
}

/// Moves the cursor within the buffer.
fn move_to(st: &mut State, new_cur: usize) {
    st.cur = new_cur;
    let target = cursor_pos(st);
    let from = Pos {
        row: st.row,
        col: st.col,
    };
    move_cursor(&mut st.out, from, target);
    st.row = target.row;
    st.col = target.col;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Redraw {
    /// Erase the rows the line occupies and draw it again.
    Relative,
    /// Draw at the current position (the start of a read, or after the
    /// screen was cleared or the cursor left the line).
    Fresh,
}

/// Draws the prompt and the buffer and puts the cursor where it belongs.
fn render(st: &mut State, mode: Redraw) {
    if mode == Redraw::Relative {
        if st.row > 0 {
            csi(&mut st.out, st.row, b'A');
        }
        st.out.extend_from_slice(b"\r\x1b[J");
    }
    let tail = st.prompt.tail.clone();
    st.out.extend_from_slice(tail.as_bytes());
    for i in 0..st.buf.len() {
        let c = st.buf[i];
        push_display(&mut st.out, c);
    }
    let raw_end = layout_to(st, st.buf.len());
    if raw_end.col == st.width {
        // The last column is filled: force the wrap the terminal postponed
        // (a space written in the pending state lands on the next row).
        st.out.extend_from_slice(b" \r");
    }
    let end = settle(raw_end, st.width);
    let target = cursor_pos(st);
    move_cursor(&mut st.out, end, target);
    st.row = target.row;
    st.col = target.col;
}

/// Moves the cursor to the end of the line and appends `suffix`.
fn finish_line(st: &mut State, suffix: &[u8]) {
    let end = end_pos(st);
    let from = Pos {
        row: st.row,
        col: st.col,
    };
    move_cursor(&mut st.out, from, end);
    st.row = end.row;
    st.col = end.col;
    st.out.extend_from_slice(suffix);
}
