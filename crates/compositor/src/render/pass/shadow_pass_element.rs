// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use hyperwm_utils::memory::Wp;

use crate::render::context::RenderContext;
use crate::render::decorations::drop_shadow_decoration::DropShadowDecoration;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The shadow data.
#[derive(Clone)]
pub struct ShadowData {
    pub deco: Wp<DropShadowDecoration>,
    pub a: f32,
    pub presentation: WindowRenderPresentation,
}

impl Default for ShadowData {
    fn default() -> Self {
        ShadowData {
            deco: Wp::null(),
            a: 1.0,
            presentation: WindowRenderPresentation::default(),
        }
    }
}

/// The shadow pass element.
pub struct ShadowPassElement {
    base: PassElementBase,
    /// The data.
    pub data: ShadowData,
}

impl ShadowPassElement {
    /// Creates a new instance.
    pub fn new(data: ShadowData) -> ShadowPassElement {
        ShadowPassElement {
            base: PassElementBase::default(),
            data,
        }
    }
}

hyperwm_utils::impl_castable!(ShadowPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for ShadowPassElement {}

impl IPassElement for ShadowPassElement {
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
        "ShadowPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Shadow
    }
}
