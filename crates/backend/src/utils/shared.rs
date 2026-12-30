// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The assertion and trace macros are `backend_rassert!`, `backend_assert!` and
// `backend_trace!` (exported at the crate root).
// A fatal assertion is `std::process::abort()`.
// HyperWM additions used across the crate: `SteadyTimePoint`, `steady_now`,
// `borrow_fd`.

//! Environment switches, assertions and small helpers shared by the backend.

use std::os::fd::{BorrowedFd, RawFd};
use std::sync::OnceLock;
use std::time::Duration;

/// `env_enabled`: whether `env` is set to `1`.
pub fn env_enabled(env: &str) -> bool {
    std::env::var_os(env).is_some_and(|v| v == "1")
}

/// `env_explicitly_disabled`: whether `env` is set to `0`.
pub fn env_explicitly_disabled(env: &str) -> bool {
    std::env::var_os(env).is_some_and(|v| v == "0")
}

/// `is_trace`: `HYPERWM_BACKEND_TRACE=1`, read once.
pub fn is_trace() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| env_enabled("HYPERWM_BACKEND_TRACE"))
}

/// A point on the steady clock: the time since the CLOCK_MONOTONIC epoch, as in
/// hyperwm-utils.
pub type SteadyTimePoint = Duration;

pub fn steady_now() -> SteadyTimePoint {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

/// Borrows a raw fd that the caller keeps open for the duration of the use,
/// for passing raw `int` fds to hyperwm-drm. Returns `None` for a negative fd
/// (passing `-1` on would fail with `EBADF`).
pub fn borrow_fd<'a>(fd: RawFd) -> Option<BorrowedFd<'a>> {
    if fd < 0 {
        return None;
    }
    // SAFETY: the backend owns every fd it passes here (session devices,
    // allocator and lease fds) and keeps it open while it is used.
    Some(unsafe { BorrowedFd::borrow_raw(fd) })
}

/// `RASSERT(expr, reason, ...)`: prints the reason with its location and aborts.
#[macro_export]
macro_rules! backend_rassert {
    ($expr:expr, $($reason:tt)+) => {
        if !($expr) {
            println!(
                "\n==========================================================================================\nASSERTION FAILED! \n\n{}\n\nat: line {} in {}",
                format!($($reason)+),
                line!(),
                file!().rsplit('/').next().unwrap_or(file!())
            );
            println!("[backend] Assertion failed!");
            ::std::process::abort();
        }
    };
}

/// `ASSERT(expr)`: `RASSERT(expr, "?")`.
#[macro_export]
macro_rules! backend_assert {
    ($expr:expr) => {
        $crate::backend_rassert!($expr, "?")
    };
}

/// Runs the statements only when `HYPERWM_BACKEND_TRACE=1`.
#[macro_export]
macro_rules! backend_trace {
    ($($body:tt)*) => {
        if $crate::utils::shared::is_trace() {
            $($body)*
        }
    };
}
