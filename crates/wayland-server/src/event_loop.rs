// Ported from libwayland 1.26.0 (MIT):
//   src/event-loop.c
//   src/timespec-util.h (timespec_add_msec, timespec_sub, timespec_to_msec)
// See LICENSES/wayland-MIT.txt.
//
// PORT: the epoll fd is closed when the last `EventLoop` handle is dropped,
// not by `destroy()`, so `get_fd` can return a borrowed fd.
// PORT: `destroy()` also drops the sources still registered (libwayland leaks
// them) and closes their fds.
// PORT: epoll events carry a source key instead of a pointer; key 0 is the
// timer heap (`&loop->timers.base`).
// PORT: the timer heap's `data` array is a `Vec` of the armed timers, so
// `wl_timer_heap_reserve`/`unreserve` only keep the `count` bookkeeping.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::SignalT;

use crate::wire::FdMask;

/// The epoll key of the timer heap's timerfd.
const TIMER_HEAP_KEY: u64 = 0;

/// Events of an event loop (`wl_event_loop_add_destroy_listener`).
#[derive(Default)]
pub struct EventLoopEvents {
    pub destroy: SignalT<()>,
}

/// Port of `struct wl_timer_heap`.
struct TimerHeap {
    /// `base.fd`: the shared timerfd, created with the first timer.
    fd: Mut<Option<OwnedFd>>,
    /// `data[0..active]`: the armed timers in heap order.
    data: Mut<Vec<EventSource>>,
    /// Timer sources added and not removed.
    count: Cell<usize>,
}

/// Port of `struct wl_event_loop`.
#[derive(Clone)]
pub struct EventLoop(pub(crate) Sp<LoopInner>);

pub(crate) struct LoopInner {
    epoll: OwnedFd,
    sources: Mut<HashMap<u64, EventSource>>,
    next_key: Cell<u64>,
    idle_list: Mut<VecDeque<EventSource>>,
    check_list: Mut<Vec<EventSource>>,
    destroy_list: Mut<Vec<EventSource>>,
    timers: TimerHeap,
    destroyed: Cell<bool>,
    events: EventLoopEvents,
}

impl Object for LoopInner {
    fn destructor(&self) {
        loop_destroy(self);
    }
}

type FdCallback = Rc<dyn Fn(RawFd, FdMask) -> i32>;
type TimerCallback = Rc<dyn Fn() -> i32>;
type SignalCallback = Rc<dyn Fn(i32) -> i32>;

/// Port of `struct wl_event_source_timer`'s own fields.
struct TimerState {
    deadline: Cell<libc::timespec>,
    heap_idx: Cell<isize>,
}

enum SourceKind {
    /// `struct wl_event_source_fd`: the callback gets the caller's fd number.
    Fd(FdCallback, RawFd),
    Timer(TimerCallback, TimerState),
    Signal(i32, SignalCallback),
    Idle(Mut<Option<Box<dyn FnOnce()>>>),
}

/// Port of `struct wl_event_source`: stays registered until `remove()`.
#[derive(Clone)]
pub struct EventSource(Sp<SourceInner>);

struct SourceInner {
    loop_: Wp<LoopInner>,
    key: u64,
    fd: Mut<Option<OwnedFd>>,
    kind: SourceKind,
    removed: Cell<bool>,
}

impl Object for SourceInner {}

impl PartialEq for EventSource {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for EventSource {}

impl std::fmt::Debug for EventSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EventSource({})", self.0.key)
    }
}

impl std::fmt::Debug for EventLoop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EventLoop({:#x})", self.0.addr())
    }
}

fn epoll_events_for(mask: FdMask) -> u32 {
    let mut events = 0u32;
    if mask.contains(FdMask::READABLE) {
        events |= libc::EPOLLIN as u32;
    }
    if mask.contains(FdMask::WRITABLE) {
        events |= libc::EPOLLOUT as u32;
    }
    events
}

fn cvt(ret: libc::c_int) -> io::Result<libc::c_int> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret)
    }
}

const NSEC_PER_SEC: i64 = 1_000_000_000;

fn monotonic_now() -> libc::timespec {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    libc::timespec {
        tv_sec: t.tv_sec as _,
        tv_nsec: t.tv_nsec as _,
    }
}

