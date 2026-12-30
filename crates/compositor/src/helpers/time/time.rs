// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Contract (architect of the fleet Skeleton): the type aliases and the
// function signatures; owner: helpers, which writes the bodies.
//
// Steady time points are a `Duration` since the CLOCK_MONOTONIC epoch (`SteadyTp`, as hyperwm-backend's `SteadyTimePoint` and hyperwm-utils' timers); system time points are `std::time::SystemTime`; durations are `Duration`.
// The overloads are named `millis_steady`/`millis_system` and `sec_nsec_steady`/`sec_nsec_system` (docs/CONVENTIONS.md, section 6).
// `till` returns a `Duration`, which cannot be negative: a point in the past gives zero (its only caller treats a non-positive delay as "no delay").
// A `SystemTime` before the Unix epoch counts as the epoch itself.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::time::{ClockId, Timespec, clock_gettime};

pub type SteadyTp = Duration;
pub type SystemTp = SystemTime;
pub type SteadyDur = Duration;
pub type SystemDur = Duration;

const TIMESPEC_NSEC_PER_SEC: u64 = 1_000_000_000;

/// Seconds and nanoseconds, as unsigned values (a `(u64, u64)` pair whose
/// arithmetic wraps).
type SNs = (u64, u64);

fn timediff(a: &SNs, b: &SNs) -> SNs {
    let mut d: SNs = (0, 0);

    d.0 = a.0.wrapping_sub(b.0);
    if a.1 >= b.1 {
        d.1 = a.1 - b.1;
    } else {
        d.1 = (TIMESPEC_NSEC_PER_SEC + a.1).wrapping_sub(b.1);
        d.0 = d.0.wrapping_sub(1);
    }

    d
}

fn timeadd(a: &SNs, b: &SNs) -> SNs {
    let mut d: SNs = (0, 0);

    d.0 = a.0.wrapping_add(b.0);
    if a.1.wrapping_add(b.1) >= TIMESPEC_NSEC_PER_SEC {
        d.1 = a.1.wrapping_add(b.1) - TIMESPEC_NSEC_PER_SEC;
        d.0 = d.0.wrapping_add(1);
    } else {
        d.1 = a.1.wrapping_add(b.1);
    }

    d
}

pub fn steady_now() -> SteadyTp {
    let ts = clock_gettime(ClockId::Monotonic);
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

pub fn system_now() -> SystemTp {
    SystemTime::now()
}

pub fn millis_steady(tp: &SteadyTp) -> u64 {
    tp.as_millis() as u64
}

pub fn sec_nsec_steady(tp: &SteadyTp) -> (u64, u64) {
    let sec = tp.as_secs();
    let nsecdur = *tp - Duration::from_secs(sec);
    (sec, nsecdur.as_nanos() as u64)
}

fn since_epoch(tp: &SystemTp) -> Duration {
    tp.duration_since(UNIX_EPOCH).unwrap_or_default()
}

pub fn millis_system(tp: &SystemTp) -> u64 {
    since_epoch(tp).as_millis() as u64
}

pub fn sec_nsec_system(tp: &SystemTp) -> (u64, u64) {
    let since = since_epoch(tp);
    let sec = since.as_secs();
    let nsecdur = since - Duration::from_secs(sec);
    (sec, nsecdur.as_nanos() as u64)
}

// The std clocks are not guaranteed to be CLOCK_REALTIME (system) and
// CLOCK_MONOTONIC (steady); on Linux they are, but the offset between them
// is measured instead of assumed.
// In general, this may shift the time around by a couple hundred ns, which
// does not matter in practice.

/// The difference between the clocks seen through `clock_gettime` and
/// through the std clocks (both REAL - MONO), used by the conversions from
/// and to `timespec`.
fn clock_correction() -> SNs {
    let mono = clock_gettime(ClockId::Monotonic);
    let real = clock_gettime(ClockId::Realtime);
    let now = steady_now();
    let now_sys = system_now();
    let std_steady = sec_nsec_steady(&now);
    let std_real = sec_nsec_system(&now_sys);

    // timespec difference, REAL - MONO
    let mut diff: SNs = (0, 0);
    diff.0 = (real.tv_sec as u64).wrapping_sub(mono.tv_sec as u64);
    if real.tv_nsec >= mono.tv_nsec {
        diff.1 = (real.tv_nsec - mono.tv_nsec) as u64;
    } else {
        diff.1 = (TIMESPEC_NSEC_PER_SEC as i64 + real.tv_nsec as i64 - mono.tv_nsec as i64) as u64;
        diff.0 = diff.0.wrapping_sub(1);
    }

    // STD difference, REAL - MONO
    let diff2 = timediff(&std_real, &std_steady);

    if diff.0 >= diff2.0 || (diff.0 == diff2.0 && diff.1 >= diff2.1) {
        timediff(&diff, &diff2)
    } else {
        timediff(&diff2, &diff)
    }
}

/// Creates a value from timespec.
pub fn from_timespec(ts: &Timespec) -> SteadyTp {
    let diff_final = clock_correction();
    let monotime: SNs = (ts.tv_sec as u64, ts.tv_nsec as u64);

    let sum = timeadd(&monotime, &diff_final);
    Duration::from_secs(sum.0) + Duration::from_nanos(sum.1)
}

/// Converts to timespec.
pub fn to_timespec(tp: &SteadyTp) -> Timespec {
    let diff_final = clock_correction();
    let tp_time = sec_nsec_steady(tp);

    let sum = timeadd(&tp_time, &diff_final);
    Timespec {
        tv_sec: sum.0 as _,
        tv_nsec: sum.1 as _,
    }
}

pub fn till(ts: &Timespec) -> SteadyDur {
    let mono = clock_gettime(ClockId::Monotonic);
    let delay = (ts.tv_sec - mono.tv_sec)
        .wrapping_mul(1_000_000_000)
        .wrapping_add(ts.tv_nsec - mono.tv_nsec);
    // Negative delays saturate to zero (see the file header).
    Duration::from_nanos(delay.max(0) as u64)
}
