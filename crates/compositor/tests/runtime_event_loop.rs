// HyperWM tests of src/managers/event_loop. The loop is a private `wl_display`'s event loop driven with
// `EventLoop::dispatch`; nothing touches the session or real hardware.
// Expected behaviour is worked out from the event loop manager's and the timer's rules.

use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::event_loop::event_loop_timer::EventLoopTimer;
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_wayland_server::{Display, EventLoop};

/// A display and its loop with a manager installed as the global event loop manager
/// whose timerfd is watched.
struct Fixture {
    _display: Display,
    event_loop: EventLoop,
}

impl Fixture {
    fn new() -> Fixture {
        let display = Display::create().expect("wl_display_create");
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));
        G_EVENT_LOOP_MANAGER.pin().watch_timers();
        Fixture {
            _display: display,
            event_loop,
        }
    }

    fn dispatch(&self) {
        self.event_loop.dispatch(0).expect("dispatch");
    }

    /// Dispatches until `done` or three seconds passed; returns `done()`.
    fn pump(&self, done: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !done() && start.elapsed() < Duration::from_secs(3) {
            self.event_loop.dispatch(5).expect("dispatch");
        }
        done()
    }

    /// Dispatches for `ms` milliseconds.
    fn pump_for(&self, ms: u64) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            self.event_loop.dispatch(2).expect("dispatch");
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        G_EVENT_LOOP_MANAGER.reset();
    }
}

fn mgr() -> hyperwm_utils::memory::Pinned<EventLoopManager> {
    G_EVENT_LOOP_MANAGER.pin()
}

fn log_order() -> Rc<RefCell<Vec<&'static str>>> {
    Rc::new(RefCell::new(Vec::new()))
}

fn timer(ms: u64, f: impl Fn() + 'static) -> Sp<EventLoopTimer> {
    make_shared(EventLoopTimer::new(
        Some(Duration::from_millis(ms)),
        Rc::new(move |_self| f()),
    ))
}

// doLater

#[test]
fn event_loop_do_later_runs_on_dispatch_in_order() {
    let f = Fixture::new();
    let order = log_order();

    for name in ["a", "b", "c"] {
        let o = order.clone();
        mgr().do_later(move || o.borrow_mut().push(name));
    }
    assert!(order.borrow().is_empty());

    f.dispatch();
    assert_eq!(*order.borrow(), vec!["a", "b", "c"]);

    // each function runs once
    f.dispatch();
    assert_eq!(order.borrow().len(), 3);
}

#[test]
fn event_loop_do_later_sequences_increase() {
    let _f = Fixture::new();
    let a = mgr().do_later(|| {});
    let b = mgr().do_later(|| {});
    let c = mgr().do_later(|| {});
    // the counter is process-wide (a static), so tests running in
    // parallel interleave: only the order is checked
    assert!(
        a >= 2,
        "the first sequence is ++LAST_DO_LATER_SEQ starting from 1"
    );
    assert!(b > a);
    assert!(c > b);
}

#[test]
fn event_loop_remove_do_later_cancels_only_that_function() {
    let f = Fixture::new();
    let order = log_order();

    let o = order.clone();
    let a = mgr().do_later(move || o.borrow_mut().push("a"));
    let o = order.clone();
    let _b = mgr().do_later(move || o.borrow_mut().push("b"));

    mgr().remove_do_later(a);
    f.dispatch();
    assert_eq!(*order.borrow(), vec!["b"]);
}

#[test]
fn event_loop_removing_every_do_later_drops_the_idle_source_and_a_new_one_works() {
    let f = Fixture::new();
    let ran = Rc::new(Cell::new(0));

    let r = ran.clone();
    let seq = mgr().do_later(move || r.set(r.get() + 1));
    mgr().remove_do_later(seq);
    f.dispatch();
    assert_eq!(ran.get(), 0);

    // unknown sequences are ignored
    mgr().remove_do_later(u64::MAX);

    let r = ran.clone();
    mgr().do_later(move || r.set(r.get() + 10));
    f.dispatch();
    assert_eq!(ran.get(), 10);
}

#[test]
fn event_loop_do_later_lock_removes_on_drop() {
    let f = Fixture::new();
    let ran = Rc::new(Cell::new(0));

    let r = ran.clone();
    let lock = mgr().do_later_lock(move || r.set(r.get() + 1));
    assert!(lock.seq > 0);
    drop(lock);
    f.dispatch();
    assert_eq!(ran.get(), 0);

    // a kept lock lets the function run
    let r = ran.clone();
    let lock = mgr().do_later_lock(move || r.set(r.get() + 1));
    f.dispatch();
    assert_eq!(ran.get(), 1);
    // dropping the lock after the run removes nothing
    drop(lock);
    f.dispatch();
    assert_eq!(ran.get(), 1);
}

