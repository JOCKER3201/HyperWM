// Ported from libwayland 1.26.0 (MIT):
//   tests/event-loop-test.c
// See LICENSES/wayland-MIT.txt.
//
// PORT: signals are raised for the calling thread (`raise`), not the
// process (`kill(getpid())`): the test harness runs tests on several threads
// and only the dispatching thread blocks the signal. Each test uses its own
// signal so parallel tests do not see each other's.
// PORT: `wl_event_loop_get_destroy_listener` has no counterpart; the destroy
// listener test checks the dropped listener instead.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_wayland_server::{Display, EventLoop, EventSource, FdMask};

#[test]
fn event_loop_post_dispatch_check() {
    let lp = EventLoop::create().unwrap();
    let (_w, r) = UnixStream::pair().unwrap();
    let dispatch_ran = Rc::new(Cell::new(0));
    let d = dispatch_ran.clone();
    let source = lp
        .add_fd(r.as_fd(), FdMask::READABLE, move |_, mask| {
            assert_eq!(mask, FdMask(0));
            d.set(d.get() + 1);
            0
        })
        .unwrap();
    source.check();
    lp.dispatch(0).unwrap();
    assert_eq!(dispatch_ran.get(), 1);
    source.remove();
    lp.destroy();
}

#[test]
fn event_loop_free_source_with_data() {
    // We have no guarantee from epoll on the order in which it reports
    // events, so two fd sources each remove the other and only one of them
    // may run.
    let lp = EventLoop::create().unwrap();
    let (mut w1, r1) = UnixStream::pair().unwrap();
    let (mut w2, r2) = UnixStream::pair().unwrap();
    let sources: Rc<RefCell<[Option<EventSource>; 2]>> = Rc::new(RefCell::new([None, None]));
    let count = Rc::new(Cell::new(0));
    let fds = [r1.as_raw_fd(), r2.as_raw_fd()];
    let make = |sources: Rc<RefCell<[Option<EventSource>; 2]>>, count: Rc<Cell<i32>>| {
        move |fd: RawFd, _mask: FdMask| {
            count.set(count.get() + 1);
            // Remove the other source.
            let other = if fd == fds[0] {
                1
            } else if fd == fds[1] {
                0
            } else {
                panic!("unexpected fd {fd}");
            };
            let s = sources.borrow_mut()[other].take();
            s.unwrap().remove();
            1
        }
    };
    let s1 = lp
        .add_fd(
            r1.as_fd(),
            FdMask::READABLE,
            make(sources.clone(), count.clone()),
        )
        .unwrap();
    let s2 = lp
        .add_fd(
            r2.as_fd(),
            FdMask::READABLE,
            make(sources.clone(), count.clone()),
        )
        .unwrap();
    *sources.borrow_mut() = [Some(s1), Some(s2)];
    w1.write_all(&5i32.to_ne_bytes()).unwrap();
    w2.write_all(&5i32.to_ne_bytes()).unwrap();
    lp.dispatch(0).unwrap();
    assert_eq!(count.get(), 1);
    let left = std::mem::take(&mut *sources.borrow_mut());
    for s in left.into_iter().flatten() {
        s.remove();
    }
    lp.destroy();
}

fn raise(signo: i32) {
    // SAFETY: the signal targets this thread, which blocks it (add_signal).
    assert_eq!(unsafe { libc::raise(signo) }, 0);
}

#[test]
fn event_loop_signal() {
    let lp = EventLoop::create().unwrap();
    let got_it = Rc::new(Cell::new(0));
    let g = got_it.clone();
    let source = lp
        .add_signal(libc::SIGUSR1, move |signo| {
            assert_eq!(signo, libc::SIGUSR1);
            g.set(g.get() + 1);
            1
        })
        .unwrap();
    lp.dispatch(0).unwrap();
    assert_eq!(got_it.get(), 0);
    raise(libc::SIGUSR1);
    lp.dispatch(1000).unwrap();
    assert_eq!(got_it.get(), 1);
    source.remove();
    lp.destroy();
}

