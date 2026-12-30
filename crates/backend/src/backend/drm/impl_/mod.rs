//! The atomic and legacy modesetting implementations.
//!
//! The helpers below are shared by both implementations and the commit code
//! of the DRM backend.

pub mod atomic;
pub mod legacy;

use std::io;
use std::os::fd::{BorrowedFd, RawFd};

use hyperwm_utils::memory::Wp;

use crate::output::output::{InternalState, OutputMode};
use crate::utils::shared::borrow_fd;

/// `strerror(errno)` of an error returned by a hyperwm-drm call (the text
/// without std's `(os error N)` suffix).
pub(crate) fn strerror(err: &io::Error) -> String {
    let text = err.to_string();
    match text.rfind(" (os error ") {
        Some(at) => text[..at].to_string(),
        None => text,
    }
}

/// The positive errno of an error returned by a hyperwm-drm call (`EIO` when
/// the error carries none).
pub(crate) fn errno_of(err: &io::Error) -> i32 {
    err.raw_os_error()
        .unwrap_or(rustix::io::Errno::IO.raw_os_error())
}

/// A raw `int` fd as a borrow for hyperwm-drm; a negative fd fails
/// with `EBADF`, as the C call would.
pub(crate) fn fd_or_ebadf<'a>(fd: RawFd) -> io::Result<BorrowedFd<'a>> {
    borrow_fd(fd)
        .ok_or_else(|| io::Error::from_raw_os_error(rustix::io::Errno::BADF.raw_os_error()))
}

/// `STATE.mode ? STATE.mode : STATE.customMode` (a weak pointer, as the
/// conditional expression's common type is `WP`).
pub(crate) fn state_mode(state: &InternalState) -> Wp<OutputMode> {
    if state.mode.valid() {
        state.mode.clone()
    } else {
        state.custom_mode.downgrade()
    }
}
