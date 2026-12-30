// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.
//
// The render context is passed as `&RenderContext`; the transformers keep their state behind interior mutability, so all of the interface takes `&self`.
// The surface render data is `&mut SurfaceRenderData` (it is never null); the motion blur data is `Option<&mut MotionBlurData>` (it may be absent).
// The monitor in the transform context is a `MonitorWp`; framebuffers are `Sp<dyn IFramebuffer>`.
// The window's effects controller holds the transformers as `Sp<dyn IWindowTransformer>` (see transformer_list.rs).

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Castable, Sp};

use crate::desktop::desktop_types::MonitorWp;
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::pass::surface_pass_element::SurfaceRenderData;
use crate::render::pass::tex_pass_element::MotionBlurData;
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The pixel box that covers a logical box, rounded outward; empty for anything not finite or not
/// positive.
pub fn pixel_box_for_logical(box_: &CBox, scale: f64) -> CBox {
    if !box_.x.is_finite()
        || !box_.y.is_finite()
        || !box_.w.is_finite()
        || !box_.h.is_finite()
        || !scale.is_finite()
        || box_.w <= 0.0
        || box_.h <= 0.0
        || scale <= 0.0
    {
        return CBox::default();
    }

    let x1 = (box_.x * scale).floor();
    let y1 = (box_.y * scale).floor();
    let x2 = ((box_.x + box_.w) * scale).ceil();
    let y2 = ((box_.y + box_.h) * scale).ceil();
    CBox::new(x1, y1, x2 - x1, y2 - y1)
}

/// The window transform buffer.
#[derive(Clone)]
pub struct WindowTransformBuffer {
    pub framebuffer: Sp<dyn IFramebuffer>,
    /// `box`.
    pub box_: CBox,
    pub success: bool,
}

impl Default for WindowTransformBuffer {
    fn default() -> Self {
        WindowTransformBuffer {
            framebuffer: Sp::null(),
            box_: CBox::default(),
            success: true,
        }
    }
}

/// The window transform stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowTransformStage {
    pub full_input_box: CBox,
    pub full_output_box: CBox,
    pub input_box: CBox,
    pub output_box: CBox,
    pub allocates_output_buffer: bool,
}

impl Default for WindowTransformStage {
    fn default() -> Self {
        WindowTransformStage {
            full_input_box: CBox::default(),
            full_output_box: CBox::default(),
            input_box: CBox::default(),
            output_box: CBox::default(),
            allocates_output_buffer: true,
        }
    }
}

/// The window transform plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowTransformPlan {
    pub source_box: CBox,
    pub output_box: CBox,
    pub stages: Vec<WindowTransformStage>,
}

/// The window transform context.
#[derive(Clone)]
pub struct WindowTransformContext {
    pub current_box: CBox,
    pub input_box: CBox,
    pub output_box: CBox,
    pub monitor: MonitorWp,
    pub standalone: bool,
    pub rendering_snapshot: bool,
}

impl Default for WindowTransformContext {
    fn default() -> Self {
        WindowTransformContext {
            current_box: CBox::default(),
            input_box: CBox::default(),
            output_box: CBox::default(),
            monitor: MonitorWp::null(),
            standalone: false,
            rendering_snapshot: false,
        }
    }
}

/// A window transformer can be attached to a window. If any is attached, the renderer draws the
/// window to a separate framebuffer, calls `transform` with it, and finally draws it back to the
/// main framebuffer after all transformers passed.  Worth noting: transformers for now only affect
/// the main pass (not popups).
pub trait IWindowTransformer: Castable {
    /// Called by the renderer; returns the output framebuffer and the monitor-local pixel box
    /// represented by it.
    fn transform(
        &self,
        ctx: &RenderContext,
        input: &WindowTransformBuffer,
        context: &WindowTransformContext,
    ) -> WindowTransformBuffer;

    fn priority(&self) -> i32 {
        0
    }

    fn active(&self) -> bool {
        true
    }

    fn blocks_direct_scanout(&self) -> bool {
        self.active()
    }

    fn allocates_output_buffer(&self) -> bool {
        true
    }

    fn transformed_extents(&self, current_box: &CBox) -> CBox {
        *current_box
    }

    fn source_box_for_output(&self, output_box: &CBox, input_box: &CBox) -> CBox {
        let _ = output_box;
        *input_box
    }

    fn transform_box_for_damage(&self, current_box: &CBox) -> CBox {
        self.transformed_extents(current_box)
    }

    /// Called by the renderer before a window's main pass is started.
    fn pre_window_render(&self, ctx: &RenderContext, render_data: &mut SurfaceRenderData) {
        let _ = (ctx, render_data);
    }

    /// Called by the renderer before the transformed window's framebuffer is rendered back to the
    /// main framebuffer.
    fn amend_transformed_render_data(
        &self,
        ctx: &RenderContext,
        current_box: &CBox,
        motion_blur_data: Option<&mut MotionBlurData>,
        presentation: &WindowRenderPresentation,
    ) {
        let _ = (ctx, current_box, motion_blur_data, presentation);
    }
}