#[test]
fn event_loop_do_later_inside_do_later_runs_in_the_same_dispatch() {
    let f = Fixture::new();
    let order = log_order();

    let o = order.clone();
    mgr().do_later(move || {
        o.borrow_mut().push("outer");
        let o2 = o.clone();
        G_EVENT_LOOP_MANAGER
            .pin()
            .do_later(move || o2.borrow_mut().push("inner"));
    });
    f.dispatch();
    assert_eq!(*order.borrow(), vec!["outer", "inner"]);
}

#[test]
fn event_loop_manager_destruction_removes_pending_functions() {
    let f = Fixture::new();
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    mgr().do_later(move || r.set(true));

    G_EVENT_LOOP_MANAGER.reset();
    f.dispatch();
    assert!(!ran.get());
}

// timers

#[test]
fn event_loop_timer_fires_once_after_its_timeout() {
    let f = Fixture::new();
    let fired = Rc::new(Cell::new(0));

    let fr = fired.clone();
    let t = timer(15, move || fr.set(fr.get() + 1));
    assert!(t.armed());
    mgr().add_timer(t.clone());

    assert!(f.pump(|| fired.get() == 1));
    // the callback ran, the timer disarmed itself (`call` resets the expiry)
    assert!(!t.armed());
    f.pump_for(40);
    assert_eq!(fired.get(), 1);
}

#[test]
fn event_loop_timers_fire_in_order_of_expiry() {
    let f = Fixture::new();
    let order = log_order();

    let o = order.clone();
    let late = timer(60, move || o.borrow_mut().push("late"));
    let o = order.clone();
    let early = timer(15, move || o.borrow_mut().push("early"));
    mgr().add_timer(late.clone());
    mgr().add_timer(early.clone());

    assert!(f.pump(|| order.borrow().len() == 2));
    assert_eq!(*order.borrow(), vec!["early", "late"]);
}

#[test]
fn event_loop_timer_added_twice_is_registered_once() {
    let f = Fixture::new();
    let fired = Rc::new(Cell::new(0));
    let fr = fired.clone();
    let t = timer(10, move || fr.set(fr.get() + 1));
    mgr().add_timer(t.clone());
    mgr().add_timer(t.clone());

    assert!(f.pump(|| fired.get() >= 1));
    f.pump_for(40);
    assert_eq!(fired.get(), 1);
}

#[test]
fn event_loop_removed_timer_does_not_fire() {
    let f = Fixture::new();
    let fired = Rc::new(Cell::new(false));
    let fr = fired.clone();
    let t = timer(10, move || fr.set(true));
    mgr().add_timer(t.clone());
    mgr().remove_timer(t.clone());
    // removing a timer that is not registered does nothing
    mgr().remove_timer(t.clone());

    f.pump_for(60);
    assert!(!fired.get());
}

#[test]
fn event_loop_cancelled_timer_does_not_fire() {
    let f = Fixture::new();
    let fired = Rc::new(Cell::new(false));
    let fr = fired.clone();
    let t = timer(10, move || fr.set(true));
    mgr().add_timer(t.clone());

    t.cancel();
    assert!(t.cancelled());
    assert!(!t.armed());

    f.pump_for(60);
    assert!(!fired.get());
}

#[test]
fn event_loop_disarmed_timer_does_not_fire_and_can_be_rearmed() {
    let f = Fixture::new();
    let fired = Rc::new(Cell::new(0));
    let fr = fired.clone();
    let t = timer(10, move || fr.set(fr.get() + 1));
    mgr().add_timer(t.clone());

    t.update_timeout(None);
    assert!(!t.armed());
    f.pump_for(50);
    assert_eq!(fired.get(), 0);

    t.update_timeout(Some(Duration::from_millis(10)));
    assert!(t.armed());
    assert!(f.pump(|| fired.get() == 1));

    // and again, from inside the loop
    t.update_timeout(Some(Duration::from_millis(10)));
    assert!(f.pump(|| fired.get() == 2));
}

#[test]
fn event_loop_timer_without_outside_reference_is_dropped_not_called() {
    let f = Fixture::new();
    let fired = Rc::new(Cell::new(false));
    let fr = fired.clone();
    // "Note: will remove the timer if the ptr is lost."
    mgr().add_timer(timer(10, move || fr.set(true)));

    f.pump_for(60);
    assert!(!fired.get());
}

