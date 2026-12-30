// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.
//
// The motion blur tracker and the expiry timer live behind interior mutability (`Mut`), as the transformer's methods take `&self`.
// The destructor is `Object::destructor`; the timer's callback owns a `WindowWp`.
// The `allow_stale` argument of `state` defaults to false, written at the call sites.
// Without an event loop manager (before startup, in tests that run no loop) there is no timer to arm: arming the expiry timer does nothing then.
// The monitor of the context's data is read as a `MonitorWp` and tested for expiry.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use std::time::Duration;

use crate::config::config_value::ConfigValue;
use crate::config::shared::types::Integer;
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::view::window::window::WindowState;
use crate::helpers::motion_blur::{State, Tracker, extents};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::fullscreen::fullscreen_controller::controller;
use crate::render::context::RenderContext;
use crate::render::pass::tex_pass_element::MotionBlurData;
use crate::render::transformer::transformer::{
    IWindowTransformer, WindowTransformBuffer, WindowTransformContext,
};
use crate::render::window_render_presentation::WindowRenderPresentation;

/// How long the last recorded movement stays valid: a timer resets the
/// window's motion blur this many milliseconds after the last `record`.
const EXPIRY_MS: u64 = 110;

/// Blurs a window along its movement between two recordings. It transforms nothing itself (the blur
/// is drawn where the window's framebuffer is drawn back, from the data
/// `amend_transformed_render_data` hands over); it widens the damage and the planned source.
pub struct MotionBlurTransformer {
    /// The window.
    window: WindowWp,
    /// The motion blur.
    motion_blur: Mut<Tracker>,
    /// The expiry timer.
    expiry_timer: Mut<Sp<EventLoopTimer>>,
}

impl Object for MotionBlurTransformer {
    fn destructor(&self) {
        self.disarm_expiry_timer();
    }
}
hyperwm_utils::impl_castable!(MotionBlurTransformer: dyn IWindowTransformer);

impl MotionBlurTransformer {
    /// Creates a new instance.
    pub fn new(window: WindowWp) -> MotionBlurTransformer {
        MotionBlurTransformer {
            window,
            motion_blur: Mut::new(Tracker::default()),
            expiry_timer: Mut::new(Sp::null()),
        }
    }

    pub fn should_enable(window: &WindowSp) -> bool {
        let pmbenabled = ConfigValue::<Integer>::new("decoration:motion_blur:enabled");
        let pmbsamples = ConfigValue::<Integer>::new("decoration:motion_blur:samples");

        if !window.valid() {
            return false;
        }

        pmbenabled.get() != 0 && pmbsamples.get() > 1 && !controller().is_fullscreen(window)
    }

    pub fn record(&self, previous: &CBox, current: &CBox) {
        self.motion_blur.borrow_mut().record(previous, current);
        self.arm_expiry_timer();
    }

    pub fn reset(&self) {
        self.motion_blur.borrow_mut().reset();
        self.disarm_expiry_timer();
    }

    /// The tracked motion blur state of the window; stale state is returned only when `allow_stale` is set.
    pub fn state(&self, allow_stale: bool) -> Option<State> {
        let pwindow = self.window.lock();
        if !Self::should_enable(&pwindow) {
            return None;
        }

        let pinned = (pwindow.state.get().0 & WindowState::PINNED.0) != 0;
        let workspace = pwindow.workspace.get();
        let workspace_offset = if pinned || !workspace.valid() {
            Vector2D::default()
        } else {
            workspace.render_offset.pin().value()
        };
        let render_offset = workspace_offset + pwindow.presentation().floating_offset();
        self.state_for_offset(&render_offset, allow_stale)
    }

    fn state_for_offset(&self, render_offset: &Vector2D, allow_stale: bool) -> Option<State> {
        let pmbsamples = ConfigValue::<Integer>::new("decoration:motion_blur:samples");
        self.motion_blur.borrow().state(
            (pmbsamples.get() as i32).clamp(2, 64),
            render_offset,
            allow_stale,
        )
    }

    fn arm_expiry_timer(&self) {
        let Some(manager) = G_EVENT_LOOP_MANAGER.try_pin() else {
            return;
        };

        if !self.expiry_timer.get().valid() {
            let window = self.window.clone();
            let timer = make_shared(EventLoopTimer::new(
                None,
                std::rc::Rc::new(move |_timer: Sp<EventLoopTimer>| {
                    let pwindow = window.lock();
                    if pwindow.valid() {
                        pwindow.effects().reset_motion_blur();
                    }
                }),
            ));
            manager.add_timer(timer.clone());
            self.expiry_timer.set(timer);
        }

        self.expiry_timer
            .get()
            .update_timeout(Some(Duration::from_millis(EXPIRY_MS)));
    }

    fn disarm_expiry_timer(&self) {
        let timer = self.expiry_timer.get();
        if timer.valid() && G_EVENT_LOOP_MANAGER.try_pin().is_some() {
            timer.update_timeout(None);
        } else if timer.valid() {
            timer.expires.set(None);
        }
    }
}

impl IWindowTransformer for MotionBlurTransformer {
    /// The blur is applied when the window's framebuffer is drawn back; the buffer passes through.
    fn transform(
        &self,
        ctx: &RenderContext,
        input: &WindowTransformBuffer,
        context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        let _ = (ctx, context);
        input.clone()
    }

    fn priority(&self) -> i32 {
        100
    }

    fn active(&self) -> bool {
        self.state(true).is_some()
    }

    fn allocates_output_buffer(&self) -> bool {
        false
    }

    fn source_box_for_output(&self, output_box: &CBox, input_box: &CBox) -> CBox {
        output_box.intersection(input_box)
    }

    /// The movement's extents, from where the box was to where it is, widened by 4.
    fn transform_box_for_damage(&self, current_box: &CBox) -> CBox {
        let Some(state) = self.state(true) else {
            return *current_box;
        };

        let rel_pos = current_box.pos() - state.current.pos();
        let scale = state.previous.size() / state.current.size();

        let previous = CBox::from_pos_size(
            state.previous.pos() + rel_pos * scale,
            current_box.size() * scale,
        );
        let mut damaged = extents(&previous, current_box);
        damaged.expand(4.0);

        damaged
    }

    fn amend_transformed_render_data(
        &self,
        ctx: &RenderContext,
        current_box: &CBox,
        motion_blur_data: Option<&mut MotionBlurData>,
        presentation: &WindowRenderPresentation,
    ) {
        let Some(motion_blur_data) = motion_blur_data else {
            return;
        };

        let pmonitor = ctx.data.borrow().monitor.lock();
        if !pmonitor.valid() {
            return;
        }

        let pwindow = self.window.lock();
        if !Self::should_enable(&pwindow) {
            return;
        }

        let Some(state) = self.state_for_offset(
            &(presentation.workspace_offset + presentation.floating_offset),
            false,
        ) else {
            return;
        };

        let position = pmonitor.position.get();
        let mut motion_blur = MotionBlurData {
            enabled: true,
            previous: state.previous,
            current: state.current,
            samples: state.samples,
            ..Default::default()
        };
        motion_blur.previous.translate(&-position);
        motion_blur.current.translate(&-position);

        let rel_pos = current_box.pos() - motion_blur.current.pos();
        let scale = motion_blur.previous.size() / motion_blur.current.size();

        motion_blur.previous = CBox::from_pos_size(
            motion_blur.previous.pos() + rel_pos * scale,
            current_box.size() * scale,
        );
        motion_blur.current = *current_box;

        *motion_blur_data = motion_blur;
    }
}
