// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the frame scheduler and its running guard. Expected values
// follow the scheduler's documented lifecycle.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_backend::backend::frame_scheduler::{FrameRunningGuard, FrameScheduler};

fn count_reschedules(s: &FrameScheduler) -> (Rc<Cell<u32>>, hyperwm_utils::signal::ListenerHandle) {
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    let listener = s.reschedule_needed.listen(move |_| c.set(c.get() + 1));
    (count, listener)
}

#[test]
fn fresh_scheduler_can_schedule() {
    let s = FrameScheduler::default();
    assert!(!s.frame_in_flight());
    assert!(!s.frame_scheduled());
    assert!(!s.frame_running());
    assert!(s.can_schedule());
}

#[test]
fn submitted_frame_is_in_flight_until_complete() {
    let s = FrameScheduler::default();
    s.on_frame_submitted();
    assert!(s.frame_in_flight());
    assert!(!s.can_schedule());
    s.on_frame_complete();
    assert!(!s.frame_in_flight());
    assert!(s.can_schedule());
}

#[test]
fn on_frame_complete_does_not_emit_frame_ready() {
    // State only: the backend fires frame_ready itself (header comment).
    let s = FrameScheduler::default();
    let fired = Rc::new(Cell::new(false));
    let f = fired.clone();
    let _l = s.frame_ready.listen(move |_| f.set(true));
    s.on_frame_submitted();
    s.on_frame_complete();
    assert!(!fired.get());
}

#[test]
fn scheduled_and_running_block_scheduling() {
    let s = FrameScheduler::default();
    s.set_frame_scheduled(true);
    assert!(s.frame_scheduled());
    assert!(!s.can_schedule());
    s.set_frame_scheduled(false);
    assert!(s.can_schedule());

    s.set_frame_running(true);
    assert!(s.frame_running());
    assert!(!s.can_schedule());
    s.set_frame_running(false);
    assert!(s.can_schedule());
}

#[test]
fn invalidate_resets_everything() {
    let s = FrameScheduler::default();
    s.on_frame_submitted();
    s.set_frame_scheduled(true);
    s.set_frame_running(true);
    s.request_reschedule();
    s.invalidate();
    assert!(!s.frame_in_flight());
    assert!(!s.frame_scheduled());
    assert!(!s.frame_running());
    assert!(s.can_schedule());

    // the reschedule request was dropped too
    let (count, _l) = count_reschedules(&s);
    drop(FrameRunningGuard::new(&s));
    assert_eq!(count.get(), 0);
}

#[test]
fn guard_sets_and_clears_frame_running() {
    let s = FrameScheduler::default();
    {
        let _guard = FrameRunningGuard::new(&s);
        assert!(s.frame_running());
        assert!(!s.can_schedule());
    }
    assert!(!s.frame_running());
}

#[test]
fn guard_without_request_does_not_reschedule() {
    let s = FrameScheduler::default();
    let (count, _l) = count_reschedules(&s);
    drop(FrameRunningGuard::new(&s));
    assert_eq!(count.get(), 0);
}

#[test]
fn guard_reschedules_once_when_requested() {
    let s = FrameScheduler::default();
    let (count, _l) = count_reschedules(&s);
    {
        let _guard = FrameRunningGuard::new(&s);
        s.request_reschedule();
    }
    assert_eq!(count.get(), 1);

    // the request is consumed
    drop(FrameRunningGuard::new(&s));
    assert_eq!(count.get(), 1);
}

#[test]
fn guard_skips_reschedule_when_frame_already_scheduled() {
    // "the running frame committed, or something already armed an idle frame"
    let s = FrameScheduler::default();
    let (count, _l) = count_reschedules(&s);
    {
        let _guard = FrameRunningGuard::new(&s);
        s.request_reschedule();
        s.set_frame_scheduled(true);
    }
    assert_eq!(count.get(), 0);
    assert!(!s.frame_running());

    // the request was consumed even though nothing fired
    s.set_frame_scheduled(false);
    drop(FrameRunningGuard::new(&s));
    assert_eq!(count.get(), 0);
}

#[test]
fn guard_skips_reschedule_when_frame_in_flight() {
    let s = FrameScheduler::default();
    let (count, _l) = count_reschedules(&s);
    {
        let _guard = FrameRunningGuard::new(&s);
        s.request_reschedule();
        s.on_frame_submitted();
    }
    assert_eq!(count.get(), 0);
}

#[test]
fn reschedule_handler_sees_frame_not_running() {
    // the guard clears frame_running before it emits, so a handler may schedule again
    let s = Rc::new(FrameScheduler::default());
    let seen = Rc::new(Cell::new(None));
    let _l = {
        let s2 = Rc::downgrade(&s);
        let seen = seen.clone();
        s.reschedule_needed.listen(move |_| {
            let s = s2.upgrade().unwrap();
            seen.set(Some((s.frame_running(), s.can_schedule())));
            s.set_frame_scheduled(true);
        })
    };
    {
        let _guard = FrameRunningGuard::new(&s);
        s.request_reschedule();
    }
    assert_eq!(seen.get(), Some((false, true)));
    assert!(s.frame_scheduled());
}

#[test]
fn reentrant_guard_inside_handler() {
    // a handler that runs a nested frame cannot strand frame_running
    let s = Rc::new(FrameScheduler::default());
    let depth = Rc::new(Cell::new(0));
    let _l = {
        let s2 = Rc::downgrade(&s);
        let depth = depth.clone();
        s.reschedule_needed.listen(move |_| {
            let s = s2.upgrade().unwrap();
            depth.set(depth.get() + 1);
            if depth.get() < 3 {
                let _guard = FrameRunningGuard::new(&s);
                s.request_reschedule();
            }
        })
    };
    {
        let _guard = FrameRunningGuard::new(&s);
        s.request_reschedule();
    }
    assert_eq!(depth.get(), 3);
    assert!(!s.frame_running());
    assert!(s.can_schedule());
}