#[test]
fn event_loop_timer_callback_gets_the_timer() {
    let f = Fixture::new();
    let seen = Rc::new(Cell::new(false));
    let s = seen.clone();
    let t: Sp<EventLoopTimer> = make_shared(EventLoopTimer::new(
        Some(Duration::from_millis(5)),
        Rc::new(move |me: Sp<EventLoopTimer>| {
            // `call` resets the expiry before the callback runs
            s.set(!me.armed() && !me.cancelled());
        }),
    ));
    mgr().add_timer(t.clone());

    assert!(f.pump(|| seen.get()));
}

#[test]
fn event_loop_timer_state_queries() {
    let _f = Fixture::new();

    let none = EventLoopTimer::new(None, Rc::new(|_| {}));
    assert!(!none.armed());
    assert!(!none.passed());
    assert_eq!(none.left_us(), f32::MAX);
    assert!(!none.cancelled());

    let t = EventLoopTimer::new(Some(Duration::from_secs(1)), Rc::new(|_| {}));
    assert!(t.armed());
    assert!(!t.passed());
    let left = t.left_us();
    assert!(left > 0.0 && left <= 1_000_000.0, "left_us = {left}");

    let past = EventLoopTimer::new(Some(Duration::ZERO), Rc::new(|_| {}));
    std::thread::sleep(Duration::from_millis(5));
    assert!(past.passed());
    assert!(past.left_us() <= 0.0);

    t.cancel();
    assert!(t.cancelled());
    assert!(!t.armed());
    assert_eq!(t.left_us(), f32::MAX);
}

// readable waiters

fn pipe() -> (OwnedFd, OwnedFd) {
    rustix::pipe::pipe().expect("pipe")
}

#[test]
fn event_loop_readable_waiter_runs_once_when_the_fd_becomes_readable() {
    let f = Fixture::new();
    let (r, w) = pipe();
    // the waiter owns `r` and closes it when it is gone; this keeps the pipe open
    let _keep = r.try_clone().unwrap();
    let ran = Rc::new(Cell::new(0));

    let rn = ran.clone();
    let waiter = mgr().do_on_readable(FileDescriptor::from(r), move || rn.set(rn.get() + 1));
    assert!(waiter.valid());

    f.pump_for(20);
    assert_eq!(ran.get(), 0);

    rustix::io::write(&w, b"x").unwrap();
    assert!(f.pump(|| ran.get() == 1));

    // the waiter is gone after running once
    assert!(waiter.expired() || !waiter.valid());
    rustix::io::write(&w, b"y").unwrap();
    f.pump_for(30);
    assert_eq!(ran.get(), 1);
}

#[test]
fn event_loop_readable_waiter_runs_immediately_when_already_readable() {
    let _f = Fixture::new();
    let (r, w) = pipe();
    rustix::io::write(&w, b"x").unwrap();

    let ran = Rc::new(Cell::new(false));
    let rn = ran.clone();
    let waiter = mgr().do_on_readable(FileDescriptor::from(r), move || rn.set(true));
    assert!(ran.get());
    assert!(!waiter.valid(), "doOnReadable returns nullptr in this case");
}

#[test]
fn event_loop_readable_waiter_runs_immediately_for_an_invalid_fd() {
    let _f = Fixture::new();
    let ran = Rc::new(Cell::new(false));
    let rn = ran.clone();
    let waiter = mgr().do_on_readable(FileDescriptor::new(), move || rn.set(true));
    assert!(ran.get());
    assert!(!waiter.valid());
}

#[test]
fn event_loop_removed_readable_waiter_never_runs() {
    let f = Fixture::new();
    let (r, w) = pipe();
    // the waiter owns `r` and closes it when it is gone; this keeps the pipe open
    let _keep = r.try_clone().unwrap();
    let ran = Rc::new(Cell::new(false));

    let rn = ran.clone();
    let waiter = mgr().do_on_readable(FileDescriptor::from(r), move || rn.set(true));
    mgr().remove_readable_waiter(&waiter);
    assert!(!waiter.valid());

    rustix::io::write(&w, b"x").unwrap();
    f.pump_for(40);
    assert!(!ran.get());

    // a null waiter is ignored
    mgr().remove_readable_waiter(&hyperwm_utils::memory::Wp::null());
}

