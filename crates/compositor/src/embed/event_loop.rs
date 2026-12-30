// HyperWM: the shell's descriptor watches and
// timers on the compositor's event loop (hyperwm-embed 1.5,
// `event_loop` module; `Host::watch_fd`, `update_fd_watch`, `unwatch_fd`,
// `add_timer`, `remove_timer`). The shell adds its sources to the
// compositor's wl_event_loop (`wl_event_loop_add_fd`, the event loop
// manager's timers) through the host.
//
// Owner (fleet Picture and tools): unit embed-render; docs/PICTURE.md section
// "Contract 1.5".
//
// Watches are sources of the compositor's wl_event_loop (level-triggered, as
// `wl_event_loop_add_fd`); timers are `EventLoopTimer`s of the event loop
// manager (CLOCK_MONOTONIC, microsecond resolution). Every callback is shell
// code: it runs under the isolation's `catch_unwind` (a panic restarts the
// shell), never while another call into the shell runs, and the events it
// causes wait until it returns. Watches and timers go with the shell object
// (`drop_shell_event_sources`, called while its parts are dropped).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_embed::event_loop::{FdCallback, FdInterest, FdReadiness, TimerCallback};
use hyperwm_embed::{FdWatchId, HostError, TimerId};
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_wayland_server::{EventSource, FdMask};

use crate::compositor::G_COMPOSITOR;
use crate::embed::isolation;
use crate::helpers::time::time::steady_now;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;

/// A descriptor watch of the shell.
struct Watch {
    source: EventSource,
    callback: FdCallback,
    interest: FdInterest,
}

/// A timer of the shell.
struct Timer {
    timer: Sp<EventLoopTimer>,
    callback: TimerCallback,
}

/// The shell's event sources.
#[derive(Default)]
struct Sources {
    next_id: u64,
    watches: BTreeMap<u64, Watch>,
    timers: BTreeMap<u64, Timer>,
}

impl Sources {
    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md
    // section 5); the shell's sources go in `drop_shell_event_sources`.
    static SOURCES: ManuallyDrop<RefCell<Sources>> = ManuallyDrop::new(RefCell::new(Sources::default()));
}

fn with_sources<R>(f: impl FnOnce(&mut Sources) -> R) -> R {
    SOURCES.with(|s| f(&mut s.borrow_mut()))
}

/// The interest as the wl_event_loop's mask (the bit values are the same).
fn mask_of(interest: FdInterest) -> FdMask {
    FdMask(interest.0 & (FdInterest::READABLE.0 | FdInterest::WRITABLE.0))
}

/// What the loop reported, as the contract's readiness (the bit values are
/// the same: readable 1, writable 2, hang-up 4, error 8).
fn readiness_of(mask: FdMask) -> FdReadiness {
    FdReadiness(mask.0 & 0xf)
}

pub fn watch_fd(
    fd: BorrowedFd<'_>,
    interest: FdInterest,
    callback: FdCallback,
) -> Result<FdWatchId, HostError> {
    if fd.as_raw_fd() < 0 {
        return Err(HostError::InvalidArgument(format!(
            "not an open descriptor ({})",
            fd.as_raw_fd()
        )));
    }
    let Some(event_loop) = G_COMPOSITOR.try_pin().and_then(|c| c.wl_event_loop.get()) else {
        return Err(HostError::Failed("the compositor has no event loop".into()));
    };
    let id = with_sources(Sources::next_id);
    // `wl_event_loop_add_fd` watches a duplicate; the descriptor stays the
    // shell's. A hang-up or an error is always reported (epoll does), also
    // while the interest is empty.
    let source = event_loop
        .add_fd(fd, mask_of(interest), move |_fd, mask| {
            fire_watch(id, readiness_of(mask));
            0
        })
        .map_err(|e| watch_error(fd, e))?;
    with_sources(|s| {
        s.watches.insert(
            id,
            Watch {
                source,
                callback,
                interest,
            },
        )
    });
    Ok(FdWatchId(id))
}

fn watch_error(fd: BorrowedFd<'_>, e: io::Error) -> HostError {
    if e.raw_os_error() == Some(libc::EBADF) {
        HostError::InvalidArgument(format!("not an open descriptor ({})", fd.as_raw_fd()))
    } else {
        HostError::Failed(format!("cannot watch descriptor {}: {e}", fd.as_raw_fd()))
    }
}

/// Runs a watch's callback as a call into the shell.
fn fire_watch(id: u64, readiness: FdReadiness) {
    let Some((callback, interest)) =
        with_sources(|s| s.watches.get(&id).map(|w| (w.callback.clone(), w.interest)))
    else {
        return;
    };
    // An empty interest keeps the watch silent; hang-ups and errors are
    // reported whatever it waits for.
    let wanted =
        FdReadiness(readiness.0 & (interest.0 | FdReadiness::HANGUP.0 | FdReadiness::ERROR.0));
    if wanted.0 == 0 {
        return;
    }
    if isolation::in_shell_call() {
        // Never while another call into the shell runs: the watch is
        // level-triggered, so the loop reports the descriptor again.
        return;
    }
    if isolation::call_shell_code(move || callback(wanted)).is_none() {
        crate::log!(Err, "embed: the shell's descriptor watch {} panicked", id);
    }
}

