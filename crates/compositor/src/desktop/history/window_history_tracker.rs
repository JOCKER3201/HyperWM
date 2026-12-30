// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The constructor's listeners are members of the tracker; the tracker itself is the global of `window_tracker()`, so they live as long.
// `full_history()` returns a copy of the history so callers can call out while iterating it.

use std::mem::ManuallyDrop;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{WindowSp, WindowWp, WorkspaceSp};
use crate::event::event_bus::bus;

/// The constructor's listeners.
#[derive(Default)]
struct WindowHistoryTrackerListeners {
    open_early: ListenerHandle,
    active: ListenerHandle,
}

/// Tracks the history of the focused windows.
pub struct WindowHistoryTracker {
    /// Ordered old -> new, meaning the front is the oldest and
    /// the back the newest.
    history: Mut<Vec<WindowWp>>,
    listeners: Mut<WindowHistoryTrackerListeners>,
}

impl Object for WindowHistoryTracker {}
hyperwm_utils::impl_castable!(WindowHistoryTracker);

impl WindowHistoryTracker {
    /// Creates the tracker.
    pub fn new(this: &Wp<WindowHistoryTracker>) -> WindowHistoryTracker {
        let s = WindowHistoryTracker {
            history: Mut::new(Vec::new()),
            listeners: Mut::new(WindowHistoryTrackerListeners::default()),
        };

        let weak = this.clone();
        let p = bus()
            .events
            .window
            .open_early
            .listen(move |p_window: &WindowSp| {
                // add a last track
                weak.pin()
                    .history
                    .with_mut(|h| h.insert(0, p_window.downgrade()));
            });

        let weak = this.clone();
        let p1 = bus().events.window.active.listen(move |(window, _reason)| {
            weak.pin().track(window.clone());
        });

        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.open_early = p;
            l.active = p1;
        }

        s
    }

    /// Tracks a window.
    fn track(&self, w: WindowSp) {
        self.history.erase_if(|e| *e == w);
        self.history.push(w.downgrade());
    }

    /// The full history.
    pub fn full_history(&self) -> Vec<WindowWp> {
        self.gc();
        self.history.snapshot()
    }

    /// The history of a workspace.
    pub fn history_for_workspace(&self, ws: &WorkspaceSp) -> Vec<WindowWp> {
        self.gc();
        let mut windows = Vec::new();

        for w in self.history.snapshot() {
            if w.pin().workspace.get() != *ws {
                continue;
            }

            windows.push(w);
        }

        windows
    }

    /// The gc.
    fn gc(&self) {
        self.history.erase_if(|e| !e.valid());
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static TRACKER: ManuallyDrop<Sp<WindowHistoryTracker>> = ManuallyDrop::new(make_shared_cyclic(WindowHistoryTracker::new));
}

/// The window history tracker.
pub fn window_tracker() -> Sp<WindowHistoryTracker> {
    TRACKER.with(|t| Sp::clone(t))
}