/// The fields of a timespec as `i64` (narrower on some 32-bit targets).
#[allow(clippy::useless_conversion)]
fn ts_parts(t: &libc::timespec) -> (i64, i64) {
    (i64::from(t.tv_sec), i64::from(t.tv_nsec))
}

/// Port of `timespec_add_msec` (via `timespec_add_nsec`).
fn timespec_add_msec(a: &libc::timespec, msec: i64) -> libc::timespec {
    let b = msec * 1_000_000;
    let (a_sec, a_nsec) = ts_parts(a);
    let mut sec = a_sec + b / NSEC_PER_SEC;
    let mut nsec = a_nsec + b % NSEC_PER_SEC;
    if nsec >= NSEC_PER_SEC {
        sec += 1;
        nsec -= NSEC_PER_SEC;
    } else if nsec < 0 {
        sec -= 1;
        nsec += NSEC_PER_SEC;
    }
    libc::timespec {
        tv_sec: sec as _,
        tv_nsec: nsec as _,
    }
}

/// Port of `timespec_sub` followed by `timespec_to_msec`.
fn timespec_sub_to_msec(a: &libc::timespec, b: &libc::timespec) -> i64 {
    let ((a_sec, a_nsec), (b_sec, b_nsec)) = (ts_parts(a), ts_parts(b));
    let mut sec = a_sec - b_sec;
    let mut nsec = a_nsec - b_nsec;
    if nsec < 0 {
        sec -= 1;
        nsec += NSEC_PER_SEC;
    }
    sec * 1000 + nsec / 1_000_000
}

/// Port of `time_lt`.
fn time_lt(ta: libc::timespec, tb: libc::timespec) -> bool {
    if ta.tv_sec != tb.tv_sec {
        return ta.tv_sec < tb.tv_sec;
    }
    ta.tv_nsec < tb.tv_nsec
}

/// Port of `set_timer`.
fn set_timer(timerfd: RawFd, deadline: libc::timespec) -> io::Result<()> {
    let its = libc::itimerspec {
        it_interval: libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        },
        it_value: deadline,
    };
    // SAFETY: valid fd and itimerspec.
    cvt(unsafe {
        libc::timerfd_settime(timerfd, libc::TFD_TIMER_ABSTIME, &its, std::ptr::null_mut())
    })?;
    Ok(())
}

/// Port of `clear_timer`.
fn clear_timer(timerfd: RawFd) -> io::Result<()> {
    let its = libc::itimerspec {
        it_interval: libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        },
        it_value: libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        },
    };
    // SAFETY: valid fd and itimerspec.
    cvt(unsafe { libc::timerfd_settime(timerfd, 0, &its, std::ptr::null_mut()) })?;
    Ok(())
}

impl EventSource {
    fn timer(&self) -> &TimerState {
        match &self.0.kind {
            SourceKind::Timer(_, t) => t,
            _ => unreachable!("not a timer source"),
        }
    }
}

impl TimerHeap {
    fn timerfd(&self) -> RawFd {
        self.fd.borrow().as_ref().map_or(-1, |f| f.as_raw_fd())
    }

    fn active(&self) -> usize {
        self.data.len()
    }

    /// Port of `heap_set`: stores `a` at `idx` and returns its old index.
    fn heap_set(data: &mut [EventSource], a: &EventSource, idx: usize) -> isize {
        let t = a.timer();
        let tmp = t.heap_idx.get();
        t.heap_idx.set(idx as isize);
        data[idx] = a.clone();
        tmp
    }

    /// Port of `heap_sift_down`.
    fn heap_sift_down(data: &mut [EventSource], num_active: usize, source: &EventSource) {
        let mut cursor_idx = source.timer().heap_idx.get() as usize;
        let key = source.timer().deadline.get();
        loop {
            let lchild_idx = cursor_idx * 2 + 1;
            if lchild_idx >= num_active {
                break;
            }
            let mut child = data[lchild_idx].clone();
            if lchild_idx + 1 < num_active {
                let other_child = data[lchild_idx + 1].clone();
                if time_lt(
                    other_child.timer().deadline.get(),
                    child.timer().deadline.get(),
                ) {
                    child = other_child;
                }
            }
            if time_lt(child.timer().deadline.get(), key) {
                cursor_idx = Self::heap_set(data, &child, cursor_idx) as usize;
            } else {
                break;
            }
        }
        Self::heap_set(data, source, cursor_idx);
    }

