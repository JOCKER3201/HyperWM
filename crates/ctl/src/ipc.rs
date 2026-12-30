// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// `send` and `IpcError` are the request/reply exchange of `request()` without its printing, so that HyperDE (docs/PICTURE.md, section "hyperctl and start-hyperwm") and the tests call the same code; `IpcError::exit_code` and its `Display` give the exit codes and log lines of the command line.
// A socket path longer than 107 bytes (`sun_path` minus the terminator) is cut to 107 bytes by `connect`.

//! The wire exchange with a socket of an instance: connect, write the
//! request, read the reply until the server closes.

use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use rustix::net::{AddressFamily, SocketAddrUnix, SocketType, sockopt};

/// The size of one read.
pub const BUFFER_SIZE: usize = 8192;

/// The receive timeout of a request (`SO_RCVTIMEO`, 5 s).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest socket path: `sun_path` minus the terminating NUL.
const MAX_SOCKET_PATH: usize = 107;

/// Why an exchange with the request socket failed; the codes are the exit
/// codes of a request.
#[derive(Debug)]
pub enum IpcError {
    /// `socket()` failed (1).
    Socket(io::Error),
    /// The receive timeout could not be set (2).
    Timeout(io::Error),
    /// `HYPERWM_INSTANCE_SIGNATURE` is empty (3).
    NoInstance,
    /// `connect()` failed (4).
    Connect {
        /// The socket path.
        path: String,
        /// The error.
        error: io::Error,
    },
    /// The request could not be written (5).
    Write(io::Error),
    /// The reply could not be read (6); `timed_out` when the server did not
    /// answer in time.
    Read {
        /// The server did not answer within the timeout.
        timed_out: bool,
        /// The error.
        error: io::Error,
    },
}

impl IpcError {
    /// The exit code of a request that fails this way.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Socket(_) => 1,
            Self::Timeout(_) => 2,
            Self::NoInstance => 3,
            Self::Connect { .. } => 4,
            Self::Write(_) => 5,
            Self::Read { .. } => 6,
        }
    }

    /// The line(s) logged for this failure (a timeout logs two).
    pub fn log_lines(&self) -> Vec<String> {
        match self {
            Self::Socket(_) => vec!["Couldn't open a socket (1)".into()],
            Self::Timeout(_) => vec!["Couldn't set socket timeout (2)".into()],
            Self::NoInstance => {
                vec!["HYPERWM_INSTANCE_SIGNATURE was not set! (Is HyperWM running?) (3)".into()]
            }
            Self::Connect { path, .. } => vec![format!("Couldn't connect to {path}. (4)")],
            Self::Write(_) => vec!["Couldn't write (5)".into()],
            Self::Read { timed_out, .. } => {
                let mut lines = Vec::new();
                if *timed_out {
                    lines.push("HyperWM IPC didn't respond in time\n".to_string());
                }
                lines.push("Couldn't read (6)".to_string());
                lines
            }
        }
    }
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.log_lines().join("\n"))
    }
}

impl std::error::Error for IpcError {}

/// A new stream socket of the Unix domain.
pub fn new_stream_socket() -> io::Result<OwnedFd> {
    rustix::net::socket(AddressFamily::UNIX, SocketType::STREAM, None).map_err(io::Error::from)
}

/// Sets the receive timeout of the socket (`SO_RCVTIMEO`).
pub fn set_receive_timeout(socket: &OwnedFd, timeout: Duration) -> io::Result<()> {
    sockopt::set_socket_timeout(socket, sockopt::Timeout::Recv, Some(timeout))
        .map_err(io::Error::from)
}

/// Connects to the Unix socket at `path`, cut to 107 bytes (the room in
/// `sun_path`).
pub fn connect(socket: &OwnedFd, path: &OsStr) -> io::Result<()> {
    let bytes = path.as_bytes();
    let cut = &bytes[..bytes.len().min(MAX_SOCKET_PATH)];
    let address = SocketAddrUnix::new(cut).map_err(io::Error::from)?;
    rustix::net::connect(socket, &address).map_err(io::Error::from)
}

/// Writes all of `data`, retrying on `EINTR`.
pub fn write_all(stream: &mut impl Write, data: &[u8]) -> bool {
    stream.write_all(data).is_ok()
}

/// Whether a read failed because the receive timeout ran out
/// (`EWOULDBLOCK`).
pub fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// The `strerror` text of an I/O error, without the " (os error N)" Rust
/// appends.
pub fn strerror(error: &io::Error) -> String {
    let text = error.to_string();
    match (error.raw_os_error(), text.rfind(" (os error ")) {
        (Some(_), Some(at)) => text[..at].to_string(),
        _ => text,
    }
}

/// Reads until the server closes the connection ("this handles partial
/// writes on the server side under high load").
pub fn read_to_end(stream: &mut impl Read) -> Result<Vec<u8>, IpcError> {
    let mut reply = Vec::new();
    let mut buffer = [0u8; BUFFER_SIZE];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return Ok(reply),
            Ok(n) => reply.extend_from_slice(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(IpcError::Read {
                    timed_out: is_timeout(&error),
                    error,
                });
            }
        }
    }
}

/// One complete exchange: connects to `socket_path`, writes `request` and
/// reads the reply until the server closes the connection. `timeout` is the
/// receive timeout (`REQUEST_TIMEOUT` for a request).
pub fn send(
    socket_path: &Path,
    request: &[u8],
    timeout: Option<Duration>,
) -> Result<Vec<u8>, IpcError> {
    let socket = new_stream_socket().map_err(IpcError::Socket)?;
    if let Some(timeout) = timeout {
        set_receive_timeout(&socket, timeout).map_err(IpcError::Timeout)?;
    }
    connect(&socket, socket_path.as_os_str()).map_err(|error| IpcError::Connect {
        path: socket_path.display().to_string(),
        error,
    })?;
    let mut stream = UnixStream::from(socket);
    stream.write_all(request).map_err(IpcError::Write)?;
    read_to_end(&mut stream)
}
