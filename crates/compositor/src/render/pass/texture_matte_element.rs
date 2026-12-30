// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::Sp;

use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::texture::ITexture;

/// The texture matte data.
#[derive(Clone, Default)]
pub struct TextureMatteData {
    pub box_: CBox,
    pub tex: Sp<dyn ITexture>,
    pub fb: Sp<dyn IFramebuffer>,
    pub disable_transform_and_modify: bool,
}

/// The texture matte element.
pub struct TextureMatteElement {
    base: PassElementBase,
    /// The data.
    pub data: TextureMatteData,
}

impl TextureMatteElement {
    /// Creates a new instance.
    pub fn new(data: TextureMatteData) -> TextureMatteElement {
        TextureMatteElement {
            base: PassElementBase::default(),
            data,
        }
    }
}

hyperwm_utils::impl_castable!(TextureMatteElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for TextureMatteElement {}

impl IPassElement for TextureMatteElement {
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
        "TextureMatteElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::TextureMatte
    }
}