#[test]
fn event_loop_multiple_same_signals() {
    let lp = EventLoop::create().unwrap();
    let calls_no = Rc::new(Cell::new(0));
    let mk = |c: Rc<Cell<i32>>| {
        move |signo: i32| {
            assert_eq!(signo, libc::SIGUSR2);
            c.set(c.get() + 1);
            1
        }
    };
    let s1 = lp.add_signal(libc::SIGUSR2, mk(calls_no.clone())).unwrap();
    let s2 = lp.add_signal(libc::SIGUSR2, mk(calls_no.clone())).unwrap();
    lp.dispatch(0).unwrap();
    assert_eq!(calls_no.get(), 0);
    // Try it more times
    for _ in 0..5 {
        calls_no.set(0);
        raise(libc::SIGUSR2);
        lp.dispatch(1000).unwrap();
        assert_eq!(calls_no.get(), 2);
    }
    s1.remove();
    // Try it again with one source
    calls_no.set(0);
    raise(libc::SIGUSR2);
    lp.dispatch(1000).unwrap();
    assert_eq!(calls_no.get(), 1);
    s2.remove();
    lp.destroy();
}

#[test]
fn event_loop_timer_updates() {
    // Two timers expire at the same time (after 10ms). The first timer to
    // receive its expiry callback updates the other timer with a much larger
    // timeout (1s); that must not delay the second timer's callback.
    let lp = EventLoop::create().unwrap();
    let count = Rc::new(Cell::new(0));
    let sources: Rc<RefCell<Vec<EventSource>>> = Rc::new(RefCell::new(Vec::new()));
    let mk = |other: usize| {
        let (count, sources) = (count.clone(), sources.clone());
        move || {
            count.set(count.get() + 1);
            let s = sources.borrow()[other].clone();
            s.timer_update(1000).unwrap();
            1
        }
    };
    let s1 = lp.add_timer(mk(1)).unwrap();
    s1.timer_update(10).unwrap();
    let s2 = lp.add_timer(mk(0)).unwrap();
    s2.timer_update(10).unwrap();
    sources.borrow_mut().extend([s1.clone(), s2.clone()]);
    std::thread::sleep(Duration::from_millis(15));
    let start = Instant::now();
    lp.dispatch(20).unwrap();
    assert_eq!(count.get(), 2);
    assert!(start.elapsed() < Duration::from_secs(1));
    s1.remove();
    s2.remove();
    lp.destroy();
}

#[test]
fn event_loop_timer_order() {
    // Only timers 1, 3, 5, ..., 19 (in that order) are dispatched.
    let lp = EventLoop::create().unwrap();
    let last = Rc::new(Cell::new(-1));
    let mut order = Vec::new();
    for i in 0..20 {
        let last = last.clone();
        let source = lp
            .add_timer(move || {
                // Check that the timers have the correct sequence
                assert_eq!(i, last.get() + 2);
                last.set(i);
                0
            })
            .unwrap();
        source.timer_update(10).unwrap();
        order.push(source);
    }
    for i in 0..20 {
        // Permute the order in which timers are updated, so as to more
        // exhaustively test the underlying priority queue code
        let j = ((i + 3) * 17) % 20;
        order[j].timer_update(j as i32).unwrap();
    }
    for i in (0..20).step_by(2) {
        order[i].timer_update(0).unwrap();
    }
    // Wait until all timers are due
    std::thread::sleep(Duration::from_millis(21));
    lp.dispatch(0).unwrap();
    assert_eq!(last.get(), 19);
    for s in &order {
        s.remove();
    }
    lp.destroy();
}

