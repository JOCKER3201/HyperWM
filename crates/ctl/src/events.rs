// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A client of the event socket (`.socket2.sock`): HyperDE talks to both sockets of the instance through this crate (docs/PICTURE.md, section "hyperctl and start-hyperwm"). The format is one `name>>data` line per event.

//! A client of the event socket of an instance.

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::environment::Environment;
use crate::ipc::{self, BUFFER_SIZE};

/// One event: the line `name>>data`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The name before the first `>>`.
    pub name: String,
    /// What follows the first `>>` (empty without one).
    pub data: String,
}

impl Event {
    /// Splits a line at its first `>>`.
    pub fn parse(line: &str) -> Self {
        match line.split_once(">>") {
            Some((name, data)) => Self {
                name: name.to_string(),
                data: data.to_string(),
            },
            None => Self {
                name: line.to_string(),
                data: String::new(),
            },
        }
    }
}

/// A connection to `.socket2.sock`.
pub struct EventStream {
    stream: UnixStream,
    pending: Vec<u8>,
}

impl EventStream {
    /// Connects to the event socket at `path`.
    pub fn connect(path: &Path) -> io::Result<Self> {
        let socket = ipc::new_stream_socket()?;
        ipc::connect(&socket, path.as_os_str())?;
        Ok(Self {
            stream: UnixStream::from(socket),
            pending: Vec::new(),
        })
    }

    /// Connects to the event socket of the instance with `signature`.
    pub fn connect_instance(env: &Environment, signature: &std::ffi::OsStr) -> io::Result<Self> {
        let path = env.instance_path(signature, ".socket2.sock");
        Self::connect(Path::new(&path))
    }

    /// The longest `read_event` waits for data (`None`: for ever).
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(timeout)
    }

    /// The next event; `Ok(None)` when the server closed the connection.
    /// A read timeout is the error `WouldBlock` (or `TimedOut`).
    pub fn read_event(&mut self) -> io::Result<Option<Event>> {
        loop {
            if let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line[..end]);
                return Ok(Some(Event::parse(&line)));
            }

            let mut buffer = [0u8; BUFFER_SIZE];
            match self.stream.read(&mut buffer) {
                Ok(0) => return Ok(None),
                Ok(n) => self.pending.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}
