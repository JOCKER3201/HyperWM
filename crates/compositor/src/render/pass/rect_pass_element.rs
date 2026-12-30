// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.

use hyperwm_utils::math::{CBox, Region};
use hyperwm_utils::memory::Mut;

use crate::desktop::desktop_types::WindowWp;
use crate::helpers::color::ColorRgba;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::renderer::G_RENDERER;
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The rect data.
#[derive(Clone)]
pub struct RectData {
    pub box_: CBox,
    pub color: ColorRgba,
    pub round: i32,
    pub rounding_power: f32,
    pub blur: bool,
    pub xray: bool,
    pub blur_a: f32,
    pub blur_pattern_box: Option<CBox>,
    pub blur_owner: WindowWp,
    pub clip_box: CBox,
    pub workspace_presentation: WindowRenderPresentation,

    // internal
    pub modified_box: CBox,
    pub top_left: [f32; 2],
    pub full_size: [f32; 2],
    pub draw_region: Region,
}

impl Default for RectData {
    fn default() -> Self {
        RectData {
            box_: CBox::default(),
            color: ColorRgba::default(),
            round: 0,
            rounding_power: 2.0,
            blur: false,
            xray: false,
            blur_a: 1.0,
            blur_pattern_box: None,
            blur_owner: WindowWp::null(),
            clip_box: CBox::default(),
            workspace_presentation: WindowRenderPresentation::default(),
            modified_box: CBox::default(),
            top_left: [0.0; 2],
            full_size: [0.0; 2],
            draw_region: Region::default(),
        }
    }
}

/// The rect pass element.
pub struct RectPassElement {
    base: PassElementBase,
    /// The data.
    pub data: Mut<RectData>,
}

impl RectPassElement {
    /// Creates a new instance.
    pub fn new(data: RectData) -> RectPassElement {
        RectPassElement {
            base: PassElementBase::default(),
            data: Mut::new(data),
        }
    }
}

hyperwm_utils::impl_castable!(RectPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for RectPassElement {}

impl IPassElement for RectPassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, _ctx: &RenderContext) -> bool {
        let (alpha, blur, xray) = {
            let d = self.data.borrow(); // leaf
            (d.color.a, d.blur, d.xray)
        };
        alpha < 1.0 && blur && (!xray || G_RENDERER.pin().blur_provider_requires_live_blur())
    }

    fn needs_precompute_blur(&self, _ctx: &RenderContext) -> bool {
        let (alpha, blur, xray) = {
            let d = self.data.borrow(); // leaf
            (d.color.a, d.blur, d.xray)
        };
        alpha < 1.0 && xray && blur && !G_RENDERER.pin().blur_provider_requires_live_blur()
    }

    fn bounding_box(&self, ctx: &RenderContext) -> Option<CBox> {
        let scale = 1.0_f32 / ctx.data.borrow().monitor.lock().scale.get();
        let mut b = self.data.borrow().box_;
        b.scale(scale as f64).round();
        Some(b)
    }

    fn opaque_region(&self, ctx: &RenderContext) -> Region {
        let (alpha, round, clip_box) = {
            let d = self.data.borrow(); // leaf
            (d.color.a, d.round, d.clip_box)
        };
        if alpha < 1.0 {
            return Region::default();
        }

        let mut bb = self.bounding_box(ctx).unwrap_or_default();
        bb.expand(-(round as f64));
        let mut rg = Region::from_box(&bb);

        if !clip_box.empty() {
            rg.intersect(&Region::from_box(&clip_box));
        }

        rg
    }

    fn pass_name(&self) -> &'static str {
        "RectPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Rect
    }
}
