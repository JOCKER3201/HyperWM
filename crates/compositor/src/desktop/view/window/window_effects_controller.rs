// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The window is a `Wp<Window>` to the window that holds this member, valid from the end of the window's construction on.
// The motion blur and wobble transformers are `Sp`s (null where there is none).
// The transformers (render/transformer, fleet Picture and tools, unit transformers-effects) are the real ones; `pre_window_render` and `amend_transformed_render_data` forward to the list.
// The renderer may not exist (before startup, in tests that draw nothing): damaging the motion blur's extents is skipped then.

use hyperwm_utils::math::{CBox, Vector2D, clamp};
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_unique};

use crate::desktop::view::window::window::{Window, WindowUpdateSource};
use crate::helpers::motion_blur::State as MotionBlurState;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::render::context::RenderContext;
use crate::render::pass::surface_pass_element::SurfaceRenderData;
use crate::render::pass::tex_pass_element::MotionBlurData;
use crate::render::renderer::G_RENDERER;
use crate::render::transformer::motion_blur_transformer::MotionBlurTransformer;
use crate::render::transformer::transformer_list::WindowTransformerList;
use crate::render::transformer::wobble_transformer::WobbleTransformer;
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The window effects controller.
pub struct WindowEffectsController {
    /// The window.
    window: Wp<Window>,
    /// The transformers.
    transformers: Up<WindowTransformerList>,
}

impl Object for WindowEffectsController {}
hyperwm_utils::impl_castable!(WindowEffectsController);

impl WindowEffectsController {
    /// Creates the window effects controller.
    pub fn new(window: Wp<Window>) -> WindowEffectsController {
        WindowEffectsController {
            window,
            transformers: make_unique(WindowTransformerList::default()),
        }
    }

    /// The motion blur transformer.
    fn motion_blur_transformer(&self) -> Sp<MotionBlurTransformer> {
        self.transformers.get::<MotionBlurTransformer>()
    }

    /// The wobble transformer.
    fn wobble_transformer(&self) -> Sp<WobbleTransformer> {
        self.transformers.get::<WobbleTransformer>()
    }

    /// The motion blur state.
    pub fn motion_blur_state(&self, allow_stale: bool) -> Option<MotionBlurState> {
        let motionblur = self.motion_blur_transformer();
        if !motionblur.valid() {
            return None;
        }

        motionblur.state(allow_stale)
    }

    /// Damages the motion blur.
    pub fn damage_motion_blur(&self, allow_stale: bool) {
        let Some(state) = self.motion_blur_state(allow_stale) else {
            return;
        };

        let mut damage = state.extents();
        damage.expand(4.0);
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_box(&damage);
        }
    }

    /// The record motion blur.
    fn record_motion_blur(&self, previous: &CBox, current: &CBox) {
        if previous == current
            || !MotionBlurTransformer::should_enable(&self.window.pin().self_.lock())
        {
            self.reset_motion_blur();
            return;
        }

        const MIN_EDGE_DELTA_PX: f64 = 2.0;

        let pmonitor = self.window.pin().monitor.lock();
        let scale = if pmonitor.valid() {
            f64::from(pmonitor.scale.get())
        } else {
            1.0
        };
        let delta = [
            (previous.x - current.x).abs(),
            (previous.y - current.y).abs(),
            (previous.x + previous.w - current.x - current.w).abs(),
            (previous.y + previous.h - current.y - current.h).abs(),
        ]
        .into_iter()
        .fold(f64::MIN, |a, b| if a < b { b } else { a })
            * scale;

        if delta <= MIN_EDGE_DELTA_PX {
            self.reset_motion_blur();
            return;
        }

        self.damage_motion_blur(true);

        let mut motionblur = self.motion_blur_transformer();
        if !motionblur.valid() {
            motionblur = self
                .transformers
                .emplace(MotionBlurTransformer::new(self.window.pin().self_.get()));
        }

        if !motionblur.valid() {
            return;
        }

        motionblur.record(previous, current);
        self.damage_motion_blur(false);
    }

    /// Resets the motion blur.
    pub fn reset_motion_blur(&self) {
        self.damage_motion_blur(true);

        let motionblur = self.motion_blur_transformer();
        if motionblur.valid() {
            MotionBlurTransformer::reset(&motionblur);
        }

        self.transformers.remove_inactive();
    }

    /// Resets the wobble.
    pub fn reset_wobble(&self) {
        let wobble = self.wobble_transformer();
        if wobble.valid() {
            wobble.reset_with_damage();
        }

        self.transformers.remove_inactive();
    }

    /// Resets it.
    pub fn reset(&self) {
        self.reset_motion_blur();
        self.reset_wobble();
    }

    /// Handles the position update.
    pub fn on_position_update(&self, previous: &CBox, current: &CBox, source: WindowUpdateSource) {
        self.record_motion_blur(previous, current);

        if previous == current {
            return;
        }

        if !WobbleTransformer::should_enable(&self.window.pin().self_.lock()) {
            self.reset_wobble();
            return;
        }

        let mut wobble = self.wobble_transformer();
        if !wobble.valid() {
            wobble = self
                .transformers
                .emplace(WobbleTransformer::new(self.window.pin().self_.get()));
        }

        let mut grab_point: Option<Vector2D> = None;
        if source == WindowUpdateSource::Mouse && current.w > 0.0 && current.h > 0.0 {
            let mouse = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
            grab_point = Some(Vector2D::new(
                clamp((mouse.x - current.x) / current.w, 0.0, 1.0),
                clamp((mouse.y - current.y) / current.h, 0.0, 1.0),
            ));
        }

        if wobble.valid() {
            wobble.record(previous, current, grab_point);
        }
    }

    /// The tick wobble.
    pub fn tick_wobble(&self) -> bool {
        let wobble = self.wobble_transformer();
        if !wobble.valid() {
            return false;
        }

        let active = wobble.tick();
        self.transformers.remove_inactive();
        active
    }

    /// Whether it has active transformers.
    pub fn has_active_transformers(&self) -> bool {
        !self.transformers.empty()
    }

    /// The blocks direct scanout.
    pub fn blocks_direct_scanout(&self) -> bool {
        self.transformers.blocks_direct_scanout()
    }

    /// The transformed extents.
    pub fn transformed_extents(&self, current_box: &CBox) -> CBox {
        self.transformers.transformed_extents(current_box)
    }

    /// The transform box for damage.
    pub fn transform_box_for_damage(&self, current_box: &CBox) -> CBox {
        self.transformers.transform_box_for_damage(current_box)
    }

    /// The pre window render.
    pub fn pre_window_render(&self, ctx: &RenderContext, render_data: &mut SurfaceRenderData) {
        self.transformers.pre_window_render(ctx, render_data);
    }

    /// The amend transformed render data.
    pub fn amend_transformed_render_data(
        &self,
        ctx: &RenderContext,
        current_box: &CBox,
        motion_blur_data: Option<&mut MotionBlurData>,
        presentation: &WindowRenderPresentation,
    ) {
        self.transformers.amend_transformed_render_data(
            ctx,
            current_box,
            motion_blur_data,
            presentation,
        );
    }

    /// The transformers.
    pub fn transformers(&self) -> &Up<WindowTransformerList> {
        &self.transformers
    }
}
