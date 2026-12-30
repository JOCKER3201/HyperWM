// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// Damaging a window goes through `try_pin` (no renderer in tests of other units: no damage).

use hyperwm_utils::memory::{Mut, Object};

use super::close_gesture::damage_window;
use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::desktop::desktop_types::WindowWp;
use crate::desktop::state::focus_state::focus_state;
use crate::layout::layout_manager::{G_LAYOUT_MANAGER, corner_from_box};
use crate::managers::input::input_manager::G_INPUT_MANAGER;

/// The resize trackpad gesture.
#[derive(Default)]
pub struct ResizeTrackpadGesture {
    base: TrackpadGestureBase,
    window: Mut<WindowWp>,
}

impl ResizeTrackpadGesture {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Object for ResizeTrackpadGesture {}
hyperwm_utils::impl_castable!(ResizeTrackpadGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for ResizeTrackpadGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);

        self.window.set(focus_state().window().downgrade());
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        let window = self.window.lock();
        if !window.valid() {
            return;
        }

        damage_window(&window);

        let delta = match (e.swipe, e.pinch) {
            (Some(swipe), _) => swipe.delta,
            (None, Some(pinch)) => pinch.delta,
            // a missing pinch event is a bug here
            (None, None) => panic!("ResizeTrackpadGesture::update: no event"),
        };
        G_LAYOUT_MANAGER.pin().resize_target(
            delta,
            window.layout_target(),
            corner_from_box(
                &window.get_window_main_surface_box(),
                G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
            ),
        );
        window.geometric.finish_animation();

        damage_window(&window);
    }

    fn end(&self, _e: &TrackpadGestureEnd) {
        self.window.reset();
    }
}
