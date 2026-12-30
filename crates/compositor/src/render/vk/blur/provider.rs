// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// The trait `IVkBlurProvider` is an `IBlurProvider` with `blur_vk`; the final `blur` is `vk_blur_provider_blur`, which casts the source to a Vulkan framebuffer and which every implementation's `IBlurProvider::blur` calls.

use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::upcast;

use crate::rassert;
use crate::render::blur::provider::{BlurContext, IBlurProvider};
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::vk::vk_framebuffer::VkFramebuffer;

/// The ivk blur provider.
pub trait IVkBlurProvider: IBlurProvider {
    fn blur_vk(
        &self,
        ctx: &RenderContext,
        source: Sp<VkFramebuffer>,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<VkFramebuffer>;
}

pub fn vk_blur_provider_blur(
    provider: &(impl IVkBlurProvider + ?Sized),
    ctx: &RenderContext,
    source: Sp<dyn IFramebuffer>,
    strength: f32,
    original_damage: &Region,
    context: &BlurContext,
) -> Sp<dyn IFramebuffer> {
    let vk_source = dynamic_pointer_cast::<VkFramebuffer, _>(&source);
    rassert!(
        vk_source.valid(),
        "Tried to use a Vulkan blur provider with a non-Vulkan framebuffer"
    );
    let result = provider.blur_vk(ctx, vk_source, strength, original_damage, context);
    upcast!(result, dyn IFramebuffer)
}