    /// Port of `heap_sift_up`.
    fn heap_sift_up(data: &mut [EventSource], source: &EventSource) {
        let mut cursor_idx = source.timer().heap_idx.get() as usize;
        let key = source.timer().deadline.get();
        while cursor_idx > 0 {
            let parent = data[(cursor_idx - 1) / 2].clone();
            if time_lt(key, parent.timer().deadline.get()) {
                cursor_idx = Self::heap_set(data, &parent, cursor_idx) as usize;
            } else {
                break;
            }
        }
        Self::heap_set(data, source, cursor_idx);
    }

    /// Port of `wl_timer_heap_disarm` (requires the timer be armed).
    fn disarm(&self, source: &EventSource) {
        let t = source.timer();
        if t.heap_idx.get() < 0 {
            crate::log::wl_abort("Timer has already been disarmed\n");
        }
        let old_source_idx = t.heap_idx.get() as usize;
        t.heap_idx.set(-1);
        t.deadline.set(libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        });
        let mut data = self.data.borrow_mut(); // leaf
        let last_end_evt = data.pop().expect("armed timer in an empty heap");
        if old_source_idx == data.len() {
            return;
        }
        data[old_source_idx] = last_end_evt.clone();
        last_end_evt.timer().heap_idx.set(old_source_idx as isize);
        // Move the displaced (active) element to its proper place.
        // Only one of sift-down and sift-up will have any effect
        let active = data.len();
        Self::heap_sift_down(&mut data, active, &last_end_evt);
        Self::heap_sift_up(&mut data, &last_end_evt);
    }

    /// Port of `wl_timer_heap_arm` (requires the timer be disarmed).
    fn arm(&self, source: &EventSource, deadline: libc::timespec) {
        let t = source.timer();
        if t.heap_idx.get() != -1 {
            crate::log::wl_abort("Timer is already armed\n");
        }
        t.deadline.set(deadline);
        let mut data = self.data.borrow_mut(); // leaf
        t.heap_idx.set(data.len() as isize);
        data.push(source.clone());
        Self::heap_sift_up(&mut data, source);
    }

    /// Port of `wl_timer_heap_dispatch`.
    fn dispatch(&self) -> io::Result<()> {
        let now = monotonic_now();
        let mut due = Vec::new();
        loop {
            let root = self.data.borrow().first().cloned();
            let Some(root) = root else { break };
            if time_lt(now, root.timer().deadline.get()) {
                break;
            }
            self.disarm(&root);
            due.push(root);
        }
        let first = self.data.borrow().first().map(|r| r.timer().deadline.get());
        match first {
            Some(deadline) => set_timer(self.timerfd(), deadline)?,
            None => clear_timer(self.timerfd())?,
        }
        // Execute precisely the functions for events before `now`, in order.
        // Because wl_event_loop_dispatch ignores return codes, do the same
        // here as well
        for source in due {
            if !source.0.removed.get()
                && let SourceKind::Timer(cb, _) = &source.0.kind
            {
                let cb = cb.clone();
                cb();
            }
        }
        Ok(())
    }
}

impl EventLoop {
    /// Port of `wl_event_loop_create`.
    pub fn create() -> io::Result<EventLoop> {
        let epoll = rustix::event::epoll::create(rustix::event::epoll::CreateFlags::CLOEXEC)?;
        Ok(EventLoop(make_shared(LoopInner {
            epoll,
            sources: Mut::new(HashMap::new()),
            next_key: Cell::new(TIMER_HEAP_KEY + 1),
            idle_list: Mut::new(VecDeque::new()),
            check_list: Mut::new(Vec::new()),
            destroy_list: Mut::new(Vec::new()),
            timers: TimerHeap {
                fd: Mut::new(None),
                data: Mut::new(Vec::new()),
                count: Cell::new(0),
            },
            destroyed: Cell::new(false),
            events: EventLoopEvents::default(),
        })))
    }

    pub fn events(&self) -> &EventLoopEvents {
        &self.0.events
    }

