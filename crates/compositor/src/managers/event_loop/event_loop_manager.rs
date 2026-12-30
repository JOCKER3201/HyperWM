// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime.
//
// The display and event loop are hyperwm-wayland-server's `Display`/`EventLoop` handles; the event source members are `Mut<Option<EventSource>>` (docs/CONVENTIONS.md, section 11).
// `do_later` and `do_on_readable` take `impl FnOnce() + 'static` (each function runs once); the constructor captures `this`, so the manager is built with `make_unique_cyclic`.
// The callbacks that reach the manager capture a `Wp` of the manager instead of using the global; the manager removes its event sources in its destructor, so they never run after it.
// The timerfd calls and the clock go through rustix; the raw `read` of the timerfd is libc's.
// The configuration files' watcher is not registered here: the configuration manager registers its own sources (the watcher's inotify fd and its debounce timer) and removes them when it goes; `set_config_source` hands a source to this manager instead, so that its destructor removes it.
// `Display::run` runs the loop; a source that cannot be added is logged and kept as `None`.

use std::collections::BTreeMap;
use std::os::fd::{BorrowedFd, RawFd};
use std::sync::atomic::{AtomicU64, Ordering};

use hyperwm_backend::backend::backend::PollFd;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique, make_unique_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Display, EventLoop, EventSource, FdMask};
use rustix::time::{
    ClockId, Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, clock_gettime,
    timerfd_create, timerfd_settime,
};

use crate::compositor::G_COMPOSITOR;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;

const TIMESPEC_NSEC_PER_SEC: i64 = 1_000_000_000;

static LAST_DO_LATER_SEQ: AtomicU64 = AtomicU64::new(1);

/// Removes its `do_later` function when dropped.
pub struct EventLoopDoLaterLock {
    pub seq: u64,
}

impl EventLoopDoLaterLock {
    pub fn new(seq: u64) -> EventLoopDoLaterLock {
        EventLoopDoLaterLock { seq }
    }
}

impl Object for EventLoopDoLaterLock {
    /// Releases the resources of the object.
    fn destructor(&self) {
        if G_EVENT_LOOP_MANAGER.valid() && self.seq > 0 {
            G_EVENT_LOOP_MANAGER.pin().remove_do_later(self.seq);
        }
    }
}

/// Runs `fn_` once when `fd` becomes readable.
pub struct ReadableWaiter {
    pub source: Mut<Option<EventSource>>,
    pub fd: Mut<FileDescriptor>,
    pub fn_: Mut<Option<Box<dyn FnOnce()>>>,
}

impl Object for ReadableWaiter {
    /// Removes the event source.
    fn destructor(&self) {
        if let Some(source) = self.source.take() {
            source.remove();
        }
    }
}
hyperwm_utils::impl_castable!(ReadableWaiter);

/// The idle data.
#[derive(Default)]
pub struct IdleData {
    pub event_source: Option<EventSource>,
    pub fns: Vec<(u64, Box<dyn FnOnce()>)>,
}

/// The event source data.
pub(crate) struct EventSourceData {
    /// Keeps the backend's poll fd alive with its event source.
    #[allow(dead_code)]
    pub(crate) poll_fd: Sp<PollFd>,
    pub(crate) event_source: Option<EventSource>,
}

/// The wayland loop.
pub(crate) struct WaylandLoop {
    pub(crate) event_loop: EventLoop,
    pub(crate) display: Display,
    pub(crate) event_source: Option<EventSource>,
}

/// The timers.
#[derive(Default)]
pub(crate) struct Timers {
    pub(crate) timers: Vec<Sp<EventLoopTimer>>,
    pub(crate) timerfd: FileDescriptor,
    pub(crate) recalc_scheduled: bool,
}

/// The listeners of the event loop manager.
#[derive(Default)]
pub(crate) struct EventLoopManagerListeners {
    pub(crate) poll_fds_changed: ListenerHandle,
}

