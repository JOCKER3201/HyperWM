// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

use hyperwm_utils::memory::{Mut, Object};

use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::config::config_value::ConfigValue;
use crate::desktop::state::focus_state::focus_state;
use crate::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::state::workspace::state::state;
use crate::workspace::abstract_workspace::WorkspaceType;

/// The workspace swipe gesture.
#[derive(Default)]
pub struct WorkspaceSwipeGesture {
    base: TrackpadGestureBase,
    session_id: Mut<u64>,
}

impl WorkspaceSwipeGesture {
    pub fn new() -> Self {
        Self::default()
    }

    fn cancel(&self) {
        let session = self.session_id.get();
        self.session_id.set(0);
        if session != 0
            && let Some(swipe) = unified_workspace_swipe().try_pin()
            && session == swipe.session_id()
        {
            swipe.cancel();
        }
    }
}

impl Object for WorkspaceSwipeGesture {
    /// Releases the resources of the object.
    fn destructor(&self) {
        self.cancel();
    }
}

hyperwm_utils::impl_castable!(WorkspaceSwipeGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for WorkspaceSwipeGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        self.cancel();
        i_trackpad_gesture_begin_base(self, e);

        thread_local! {
            static PSWIPENEW: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_create_new");
        }

        if G_SESSION_LOCK_MANAGER.pin().is_session_locked()
            || unified_workspace_swipe().pin().is_gesture_in_progress()
        {
            return;
        }

        let monitor = focus_state().monitor();
        if !monitor.valid() {
            return;
        }

        let mut on_monitor = 0;
        for w in state().workspaces() {
            let Some(w) = w.try_pin() else { continue };
            if w.monitor.get() == monitor && w.type_() != WorkspaceType::Special {
                on_monitor += 1;
            }
        }

        if on_monitor < 2 && PSWIPENEW.with(|v| v.get()) == 0 {
            return; // disallow swiping when there's 1 workspace on a monitor
        }

        let swipe = unified_workspace_swipe().pin();
        if swipe.begin(monitor) {
            self.session_id.set(swipe.session_id());
        }
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        let swipe = unified_workspace_swipe().pin();
        if self.session_id.get() == 0 || self.session_id.get() != swipe.session_id() {
            return;
        }

        let delta = self.distance_update(e);

        thread_local! {
            static PSWIPEINVR: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_invert");
        }

        let d = swipe.current_delta()
            + (if PSWIPEINVR.with(|v| v.get()) != 0 {
                -delta
            } else {
                delta
            }) as f64;
        swipe.update(d);
    }

    fn end(&self, _e: &TrackpadGestureEnd) {
        let session = self.session_id.get();
        self.session_id.set(0);
        let swipe = unified_workspace_swipe().pin();
        if session == 0 || session != swipe.session_id() {
            return;
        }

        swipe.end();
    }

    fn is_direction_sensitive(&self) -> bool {
        true
    }
}
