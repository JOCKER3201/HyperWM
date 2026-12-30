// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.

use hyperwm_utils::math::{CBox, Region};
use hyperwm_utils::memory::{Mut, Up};

use crate::desktop::desktop_types::WindowWp;
use crate::render::context::RenderContext;
use crate::render::pass::pass::RenderPass;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::pass::tex_pass_element::MotionBlurData;
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The transformed window data.
pub struct TransformedWindowData {
    pub pass: Up<RenderPass>,
    pub window: WindowWp,
    pub current_box: CBox,
    pub blur_box: CBox,
    pub blur: bool,
    pub blur_uses_live: bool,
    pub blur_a: f32,
    pub blur_round: i32,
    pub blur_rounding_power: f32,
    pub transformed_box: CBox,
    pub motion_blur: MotionBlurData,
    pub standalone: bool,
    pub rendering_snapshot: bool,
    pub workspace_presentation: WindowRenderPresentation,
}

impl Default for TransformedWindowData {
    fn default() -> Self {
        TransformedWindowData {
            pass: Up::null(),
            window: WindowWp::null(),
            current_box: CBox::default(),
            blur_box: CBox::default(),
            blur: false,
            blur_uses_live: false,
            blur_a: 1.0,
            blur_round: 0,
            blur_rounding_power: 2.0,
            transformed_box: CBox::default(),
            motion_blur: MotionBlurData::default(),
            standalone: false,
            rendering_snapshot: false,
            workspace_presentation: WindowRenderPresentation::default(),
        }
    }
}

/// The transformed window pass element.
pub struct TransformedWindowPassElement {
    base: PassElementBase,
    /// The data.
    pub data: Mut<TransformedWindowData>,
}

impl TransformedWindowPassElement {
    /// Creates a new instance.
    pub fn new(data: TransformedWindowData) -> TransformedWindowPassElement {
        TransformedWindowPassElement {
            base: PassElementBase::default(),
            data: Mut::new(data),
        }
    }
}

hyperwm_utils::impl_castable!(TransformedWindowPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for TransformedWindowPassElement {}

impl IPassElement for TransformedWindowPassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        let (blur, blur_uses_live, pass) = {
            let d = self.data.borrow(); // leaf
            (d.blur, d.blur_uses_live, d.pass.downgrade())
        };
        (blur && blur_uses_live) || pass.try_pin().is_some_and(|pass| pass.needs_live_blur(ctx))
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        let (blur, blur_uses_live, pass) = {
            let d = self.data.borrow(); // leaf
            (d.blur, d.blur_uses_live, d.pass.downgrade())
        };
        (blur && !blur_uses_live)
            || pass
                .try_pin()
                .is_some_and(|pass| pass.needs_precompute_blur(ctx))
    }

    fn bounding_box(&self, _ctx: &RenderContext) -> Option<CBox> {
        let d = self.data.borrow(); // leaf
        if d.motion_blur.enabled {
            return Some(d.motion_blur.extents());
        }

        Some(if d.transformed_box.empty() {
            d.current_box
        } else {
            d.transformed_box
        })
    }

    fn opaque_region(&self, _ctx: &RenderContext) -> Region {
        Region::default()
    }

    fn disable_simplification(&self, _ctx: &RenderContext) -> bool {
        true
    }

    fn pass_name(&self) -> &'static str {
        "TransformedWindowPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::TransformedWindow
    }
}
