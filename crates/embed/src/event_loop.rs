// HyperWM: the compositor's event loop as the shell
// uses it (contract 1.5). Plugins run on the compositor's thread
// and add their sources to its wl_event_loop directly; the shell's services
// (D-Bus connections, PipeWire, inotify, timers) need the same, because the
// shell has no thread or loop of its own once it is embedded.

//! File descriptors and timers on the compositor's event loop.
//!
//! The shell runs on the compositor's thread and never blocks it, so its own
//! event sources run on the compositor's event loop (contract 1.5):
//!
//! - [`crate::Host::watch_fd`] calls a callback when a file descriptor is
//!   readable or writable (as `wl_event_loop_add_fd`), until
//!   [`crate::Host::unwatch_fd`]; [`crate::Host::update_fd_watch`] changes
//!   what it waits for;
//! - [`crate::Host::add_timer`] calls a callback once at a point in time
//!   (`CLOCK_MONOTONIC`), until it fired or [`crate::Host::remove_timer`]
//!   removed it; a deadline in the past fires on the next loop iteration, so
//!   a timer at [`std::time::Duration::ZERO`] is an idle callback.
//!
//! The callbacks are calls into the shell: they run on the compositor's
//! thread under `catch_unwind` (a panic counts as a panic of the shell), never
//! while another call into the shell runs, and events they cause are queued
//! until they return. Watches and timers go with the shell object: a
//! restarted shell adds its own again. The host does not own the watched
//! descriptors; the shell keeps them open while they are watched and closes
//! them after [`crate::Host::unwatch_fd`].
//!
//! A shell whose event loop has a pollable descriptor of its own (an epoll
//! descriptor, say) watches that one descriptor and runs its loop's dispatch
//! from the callback, with a timer at its loop's next deadline.

use std::rc::Rc;

/// What a watch waits for (a bit set, as `WL_EVENT_READABLE` and
/// `WL_EVENT_WRITABLE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FdInterest(pub u32);

impl FdInterest {
    /// Nothing (the watch stays, but its callback is not called).
    pub const NONE: FdInterest = FdInterest(0);
    /// The descriptor is readable.
    pub const READABLE: FdInterest = FdInterest(1);
    /// The descriptor is writable.
    pub const WRITABLE: FdInterest = FdInterest(2);

    /// Whether every bit of `other` is set.
    pub fn contains(self, other: FdInterest) -> bool {
        self.0 & other.0 == other.0
    }

    /// The union.
    pub fn union(self, other: FdInterest) -> FdInterest {
        FdInterest(self.0 | other.0)
    }
}

/// What happened on a watched descriptor (a bit set, as the mask
/// `wl_event_loop_fd_func_t` receives).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FdReadiness(pub u32);

impl FdReadiness {
    /// The descriptor is readable.
    pub const READABLE: FdReadiness = FdReadiness(1);
    /// The descriptor is writable.
    pub const WRITABLE: FdReadiness = FdReadiness(2);
    /// The peer hung up (`WL_EVENT_HANGUP`); always reported.
    pub const HANGUP: FdReadiness = FdReadiness(4);
    /// An error condition (`WL_EVENT_ERROR`); always reported.
    pub const ERROR: FdReadiness = FdReadiness(8);

    /// Whether every bit of `other` is set.
    pub fn contains(self, other: FdReadiness) -> bool {
        self.0 & other.0 == other.0
    }
}

/// The callback of a descriptor watch.
pub type FdCallback = Rc<dyn Fn(FdReadiness)>;

/// The callback of a timer.
pub type TimerCallback = Rc<dyn Fn()>;
