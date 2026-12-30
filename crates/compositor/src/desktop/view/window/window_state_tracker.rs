// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The window is a `Wp<Window>` to the window that holds this member, valid from the end of the window's construction on.

use hyperwm_utils::memory::{Mut, Object, Wp};

use crate::desktop::view::window::window::{Window, WindowState};
use crate::event::event_bus::bus;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;

/// A window state update (complete: a plain value type).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WindowStateUpdate {
    pub floating: Option<bool>,
    pub pinned: Option<bool>,
}

/// The window state snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WindowStateSnapshot {
    floating: bool,
    pinned: bool,
}

/// The window state event tracker.
pub struct WindowStateEventTracker {
    /// The window.
    window: Wp<Window>,
    /// The last state.
    last_state: Mut<Option<WindowStateSnapshot>>,
    /// The sequence.
    sequence: Mut<u64>,
    /// The pending.
    pending: Mut<bool>,
}

impl Object for WindowStateEventTracker {}
hyperwm_utils::impl_castable!(WindowStateEventTracker);

impl WindowStateEventTracker {
    /// Creates the window state event tracker.
    pub fn new(window: Wp<Window>) -> WindowStateEventTracker {
        WindowStateEventTracker {
            window,
            last_state: Mut::new(None),
            sequence: Mut::new(0),
            pending: Mut::new(false),
        }
    }

    /// Starts it.
    pub fn start(&self) {
        self.stop();
        self.last_state.set(Some(self.snapshot()));
    }

    /// Stops it.
    pub fn stop(&self) {
        self.last_state.set(None);
        self.pending.set(false);
        self.sequence.set(self.sequence.get().wrapping_add(1));
    }

    /// Schedules the update.
    pub fn schedule_update(&self) {
        if self.last_state.borrow().is_none() || self.pending.get() {
            return;
        }

        self.pending.set(true);
        // Layout and group mutations must finish before listeners can act on the window.
        let weak = self.window.pin().self_.get();
        self.sequence.set(self.sequence.get().wrapping_add(1));
        let sequence = self.sequence.get();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let window = weak.lock();
            if !window.valid() {
                return;
            }

            window.state_tracker().emit_update(sequence);
        });
    }

    /// Emits the update.
    fn emit_update(&self, sequence: u64) {
        if self.last_state.borrow().is_none()
            || !self.pending.get()
            || sequence != self.sequence.get()
        {
            return;
        }

        let state = self.snapshot();
        let last = self.last_state.get().unwrap_or_default();
        let mut update = WindowStateUpdate::default();
        if state.floating != last.floating {
            update.floating = Some(state.floating);
        }
        if state.pinned != last.pinned {
            update.pinned = Some(state.pinned);
        }

        self.last_state.set(Some(state));
        self.pending.set(false);

        if update.floating.is_none() && update.pinned.is_none() {
            return;
        }

        let window = self.window.pin();
        bus()
            .events
            .window
            .update_state
            .emit((window.self_.lock(), update));
    }

    /// The snapshot.
    fn snapshot(&self) -> WindowStateSnapshot {
        let window = self.window.pin();
        WindowStateSnapshot {
            floating: window.is_floating(),
            pinned: (window.state.get() & WindowState::PINNED).any(),
        }
    }
}
