// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};

/// The framebuffer element data.
#[derive(Clone, Copy, Debug)]
pub struct FramebufferElementData {
    pub main: bool,
    pub framebuffer_id: u8,
}

impl Default for FramebufferElementData {
    fn default() -> Self {
        FramebufferElementData {
            main: true,
            framebuffer_id: 0,
        }
    }
}

/// The framebuffer element.
pub struct FramebufferElement {
    base: PassElementBase,
    /// The data.
    pub data: FramebufferElementData,
}

impl FramebufferElement {
    /// Creates a new instance.
    pub fn new(data: FramebufferElementData) -> FramebufferElement {
        FramebufferElement {
            base: PassElementBase::default(),
            data,
        }
    }
}

hyperwm_utils::impl_castable!(FramebufferElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for FramebufferElement {}

impl IPassElement for FramebufferElement {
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
        "FramebufferElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Framebuffer
    }
}
