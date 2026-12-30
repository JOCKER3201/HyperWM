// HyperWM: the overview's clock. hyper-shell's recents run on HyperTK's event loop (Timer,
// frame ticks, `core::now_ms`); here the compositor passes the time to every call and drives the timers as deadlines
// (docs/OVERVIEW.md section 12.3). Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): architect (written in full); docs/OVERVIEW.md section 12.

//! Time and timers.
//!
//! [`Time`] is a point on `CLOCK_MONOTONIC`, counted from the clock's epoch, as the compositor's `SteadyTp`. Nothing
//! in this crate reads a clock: every call that can start, step or fire something takes `now`. A [`Timer`] is a
//! deadline the owner checks with [`Timer::fire`] when it advances; [`Overviews::next_deadline`] gathers the earliest
//! one so that the compositor can wake up for it.
//!
//! [`Overviews::next_deadline`]: crate::overviews::Overviews::next_deadline

use std::time::Duration;

/// A point on the monotonic clock, from its epoch.
pub type Time = Duration;

/// `ms` milliseconds as a [`Duration`] (negative and NaN count as 0).
pub fn ms(ms: f64) -> Duration {
    if ms.is_nan() || ms <= 0.0 {
        Duration::ZERO
    } else {
        Duration::from_secs_f64(ms / 1000.0)
    }
}

/// `time` in milliseconds, as the shell's `now_ms()` and sample times count.
pub fn as_ms(time: Time) -> f64 {
    time.as_secs_f64() * 1000.0
}

/// A Qt/HyperTK `Timer`: one-shot or repeating, with an interval; `restart` (`start` while running) starts the
/// interval over at `now`, `stop` cancels it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timer {
    interval: Duration,
    repeating: bool,
    deadline: Option<Time>,
}

impl Timer {
    /// A one-shot timer of `interval_ms`.
    pub fn one_shot(interval_ms: u64) -> Timer {
        Timer {
            interval: Duration::from_millis(interval_ms),
            repeating: false,
            deadline: None,
        }
    }

    /// A repeating timer of `interval_ms`.
    pub fn repeating(interval_ms: u64) -> Timer {
        Timer {
            interval: Duration::from_millis(interval_ms),
            repeating: true,
            deadline: None,
        }
    }

    /// The interval.
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// Starts it at `now` (over again when it runs, as Qt's `restart()`).
    pub fn restart(&mut self, now: Time) {
        self.deadline = Some(now + self.interval);
    }

    /// Starts it at `now` unless it runs already (Qt's `start()` on a running timer restarts it; HyperTK's
    /// `Timer::start` does too: use [`Timer::restart`] for both. This is the "start unless running" a caller needs
    /// for a repeating timer that a binding keeps on, such as `edge_scroll` while `edge_direction != 0`).
    pub fn ensure_running(&mut self, now: Time) {
        if self.deadline.is_none() {
            self.restart(now);
        }
    }

    /// Stops it.
    pub fn stop(&mut self) {
        self.deadline = None;
    }

    /// Whether it runs.
    pub fn running(&self) -> bool {
        self.deadline.is_some()
    }

    /// When it fires next.
    pub fn deadline(&self) -> Option<Time> {
        self.deadline
    }

    /// Whether it fires at `now`: true once per elapsed deadline. A one-shot timer stops; a repeating one moves its
    /// deadline on by its interval (once per call: a caller that advanced over several intervals calls again while it
    /// returns true, so every tick runs, as a late event loop runs a repeating timer once per wake-up in HyperTK;
    /// callers that need HyperTK's behaviour exactly take one tick per call).
    pub fn fire(&mut self, now: Time) -> bool {
        match self.deadline {
            Some(deadline) if deadline <= now => {
                self.deadline = if self.repeating {
                    Some(deadline + self.interval)
                } else {
                    None
                };
                true
            }
            _ => false,
        }
    }
}

/// The earliest of some deadlines.
pub fn earliest(deadlines: impl IntoIterator<Item = Option<Time>>) -> Option<Time> {
    deadlines.into_iter().flatten().min()
}
