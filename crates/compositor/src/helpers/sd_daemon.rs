// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `sd_notify` is the generic `$NOTIFY_SOCKET` datagram (docs/CONVENTIONS.md, section 14): a plain AF_UNIX datagram socket through rustix, no systemd library. Errors are returned as negative errno values.
// Unsetting `$NOTIFY_SOCKET` goes through `std::env::remove_var`, which is unsafe in edition 2024: the caller guarantees no other thread reads the environment at that moment.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use rustix::fs::{Access, AtFlags, CWD, accessat};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};

pub fn sd_booted() -> i32 {
    match accessat(
        CWD,
        "/run/systemd/system/",
        Access::EXISTS,
        AtFlags::SYMLINK_NOFOLLOW,
    ) {
        Ok(()) => 1,
        Err(Errno::NOENT) => 0,
        Err(e) => -e.raw_os_error(),
    }
}

const ENV_VAR: &str = "NOTIFY_SOCKET";

///
/// # Safety
///
/// With `unset_environment`, no other thread may read or write the process
/// environment during the call (`unsetenv`).
pub unsafe fn sd_notify(unset_environment: bool, state: &str) -> i32 {
    let fd = match socket_with(
        AddressFamily::UNIX,
        SocketType::DGRAM,
        SocketFlags::CLOEXEC,
        None,
    ) {
        Ok(fd) => fd,
        Err(e) => return -e.raw_os_error(),
    };

    // Cleanup on every return path: unset the variable and close the socket.
    struct Cleanup {
        unset_environment: bool,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if self.unset_environment {
                // SAFETY: guaranteed by the caller of `sd_notify`.
                unsafe { std::env::remove_var(ENV_VAR) };
            }
        }
    }
    let _cleanup = Cleanup { unset_environment };

    let Some(addr) = std::env::var_os(ENV_VAR) else {
        return 0;
    };

    // `strnlen(addr, sizeof(sun_path) - 1)`: at most 107 bytes of the address.
    let mut bytes = addr.as_bytes().to_vec();
    if let Some(nul) = bytes.iter().position(|b| *b == 0) {
        bytes.truncate(nul);
    }
    bytes.truncate(107);

    // A leading '@' becomes NUL and the socket connects with the full
    // `sizeof(struct sockaddr_un)`, so an abstract name is the rest of the
    // zero-padded `sun_path`.
    let unix_addr = if bytes.first() == Some(&b'@') {
        let mut name = bytes[1..].to_vec();
        name.resize(107, 0);
        SocketAddrUnix::new_abstract_name(&name)
    } else {
        SocketAddrUnix::new(OsStr::from_bytes(&bytes))
    };
    let unix_addr = match unix_addr {
        Ok(a) => a,
        Err(e) => return -e.raw_os_error(),
    };

    if let Err(e) = connect(&fd, &unix_addr) {
        return -e.raw_os_error();
    }

    // arbitrary value which seems to be enough for s-d messages
    let state_bytes = state.as_bytes();
    let state_len = state_bytes
        .iter()
        .take(128)
        .position(|b| *b == 0)
        .unwrap_or(state_bytes.len().min(128));
    match rustix::io::write(&fd, &state_bytes[..state_len]) {
        Ok(n) if n == state_len => 1,
        // A short write is reported as 0, "not sent".
        Ok(_) => 0,
        Err(e) => -e.raw_os_error(),
    }
}
