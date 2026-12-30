// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The pending close timers are a thread-local vector.
// The callback on begin is a no-op callback that removes itself when it runs (the animated variable keeps an `Rc` callback, never a null one).
// Damaging a window goes through `try_pin` (no renderer in tests of other units: no damage).
// The decoration positioner's window update goes through `try_pin` (the compositor creates the positioner at startup; code that runs without it takes no decoration positions).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::WindowAlpha;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER;
use crate::render::renderer::G_RENDERER;

const MAX_DISTANCE: f32 = 200.0;

thread_local! {
    static TRACKPAD_CLOSE_TIMERS: RefCell<Vec<Sp<EventLoopTimer>>> = const { RefCell::new(Vec::new()) };
}

//
fn lerp_val(from: Vector2D, to: Vector2D, t: f32) -> Vector2D {
    Vector2D::new(
        from.x + ((to.x - from.x) * t as f64),
        from.y + ((to.y - from.y) * t as f64),
    )
}

/// `lerp` for floats.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + t * (b - a)
}

pub(crate) fn damage_window(window: &WindowSp) {
    if let Some(r) = G_RENDERER.try_pin() {
        r.damage_window(window, false);
    }
}

pub(crate) fn decoration_positioner_window_update(window: &WindowSp) {
    if let Some(p) = G_DECORATION_POSITIONER.try_pin() {
        p.on_window_update(window);
    }
}

/// The close trackpad gesture.
#[derive(Default)]
pub struct CloseTrackpadGesture {
    base: TrackpadGestureBase,
    window: Mut<WindowWp>,

    pos_from: Mut<Vector2D>,
    pos_to: Mut<Vector2D>,
    size_from: Mut<Vector2D>,
    size_to: Mut<Vector2D>,
    alpha_from: Mut<f32>,
    alpha_to: Mut<f32>,

    last_delta: Mut<f32>,
}

