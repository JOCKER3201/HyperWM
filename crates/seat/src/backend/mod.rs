// HyperWM (the shared poll helper);
// the backends below are ported from seatd 0.9.3 (MIT), see their headers.

//! The libseat backends (`libseat/backend/`).

use std::os::fd::BorrowedFd;

use rustix::event::{PollFd, PollFlags};
use rustix::io::Errno;
use rustix::time::Timespec;

pub mod logind;
pub mod noop;
pub mod seatd;

/// `poll(2)` on one fd with a millisecond timeout (negative means infinite).
/// Returns the reported events.
pub(crate) fn poll_one(
    fd: BorrowedFd<'_>,
    events: PollFlags,
    timeout_ms: i32,
) -> Result<PollFlags, Errno> {
    let mut fds = [PollFd::new(&fd, events)];
    let timeout = (timeout_ms >= 0).then(|| Timespec {
        tv_sec: (timeout_ms / 1000) as _,
        tv_nsec: ((timeout_ms % 1000) * 1_000_000) as _,
    });
    rustix::event::poll(&mut fds, timeout.as_ref())?;
    Ok(fds[0].revents())
}
