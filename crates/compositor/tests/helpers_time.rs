// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests: helpers/time (the time and timer helpers).
//
// Expected values come from the time helpers' definitions: steady time points are
// CLOCK_MONOTONIC, system time points CLOCK_REALTIME, and the timespec
// conversions are inverse to each other up to the clock correction
// the helpers allow ("a couple hundred ns").

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hyperwm_compositor::helpers::time::time::*;
use hyperwm_compositor::helpers::time::timer::Timer;
use rustix::time::{ClockId, Timespec, clock_gettime};

fn mono() -> Duration {
    let ts = clock_gettime(ClockId::Monotonic);
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

#[test]
fn steady_now_is_clock_monotonic() {
    let before = mono();
    let now = steady_now();
    let after = mono();
    assert!(before <= now && now <= after);
}

#[test]
fn system_now_is_the_wall_clock() {
    let before = SystemTime::now();
    let now = system_now();
    let after = SystemTime::now();
    assert!(before <= now && now <= after);
}

#[test]
fn millis_and_sec_nsec_of_steady_points() {
    let tp = Duration::new(12, 345_678_901);
    assert_eq!(millis_steady(&tp), 12_345);
    assert_eq!(sec_nsec_steady(&tp), (12, 345_678_901));
    assert_eq!(sec_nsec_steady(&Duration::ZERO), (0, 0));
}

#[test]
fn millis_and_sec_nsec_of_system_points() {
    let tp = UNIX_EPOCH + Duration::new(1_700_000_000, 999_999_999);
    assert_eq!(millis_system(&tp), 1_700_000_000_999);
    assert_eq!(sec_nsec_system(&tp), (1_700_000_000, 999_999_999));
    // Before the epoch: counted as the epoch (see time.rs).
    assert_eq!(millis_system(&(UNIX_EPOCH - Duration::from_secs(5))), 0);
}

#[test]
fn timespec_round_trip() {
    let tp = steady_now() + Duration::from_millis(1500);
    let ts = to_timespec(&tp);
    let back = from_timespec(&ts);
    let diff = back.abs_diff(tp);
    assert!(diff < Duration::from_micros(100), "{diff:?}");

    // A timespec on CLOCK_MONOTONIC maps to the same steady point.
    let ts = Timespec {
        tv_sec: 1000,
        tv_nsec: 5,
    };
    let tp = from_timespec(&ts);
    let diff = tp.abs_diff(Duration::new(1000, 5));
    assert!(diff < Duration::from_micros(100), "{diff:?}");
}

#[test]
fn till_future_and_past() {
    let now = clock_gettime(ClockId::Monotonic);
    let future = Timespec {
        tv_sec: now.tv_sec + 10,
        tv_nsec: now.tv_nsec,
    };
    let d = till(&future);
    assert!(d <= Duration::from_secs(10) && d > Duration::from_secs(9));

    let past = Timespec {
        tv_sec: now.tv_sec - 10,
        tv_nsec: now.tv_nsec,
    };
    assert_eq!(till(&past), Duration::ZERO);
}

#[test]
fn timer_measures_since_reset() {
    let mut timer = Timer::default();
    timer.reset();
    let reset_at = *timer.chrono();
    assert!(reset_at <= steady_now());
    std::thread::sleep(Duration::from_millis(20));
    let ms = timer.get_millis();
    let s = timer.get_seconds();
    assert!(ms >= 20.0, "{ms}");
    assert!((0.02..10.0).contains(&s), "{s}");
    assert_eq!(*timer.chrono(), reset_at);
}
