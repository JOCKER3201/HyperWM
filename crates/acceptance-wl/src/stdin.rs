// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The command channel from the test: lines on standard input.

use std::io;

/// A line reader on standard input that never blocks when used with
/// [`crate::wait_ready`]: poll first, then call [`StdinLines::read_lines`]
/// once. End of file is remembered; the owner keeps running, because clients
/// started by the compositor itself (for example from a key binding) have no
/// controlling pipe.
#[derive(Default)]
pub struct StdinLines {
    pending: Vec<u8>,
    eof: bool,
}

impl StdinLines {
    /// A reader for file descriptor 0.
    pub fn new() -> StdinLines {
        StdinLines::default()
    }

    /// The descriptor to poll.
    pub fn fd(&self) -> i32 {
        0
    }

    /// Whether the end of input was seen.
    pub fn is_eof(&self) -> bool {
        self.eof
    }

    /// Reads what is available (one `read`, which does not block after a
    /// readable poll) and returns the complete lines, without line ends and
    /// without empty lines. A partial last line at end of file counts as a
    /// line.
    pub fn read_lines(&mut self) -> io::Result<Vec<String>> {
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: `buf` is a valid writable buffer of the given length.
            let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                match err.kind() {
                    io::ErrorKind::Interrupted => continue,
                    io::ErrorKind::WouldBlock => return Ok(Vec::new()),
                    _ => return Err(err),
                }
            }
            if n == 0 {
                self.eof = true;
            } else {
                self.pending.extend_from_slice(&buf[..n as usize]);
            }
            break;
        }
        let mut lines = Vec::new();
        while let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            push_line(&mut lines, &line);
        }
        if self.eof && !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            push_line(&mut lines, &rest);
        }
        Ok(lines)
    }
}

fn push_line(lines: &mut Vec<String>, raw: &[u8]) {
    let text = String::from_utf8_lossy(raw);
    let text = text.trim_end_matches(['\n', '\r']);
    if !text.trim().is_empty() {
        lines.push(text.to_owned());
    }
}
