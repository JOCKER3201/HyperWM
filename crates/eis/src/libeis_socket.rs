// Ported from libei 1.6.0 (MIT):
//   src/libeis-socket.c
// See LICENSES/libei-MIT.txt.
//
// PORT: only the Linux `SO_PEERCRED` branch of the credentials lookup exists (`Client::socket_pid`).
// PORT: the listener socket is created close-on-exec as well.

use crate::libeis::{Backend, Eis};
use crate::libeis_client::Client;
use crate::util_sources::Source;
use rustix::fs::{FlockOperation, Mode, OFlags, chmod, flock, open, unlink};
use rustix::io::Errno;
use rustix::net::{
    AddressFamily, SocketAddrUnix, SocketFlags, SocketType, accept_with, bind, listen, socket_with,
};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::rc::Rc;

/// The socket backend (`struct eis_socket`): a listening Unix socket plus its lock file.
pub(crate) struct EisSocket {
    listener: Source,
    socketpath: String,
    lockpath: String,
    // Held for the flock, released on drop.
    _lockfd: OwnedFd,
}

impl Drop for EisSocket {
    fn drop(&mut self) {
        self.listener.remove();
        let _ = unlink(self.lockpath.as_str());
        let _ = unlink(self.socketpath.as_str());
    }
}

impl Eis {
    /// `eis_setup_backend_socket()`: listens on a Unix socket. A relative path is relative to
    /// `$XDG_RUNTIME_DIR`; a `.lock` file next to the socket guards against a second server.
    pub fn setup_backend_socket(&self, socketpath: &str) -> Result<(), Errno> {
        let eis = &self.0;
        if eis.backend.borrow().is_some() || socketpath.is_empty() {
            log_bug_client!(
                eis,
                "setup_backend_socket: a backend is already set up or the path is empty"
            );
            return Err(Errno::INVAL);
        }

        let path = if socketpath.starts_with('/') {
            socketpath.to_owned()
        } else {
            let xdg = std::env::var_os("XDG_RUNTIME_DIR").ok_or(Errno::NOTDIR)?;
            format!("{}/{}", xdg.to_string_lossy(), socketpath)
        };

        // Create a lockfile first, if that succeeds but the real socket path exists
        // it's a leftover from an unclean shutdown and we can remove the old
        // socket file.
        let lockfile = format!("{path}.lock");
        let lockfd = open(
            lockfile.as_str(),
            OFlags::CREATE | OFlags::CLOEXEC | OFlags::RDWR,
            Mode::RUSR | Mode::WUSR,
        )
        .and_then(|fd| flock(&fd, FlockOperation::NonBlockingLockExclusive).map(|()| fd))
        .inspect_err(|_| {
            log_error!(
                eis,
                "Failed to create lockfile {lockfile}, is another EIS running?"
            )
        })?;

        match std::fs::symlink_metadata(Path::new(&path)) {
            Ok(meta) => {
                use std::os::unix::fs::FileTypeExt;
                if meta.file_type().is_socket() {
                    let _ = unlink(path.as_str());
                } else {
                    log_error!(eis, "Socket path {path} exists but is not a socket");
                    return Err(Errno::EXIST);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                log_error!(eis, "Failed to stat socket path {path} ({e})");
                return Err(e.raw_os_error().map_or(Errno::IO, Errno::from_raw_os_error));
            }
        }

        // Lockfile succeeded and path is unlinked (if it existed), let's set up the socket
        let addr = SocketAddrUnix::new(path.as_str()).map_err(|_| Errno::INVAL)?;
        let sockfd = socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
            None,
        )?;
        bind(&sockfd, &addr)?;
        // Restrict socket to owner-only access regardless of umask.
        // PORT: upstream calls fchmod() on the socket fd, which does not touch the socket file on
        // PORT: Linux (the mode comes from the umask); chmod() on the path does.
        chmod(path.as_str(), Mode::RUSR | Mode::WUSR)?;
        listen(&sockfd, 2)?;

        let weak = Rc::downgrade(eis);
        let accept_fd = sockfd
            .try_clone()
            .map_err(|e| e.raw_os_error().map_or(Errno::IO, Errno::from_raw_os_error))?;
        let listener = eis.sink.add_source(sockfd, move || {
            let Some(eis) = weak.upgrade() else { return };
            log_debug!(eis, "New client connection waiting");
            let Ok(fd) = accept_with(&accept_fd, SocketFlags::NONBLOCK | SocketFlags::CLOEXEC)
            else {
                return;
            };
            // On failure the fd is closed when it drops.
            let _ = Client::new(&eis, fd);
        })?;

        *eis.backend.borrow_mut() = Some(Backend::Socket(EisSocket {
            listener,
            socketpath: path,
            lockpath: lockfile,
            _lockfd: lockfd,
        }));
        Ok(())
    }
}
