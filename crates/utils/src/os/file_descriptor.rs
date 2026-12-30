// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The descriptor is an `Option<OwnedFd>` (docs/CONVENTIONS.md section 9); `get()`
// reports -1 when invalid. `from_raw` is unsafe (it takes ownership of an
// arbitrary integer); `From<OwnedFd>` is the safe constructor. Moving is a Rust
// move, so a descriptor cannot be assigned to itself. The flags of `duplicate`
// (`F_DUPFD_CLOEXEC` by default) are written at the call sites. The static
// `is_readable_fd`/`is_closed_fd` take a raw descriptor.

use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};

#[derive(Default)]
pub struct FileDescriptor {
    fd: Option<OwnedFd>,
}

impl FileDescriptor {
    pub fn new() -> Self {
        Self { fd: None }
    }

    /// Takes ownership of `fd`; -1 is an invalid descriptor.
    ///
    /// # Safety
    /// `fd` must be -1 or an open descriptor that nothing else owns.
    pub unsafe fn from_raw(fd: RawFd) -> Self {
        if fd == -1 {
            return Self { fd: None };
        }
        // SAFETY: the caller guarantees `fd` is open and exclusively owned.
        Self {
            fd: Some(unsafe { OwnedFd::from_raw_fd(fd) }),
        }
    }

    pub fn is_valid(&self) -> bool {
        self.fd.is_some()
    }

    pub fn get(&self) -> RawFd {
        self.fd.as_ref().map_or(-1, |fd| fd.as_raw_fd())
    }

    pub fn get_flags(&self) -> i32 {
        // SAFETY: plain fcntl on an integer; an invalid fd just fails with EBADF.
        unsafe { libc::fcntl(self.get(), libc::F_GETFD) }
    }

    pub fn set_flags(&mut self, flags: i32) -> bool {
        // SAFETY: plain fcntl on an integer; an invalid fd just fails with EBADF.
        unsafe { libc::fcntl(self.get(), libc::F_SETFD, flags) != -1 }
    }

    pub fn take(&mut self) -> RawFd {
        self.fd.take().map_or(-1, |fd| fd.into_raw_fd())
    }

    pub fn reset(&mut self) {
        self.fd = None;
    }

    pub fn duplicate(&self, flags: i32) -> FileDescriptor {
        if self.fd.is_none() {
            return FileDescriptor::new();
        }

        // SAFETY: plain fcntl; the result is a new descriptor owned by the new object.
        let new_fd = unsafe { libc::fcntl(self.get(), flags, 0) };
        // SAFETY: `new_fd` is -1 or a fresh descriptor nobody else owns.
        unsafe { FileDescriptor::from_raw(new_fd) }
    }

    pub fn is_readable(&self) -> bool {
        Self::is_readable_fd(self.get())
    }

    pub fn is_closed(&self) -> bool {
        Self::is_closed_fd(self.get())
    }

    pub fn is_closed_fd(fd: RawFd) -> bool {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };

        // SAFETY: `pfd` is a valid pollfd for the duration of the call.
        if unsafe { libc::poll(&mut pfd, 1, 0) } < 0 {
            return true;
        }

        (pfd.revents & (libc::POLLHUP | libc::POLLERR)) != 0
    }

    pub fn is_readable_fd(fd: RawFd) -> bool {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };

        // SAFETY: `pfd` is a valid pollfd for the duration of the call.
        unsafe { libc::poll(&mut pfd, 1, 0) > 0 && (pfd.revents & libc::POLLIN) != 0 }
    }
}

impl PartialEq for FileDescriptor {
    fn eq(&self, rhs: &Self) -> bool {
        self.get() == rhs.get()
    }
}

impl From<OwnedFd> for FileDescriptor {
    fn from(fd: OwnedFd) -> Self {
        Self { fd: Some(fd) }
    }
}
