// Ported from libei 1.6.0 (MIT):
//   src/libeis-fd.c
// See LICENSES/libei-MIT.txt.

use crate::libeis::{Backend, Eis};
use crate::libeis_client::Client;
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
use std::os::fd::OwnedFd;

/// The fd backend: clients are added with [`Eis::backend_fd_add_client`] (`struct eis_fd`).
pub(crate) struct EisFd;

impl Eis {
    /// `eis_setup_backend_fd()`
    pub fn setup_backend_fd(&self) -> Result<(), Errno> {
        if self.0.backend.borrow().is_some() {
            log_bug_client!(self.0, "setup_backend_fd: a backend is already set up");
            return Err(Errno::BUSY);
        }
        *self.0.backend.borrow_mut() = Some(Backend::Fd(EisFd));
        Ok(())
    }

    /// `eis_backend_fd_add_client()`: creates a socketpair, adds one end as a new client and
    /// returns the other end, to be handed to the ei client.
    pub fn backend_fd_add_client(&self) -> Result<OwnedFd, Errno> {
        if self.0.backend.borrow().is_none() {
            log_bug_client!(self.0, "backend_fd_add_client: no backend set up");
            return Err(Errno::INVAL);
        }
        let (server, client_end) = socketpair(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
            None,
        )?;
        match Client::new(&self.0, server) {
            Some(_client) => Ok(client_end),
            None => Err(Errno::NOMEM),
        }
    }
}
