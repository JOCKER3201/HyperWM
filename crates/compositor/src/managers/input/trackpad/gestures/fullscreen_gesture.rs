// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// Damaging a window goes through `try_pin` (no renderer in tests of other units: no damage).
// The decoration positioner's window update goes through `try_pin` (the compositor creates the positioner at startup; code that runs without it takes no decoration positions).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object};

use super::close_gesture::{damage_window, decoration_positioner_window_update};
use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::animation::workspace_animation_controller::override_fullscreen_fade_amount;
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::managers::fullscreen::fullscreen_controller::controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;

const MAX_DISTANCE: f32 = 250.0;

//
fn lerp_val(from: Vector2D, to: Vector2D, t: f32) -> Vector2D {
    Vector2D::new(
        from.x + ((to.x - from.x) * t as f64),
        from.y + ((to.y - from.y) * t as f64),
    )
}

/// The fullscreen gesture mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FullscreenGestureMode {
    #[default]
    Fullscreen = 0,
    Maximize,
}

/// The fullscreen trackpad gesture.
pub struct FullscreenTrackpadGesture {
    base: TrackpadGestureBase,
    /// The constructor's `mode`.
    pub mode: String,
    window: Mut<WindowWp>,

    pos_from: Mut<Vector2D>,
    pos_to: Mut<Vector2D>,
    size_from: Mut<Vector2D>,
    size_to: Mut<Vector2D>,

    last_delta: Mut<f32>,

    gesture_mode: FullscreenGestureMode,
    original_mode: Mut<FullscreenMode>,
}

impl FullscreenTrackpadGesture {
    pub fn new(mode: &str) -> Self {
        let lc = mode.to_ascii_lowercase();

        let gesture_mode = if lc.starts_with("fullscreen") {
            FullscreenGestureMode::Fullscreen
        } else if lc.starts_with("maximize") {
            FullscreenGestureMode::Maximize
        } else {
            FullscreenGestureMode::Fullscreen
        };

        Self {
            base: TrackpadGestureBase::default(),
            mode: mode.to_string(),
            window: Mut::new(WindowWp::default()),
            pos_from: Mut::new(Vector2D::default()),
            pos_to: Mut::new(Vector2D::default()),
            size_from: Mut::new(Vector2D::default()),
            size_to: Mut::new(Vector2D::default()),
            last_delta: Mut::new(0.0),
            gesture_mode,
            original_mode: Mut::new(FullscreenMode::None),
        }
    }

    pub fn gesture_mode(&self) -> FullscreenGestureMode {
        self.gesture_mode
    }

    pub fn fs_mode_for_mode(&self, mode: FullscreenGestureMode) -> FullscreenMode {
        match mode {
            FullscreenGestureMode::Fullscreen => FullscreenMode::Fullscreen,
            FullscreenGestureMode::Maximize => FullscreenMode::Maximized,
        }
    }
}

impl Object for FullscreenTrackpadGesture {}
hyperwm_utils::impl_castable!(FullscreenTrackpadGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for FullscreenTrackpadGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);

        self.window.set(focus_state().window().downgrade());

        let window = self.window.lock();
        if !window.valid() {
            return;
        }

        self.pos_from
            .set(IGeometric::position(&*window, GeometricValueType::Goal));
        self.size_from
            .set(IGeometric::size(&*window, GeometricValueType::Goal));

        self.original_mode
            .set(controller().get_fullscreen_modes(&window).internal);

        let mode = if !controller().is_fullscreen(&window) {
            self.fs_mode_for_mode(self.gesture_mode)
        } else {
            FullscreenMode::None
        };
        controller().set_fullscreen_mode(&window, Some(mode), None, None);

        self.pos_to
            .set(IGeometric::position(&*window, GeometricValueType::Goal));
        self.size_to
            .set(IGeometric::size(&*window, GeometricValueType::Goal));

        self.last_delta.set(0.0);
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        let window = self.window.lock();
        if !window.valid() {
            return;
        }

        damage_window(&window);

        self.last_delta
            .set(self.last_delta.get() + self.distance_update(e));

        let fadepercent = (self.last_delta.get() / MAX_DISTANCE).clamp(0.0, 1.0);

        window
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(lerp_val(
                self.pos_from.get(),
                self.pos_to.get(),
                fadepercent,
            ));
        window
            .geometric
            .size_animation()
            .pin()
            .set_value_and_warp(lerp_val(
                self.size_from.get(),
                self.size_to.get(),
                fadepercent,
            ));

        override_fullscreen_fade_amount(
            &window.workspace.get(),
            if self.original_mode.get() == FullscreenMode::None {
                1.0 - fadepercent
            } else {
                fadepercent
            },
            &window,
        );

        decoration_positioner_window_update(&window);

        damage_window(&window);
    }

    fn end(&self, _e: &TrackpadGestureEnd) {
        let window = self.window.lock();
        if !window.valid() {
            return;
        }

        let completion = (self.last_delta.get() / MAX_DISTANCE).clamp(0.0, 1.0);

        if completion < 0.2 {
            // revert the animation
            damage_window(&window);
            override_fullscreen_fade_amount(
                &window.workspace.get(),
                if self.original_mode.get() == FullscreenMode::None {
                    1.0
                } else {
                    0.0
                },
                &window,
            );
            let mode = if !controller().is_fullscreen(&window) {
                self.original_mode.get()
            } else {
                FullscreenMode::None
            };
            controller().set_fullscreen_mode(&window, Some(mode), None, None);
            return;
        }

        IGeometricMovable::move_(&*window, self.pos_to.get());
        IGeometricMovable::resize(&*window, self.size_to.get());

        // the gesture warps the window's real size goal around during update(), which races the deferred
        // sendWindowSize() queued when fullscreen began and can leave the client configured to an
        // intermediate size. force a configure to the final size so the client matches its box.
        window.send_window_size(true);

        override_fullscreen_fade_amount(
            &window.workspace.get(),
            if self.original_mode.get() == FullscreenMode::None {
                0.0
            } else {
                1.0
            },
            &WindowSp::null(),
        );
    }
}
