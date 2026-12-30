// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// Damaging a window goes through `try_pin` (no renderer in tests of other units: no damage).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object};

use super::close_gesture::damage_window;
use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::desktop::desktop_types::WindowWp;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;

/// The move trackpad gesture.
#[derive(Default)]
pub struct MoveTrackpadGesture {
    base: TrackpadGestureBase,
    window: Mut<WindowWp>,
    last_delta: Mut<Vector2D>,
}

impl MoveTrackpadGesture {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Object for MoveTrackpadGesture {}
hyperwm_utils::impl_castable!(MoveTrackpadGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for MoveTrackpadGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);

        self.window.set(focus_state().window().downgrade());
        self.last_delta.set(Vector2D::default());
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        let window = self.window.lock();
        if !window.valid() {
            return;
        }

        let delta = match (e.swipe, e.pinch) {
            (Some(swipe), _) => swipe.delta,
            (None, Some(pinch)) => pinch.delta,
            // a missing pinch event is a bug here
            (None, None) => panic!("MoveTrackpadGesture::update: no event"),
        };

        if window.is_floating() {
            G_LAYOUT_MANAGER
                .pin()
                .move_target(delta, window.layout_target());
            window.geometric.finish_animation();
            return;
        }

        // tiled window -> displace, then execute a move dispatcher on end.

        damage_window(&window);

        // funny name but works on tiled too lmao
        self.last_delta.set(self.last_delta.get() + delta);
        window.presentation().set_floating_offset(
            (self.last_delta.get() * 0.5)
                .clamp(&Vector2D::new(-100.0, -100.0), &Vector2D::new(100.0, 100.0)),
        );

        damage_window(&window);
    }

    fn end(&self, _e: &TrackpadGestureEnd) {
        let window = self.window.lock();
        if !window.valid() {
            return;
        }

        if window.is_floating() || self.last_delta.get().size() < 0.1 {
            return;
        }

        // tiled: attempt to move window in the given direction

        let windowpos = IGeometric::position(&*window, GeometricValueType::Goal)
            + window.presentation().floating_offset();

        window.presentation().clear_floating_offset();

        let last_delta = self.last_delta.get();
        if last_delta.x.abs() > last_delta.y.abs() {
            // horizontal
            G_LAYOUT_MANAGER.pin().move_in_direction(
                window.layout_target(),
                if last_delta.x > 0.0 { "r" } else { "l" },
                false,
            );
        } else {
            // vertical
            G_LAYOUT_MANAGER.pin().move_in_direction(
                window.layout_target(),
                if last_delta.y > 0.0 { "b" } else { "t" },
                false,
            );
        }

        let goal = IGeometric::position(&*window, GeometricValueType::Goal);

        window
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(windowpos);
        IGeometricMovable::move_(&*window, goal);

        self.window.reset();
    }
}
