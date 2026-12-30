// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Time points are `Duration`s since the CLOCK_MONOTONIC epoch (as in animation);
// the maximum timestamp is `TIMESTAMP_MAX`, i64::MAX nanoseconds. A negative
// duration cannot exist, so only zero takes the "<= zero" branch. The owning loop
// is a `Mut<Wp<EventLoop>>`. The callback is an `Rc<dyn Fn(&dyn ITimer)>` that
// cannot be empty.

use std::rc::Rc;

use super::event_loop::EventLoop;
use crate::animation::animated_variable::steady_now;
use crate::impl_castable;
use crate::memory::{Castable, Mut, Object, Wp};

pub type Timestamp = std::time::Duration;
pub type Duration = std::time::Duration;

/// `Timestamp::max()`.
pub const TIMESTAMP_MAX: Timestamp = Timestamp::from_nanos(i64::MAX as u64);

pub type TimerCallback = Rc<dyn Fn(&dyn ITimer)>;

/// A basic timer for the event loop. This timer is a one-shot timer by design,
/// but can be a repeat timer by simply re-arming it in the callback.
/// Re-arming with an already elapsed timeout may fire it again in the same dispatch.
pub trait ITimer: Castable {
    /// Update this timer's timeout. Passing `None` will disarm the timer.
    /// If the timer is already pending, this will not call it - e.g. if the timer is to
    /// fire in 2137ms, but you call update_timeout(500ms), it will fire in 500ms, or with
    /// update_timeout(3000ms), in 3s.
    fn update_timeout(&self, timeout: Option<Duration>);
}

pub struct Timer {
    loop_: Mut<Wp<EventLoop>>,
    expiry: Mut<Option<Timestamp>>,
    callback: TimerCallback,
}

impl Timer {
    pub fn new(loop_: Wp<EventLoop>, dur: Option<Duration>, callback: TimerCallback) -> Self {
        let timer = Self {
            loop_: Mut::new(loop_),
            expiry: Mut::new(None),
            callback,
        };
        timer.update_timeout(dur);
        timer
    }

    pub fn expires_at(&self) -> Option<Timestamp> {
        self.expiry.get()
    }

    pub fn expired(&self) -> bool {
        self.expiry
            .get()
            .is_some_and(|expiry| steady_now() >= expiry)
    }

    pub fn fire(&self) {
        self.expiry.set(None);
        (self.callback)(self);
    }

    pub fn detach(&self) {
        self.loop_.reset();
        self.expiry.set(None);
    }
}

impl ITimer for Timer {
    fn update_timeout(&self, timeout: Option<Duration>) {
        match timeout {
            None => self.expiry.set(None),
            Some(timeout) => {
                let now = steady_now();
                if timeout.is_zero() {
                    self.expiry.set(Some(now));
                } else if timeout >= TIMESTAMP_MAX.saturating_sub(now) {
                    self.expiry.set(Some(TIMESTAMP_MAX));
                } else {
                    self.expiry.set(Some(now + timeout));
                }
            }
        }

        if let Some(loop_) = self.loop_.try_pin() {
            loop_.timer_changed(true);
        }
    }
}

impl Object for Timer {
    fn destructor(&self) {
        if let Some(loop_) = self.loop_.try_pin() {
            loop_.timer_changed(false);
        }
    }
}
impl_castable!(Timer: dyn ITimer);