/// Updates the fd watch.
pub fn update_fd_watch(watch: FdWatchId, interest: FdInterest) -> Result<(), HostError> {
    let source = with_sources(|s| {
        s.watches.get_mut(&watch.0).map(|w| {
            w.interest = interest;
            w.source.clone()
        })
    });
    let Some(source) = source else {
        return Err(HostError::InvalidArgument(format!(
            "no descriptor watch {}",
            watch.0
        )));
    };
    source
        .fd_update(mask_of(interest))
        .map_err(|e| HostError::Failed(format!("cannot update descriptor watch {}: {e}", watch.0)))
}

pub fn unwatch_fd(watch: FdWatchId) -> Result<(), HostError> {
    let Some(w) = with_sources(|s| s.watches.remove(&watch.0)) else {
        return Err(HostError::InvalidArgument(format!(
            "no descriptor watch {}",
            watch.0
        )));
    };
    w.source.remove();
    // The callback is shell code; it drops outside the sources' borrow.
    drop_shell_value(w.callback);
    Ok(())
}

/// `Host::add_timer`: `deadline` on the monotonic clock (`steady_now`'s
/// clock); one in the past fires on the next iteration of the loop.
pub fn add_timer(deadline: Duration, callback: TimerCallback) -> Result<TimerId, HostError> {
    let Some(manager) = G_EVENT_LOOP_MANAGER.try_pin() else {
        return Err(HostError::Failed("the compositor has no event loop".into()));
    };
    let id = with_sources(Sources::next_id);
    let timer = make_shared(EventLoopTimer::new(
        Some(deadline.saturating_sub(steady_now())),
        Rc::new(move |_timer: Sp<EventLoopTimer>| fire_timer(id)),
    ));
    manager.add_timer(timer.clone());
    drop(manager);
    with_sources(|s| s.timers.insert(id, Timer { timer, callback }));
    Ok(TimerId(id))
}

/// Runs a timer's callback once as a call into the shell; the timer is gone
/// afterwards.
fn fire_timer(id: u64) {
    if isolation::in_shell_call() {
        // Never while another call into the shell runs: try again on the
        // next iteration.
        if let Some(timer) = with_sources(|s| s.timers.get(&id).map(|t| t.timer.clone())) {
            timer.update_timeout(Some(Duration::ZERO));
        }
        return;
    }
    let Some(t) = with_sources(|s| s.timers.remove(&id)) else {
        return;
    };
    if let Some(manager) = G_EVENT_LOOP_MANAGER.try_pin() {
        manager.remove_timer(t.timer.clone());
    }
    let callback = t.callback;
    if isolation::call_shell_code(move || callback()).is_none() {
        crate::log!(Err, "embed: the shell's timer {} panicked", id);
    }
}

/// Removes the timer.
pub fn remove_timer(timer: TimerId) -> Result<(), HostError> {
    let Some(t) = with_sources(|s| s.timers.remove(&timer.0)) else {
        return Err(HostError::InvalidArgument(format!("no timer {}", timer.0)));
    };
    t.timer.cancel();
    if let Some(manager) = G_EVENT_LOOP_MANAGER.try_pin() {
        manager.remove_timer(t.timer.clone());
    }
    drop_shell_value(t.callback);
    Ok(())
}

/// How many watches and timers the shell has (tests).
pub fn shell_event_source_count() -> (usize, usize) {
    with_sources(|s| (s.watches.len(), s.timers.len()))
}

/// Removes every watch and timer of the shell (its object goes: a panic, or
/// the shutdown); the callbacks drop as shell code.
pub(crate) fn drop_shell_event_sources() {
    let (watches, timers) = with_sources(|s| {
        (
            std::mem::take(&mut s.watches),
            std::mem::take(&mut s.timers),
        )
    });
    let manager = G_EVENT_LOOP_MANAGER.try_pin();
    let mut callbacks: Vec<Box<dyn std::any::Any>> = Vec::new();
    for (_, w) in watches {
        w.source.remove();
        callbacks.push(Box::new(w.callback));
    }
    for (_, t) in timers {
        t.timer.cancel();
        if let Some(manager) = &manager {
            manager.remove_timer(t.timer.clone());
        }
        callbacks.push(Box::new(t.callback));
    }
    drop(manager);
    if !callbacks.is_empty() && isolation::run_isolated(move || drop(callbacks)).is_none() {
        crate::log!(
            Err,
            "embed: dropping the shell's watch and timer callbacks panicked"
        );
    }
}

/// Drops a closure of the shell (its captures' `Drop` is shell code).
fn drop_shell_value<T: 'static>(value: T) {
    if isolation::call_shell_code(move || drop(value)).is_none() {
        crate::log!(Err, "embed: dropping a callback of the shell panicked");
    }
}
