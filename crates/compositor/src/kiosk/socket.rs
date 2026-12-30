// HyperWM: the Wayland socket of each kiosk output
// (docs/KIOSK.md section 4). BSD-3-Clause, as the rest of the compositor.
//
// Owner (fleet Picture and tools): unit kiosk; docs/PICTURE.md section
// "Kiosk".
//
// The socket is `kiosk-<connector>` in the runtime directory, with a lock
// file beside it as libwayland's `wl_display_add_socket` keeps one (an
// exclusive `flock` held while the socket lives, so that a stale socket file
// of a crashed compositor can be replaced and a live one is never taken
// over). The compositor listens on it itself and creates the clients that
// connect, as `protocols/security_context.rs` does for sandboxed clients, so
// that it can record which kiosk output each client belongs to.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hyperwm_wayland_server::{EventLoop, EventSource, FdMask};

use crate::log;

/// The prefix of a kiosk socket's name.
pub const SOCKET_PREFIX: &str = "kiosk-";

/// The socket's name for `connector`: `kiosk-<connector>`. Characters a file
/// name or a `WAYLAND_DISPLAY` value should not carry (a path separator, a
/// space, anything outside ASCII letters, digits and `-_.`) become `_`.
pub fn socket_name(connector: &str) -> String {
    let clean: String = connector
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{SOCKET_PREFIX}{clean}")
}

/// A listening socket of a kiosk output. Dropping it stops the listening and
/// removes the socket and its lock file.
pub struct KioskSocket {
    name: String,
    path: PathBuf,
    lock_path: PathBuf,
    /// Holds the `flock`; closed (released) after the files are removed.
    _lock: OwnedFd,
    _listener: Rc<OwnedFd>,
    source: Option<EventSource>,
}

impl KioskSocket {
    /// Listens on `<dir>/<name>`; `on_client` gets every accepted connection.
    pub fn open(
        event_loop: &EventLoop,
        dir: &Path,
        name: &str,
        on_client: impl Fn(OwnedFd) + 'static,
    ) -> io::Result<KioskSocket> {
        let path = dir.join(name);
        let lock_path = dir.join(format!("{name}.lock"));

        let lock: OwnedFd = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)?
            .into();
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).map_err(
            |e| {
                if e == rustix::io::Errno::WOULDBLOCK {
                    io::Error::new(
                        io::ErrorKind::AddrInUse,
                        format!("{} is in use by another process", lock_path.display()),
                    )
                } else {
                    io::Error::from(e)
                }
            },
        )?;

        // we hold the lock: a socket file that is still there is stale
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            use std::os::unix::fs::FileTypeExt;
            if meta.file_type().is_socket() {
                std::fs::remove_file(&path)?;
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} exists and is not a socket", path.display()),
                ));
            }
        }

        let listener = rustix::net::socket_with(
            rustix::net::AddressFamily::UNIX,
            rustix::net::SocketType::STREAM,
            rustix::net::SocketFlags::CLOEXEC | rustix::net::SocketFlags::NONBLOCK,
            None,
        )?;
        let address = rustix::net::SocketAddrUnix::new(&path)?;
        rustix::net::bind(&listener, &address)?;
        rustix::net::listen(&listener, 128)?;

        let listener = Rc::new(listener);
        let accept_on = listener.clone();
        let source = event_loop.add_fd(listener.as_fd(), FdMask::READABLE, move |_fd, _mask| {
            loop {
                match rustix::net::accept_with(&*accept_on, rustix::net::SocketFlags::CLOEXEC) {
                    Ok(client) => on_client(client),
                    Err(rustix::io::Errno::WOULDBLOCK) => break,
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(e) => {
                        log!(Err, "kiosk socket: accept failed: {}", e);
                        break;
                    }
                }
            }
            0
        })?;

        Ok(KioskSocket {
            name: name.to_string(),
            path,
            lock_path,
            _lock: lock,
            _listener: listener,
            source: Some(source),
        })
    }

    /// The socket's name, the `WAYLAND_DISPLAY` of its clients.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The socket's path.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for KioskSocket {
    fn drop(&mut self) {
        if let Some(source) = self.source.take() {
            source.remove();
        }
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_prefixed_and_cleaned() {
        assert_eq!(socket_name("HDMI-A-2"), "kiosk-HDMI-A-2");
        assert_eq!(socket_name("DP 1/x"), "kiosk-DP_1_x");
        assert_eq!(socket_name("eDP-1"), "kiosk-eDP-1");
    }
}