#[test]
fn event_loop_readable_waiter_on_hangup_is_dropped_without_running() {
    let f = Fixture::new();
    let (r, w) = pipe();
    let ran = Rc::new(Cell::new(false));

    let rn = ran.clone();
    let waiter = mgr().do_on_readable(FileDescriptor::from(r), move || rn.set(true));
    assert!(waiter.valid());

    // the write end closes without data: EPOLLHUP, no readable data
    drop(w);
    assert!(f.pump(|| !waiter.valid()));
    assert!(!ran.get());
}

#[test]
fn event_loop_readable_waiter_function_may_register_another() {
    let f = Fixture::new();
    let (r1, w1) = pipe();
    let (r2, w2) = pipe();
    let order = log_order();

    let o = order.clone();
    mgr().do_on_readable(FileDescriptor::from(r1), move || {
        o.borrow_mut().push("first");
        let o2 = o.clone();
        G_EVENT_LOOP_MANAGER
            .pin()
            .do_on_readable(FileDescriptor::from(r2), move || {
                o2.borrow_mut().push("second")
            });
    });

    rustix::io::write(&w1, b"x").unwrap();
    assert!(f.pump(|| order.borrow().len() == 1));
    rustix::io::write(&w2, b"x").unwrap();
    assert!(f.pump(|| order.borrow().len() == 2));
    assert_eq!(*order.borrow(), vec!["first", "second"]);
}

// the backend's poll fds (sync_poll_fds)

fn poll_fd(fd: &OwnedFd, counter: &Rc<Cell<u32>>) -> Sp<hyperwm_backend::backend::backend::PollFd> {
    use std::os::fd::AsRawFd;
    let c = counter.clone();
    make_shared(hyperwm_backend::backend::backend::PollFd {
        fd: fd.as_raw_fd(),
        on_signal: Some(Rc::new(move || c.set(c.get() + 1))),
    })
}

#[test]
fn event_loop_poll_fds_get_event_sources_that_call_on_signal() {
    let f = Fixture::new();
    let (r, w) = pipe();
    let hits = Rc::new(Cell::new(0));

    mgr().apply_poll_fds(vec![poll_fd(&r, &hits)]);
    f.pump_for(20);
    assert_eq!(hits.get(), 0);

    rustix::io::write(&w, b"x").unwrap();
    assert!(f.pump(|| hits.get() >= 1));
}

#[test]
fn event_loop_poll_fds_already_watched_are_kept_once() {
    let f = Fixture::new();
    let (r, w) = pipe();
    let hits = Rc::new(Cell::new(0));
    let pfd = poll_fd(&r, &hits);

    mgr().apply_poll_fds(vec![pfd.clone()]);
    // the same fd again: no second event source
    mgr().apply_poll_fds(vec![pfd.clone(), pfd.clone()]);

    rustix::io::write(&w, b"x").unwrap();
    // one dispatch with one source: `on_signal` runs once per dispatch round that sees the fd
    f.event_loop.dispatch(50).unwrap();
    assert_eq!(hits.get(), 1);
    let _ = pfd;
}

#[test]
fn event_loop_poll_fds_that_disappear_lose_their_event_source() {
    let f = Fixture::new();
    let (r1, w1) = pipe();
    let (r2, w2) = pipe();
    let hits1 = Rc::new(Cell::new(0));
    let hits2 = Rc::new(Cell::new(0));

    mgr().apply_poll_fds(vec![poll_fd(&r1, &hits1), poll_fd(&r2, &hits2)]);

    // the first fd is gone from the backend's list
    mgr().apply_poll_fds(vec![poll_fd(&r2, &hits2)]);

    rustix::io::write(&w1, b"x").unwrap();
    f.pump_for(40);
    assert_eq!(hits1.get(), 0);

    rustix::io::write(&w2, b"x").unwrap();
    assert!(f.pump(|| hits2.get() >= 1));

    // an empty list removes the rest
    mgr().apply_poll_fds(vec![]);
    let before = hits2.get();
    rustix::io::write(&w2, b"y").unwrap();
    f.pump_for(40);
    assert_eq!(hits2.get(), before);
}

#[test]
fn event_loop_manager_destruction_removes_the_poll_fd_sources() {
    let f = Fixture::new();
    let (r, w) = pipe();
    let hits = Rc::new(Cell::new(0));
    mgr().apply_poll_fds(vec![poll_fd(&r, &hits)]);

    G_EVENT_LOOP_MANAGER.reset();
    rustix::io::write(&w, b"x").unwrap();
    f.dispatch();
    assert_eq!(hits.get(), 0);
}
