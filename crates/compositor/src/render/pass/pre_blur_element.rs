// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};

/// The pre blur element.
#[derive(Default)]
pub struct PreBlurElement {
    base: PassElementBase,
}

impl PreBlurElement {
    /// Creates a new instance.
    pub fn new() -> PreBlurElement {
        PreBlurElement::default()
    }
}

hyperwm_utils::impl_castable!(PreBlurElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for PreBlurElement {}

impl IPassElement for PreBlurElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn needs_precompute_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn disable_simplification(&self, _ctx: &RenderContext) -> bool {
        true
    }

    fn requires_full_damage(&self, _ctx: &RenderContext) -> bool {
        true
    }

    fn undiscardable(&self, _ctx: &RenderContext) -> bool {
        true
    }

    fn pass_name(&self) -> &'static str {
        "PreBlurElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::PreBlur
    }
}
