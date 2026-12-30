// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.

use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Sp};

use crate::desktop::desktop_types::{LayerSurfaceWp, WindowWp};
use crate::helpers::motion_blur;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The discard opaque.
pub const DISCARD_OPAQUE: u8 = 1;
/// The discard alpha.
pub const DISCARD_ALPHA: u8 = 1 << 1;

/// The wrap clamp to edge.
pub const WRAP_CLAMP_TO_EDGE: u8 = 0;
/// The wrap repeat.
pub const WRAP_REPEAT: u8 = 1;

/// The motion blur data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionBlurData {
    pub enabled: bool,
    pub previous: CBox,
    pub current: CBox,
    pub source: CBox,
    pub source_tex_origin: Vector2D,
    pub source_tex_size: Vector2D,
    pub samples: i32,
}

impl Default for MotionBlurData {
    fn default() -> Self {
        MotionBlurData {
            enabled: false,
            previous: CBox::default(),
            current: CBox::default(),
            source: CBox::default(),
            source_tex_origin: Vector2D::default(),
            source_tex_size: Vector2D::default(),
            samples: 1,
        }
    }
}

impl MotionBlurData {
    pub fn extents(&self) -> CBox {
        if !self.enabled {
            return self.current;
        }

        motion_blur::extents(&self.previous, &self.current)
    }
}

/// The tex render data.
#[derive(Clone)]
pub struct TexRenderData {
    pub tex: Sp<dyn ITexture>,
    pub box_: CBox,
    pub a: f32,
    pub blur_a: f32,
    pub overall_a: f32,
    pub damage: Region,
    pub use_provided_damage: bool,
    pub round: i32,
    pub rounding_power: f32,
    pub clip_box: CBox,
    pub blur: bool,
    pub force_blur_blend: bool,
    pub blur_pattern_box: Option<CBox>,
    pub ignore_alpha: Option<f32>,
    pub block_blur_optimization: Option<bool>,
    pub live_blur_override: Option<bool>,
    pub cm_back_to_srgb: bool,
    pub discard_active: bool,
    pub allow_custom_uv: bool,
    pub surface: Sp<WlSurfaceResource>,
    pub wrap_x: u8,
    pub wrap_y: u8,
    pub discard_mode: u8,
    pub discard_opacity: f32,
    pub clip_region: Region,
    pub current_ls: LayerSurfaceWp,
    pub blur_owner: WindowWp,
    pub blurred_bg: Sp<dyn ITexture>,
    pub blur_alpha_matte: Sp<dyn ITexture>,
    pub motion_blur: MotionBlurData,
    pub blur_shape_invalid: bool,
    pub workspace_presentation: WindowRenderPresentation,
}

impl Default for TexRenderData {
    fn default() -> Self {
        TexRenderData {
            tex: Sp::null(),
            box_: CBox::default(),
            a: 1.0,
            blur_a: 1.0,
            overall_a: 1.0,
            damage: Region::default(),
            use_provided_damage: false,
            round: 0,
            rounding_power: 2.0,
            clip_box: CBox::default(),
            blur: false,
            force_blur_blend: false,
            blur_pattern_box: None,
            ignore_alpha: None,
            block_blur_optimization: None,
            live_blur_override: None,
            cm_back_to_srgb: false,
            discard_active: false,
            allow_custom_uv: false,
            surface: Sp::null(),
            wrap_x: WRAP_CLAMP_TO_EDGE,
            wrap_y: WRAP_CLAMP_TO_EDGE,
            discard_mode: DISCARD_OPAQUE,
            discard_opacity: 0.0,
            clip_region: Region::default(),
            current_ls: LayerSurfaceWp::null(),
            blur_owner: WindowWp::null(),
            blurred_bg: Sp::null(),
            blur_alpha_matte: Sp::null(),
            motion_blur: MotionBlurData::default(),
            blur_shape_invalid: false,
            workspace_presentation: WindowRenderPresentation::default(),
        }
    }
}

/// The tex pass element.
pub struct TexPassElement {
    base: PassElementBase,
    /// The data.
    pub data: Mut<TexRenderData>,
}

impl TexPassElement {
    /// Creates a texture pass element from its render data.
    pub fn new(data: TexRenderData) -> TexPassElement {
        TexPassElement {
            base: PassElementBase::default(),
            data: Mut::new(data),
        }
    }

    pub fn uses_live_blur(&self, ctx: &RenderContext) -> bool {
        let (blur, live_blur_override, block_blur_optimization, current_ls, blur_owner) = {
            let d = self.data.borrow(); // leaf
            (
                d.blur,
                d.live_blur_override,
                d.block_blur_optimization,
                d.current_ls.clone(),
                d.blur_owner.clone(),
            )
        };

        // Pass planning caches its results; an element may be queried with a different context.
        if let Some(live) = live_blur_override {
            return blur && live;
        }

        blur && (block_blur_optimization.unwrap_or(false)
            || !G_RENDERER.pin().should_use_new_blur_optimizations(
                ctx,
                current_ls.lock(),
                blur_owner.lock(),
            ))
    }
}

hyperwm_utils::impl_castable!(TexPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for TexPassElement {}

impl IPassElement for TexPassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        self.uses_live_blur(ctx)
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        self.data.borrow().blur && !self.uses_live_blur(ctx)
    }

    fn bounding_box(&self, ctx: &RenderContext) -> Option<CBox> {
        let scale = 1.0_f32 / ctx.data.borrow().monitor.lock().scale.get();
        let (motion_blur, box_) = {
            let d = self.data.borrow(); // leaf
            (d.motion_blur, d.box_)
        };
        if motion_blur.enabled {
            let mut b = motion_blur.extents();
            b.scale(scale as f64).round();
            return Some(b);
        }

        let mut b = box_;
        b.scale(scale as f64).round();
        Some(b)
    }

    fn opaque_region(&self, _ctx: &RenderContext) -> Region {
        Region::default() // TODO:
    }

    fn discard(&self, _ctx: &RenderContext) {}

    fn pass_name(&self) -> &'static str {
        "TexPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Texture
    }
}
