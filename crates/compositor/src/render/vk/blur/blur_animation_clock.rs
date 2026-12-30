// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// `Time::steady_tp` is a `Duration` since the monotonic clock's epoch (`helpers::time`), which cannot be negative; the signed difference of two time points is computed in nanoseconds and converted to a floating-point number of seconds.

use crate::helpers::time::time::{SteadyTp, steady_now};

/// The signed difference of two time points in seconds.
pub fn seconds_between(a: SteadyTp, b: SteadyTp) -> f64 {
    let nanos = a.as_nanos() as i128 - b.as_nanos() as i128;
    nanos as f64 / 1e9
}

/// The animation time of the animated blur variants, integrated with the speed that was in effect
/// since the last update.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurAnimationClock {
    last_update: SteadyTp,
    time: f64,
    previous_speed: f32,
}

impl Default for BlurAnimationClock {
    fn default() -> Self {
        BlurAnimationClock::new(steady_now())
    }
}

impl BlurAnimationClock {
    /// Creates a new instance.
    pub fn new(now: SteadyTp) -> BlurAnimationClock {
        BlurAnimationClock {
            last_update: now,
            time: 0.0,
            previous_speed: 0.0,
        }
    }

    /// Read-only capture sampling never moves the live anchor or changes its speed.
    pub fn sample(&self, now: SteadyTp) -> f64 {
        // A config hook can advance the live anchor past the capture's fixed timestamp.
        let elapsed = seconds_between(now, self.last_update).max(0.0);
        self.time + elapsed * self.previous_speed as f64
    }

    pub fn update(&mut self, now: SteadyTp, speed: f32) -> f64 {
        self.time += seconds_between(now, self.last_update) * self.previous_speed as f64;
        self.last_update = now;
        self.previous_speed = speed;
        self.time
    }
}