/// The event loop manager.
pub struct EventLoopManager {
    pub(crate) self_: Mut<Wp<EventLoopManager>>,
    pub(crate) wayland: Mut<WaylandLoop>,
    pub(crate) timers: Mut<Timers>,
    pub(crate) idle: Mut<IdleData>,
    pub(crate) backend_event_sources: Mut<BTreeMap<i32, EventSourceData>>,
    pub(crate) readable_waiters: Mut<Vec<Up<ReadableWaiter>>>,
    pub(crate) listeners: Mut<EventLoopManagerListeners>,
    pub(crate) config_sources: Mut<Vec<EventSource>>,
}

impl Object for EventLoopManager {
    /// Releases the resources of the object.
    fn destructor(&self) {
        let sources = self.backend_event_sources.take();
        for (_, event_source_data) in sources {
            if let Some(source) = event_source_data.event_source {
                source.remove();
            }
        }

        self.readable_waiters.clear();

        let wayland_source = self.wayland.with_mut(|w| w.event_source.take());
        if let Some(source) = wayland_source {
            source.remove();
        }

        let idle_source = self.idle.with_mut(|i| i.event_source.take());
        if let Some(source) = idle_source {
            source.remove();
        }

        for source in self.config_sources.take() {
            source.remove();
        }
    }
}
hyperwm_utils::impl_castable!(EventLoopManager);

