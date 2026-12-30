// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use hyperwm_utils::math::{CBox, Region, Vector2D};

use crate::helpers::color::ColorRgba;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};

/// The clear data.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClearData {
    pub color: ColorRgba,
}

/// The clear pass element.
pub struct ClearPassElement {
    base: PassElementBase,
    /// The data.
    pub data: ClearData,
}

impl ClearPassElement {
    /// Creates a new instance.
    pub fn new(data: ClearData) -> ClearPassElement {
        ClearPassElement {
            base: PassElementBase::default(),
            data,
        }
    }
}

hyperwm_utils::impl_castable!(ClearPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for ClearPassElement {}

impl IPassElement for ClearPassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn needs_precompute_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn bounding_box(&self, _ctx: &RenderContext) -> Option<CBox> {
        Some(CBox::from_pos_size(
            Vector2D::default(),
            Vector2D::new(i16::MAX as f64, i16::MAX as f64),
        ))
    }

    fn opaque_region(&self, ctx: &RenderContext) -> Region {
        Region::from_box(&self.bounding_box(ctx).unwrap())
    }

    fn pass_name(&self) -> &'static str {
        "ClearPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Clear
    }
}
