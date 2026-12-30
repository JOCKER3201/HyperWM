// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::types::RenderModifData;

/// The renderer hints data.
#[derive(Clone, Debug, Default)]
pub struct RendererHintsData {
    pub render_modif: Option<RenderModifData>,
}

/// The renderer hints pass element.
pub struct RendererHintsPassElement {
    base: PassElementBase,
    /// The data.
    pub data: RendererHintsData,
}

impl RendererHintsPassElement {
    /// Creates a new instance.
    pub fn new(data: RendererHintsData) -> RendererHintsPassElement {
        RendererHintsPassElement {
            base: PassElementBase::default(),
            data,
        }
    }
}

hyperwm_utils::impl_castable!(RendererHintsPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for RendererHintsPassElement {}

impl IPassElement for RendererHintsPassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn needs_precompute_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn undiscardable(&self, _ctx: &RenderContext) -> bool {
        true
    }

    fn pass_name(&self) -> &'static str {
        "RendererHintsPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Hints
    }
}