/// Reads the expirations of the timerfd.
fn read_timerfd(fd: RawFd) -> std::io::Result<()> {
    let mut expirations: u64 = 0;
    // SAFETY: the buffer is a valid, writable u64 for the whole call; the fd
    // is only used for the duration of the call.
    let r = unsafe {
        libc::read(
            fd,
            (&mut expirations as *mut u64).cast::<libc::c_void>(),
            std::mem::size_of::<u64>(),
        )
    };
    if r < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn timespec_add_ns(ts: &mut Timespec, delta: i64) {
    let delta_ns_low = delta % TIMESPEC_NSEC_PER_SEC;
    let delta_s_high = delta / TIMESPEC_NSEC_PER_SEC;

    ts.tv_sec += delta_s_high;

    ts.tv_nsec += delta_ns_low;
    if ts.tv_nsec >= TIMESPEC_NSEC_PER_SEC {
        ts.tv_nsec -= TIMESPEC_NSEC_PER_SEC;
        ts.tv_sec += 1;
    }
}

impl EventLoopManager {
    pub fn new(
        this: &Wp<EventLoopManager>,
        display: &Display,
        wl_event_loop: &EventLoop,
    ) -> EventLoopManager {
        let timerfd = timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC)
            .map(FileDescriptor::from)
            .unwrap_or_default();

        EventLoopManager {
            self_: Mut::new(this.clone()),
            wayland: Mut::new(WaylandLoop {
                event_loop: wl_event_loop.clone(),
                display: display.clone(),
                event_source: None,
            }),
            timers: Mut::new(Timers {
                timers: Vec::new(),
                timerfd,
                recalc_scheduled: false,
            }),
            idle: Mut::new(IdleData::default()),
            backend_event_sources: Mut::new(BTreeMap::new()),
            readable_waiters: Mut::new(Vec::new()),
            listeners: Mut::new(EventLoopManagerListeners::default()),
            config_sources: Mut::new(Vec::new()),
        }
    }

    /// Builds the manager as a `Up`.
    pub fn create(display: &Display, wl_event_loop: &EventLoop) -> Up<EventLoopManager> {
        make_unique_cyclic(|this| EventLoopManager::new(this, display, wl_event_loop))
    }

    pub(crate) fn event_loop(&self) -> EventLoop {
        self.wayland.with(|w| w.event_loop.clone())
    }

    /// Hands an event source of the configuration manager (its watcher's
    /// fd, its debounce timer) to the manager, which removes it with its
    /// own.
    pub fn set_config_source(&self, source: EventSource) {
        self.config_sources.push(source);
    }

    fn handle_waiter_fd(&self, waiter: &Wp<ReadableWaiter>, mask: FdMask) -> i32 {
        let Some(waiter) = waiter.try_pin() else {
            crate::log!(Err, "handle_waiter_fd: failed casting waiter");
            return 0;
        };

        if mask.contains(FdMask::HANGUP) || mask.contains(FdMask::ERROR) {
            crate::log!(Err, "handle_waiter_fd: readable waiter error");
            self.on_fd_readable_fail(&waiter);
            return 0;
        }

        if mask.contains(FdMask::READABLE) {
            self.on_fd_readable(&waiter);
        }

        0
    }

    pub fn on_fd_readable(&self, waiter: &ReadableWaiter) {
        let it = self.readable_waiters.position(|w| w.points_to(waiter));

        // ???
        let Some(it) = it else {
            return;
        };

        // remove even_source if fn() somehow causes a reentry
        if let Some(source) = waiter.source.take() {
            source.remove();
        }

        let taken = self.readable_waiters.remove(it);

        if let Some(f) = taken.fn_.take() {
            f();
        }
    }

    pub fn on_fd_readable_fail(&self, waiter: &ReadableWaiter) {
        let it = self.readable_waiters.position(|w| w.points_to(waiter));

        // ???
        let Some(it) = it else {
            return;
        };

        let removed = self.readable_waiters.remove(it);
        drop(removed);
    }

    /// The first statement of the loop entry: watches the timerfd, so the
    /// timers fire from the event loop. Public so tests can drive the loop
    /// with `EventLoop::dispatch` instead of `wl_display_run`.
    pub fn watch_timers(&self) {
        let event_loop = self.event_loop();

        let timerfd = self.timers.with(|t| t.timerfd.get());
        let this = self.self_.get();
        // SAFETY: the timerfd is owned by `timers` for the manager's lifetime;
        // the loop duplicates it.
        let timerfd_borrowed = unsafe { BorrowedFd::borrow_raw(timerfd) };
        let source = event_loop.add_fd(timerfd_borrowed, FdMask::READABLE, move |fd, _mask| {
            // timer write
            if !FileDescriptor::is_readable_fd(fd) {
                crate::log!(
                    Err,
                    "timer_write: triggered a non readable event on fd : {}",
                    fd
                );
            } else if let Err(e) = read_timerfd(fd) {
                crate::log!(Err, "timer_write: read failed on fd {}: {}", fd, e);
            }

            if let Some(this) = this.try_pin() {
                this.on_timer_fire();
            }
            0
        });
        match source {
            Ok(source) => self.wayland.with_mut(|w| w.event_source = Some(source)),
            Err(e) => crate::log!(Err, "enter_loop: failed to watch the timerfd: {}", e),
        }
    }

    pub fn enter_loop(&self) {
        let display = self.wayland.with(|w| w.display.clone());

        self.watch_timers();

        self.sync_poll_fds();

        let this = self.self_.get();
        let backend = G_COMPOSITOR.pin().backend.get();
        let listener = backend.events.poll_fds_changed.listen(move |_| {
            if let Some(this) = this.try_pin() {
                this.sync_poll_fds();
            }
        });
        self.listeners.with_mut(|l| l.poll_fds_changed = listener);

        // if we have a session, dispatch it to get the pending input devices
        if backend.has_session() {
            backend.session.pin().dispatch_pending_events_async();
        }

        display.run();

        crate::log!(Debug, "Kicked off the event loop! :(");
    }

    pub fn on_timer_fire(&self) {
        let cpy = self.timers.with(|t| t.timers.clone());
        for t in &cpy {
            // if it's 2, it was lost (the vector and the copy). Don't call it.
            if t.strong_ref() > 2 && t.passed() && !t.cancelled() {
                t.call(t.clone());
            }
        }
        drop(cpy);

        self.schedule_recalc();
    }

    /// Adds a timer. Note: will remove the timer if the ptr is lost.
    pub fn add_timer(&self, timer: Sp<EventLoopTimer>) {
        if self.timers.with(|t| t.timers.contains(&timer)) {
            return;
        }
        self.timers.with_mut(|t| t.timers.push(timer));
        self.schedule_recalc();
    }

    pub fn remove_timer(&self, timer: Sp<EventLoopTimer>) {
        if !self.timers.with(|t| t.timers.contains(&timer)) {
            return;
        }
        let removed = self.timers.with_mut(|t| {
            let (removed, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut t.timers)
                .into_iter()
                .partition(|x| timer == *x);
            t.timers = kept;
            removed
        });
        drop(removed);
        self.schedule_recalc();
    }

    /// Schedules a recalc of the timers.
    pub fn schedule_recalc(&self) {
        // do not do it instantly, do it later. Avoid recursive access to the timer
        // vector, it could be catastrophic if we modify it while iterating

        if self.timers.with(|t| t.recalc_scheduled) {
            return;
        }

        self.timers.with_mut(|t| t.recalc_scheduled = true);

        let this = self.self_.get();
        self.do_later(move || {
            if let Some(this) = this.try_pin() {
                this.nudge_timers();
            }
        });
    }

    fn nudge_timers(&self) {
        self.timers.with_mut(|t| t.recalc_scheduled = false);

        // remove timers that have gone missing
        let gone = self.timers.with_mut(|t| {
            let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut t.timers)
                .into_iter()
                .partition(|x| x.strong_ref() <= 1);
            t.timers = kept;
            gone
        });
        drop(gone);

        let mut next_timer_us: i64 = 10 * 1000 * 1000; // 10s

        for t in self.timers.with(|t| t.timers.clone()) {
            let us = t.left_us();
            if us < next_timer_us as f32 {
                next_timer_us = us as i64;
            }
        }

        next_timer_us = (next_timer_us + 1).clamp(1, i64::MAX);

        let mut now = clock_gettime(ClockId::Monotonic);
        timespec_add_ns(&mut now, next_timer_us.saturating_mul(1000));

        let ts = Itimerspec {
            it_interval: Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: now,
        };

        let timerfd = self.timers.with(|t| t.timerfd.get());
        if timerfd >= 0 {
            // SAFETY: the timerfd is owned by `timers` for the manager's lifetime.
            let fd = unsafe { BorrowedFd::borrow_raw(timerfd) };
            let _ = timerfd_settime(fd, TimerfdTimerFlags::ABSTIME, &ts);
        }
    }

    /// Runs `f` later, in a Wayland idle event. Returns a sequence
    /// for `remove_do_later`.
    pub fn do_later(&self, f: impl FnOnce() + 'static) -> u64 {
        let new_seq = LAST_DO_LATER_SEQ.fetch_add(1, Ordering::Relaxed) + 1;

        self.idle
            .with_mut(|idle| idle.fns.push((new_seq, Box::new(f))));

        if self.idle.with(|idle| idle.event_source.is_some()) {
            return new_seq;
        }

        let this = self.self_.get();
        let source = self.event_loop().add_idle(move || {
            let Some(this) = this.try_pin() else {
                return;
            };
            let fns = this.idle.with_mut(|idle| {
                let fns = std::mem::take(&mut idle.fns);
                idle.event_source = None;
                fns
            });
            for (_, f) in fns {
                f();
            }
        });
        self.idle.with_mut(|idle| idle.event_source = Some(source));

        new_seq
    }

    pub fn remove_do_later(&self, seq: u64) {
        let removed = self.idle.with_mut(|idle| {
            let (removed, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut idle.fns)
                .into_iter()
                .partition(|e| e.0 == seq);
            idle.fns = kept;
            removed
        });
        drop(removed);

        let source = self.idle.with_mut(|idle| {
            if idle.fns.is_empty() {
                idle.event_source.take()
            } else {
                None
            }
        });
        if let Some(source) = source {
            source.remove();
        }
    }

    /// A `do_later` removed when the lock drops.
    pub fn do_later_lock(&self, f: impl FnOnce() + 'static) -> Up<EventLoopDoLaterLock> {
        make_unique(EventLoopDoLaterLock::new(self.do_later(f)))
    }

    pub fn do_on_readable(
        &self,
        fd: FileDescriptor,
        f: impl FnOnce() + 'static,
    ) -> Wp<ReadableWaiter> {
        if !fd.is_valid() || fd.is_readable() {
            f();
            return Wp::null();
        }

        let raw = fd.get();
        let waiter = make_unique(ReadableWaiter {
            source: Mut::new(None),
            fd: Mut::new(fd),
            fn_: Mut::new(Some(Box::new(f))),
        });
        let weak = waiter.downgrade();
        self.readable_waiters.push(waiter);

        let this = self.self_.get();
        let w = weak.clone();
        // SAFETY: the descriptor is owned by the waiter, which outlives the
        // call (the loop duplicates it).
        let borrowed = unsafe { BorrowedFd::borrow_raw(raw) };
        match self
            .event_loop()
            .add_fd(borrowed, FdMask::READABLE, move |_fd, mask| {
                match this.try_pin() {
                    Some(this) => this.handle_waiter_fd(&w, mask),
                    None => 0,
                }
            }) {
            Ok(source) => {
                if let Some(waiter) = weak.try_pin() {
                    waiter.source.set(Some(source));
                }
            }
            Err(e) => crate::log!(Err, "do_on_readable: failed to watch the fd: {}", e),
        }

        weak
    }

    pub fn remove_readable_waiter(&self, waiter: &Wp<ReadableWaiter>) {
        if !waiter.valid() {
            return;
        }

        // erasing the owning `Up` runs the waiter's destructor, which removes the event source.
        self.readable_waiters.erase_if(|w| *waiter == *w);
    }

    /// Manages the event sources after the backend poll file descriptors change.
    fn sync_poll_fds(&self) {
        let backend_poll_fds = G_COMPOSITOR.pin().backend.get().get_poll_fds();
        self.apply_poll_fds(backend_poll_fds);
    }

    /// The body of the poll fds sync once the backend's poll fds are known
    /// (public so tests can hand in their own).
    pub fn apply_poll_fds(&self, backend_poll_fds: Vec<Sp<PollFd>>) {
        // If no pollFD has the same fd, remove this event source
        let stale: Vec<i32> = self.backend_event_sources.with(|sources| {
            sources
                .keys()
                .filter(|fd| !backend_poll_fds.iter().any(|poll_fd| poll_fd.fd == **fd))
                .copied()
                .collect()
        });
        for fd in stale {
            let data = self
                .backend_event_sources
                .with_mut(|sources| sources.remove(&fd));
            if let Some(source) = data.and_then(|d| d.event_source) {
                source.remove();
            }
        }

        for fd in backend_poll_fds {
            if self
                .backend_event_sources
                .with(|sources| sources.contains_key(&fd.fd))
            {
                continue;
            }

            let poll_fd = fd.downgrade();
            // SAFETY: the descriptor belongs to the backend's poll fd, which
            // the map keeps alive; the loop duplicates it.
            let borrowed = unsafe { BorrowedFd::borrow_raw(fd.fd) };
            let event_source =
                match self
                    .event_loop()
                    .add_fd(borrowed, FdMask::READABLE, move |_fd, _mask| {
                        // the backend poll fd write
                        if let Some(poll_fd) = poll_fd.try_pin() {
                            if let Some(on_signal) = poll_fd.on_signal.clone() {
                                on_signal();
                            }
                        }
                        0
                    }) {
                    Ok(source) => Some(source),
                    Err(e) => {
                        crate::log!(Err, "sync_poll_fds: failed to watch fd {}: {}", fd.fd, e);
                        None
                    }
                };
            let key = fd.fd;
            self.backend_event_sources.with_mut(|sources| {
                sources.insert(
                    key,
                    EventSourceData {
                        poll_fd: fd,
                        event_source,
                    },
                );
            });
        }
    }
}

global!(
    pub static G_EVENT_LOOP_MANAGER: EventLoopManager
);
