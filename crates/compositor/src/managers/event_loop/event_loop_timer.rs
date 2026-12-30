// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime.
//
// The timer callback is `EventLoopTimerCallback`, a closure that captures its data (docs/CONVENTIONS.md, section 11).
// The arithmetic on `steady_tp` is signed integer arithmetic on `Duration`s (`SteadyTp` is unsigned), truncating toward zero.

use std::rc::Rc;
use std::time::Duration;

use hyperwm_utils::memory::{Mut, Object, Sp};

use crate::helpers::time::time::{SteadyDur, SteadyTp, steady_now};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;

/// The timer's callback; it gets the timer itself.
pub type EventLoopTimerCallback = Rc<dyn Fn(Sp<EventLoopTimer>)>;

/// The event loop timer.
pub struct EventLoopTimer {
    pub(crate) cb: Mut<Option<EventLoopTimerCallback>>,
    pub(crate) expires: Mut<Option<SteadyTp>>,
    pub(crate) was_cancelled: Mut<bool>,
}

impl Object for EventLoopTimer {}
hyperwm_utils::impl_castable!(EventLoopTimer);

impl EventLoopTimer {
    /// Creates a timer: armed when `timeout` is given.
    pub fn new(timeout: Option<SteadyDur>, cb: EventLoopTimerCallback) -> EventLoopTimer {
        EventLoopTimer {
            cb: Mut::new(Some(cb)),
            expires: Mut::new(timeout.map(|t| steady_now() + t)),
            was_cancelled: Mut::new(false),
        }
    }

    /// Arms with a timeout, disarms with `None`.
    pub fn update_timeout(&self, timeout: Option<SteadyDur>) {
        let Some(timeout) = timeout else {
            self.expires.set(None);
            G_EVENT_LOOP_MANAGER.pin().schedule_recalc();
            return;
        };

        self.expires.set(Some(steady_now() + timeout));

        G_EVENT_LOOP_MANAGER.pin().schedule_recalc();
    }

    pub fn passed(&self) -> bool {
        let Some(expires) = self.expires.get() else {
            return false;
        };
        steady_now() > expires
    }

    pub fn cancel(&self) {
        self.was_cancelled.set(true);
        self.expires.set(None);
    }

    pub fn cancelled(&self) -> bool {
        self.was_cancelled.get()
    }

    /// Resets the expiry and runs the callback.
    pub fn call(&self, self_: Sp<EventLoopTimer>) {
        self.expires.set(None);
        // the clone lets the callback replace itself (docs/CONVENTIONS.md, section 4)
        if let Some(cb) = self.cb.get() {
            cb(self_);
        }
    }

    pub fn left_us(&self) -> f32 {
        let Some(expires) = self.expires.get() else {
            return f32::MAX;
        };

        // the microseconds until the expiry
        let now = steady_now();
        let micros: i64 = if expires >= now {
            duration_micros(expires - now)
        } else {
            -duration_micros(now - expires)
        };
        micros as f32
    }

    pub fn armed(&self) -> bool {
        self.expires.get().is_some()
    }
}

fn duration_micros(d: Duration) -> i64 {
    d.as_micros() as i64
}
