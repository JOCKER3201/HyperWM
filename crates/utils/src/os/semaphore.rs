// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The descriptor is a `FileDescriptor`, closed (releasing the lock) on drop.

use std::ffi::CString;
use std::os::fd::RawFd;

use super::file_descriptor::FileDescriptor;

/// This is a named flock, Scoped, RAII.
pub struct Semaphore {
    fd: FileDescriptor,
}

impl Semaphore {
    pub fn new(name: &str) -> Self {
        let mut s = Self {
            fd: FileDescriptor::new(),
        };

        let Ok(shm_name) = CString::new(format!("/hyperwm_{name}")) else {
            return s;
        };
        // SAFETY: `shm_name` is a valid NUL-terminated string.
        let raw: RawFd = unsafe {
            libc::shm_open(
                shm_name.as_ptr(),
                libc::O_CREAT | libc::O_RDWR | libc::O_CLOEXEC,
                0o600,
            )
        };
        // SAFETY: `raw` is -1 or a fresh descriptor nobody else owns.
        s.fd = unsafe { FileDescriptor::from_raw(raw) };

        if !s.fd.is_valid() {
            return s;
        }

        // SAFETY: flock on a descriptor we own.
        while unsafe { libc::flock(s.fd.get(), libc::LOCK_EX) } == -1 {
            if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                s.fd.reset();
                return s;
            }
        }

        s
    }
}
