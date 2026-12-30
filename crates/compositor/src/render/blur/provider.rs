// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md. The blur type
// enumeration is complete (the option decoration:blur:variant names its
// values; created by config-manager); `IBlurProvider`, `BlurShape` and
// `BlurContext` are the architect's contract (complete). The providers
// are `render::vk::blur`.

/// The blur type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlurType {
    #[default]
    DualKawase = 0,
    Frost = 1,
    Ripple = 2,
    Drops = 3,
    Water = 4,
    FluidJar = 5,
    Prism = 6,
    HeatShimmer = 7,
    Acrylic = 8,
    Aurora = 9,
    Haze = 10,
}

// ------------------------------------------------------------------------- //
// The rest of the blur contract (the architect's contract, complete).

use hyperwm_utils::math::{CBox, Region};
use hyperwm_utils::memory::{Castable, Sp};

use crate::desktop::desktop_types::WindowWp;
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The blur shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurShape {
    pub box_: CBox,
    pub radius: f32,
    pub rounding_power: f32,
}

impl Default for BlurShape {
    fn default() -> Self {
        BlurShape {
            box_: CBox::default(),
            radius: 0.0,
            rounding_power: 2.0,
        }
    }
}

/// The blur context.
#[derive(Clone, Default)]
pub struct BlurContext {
    pub pattern_box: Option<CBox>,
    pub owner: WindowWp,
    pub shape: Option<BlurShape>,
    pub workspace_presentation: WindowRenderPresentation,
}

/// The iblur provider.
pub trait IBlurProvider: Castable {
    fn type_(&self) -> BlurType;
    /// Whether this is animated.
    fn is_animated(&self, ctx: &RenderContext) -> bool;
    fn requires_live_blur(&self) -> bool;
    fn expand_damage(&self, damage: &mut Region, multiplier: f32);
    fn blur(
        &self,
        ctx: &RenderContext,
        source: Sp<dyn IFramebuffer>,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<dyn IFramebuffer>;
}
