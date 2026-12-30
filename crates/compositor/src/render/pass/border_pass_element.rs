// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use hyperwm_utils::math::CBox;

use crate::config::shared::complex::complex_data_types::GradientValueData;
use crate::desktop::desktop_types::WindowWp;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};

/// The border data.
#[derive(Clone)]
pub struct BorderData {
    pub box_: CBox,
    pub grad1: GradientValueData,
    pub grad2: GradientValueData,
    pub has_grad2: bool,
    pub lerp: f32,
    pub a: f32,
    pub round: i32,
    pub border_size: i32,
    pub outer_round: i32,
    pub rounding_power: f32,
    pub window: WindowWp,
}

impl Default for BorderData {
    fn default() -> Self {
        BorderData {
            box_: CBox::default(),
            grad1: GradientValueData::default(),
            grad2: GradientValueData::default(),
            has_grad2: false,
            lerp: 0.0,
            a: 1.0,
            round: 0,
            border_size: 1,
            outer_round: -1,
            rounding_power: 2.0,
            window: WindowWp::null(),
        }
    }
}

/// The border pass element.
pub struct BorderPassElement {
    base: PassElementBase,
    /// The data.
    pub data: BorderData,
}

impl BorderPassElement {
    /// Creates a new instance.
    pub fn new(data: BorderData) -> BorderPassElement {
        BorderPassElement {
            base: PassElementBase::default(),
            data,
        }
    }
}

hyperwm_utils::impl_castable!(BorderPassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for BorderPassElement {}

impl IPassElement for BorderPassElement {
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
        "BorderPassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Border
    }
}
