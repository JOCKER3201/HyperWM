// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Waiting for the compositor and the test at the same time.

use std::io;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use crate::{StdinLines, Wl, poll_fds};

/// Which sources have something to read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ready {
    /// The Wayland socket is readable (or hung up).
    pub wayland: bool,
    /// Standard input is readable (or at end of file).
    pub stdin: bool,
}

/// Polls the Wayland socket and, when given and not at end of file, standard
/// input, for at most `timeout` (`None` waits forever).
pub fn wait_ready(
    wl: &Wl,
    stdin: Option<&StdinLines>,
    timeout: Option<Duration>,
) -> io::Result<Ready> {
    let mut fds = vec![libc::pollfd {
        fd: wl.fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    let watch_stdin = stdin.filter(|s| !s.is_eof());
    if let Some(s) = watch_stdin {
        fds.push(libc::pollfd {
            fd: s.fd(),
            events: libc::POLLIN,
            revents: 0,
        });
    }
    poll_fds(&mut fds, timeout)?;
    Ok(Ready {
        wayland: fds[0].revents != 0,
        stdin: fds.get(1).is_some_and(|f| f.revents != 0),
    })
}

/// What a callback of [`run_loop`] decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Keep running.
    Continue,
    /// Stop the loop; [`run_loop`] returns this exit code.
    Quit(i32),
}

/// The main loop of a test client. Waits for the Wayland socket and standard
/// input; events are dispatched (and `after_events` runs once per batch), each
/// complete input line is passed to `on_line`. Returns `Ok(Some(code))` when a
/// callback asked to quit, `Ok(None)` when `deadline` passed (call again to
/// continue), and an error when the compositor hung up or reported a protocol
/// error. `after_events` also runs once before the first wait, because events
/// dispatched earlier (for instance during a round trip) leave the socket idle
/// and would otherwise never be noticed.
pub fn run_loop(
    wl: &Wl,
    stdin: &mut StdinLines,
    deadline: Option<Instant>,
    mut on_line: impl FnMut(&str) -> Flow,
    mut after_events: impl FnMut() -> Flow,
) -> io::Result<Option<i32>> {
    if let Flow::Quit(code) = after_events() {
        return Ok(Some(code));
    }
    loop {
        let timeout = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if timeout.is_some_and(|t| t.is_zero()) {
            return Ok(None);
        }
        let ready = wait_ready(wl, Some(stdin), timeout)?;
        if ready.wayland {
            wl.pump()?;
            if let Flow::Quit(code) = after_events() {
                return Ok(Some(code));
            }
        }
        if ready.stdin {
            for line in stdin.read_lines()? {
                if let Flow::Quit(code) = on_line(&line) {
                    return Ok(Some(code));
                }
            }
        }
    }
}
