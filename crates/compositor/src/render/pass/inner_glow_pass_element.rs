// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use hyperwm_utils::memory::Wp;

use crate::render::context::RenderContext;
use crate::render::decorations::inner_glow_decoration::InnerGlowDecoration;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The inner glow data.
#[derive(Clone)]
pub struct InnerGlowData {
    pub deco: Wp<InnerGlowDecoration>,
    pub a: f32,
    pub presentation: WindowRenderPresentation,
}

impl Default for InnerGlowData {
    fn default() -> Self {
        InnerGlowData {
            deco: Wp::null(),
            a: 1.0,
            presentation: WindowRenderPresentation::default(),
        }
    }
}

/// The inner glow pass element.
pub struct InnerGlowPassElement {
    base: PassElementBase,
    /// The data.
    pub data: InnerGlowData,
}

impl InnerGlowPassElement {
    /// Creates a new instance.
    pub fn new(data: InnerGlowData) -> InnerGlowPassElement {
        InnerGlowPassElement {
            base: PassElementBase::default(),
            data,
        }
    }
}

hyperwm_utils::impl_castable!(InnerGlowPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for InnerGlowPassElement {}

impl IPassElement for InnerGlowPassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn needs_precompute_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn pass_name(&self) -> &'static str {
        "InnerGlowPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::InnerGlow
    }
}