#[test]
fn event_loop_timer_cancellation() {
    // When several timers are dispatched in one `dispatch`, a callback that
    // modifies the others only prevents their callbacks when it removes
    // them, not when it disarms or reschedules them.
    let lp = EventLoop::create().unwrap();
    let timers: Rc<RefCell<Vec<EventSource>>> = Rc::new(RefCell::new(Vec::new()));
    let order = Rc::new(RefCell::new([0; 4]));
    let called = Rc::new(Cell::new(0));
    let first = Rc::new(Cell::new(0usize));
    for i in 0..4 {
        let (timers_c, order, called, first) =
            (timers.clone(), order.clone(), called.clone(), first.clone());
        let t = lp
            .add_timer(move || {
                called.set(called.get() + 1);
                order.borrow_mut()[i] = called.get();
                if called.get() == 1 {
                    first.set(i);
                    let all = timers_c.borrow().clone();
                    // Removing a timer always prevents its callback from
                    // being called ...
                    all[(i + 1) % 4].remove();
                    // ... but disarming or rescheduling a timer does not.
                    all[(i + 2) % 4].timer_update(0).unwrap();
                    all[(i + 3) % 4].timer_update(2_000_000_000).unwrap();
                }
                0
            })
            .unwrap();
        t.timer_update(1).unwrap();
        timers.borrow_mut().push(t);
    }
    std::thread::sleep(Duration::from_millis(2));
    lp.dispatch(0).unwrap();
    let f = first.get();
    let o = *order.borrow();
    assert_eq!(o[f], 1);
    assert_eq!(o[(f + 1) % 4], 0);
    assert!(o[(f + 2) % 4] > 1);
    assert!(o[(f + 3) % 4] > 1);
    let all = timers.borrow().clone();
    all[f].remove();
    all[(f + 2) % 4].remove();
    all[(f + 3) % 4].remove();
    lp.destroy();
}

#[test]
fn event_loop_destroy() {
    let lp = EventLoop::create().unwrap();
    let a = Rc::new(Cell::new(false));
    let b = Rc::new(Cell::new(false));
    let (a2, b2) = (a.clone(), b.clone());
    let la = lp.events().destroy.listen(move |_| a2.set(true));
    let _lb = lp.events().destroy.listen(move |_| b2.set(true));
    drop(la);
    lp.destroy();
    assert!(!a.get());
    assert!(b.get());

    // Test to make sure it gets fired on display destruction
    let display = Display::create().unwrap();
    let lp = display.get_event_loop();
    a.set(false);
    let a2 = a.clone();
    let _la = lp.events().destroy.listen(move |_| a2.set(true));
    display.destroy();
    assert!(a.get());
}

#[test]
fn idle_runs_once_and_can_be_removed() {
    let lp = EventLoop::create().unwrap();
    let hits = Rc::new(Cell::new(0));
    let h = hits.clone();
    lp.add_idle(move || h.set(h.get() + 1));
    let h = hits.clone();
    let removed = lp.add_idle(move || h.set(h.get() + 100));
    removed.remove();
    lp.dispatch_idle();
    lp.dispatch_idle();
    assert_eq!(hits.get(), 1);
    // An idle added from an idle callback runs in the same pass.
    let (h, l2) = (hits.clone(), lp.clone());
    lp.add_idle(move || {
        let h = h.clone();
        l2.add_idle(move || h.set(h.get() + 10));
    });
    lp.dispatch_idle();
    assert_eq!(hits.get(), 11);
}

#[test]
fn removed_timer_is_not_dispatched_and_timerfd_is_shared() {
    let lp = EventLoop::create().unwrap();
    let hits = Rc::new(Cell::new(0));
    let h = hits.clone();
    let t1 = lp
        .add_timer(move || {
            h.set(h.get() + 1);
            0
        })
        .unwrap();
    let h = hits.clone();
    let t2 = lp
        .add_timer(move || {
            h.set(h.get() + 10);
            0
        })
        .unwrap();
    t1.timer_update(1).unwrap();
    t2.timer_update(1).unwrap();
    t2.remove();
    std::thread::sleep(Duration::from_millis(3));
    lp.dispatch(0).unwrap();
    assert_eq!(hits.get(), 1);
    // A disarmed timer stays quiet.
    t1.timer_update(1).unwrap();
    t1.timer_update(0).unwrap();
    lp.dispatch(20).unwrap();
    assert_eq!(hits.get(), 1);
    t1.remove();
}
