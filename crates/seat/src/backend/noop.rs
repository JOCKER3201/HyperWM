// Ported from seatd 0.9.3 (MIT):
//   libseat/backend/noop.c
// See LICENSES/seatd-MIT.txt.
//
// PORT: `calloc` plus `destroy` is `Rc` plus `Drop` on the socket pair

//! The noop backend: opens devices directly, with the privileges the process
//! already has.

use std::cell::Cell;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::rc::{Rc, Weak};

use rustix::event::PollFlags;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType};

use super::poll_one;
use crate::libseat::{Libseat, Result, SeatImpl, SeatListener};
use crate::log::log_error;

/// `struct backend_noop`.
struct BackendNoop {
    seat_listener: SeatListener,
    self_: Weak<BackendNoop>,

    initial_setup: Cell<bool>,
    sockets: (OwnedFd, OwnedFd),
}

impl BackendNoop {
    fn as_libseat(&self) -> Libseat {
        Libseat::new(
            self.self_
                .upgrade()
                .expect("backend is alive while dispatching"),
        )
    }
}

impl SeatImpl for BackendNoop {
    fn close_seat(&self) -> Result<()> {
        // The socket pair closes when the last handle drops.
        Ok(())
    }

    fn disable_seat(&self) -> Result<()> {
        Ok(())
    }

    fn seat_name(&self) -> &str {
        "seat0"
    }

    fn open_device(&self, path: &Path) -> Result<(i32, OwnedFd)> {
        let tmpfd = match rustix::fs::open(
            path,
            OFlags::RDWR | OFlags::NOCTTY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(e) => {
                log_error!("Failed to open device: {}", e);
                return Err(e);
            }
        };

        Ok((tmpfd.as_raw_fd(), tmpfd))
    }

    fn close_device(&self, _device_id: i32) -> Result<()> {
        Ok(())
    }

    fn switch_session(&self, s: i32) -> Result<()> {
        log_error!("No-op backend cannot switch to session {}", s);
        Err(Errno::PERM) // PORT: upstream returns -1 without setting errno; the caller sees whatever errno was left
    }

    fn get_fd(&self) -> Result<RawFd> {
        Ok(self.sockets.0.as_raw_fd())
    }

    fn dispatch(&self, timeout: i32) -> Result<usize> {
        if self.initial_setup.get() {
            self.initial_setup.set(false);
            (self.seat_listener.enable_seat.clone())(&self.as_libseat());
        }

        match poll_one(self.sockets.0.as_fd(), PollFlags::IN, timeout) {
            Ok(_) => {}
            Err(Errno::AGAIN | Errno::INTR) => return Ok(0),
            Err(e) => return Err(e),
        }

        Ok(0)
    }
}

/// `noop_open_seat`.
pub fn open_seat(listener: SeatListener) -> Result<Libseat> {
    let sockets = match rustix::net::socketpair(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    ) {
        Ok(sockets) => sockets,
        Err(e) => {
            log_error!("socketpair() failed: {}", e);
            return Err(e);
        }
    };

    let backend = Rc::new_cyclic(|self_| BackendNoop {
        seat_listener: listener,
        self_: self_.clone(),
        initial_setup: Cell::new(true),
        sockets,
    });
    Ok(Libseat::new(backend))
}