    /// Port of `wl_event_loop_get_fd`.
    pub fn get_fd(&self) -> BorrowedFd<'_> {
        self.0.epoll.as_fd()
    }

    fn new_key(&self) -> u64 {
        let key = self.0.next_key.get();
        self.0.next_key.set(key + 1);
        key
    }

    fn epoll_add(&self, fd: RawFd, events: u32, key: u64) -> io::Result<()> {
        let mut ev = libc::epoll_event { events, u64: key };
        // SAFETY: both fds are open; `ev` is a valid epoll_event.
        cvt(unsafe {
            libc::epoll_ctl(self.0.epoll.as_raw_fd(), libc::EPOLL_CTL_ADD, fd, &mut ev)
        })?;
        Ok(())
    }

    /// Port of `add_source`.
    fn add_source(&self, fd: OwnedFd, mask: FdMask, kind: SourceKind) -> io::Result<EventSource> {
        let key = self.new_key();
        // On failure `fd` is closed by dropping it, as upstream's close().
        self.epoll_add(fd.as_raw_fd(), epoll_events_for(mask), key)?;
        let source = EventSource(make_shared(SourceInner {
            loop_: self.0.downgrade(),
            key,
            fd: Mut::new(Some(fd)),
            kind,
            removed: Cell::new(false),
        }));
        self.0.sources.borrow_mut().insert(key, source.clone());
        Ok(source)
    }

    /// Port of `wl_event_loop_add_fd`: epoll watches a duplicate
    /// (`F_DUPFD_CLOEXEC`) and the callback receives the caller's fd number.
    pub fn add_fd(
        &self,
        fd: BorrowedFd<'_>,
        mask: FdMask,
        cb: impl Fn(RawFd, FdMask) -> i32 + 'static,
    ) -> io::Result<EventSource> {
        let dup = rustix::io::fcntl_dupfd_cloexec(fd, 0)?;
        self.add_source(dup, mask, SourceKind::Fd(Rc::new(cb), fd.as_raw_fd()))
    }

    /// Port of `wl_timer_heap_ensure_timerfd`.
    fn ensure_timerfd(&self) -> io::Result<()> {
        if self.0.timers.fd.borrow().is_some() {
            return Ok(());
        }
        // SAFETY: plain syscall.
        let fd = cvt(unsafe {
            libc::timerfd_create(
                libc::CLOCK_MONOTONIC,
                libc::TFD_CLOEXEC | libc::TFD_NONBLOCK,
            )
        })?;
        // SAFETY: fresh descriptor we own.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        self.epoll_add(fd.as_raw_fd(), libc::EPOLLIN as u32, TIMER_HEAP_KEY)?;
        self.0.timers.fd.set(Some(fd));
        Ok(())
    }

    /// Port of `wl_event_loop_add_timer`: all timers of a loop share one
    /// timerfd ordered by a heap of deadlines.
    pub fn add_timer(&self, cb: impl Fn() -> i32 + 'static) -> io::Result<EventSource> {
        self.ensure_timerfd()?;
        let source = EventSource(make_shared(SourceInner {
            loop_: self.0.downgrade(),
            key: self.new_key(),
            fd: Mut::new(None),
            kind: SourceKind::Timer(
                Rc::new(cb),
                TimerState {
                    deadline: Cell::new(libc::timespec {
                        tv_sec: 0,
                        tv_nsec: 0,
                    }),
                    heap_idx: Cell::new(-1),
                },
            ),
            removed: Cell::new(false),
        }));
        // wl_timer_heap_reserve
        self.0.timers.count.set(self.0.timers.count.get() + 1);
        Ok(source)
    }

    /// Port of `wl_event_loop_add_signal`: blocks the signal in the calling
    /// thread and reads it from a signalfd.
    pub fn add_signal(
        &self,
        signo: i32,
        cb: impl Fn(i32) -> i32 + 'static,
    ) -> io::Result<EventSource> {
        // SAFETY: sigset_t is plain data, initialized by sigemptyset.
        let fd = unsafe {
            let mut mask: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut mask);
            cvt(libc::sigaddset(&mut mask, signo))?;
            let fd = libc::signalfd(-1, &mask, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK);
            // sigprocmask(SIG_BLOCK) runs whether or not signalfd failed.
            let r = libc::pthread_sigmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut());
            let owned = OwnedFd::from_raw_fd(cvt(fd)?);
            if r != 0 {
                return Err(io::Error::from_raw_os_error(r));
            }
            owned
        };
        self.add_source(fd, FdMask::READABLE, SourceKind::Signal(signo, Rc::new(cb)))
    }

    /// Port of `wl_event_loop_add_idle`: runs once on the next idle dispatch.
    pub fn add_idle(&self, cb: impl FnOnce() + 'static) -> EventSource {
        let source = EventSource(make_shared(SourceInner {
            loop_: self.0.downgrade(),
            key: self.new_key(),
            fd: Mut::new(None),
            kind: SourceKind::Idle(Mut::new(Some(Box::new(cb)))),
            removed: Cell::new(false),
        }));
        self.0.idle_list.borrow_mut().push_back(source.clone());
        source
    }

    /// Port of `wl_event_loop_dispatch_idle`.
    pub fn dispatch_idle(&self) {
        loop {
            let next = self.0.idle_list.borrow().front().cloned();
            let Some(source) = next else { break };
            if let SourceKind::Idle(cb) = &source.0.kind {
                let f = cb.take();
                if let Some(f) = f {
                    f();
                }
            }
            source.remove();
        }
    }

    /// Port of `wl_event_loop_process_destroy_list`.
    fn process_destroy_list(&self) {
        let list = std::mem::take(&mut *self.0.destroy_list.borrow_mut());
        drop(list);
    }

    /// Port of `wl_event_loop_dispatch`: idle sources, `epoll_wait` (retried
    /// on EINTR with the remaining timeout), timers, the other ready sources,
    /// idle sources again, then the check list.
    pub fn dispatch(&self, timeout_ms: i32) -> io::Result<()> {
        self.dispatch_idle();
        let mut timeout = timeout_ms;
        let use_timeout = timeout > 0;
        let deadline = if use_timeout {
            timespec_add_msec(&monotonic_now(), timeout as i64)
        } else {
            libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            }
        };
        let mut ep = [libc::epoll_event { events: 0, u64: 0 }; 32];
        let count = loop {
            // SAFETY: `ep` is a valid buffer of 32 entries.
            let count = unsafe {
                libc::epoll_wait(
                    self.0.epoll.as_raw_fd(),
                    ep.as_mut_ptr(),
                    ep.len() as i32,
                    timeout,
                )
            };
            if count >= 0 {
                break Ok(count as usize); // have events or timeout
            }
            let err = io::Error::last_os_error();
            if !matches!(err.raw_os_error(), Some(libc::EINTR) | Some(libc::EAGAIN)) {
                break Err(err); // have error
            }
            if use_timeout {
                let t = timespec_sub_to_msec(&deadline, &monotonic_now());
                if t <= 0 {
                    // too late
                    break Ok(0);
                }
                timeout = t as i32;
            }
        }?;
        let ready: Vec<(u64, u32)> = ep[..count].iter().map(|e| (e.u64, e.events)).collect();
        let has_timers = ready.iter().any(|(key, _)| *key == TIMER_HEAP_KEY);
        if has_timers {
            // Dispatch timer sources before non-timer sources, so that the
            // non-timer sources can not cancel (by calling
            // `wl_event_source_timer_update`) the dispatching of the timers
            // (Note that timer sources also can't cancel pending non-timer
            // sources, since epoll_wait has already been called)
            self.0.timers.dispatch()?;
        }
        for (key, events) in ready {
            if key == TIMER_HEAP_KEY {
                continue; // noop_dispatch
            }
            let source = self.0.sources.borrow().get(&key).cloned();
            let Some(source) = source else { continue };
            if source.0.fd.borrow().is_some() {
                source.dispatch(events);
            }
        }
        self.process_destroy_list();
        self.dispatch_idle();
        while self.post_dispatch_check() {}
        Ok(())
    }

    /// Port of `post_dispatch_check`: true when any checked source returned
    /// a non-zero value (negative values included, as upstream).
    fn post_dispatch_check(&self) -> bool {
        let list = self.0.check_list.snapshot();
        let mut needs_recheck = false;
        for source in list {
            if source.0.removed.get() {
                continue;
            }
            let r = source.dispatch(0);
            if r < 0 {
                crate::log::wl_log("Source dispatch function returned negative value!\n");
                crate::log::wl_log(
                    "This would previously accidentally suppress a follow-up dispatch\n",
                );
            }
            needs_recheck |= r != 0;
        }
        needs_recheck
    }

    /// Port of `wl_event_loop_destroy`.
    pub fn destroy(&self) {
        loop_destroy(&self.0);
    }
}

