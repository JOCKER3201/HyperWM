// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit decorations; docs/PICTURE.md.
//
// The gradient is held by its decoration, which reaches it through `&self`: its members are `Mut`, and the animated variables are `Mut<AnimVarUp<f32>>` like every animated member (an unset variable is a null `Up`).
// `on_angle_animation_end` takes only the animation (it reads no member of the gradient), so the end callbacks are the free function of that name instead of a closure over the gradient.
// Clearing the end callback is a callback that does nothing and removes itself when it runs (the animated variable keeps an `Rc` callback, never a null one).
// Setting the fade progress is `assign(1.0)`; the animation is downcast with `dynamic_pointer_cast::<AnimatedVariable<f32>, _>`.

use std::f64::consts::PI;
use std::rc::Rc;

use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_utils::animation::animated_variable::IBaseAnimatedVariable;
use hyperwm_utils::memory::{Mut, Sp, Wp, dynamic_pointer_cast};

use crate::animation::animation_manager;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::WindowSp;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp, AnimatedVariable};
use crate::helpers::misc_functions::normalize_angle_rad;
use crate::render::decorations::i_window_decoration::IWindowDecoration;

/// The gradient render state.
#[derive(Clone, Debug, Default)]
pub struct GradientRenderState {
    pub current: GradientValueData,
    pub previous: GradientValueData,
    pub progress: f32,
    pub transitioning: bool,
}

/// The animated decoration gradient.
#[derive(Default)]
pub struct AnimatedDecorationGradient {
    /// The current.
    current: Mut<GradientValueData>,
    /// The previous.
    previous: Mut<GradientValueData>,
    /// The fade progress.
    fade_progress: Mut<AnimVarUp<f32>>,
    /// The angle progress.
    angle_progress: Mut<AnimVarUp<f32>>,
}

impl AnimatedDecorationGradient {
    /// Creates a new instance.
    pub fn new(initial_gradient: GradientValueData) -> AnimatedDecorationGradient {
        AnimatedDecorationGradient {
            current: Mut::new(initial_gradient.clone()),
            previous: Mut::new(initial_gradient),
            fade_progress: Mut::default(),
            angle_progress: Mut::default(),
        }
    }

    pub fn initialize_animations(
        &self,
        window: WindowSp,
        decoration: Sp<dyn IWindowDecoration>,
        fade_config: &str,
        angle_config: &str,
    ) {
        let mgr = animation_manager::mgr().pin();
        let tree = animation_tree().pin();
        mgr.create_animation_window_decoration(
            &0.0f32,
            &self.fade_progress,
            tree.get_animation_property_config(fade_config),
            window.clone(),
            decoration.clone(),
            AVarDamagePolicy::Decoration,
        );
        mgr.create_animation_window_decoration(
            &0.0f32,
            &self.angle_progress,
            tree.get_animation_property_config(angle_config),
            window,
            decoration,
            AVarDamagePolicy::Decoration,
        );
    }

    /// Sets the target.
    pub fn set_target(&self, gradient: &GradientValueData, transition: bool) {
        if *gradient == self.current.get() {
            return;
        }

        if !transition {
            self.current.set(gradient.clone());
            return;
        }

        self.previous.set(self.current.get());
        self.current.set(gradient.clone());
        self.fade_progress.pin().set_value_and_warp(0.0);
        self.fade_progress.pin().assign(1.0);
    }

    pub fn render_state(&self) -> GradientRenderState {
        let mut state = GradientRenderState {
            current: self.current.get(),
            previous: self.previous.get(),
            progress: self.fade_progress.pin().value(),
            transitioning: self.fade_progress.pin().is_being_animated(),
        };

        if !self.angle_progress.pin().enabled() {
            return state;
        }

        state.current.angle += (f64::from(self.angle_progress.pin().value()) * PI * 2.0) as f32;
        state.current.angle = normalize_angle_rad(f64::from(state.current.angle)) as f32;

        // Rotating gradients should fade colors without also interpolating their angles.
        if state.transitioning {
            state.previous.angle = state.current.angle;
        }

        state
    }

    pub fn on_window_map(&self) {
        self.fade_progress.pin().reset_all_callbacks();
        self.angle_progress.pin().reset_all_callbacks();

        if !self.angle_progress.pin().enabled() {
            return;
        }

        self.angle_progress.pin().set_value_and_warp(0.0);
        self.angle_progress
            .pin()
            .set_callback_on_end(Rc::new(on_angle_animation_end), false);
        self.angle_progress.pin().assign(1.0);
    }

    pub fn on_window_focus(&self) {
        if !self.angle_progress.pin().enabled() || self.angle_progress.pin().is_being_animated() {
            return;
        }

        self.angle_progress.pin().set_value_and_warp(0.0);
        self.angle_progress.pin().assign(1.0);
    }
}

/// Restarts a "loop" animation.
fn on_angle_animation_end(animation: Wp<dyn IBaseAnimatedVariable>) {
    let Some(base) = animation.try_pin() else {
        return;
    };
    if base.base_animated_variable().get_style() != "loop"
        || !base.base_animated_variable().enabled()
    {
        return;
    }
    drop(base);

    let animation = dynamic_pointer_cast::<AnimatedVariable<f32>, _>(&animation);
    if !animation.valid() {
        return;
    }
    // clearing the end callback: a callback that removes itself when it runs (the animated variable keeps an `Rc` callback, never a null one)
    animation.pin().set_callback_on_end(Rc::new(|_| {}), true);
    animation.pin().set_value_and_warp(0.0);
    animation.pin().assign(1.0);
    animation
        .pin()
        .set_callback_on_end(Rc::new(on_angle_animation_end), false);
}
