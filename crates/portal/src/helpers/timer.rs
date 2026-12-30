// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The callback is an `Rc<dyn Fn()>`; the timer thread is a hypertk-core timer (core/portal_manager.rs).

use std::rc::Rc;
use std::time::{Duration, Instant};

/// A timer with a callback and a duration in milliseconds.
#[derive(Clone)]
pub struct Timer {
    pub callback: Rc<dyn Fn()>,
    start: Instant,
    duration: f32,
}

impl Timer {
    /// Creates a new instance.
    pub fn new(ms: f32, callback: impl Fn() + 'static) -> Timer {
        Timer {
            duration: ms,
            start: Instant::now(),
            callback: Rc::new(callback),
        }
    }

    /// Whether the duration (whole milliseconds) has gone by.
    pub fn passed(&self) -> bool {
        Instant::now() > self.start + Duration::from_millis(self.duration.max(0.0) as u64)
    }

    /// The milliseconds since the timer started.
    pub fn passed_ms(&self) -> f32 {
        self.start.elapsed().as_millis() as f32
    }

    /// The duration in milliseconds.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// When the timer is due (the instant `passed()` becomes true).
    pub fn deadline(&self) -> Instant {
        self.start + Duration::from_millis(self.duration.max(0.0) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_timer_passes_at_once_and_keeps_duration() {
        let t = Timer::new(0.0, || {});
        std::thread::sleep(Duration::from_millis(1));
        assert!(t.passed());
        assert_eq!(t.duration(), 0.0);
    }

    #[test]
    fn long_timer_has_not_passed() {
        let t = Timer::new(60_000.0, || {});
        assert!(!t.passed());
        assert!(t.passed_ms() < 60_000.0);
        assert!(t.deadline() > Instant::now());
    }

    #[test]
    fn fractional_durations_truncate_like_the_cast() {
        // The duration is cut to whole milliseconds: 6.9 becomes 6.
        let t = Timer::new(6.9, || {});
        assert_eq!(t.deadline() - t.start, Duration::from_millis(6));
    }
}