impl CloseTrackpadGesture {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Object for CloseTrackpadGesture {}
hyperwm_utils::impl_castable!(CloseTrackpadGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for CloseTrackpadGesture {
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

        self.alpha_from
            .set(window.presentation().alpha_goal(WindowAlpha::Fade));
        self.pos_from
            .set(IGeometric::position(&*window, GeometricValueType::Goal));
        self.size_from
            .set(IGeometric::size(&*window, GeometricValueType::Goal));

        // FIXME: this shouldn't be needed but it is because style is decided by the fuckin anim from this
        let windows_out = animation_tree()
            .pin()
            .get_animation_property_config("windowsOut");
        window
            .geometric
            .position_animation()
            .pin()
            .set_config(windows_out.clone());
        window
            .geometric
            .size_animation()
            .pin()
            .set_config(windows_out);
        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_config(
                animation_tree()
                    .pin()
                    .get_animation_property_config("fadeOut"),
            );

        let outctx = window.presentation().animate_out();
        self.alpha_to.set(outctx.alpha.to);
        self.pos_to.set(outctx.pos.to);
        self.size_to.set(outctx.size.to);

        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(self.alpha_from.get());
        window
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(self.pos_from.get());
        window
            .geometric
            .size_animation()
            .pin()
            .set_value_and_warp(self.size_from.get());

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
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(lerp(
                self.alpha_from.get(),
                self.alpha_to.get(),
                fadepercent,
            ));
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

        decoration_positioner_window_update(&window);

        damage_window(&window);
    }

    fn end(&self, _e: &TrackpadGestureEnd) {
        thread_local! {
            static PTIMEOUT: ConfigValue<i64> = ConfigValue::new("gestures:close_max_timeout");
        }

        let window = self.window.lock();
        if !window.valid() {
            return;
        }

        let completion = (self.last_delta.get() / MAX_DISTANCE).clamp(0.0, 1.0);

        if completion < 0.2 {
            // revert the animation
            damage_window(&window);

            // FIXME: this shouldn't be needed but it is because style is decided by the fuckin anim from this
            let windows_move = animation_tree()
                .pin()
                .get_animation_property_config("windowsMove");
            window
                .geometric
                .position_animation()
                .pin()
                .set_config(windows_move.clone());
            window
                .geometric
                .size_animation()
                .pin()
                .set_config(windows_move);
            window
                .presentation()
                .alpha(WindowAlpha::Fade)
                .pin()
                .set_config(animation_tree().pin().get_animation_property_config("fade"));

            window
                .presentation()
                .alpha(WindowAlpha::Fade)
                .pin()
                .assign(self.alpha_from.get());
            IGeometricMovable::move_(&*window, self.pos_from.get());
            IGeometricMovable::resize(&*window, self.size_from.get());
            return;
        }

        // commence. Close the window and restore our current state to avoid a harsh anim
        let current_alpha = window.presentation().alpha_value(WindowAlpha::Fade);
        let current_pos = IGeometric::position(&*window, GeometricValueType::Current);
        let current_size = IGeometric::size(&*window, GeometricValueType::Current);

        // HyperWM: to the background while HyperDE's background state is on (docs/BACKGROUND.md section 3.1).
        let focused = focus_state().window();
        if focused.valid() {
            crate::home::background::close_by_user(&focused);
        }

        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(current_alpha);
        window
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(current_pos);
        window
            .geometric
            .size_animation()
            .pin()
            .set_value_and_warp(current_size);

        // this is a kinda hack, but oh well.
        let window_ref = self.window.get();
        window
            .geometric
            .position_animation()
            .pin()
            .set_callback_on_begin(
                Rc::new({
                    let window = window_ref.clone();
                    move |_| {
                        let window = window.lock();
                        if !window.valid() || !IView::mapped(&*window) {
                            return;
                        }

                        window
                            .geometric
                            .position_animation()
                            .pin()
                            .set_value_and_warp(current_pos);
                    }
                }),
                false,
            );

        window
            .geometric
            .size_animation()
            .pin()
            .set_callback_on_begin(
                Rc::new({
                    let window = window_ref.clone();
                    move |_| {
                        let window = window.lock();
                        if !window.valid() || !IView::mapped(&*window) {
                            return;
                        }

                        window
                            .geometric
                            .size_animation()
                            .pin()
                            .set_value_and_warp(current_size);
                    }
                }),
                false,
            );

        // we give windows 2s to close. If they don't, pop them back in.
        let timeout = PTIMEOUT.with(|v| v.get()).max(0) as u64;
        let timer = make_shared(EventLoopTimer::new(
            Some(Duration::from_millis(timeout)),
            Rc::new({
                let window: WindowWp = window_ref.clone();
                move |self_: Sp<EventLoopTimer>| {
                    TRACKPAD_CLOSE_TIMERS.with(|t| {
                        let removed: Vec<Sp<EventLoopTimer>> = {
                            let mut t = t.borrow_mut();
                            let (gone, kept): (Vec<_>, Vec<_>) =
                                t.drain(..).partition(|other| *other == self_);
                            *t = kept;
                            gone
                        };
                        drop(removed);
                    });

                    // if after 2 seconds the window is still alive and mapped, we revert our changes.
                    let window = window.lock();
                    if !window.valid() {
                        return;
                    }

                    // the callback on begin is reset to a no-op.
                    window
                        .geometric
                        .position_animation()
                        .pin()
                        .set_callback_on_begin(Rc::new(|_| {}), true);
                    window
                        .geometric
                        .size_animation()
                        .pin()
                        .set_callback_on_begin(Rc::new(|_| {}), true);

                    if !IView::mapped(&*window) {
                        return;
                    }

                    window.layout_target().recalc();
                    window.presentation().refresh_values();
                    window.send_window_size(true);
                    window
                        .presentation()
                        .alpha(WindowAlpha::Fade)
                        .pin()
                        .assign(1.0);
                }
            }),
        ));
        TRACKPAD_CLOSE_TIMERS.with(|t| t.borrow_mut().push(timer.clone()));
        G_EVENT_LOOP_MANAGER.pin().add_timer(timer);

        self.window.reset();
    }
}

/// The close timers still pending (for tests).
pub fn pending_close_timers() -> usize {
    TRACKPAD_CLOSE_TIMERS.with(|t| t.borrow().len())
}

/// Drops the pending close timers (teardown; the vector is a thread-local).
pub fn clear_close_timers() {
    let old = TRACKPAD_CLOSE_TIMERS.with(|t| std::mem::take(&mut *t.borrow_mut()));
    drop(old);
}