fn loop_destroy(inner: &LoopInner) {
    if inner.destroyed.replace(true) {
        return;
    }
    inner.events.destroy.emit(());
    let list = std::mem::take(&mut *inner.destroy_list.borrow_mut());
    drop(list);
    // wl_timer_heap_release
    let timerfd = inner.timers.fd.take();
    drop(timerfd);
    let armed = std::mem::take(&mut *inner.timers.data.borrow_mut());
    for t in &armed {
        t.timer().heap_idx.set(-1);
        t.0.removed.set(true);
    }
    drop(armed);
    let sources = std::mem::take(&mut *inner.sources.borrow_mut());
    for source in sources.values() {
        source.0.removed.set(true);
        let fd = source.0.fd.take();
        drop(fd);
    }
    drop(sources);
    let idle = std::mem::take(&mut *inner.idle_list.borrow_mut());
    drop(idle);
    let check = std::mem::take(&mut *inner.check_list.borrow_mut());
    drop(check);
}

impl EventSource {
    fn raw_fd(&self) -> Option<RawFd> {
        self.0.fd.borrow().as_ref().map(|f| f.as_raw_fd())
    }

    /// Dispatches one source: the `dispatch` function of each source interface.
    fn dispatch(&self, events: u32) -> i32 {
        if self.0.removed.get() {
            return 0;
        }
        match &self.0.kind {
            SourceKind::Fd(cb, fd) => {
                let mut mask = FdMask(0);
                if events & libc::EPOLLIN as u32 != 0 {
                    mask |= FdMask::READABLE;
                }
                if events & libc::EPOLLOUT as u32 != 0 {
                    mask |= FdMask::WRITABLE;
                }
                if events & libc::EPOLLHUP as u32 != 0 {
                    mask |= FdMask::HANGUP;
                }
                if events & libc::EPOLLERR as u32 != 0 {
                    mask |= FdMask::ERROR;
                }
                let cb = cb.clone();
                cb(*fd, mask)
            }
            // wl_event_source_timer_dispatch (reached from the check list)
            SourceKind::Timer(cb, _) => {
                let cb = cb.clone();
                cb()
            }
            SourceKind::Signal(signo, cb) => {
                if let Some(fd) = self.raw_fd() {
                    // SAFETY: signalfd_siginfo is plain data.
                    let mut info: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
                    let size = std::mem::size_of::<libc::signalfd_siginfo>();
                    // SAFETY: reading `size` bytes into `info`.
                    let len = unsafe { libc::read(fd, (&raw mut info).cast(), size) };
                    let err = io::Error::last_os_error();
                    if !(len == -1 && err.raw_os_error() == Some(libc::EAGAIN))
                        && len != size as isize
                    {
                        // Is there anything we can do here? Will this ever happen?
                        crate::log::wl_log(&format!("signalfd read error: {err}\n"));
                    }
                }
                let cb = cb.clone();
                cb(*signo)
            }
            SourceKind::Idle(cb) => {
                let f = cb.take();
                if let Some(f) = f {
                    f();
                }
                0
            }
        }
    }

