// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `fading_out_state()` returns an `Sp<FadingOutState>`, a thread-local created on first use (docs/CONVENTIONS.md, section 5); `compositor.rs` creates it at startup.
// `fadeouts()` returns a copy of the list.
// `cleanup`'s predicate calls the fadeouts (`monitor()`, `done()`), so it runs on a snapshot first and the matching entries are erased afterwards; they drop after the list's borrow ends.

use std::mem::ManuallyDrop;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::state::fadeout::IFadeout;
use crate::event::event_bus::bus;
use crate::log;

/// The fading out state.
pub struct FadingOutState {
    /// The fadeouts.
    fadeouts: Mut<Vec<Sp<dyn IFadeout>>>,
    /// The tick listener.
    tick_listener: Mut<ListenerHandle>,
}

impl Object for FadingOutState {}
hyperwm_utils::impl_castable!(FadingOutState);

impl FadingOutState {
    /// Creates the state.
    pub fn new(this: &Wp<FadingOutState>) -> FadingOutState {
        let s = FadingOutState {
            fadeouts: Mut::new(Vec::new()),
            tick_listener: Mut::new(ListenerHandle::default()),
        };

        // Collect after animation updates and their final damage callbacks have unwound,
        // even when DPMS or direct scanout prevents a composited frame.
        let weak = this.clone();
        let l = bus()
            .events
            .tick
            .listen(move |_| weak.pin().cleanup(&Sp::null()));
        s.tick_listener.set(l);

        s
    }

    /// The fadeouts.
    pub fn fadeouts(&self) -> Vec<Sp<dyn IFadeout>> {
        self.fadeouts.snapshot()
    }

    /// Adds a fadeout.
    pub fn add(&self, fadeout: Sp<dyn IFadeout>) {
        if !fadeout.valid() || fadeout.monitor().expired() || fadeout.done() {
            return;
        }

        self.fadeouts.push(fadeout);
    }

    /// Cleans up the fadeouts of a monitor.
    pub fn cleanup_for_monitor(&self, monitor: &MonitorSp) {
        if !monitor.valid() {
            return;
        }

        self.cleanup(monitor);
    }

    /// Cleans up the fadeouts that are done, optionally only those of a monitor.
    fn cleanup(&self, monitor: &MonitorSp) {
        let sizebefore = self.fadeouts.len();

        let to_remove: Vec<Sp<dyn IFadeout>> = self
            .fadeouts
            .snapshot()
            .into_iter()
            .filter(|fadeout| {
                !fadeout.valid()
                    || fadeout.monitor().expired()
                    || ((!monitor.valid() || fadeout.monitor() == *monitor) && fadeout.done())
            })
            .collect();
        if !to_remove.is_empty() {
            self.fadeouts
                .erase_if(|fadeout| to_remove.iter().any(|r| r == fadeout));
        }
        drop(to_remove);

        if sizebefore != self.fadeouts.len() {
            log!(
                Debug,
                "Cleanup: removed {} fadeouts",
                sizebefore - self.fadeouts.len()
            );
        }
    }

    /// Clears it.
    pub fn clear(&self) {
        self.fadeouts.clear();
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static FADING_OUT_STATE: ManuallyDrop<Sp<FadingOutState>> = ManuallyDrop::new(make_shared_cyclic(FadingOutState::new));
}

/// The fading out state.
pub fn fading_out_state() -> Sp<FadingOutState> {
    FADING_OUT_STATE.with(|s| Sp::clone(s))
}
