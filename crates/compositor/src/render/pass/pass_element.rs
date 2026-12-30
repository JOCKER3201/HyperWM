// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (written
// in full by the architect: the interface every unit's elements implement).
//
// The data members of `IPassElement` (the two cached flags) live in `PassElementBase`, embedded by every element (docs/CONVENTIONS.md section 6). Elements are held as `Up<dyn IPassElement>`; the element renderer gets them as `Wp` and casts them with `dynamic_pointer_cast`.
// Custom elements (`PassElementType::Custom`) have no plugin API behind them in HyperWM; the elements of the embedded shell and the overview (docs/PICTURE.md) use `draw` returning sub-elements.

use hyperwm_utils::math::{CBox, Region};
use hyperwm_utils::memory::{Castable, Mut, Up};

use crate::render::context::RenderContext;

/// The pass element type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PassElementType {
    #[default]
    Unknown = 0,
    Border,
    Clear,
    Framebuffer,
    PreBlur,
    Rect,
    Hints,
    Shadow,
    Surface,
    Texture,
    TextureMatte,
    InnerGlow,
    TransformedWindow,
    Custom,
    BackdropScope,
}

/// The data members of `IPassElement`: cached results, computed once per
/// frame in `RenderPass::render()`.
pub struct PassElementBase {
    /// The needs live blur cached.
    pub needs_live_blur_cached: Mut<bool>,
    /// The needs precompute blur cached.
    pub needs_precompute_blur_cached: Mut<bool>,
}

impl Default for PassElementBase {
    fn default() -> Self {
        PassElementBase {
            needs_live_blur_cached: Mut::new(false),
            needs_precompute_blur_cached: Mut::new(false),
        }
    }
}

/// `IPassElement`.
pub trait IPassElement: Castable {
    /// The embedded data members.
    fn pass_element_base(&self) -> &PassElementBase;

    /// Sub-elements to draw in this element's place; the base draws none.
    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        let _ = ctx;
        Vec::new()
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool;

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool;

    fn pass_name(&self) -> &'static str;

    fn type_(&self) -> PassElementType;

    /// The base does nothing.
    fn discard(&self, ctx: &RenderContext) {
        let _ = ctx;
    }

    /// The base returns false.
    fn undiscardable(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    /// In monitor-local logical coordinates; the base has none.
    fn bounding_box(&self, ctx: &RenderContext) -> Option<CBox> {
        let _ = ctx;
        None
    }

    /// In monitor-local logical coordinates; the base is empty.
    fn opaque_region(&self, ctx: &RenderContext) -> Region {
        let _ = ctx;
        Region::default()
    }

    /// The base returns false.
    fn disable_simplification(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    /// The base returns false.
    fn requires_full_damage(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }
}