    /// Port of `wl_event_source_fd_update`.
    pub fn fd_update(&self, mask: FdMask) -> io::Result<()> {
        let Some(loop_) = self.0.loop_.try_pin() else {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        };
        let Some(fd) = self.raw_fd() else {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        };
        let mut ev = libc::epoll_event {
            events: epoll_events_for(mask),
            u64: self.0.key,
        };
        // SAFETY: both fds are open; `ev` is valid.
        cvt(unsafe { libc::epoll_ctl(loop_.epoll.as_raw_fd(), libc::EPOLL_CTL_MOD, fd, &mut ev) })?;
        Ok(())
    }

    /// Port of `wl_event_source_timer_update`: arms the timer `ms_delay`
    /// milliseconds from now; 0 (or less) disarms it.
    pub fn timer_update(&self, ms_delay: i32) -> io::Result<()> {
        let SourceKind::Timer(_, tsource) = &self.0.kind else {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        };
        let Some(loop_) = self.0.loop_.try_pin() else {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        };
        if self.0.removed.get() {
            // PORT: upstream reads freed memory here.
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        let timers = &loop_.timers;
        if ms_delay > 0 {
            let now = monotonic_now();
            let (now_sec, now_nsec) = ts_parts(&now);
            let mut nsec = now_nsec + (ms_delay % 1000) as i64 * 1_000_000;
            let mut sec = now_sec + (ms_delay / 1000) as i64;
            if nsec >= 1_000_000_000 {
                nsec -= 1_000_000_000;
                sec += 1;
            }
            let deadline = libc::timespec {
                tv_sec: sec as _,
                tv_nsec: nsec as _,
            };
            if tsource.heap_idx.get() == -1 {
                timers.arm(self, deadline);
            } else if time_lt(deadline, tsource.deadline.get()) {
                tsource.deadline.set(deadline);
                let mut data = timers.data.borrow_mut(); // leaf
                TimerHeap::heap_sift_up(&mut data, self);
            } else {
                tsource.deadline.set(deadline);
                let mut data = timers.data.borrow_mut(); // leaf
                let active = data.len();
                TimerHeap::heap_sift_down(&mut data, active, self);
            }
            if tsource.heap_idx.get() == 0 {
                // Only update the timerfd if the new deadline is the earliest
                set_timer(timers.timerfd(), deadline)?;
            }
        } else {
            if tsource.heap_idx.get() == -1 {
                return Ok(());
            }
            timers.disarm(self);
            if timers.active() == 0 {
                // Only update the timerfd if this was the last active timer
                clear_timer(timers.timerfd())?;
            }
        }
        Ok(())
    }

    /// Port of `wl_event_source_check`: the source is dispatched after every
    /// `dispatch` until no checked source reports work (returns non-zero).
    pub fn check(&self) {
        let Some(loop_) = self.0.loop_.try_pin() else {
            return;
        };
        // PORT: upstream re-inserts the link (corrupting the list) when called
        // twice; here a second call is a no-op.
        if !loop_.check_list.any(|s| s == self) {
            loop_.check_list.push(self.clone());
        }
    }

    /// Port of `wl_event_source_remove`: the fd is unregistered and closed at
    /// once, a timer is disarmed; the source itself is released after the
    /// current dispatch.
    pub fn remove(&self) {
        if self.0.removed.get() {
            return;
        }
        let loop_ = self.0.loop_.try_pin();
        // We need to explicitly remove the fd, since closing the fd isn't
        // enough in case we've dup'ed the fd.
        let fd = self.0.fd.take();
        if let (Some(l), Some(fd)) = (&loop_, &fd) {
            // SAFETY: both fds are open.
            unsafe {
                libc::epoll_ctl(
                    l.epoll.as_raw_fd(),
                    libc::EPOLL_CTL_DEL,
                    fd.as_raw_fd(),
                    std::ptr::null_mut(),
                );
            }
        }
        drop(fd);
        if let (SourceKind::Timer(..), Some(l)) = (&self.0.kind, &loop_) {
            // Disarm the timer (and the loop's timerfd, if necessary), before
            // removing its space in the loop timer heap
            let _ = self.timer_update(0);
            // wl_timer_heap_unreserve
            l.timers.count.set(l.timers.count.get().saturating_sub(1));
        }
        // Set the removed flag to indicate that the timer should NOT be
        // dispatched in `wl_event_loop_dispatch` (TIMER_REMOVED).
        self.0.removed.set(true);
        if let Some(l) = loop_ {
            let removed = l.sources.borrow_mut().remove(&self.0.key);
            drop(removed);
            l.idle_list.borrow_mut().retain(|s| s != self);
            l.check_list.erase_if(|s| s == self);
            l.destroy_list.push(self.clone());
        }
    }

    /// True once `remove()` ran (or the loop was destroyed).
    pub fn is_removed(&self) -> bool {
        self.0.removed.get()
    }
}
