// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md.
//
// `VkElementRenderer` draws on render::vulkan's `VulkanImpl`; clearing per damage rectangle is `vkCmdClearAttachments` with that rectangle.
// HyperWM: a clear also clears the frame's unmodified sRGB copy (the mirror attachment) to the configured colour,
// as the draws write their configured colours into it (docs/PICTURE.md, the capture encoding).

use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Object, Wp};
use hyperwm_vulkan::vk;

use crate::helpers::color::ColorRgba;
use crate::log;
use crate::rassert;
use crate::render::context::RenderContext;
use crate::render::element_renderer::IElementRenderer;
use crate::render::pass::border_pass_element::BorderPassElement;
use crate::render::pass::clear_pass_element::ClearPassElement;
use crate::render::pass::framebuffer_element::FramebufferElement;
use crate::render::pass::inner_glow_pass_element::InnerGlowPassElement;
use crate::render::pass::pre_blur_element::PreBlurElement;
use crate::render::pass::rect_pass_element::RectPassElement;
use crate::render::pass::shadow_pass_element::ShadowPassElement;
use crate::render::pass::tex_pass_element::{DISCARD_ALPHA, TexPassElement};
use crate::render::pass::texture_matte_element::TextureMatteElement;
use crate::render::renderer::G_RENDERER;
use crate::render::shader_loader::SH_FEAT_MIRROR;
use crate::render::vulkan::{BorderRenderData, G_VULKAN, RectRenderData, TextureRenderData};

/// The colour attachment of the unmodified copy (the mirror) in a frame
/// that writes one (the shaders' `layout(location = 1)` output).
const MIRROR_ATTACHMENT: u32 = 1;

/// On Vulkan.
#[derive(Default)]
pub struct VkElementRenderer {}

impl Object for VkElementRenderer {}
hyperwm_utils::impl_castable!(VkElementRenderer: dyn IElementRenderer);

impl IElementRenderer for VkElementRenderer {
    fn draw_border(&self, ctx: &RenderContext, element: Wp<BorderPassElement>, damage: &Region) {
        let _ = damage;
        let el = element.pin();
        let data = &el.data;
        let border = BorderRenderData {
            round: data.round,
            rounding_power: data.rounding_power,
            border_size: data.border_size,
            a: data.a,
            outer_round: data.outer_round,
        };
        let vkimpl = G_VULKAN.pin();
        if data.has_grad2 {
            vkimpl.render_border_lerp(ctx, &data.box_, &data.grad1, &data.grad2, data.lerp, border);
        } else {
            vkimpl.render_border(ctx, &data.box_, &data.grad1, border);
        }
    }

    fn draw_clear(&self, ctx: &RenderContext, element: Wp<ClearPassElement>, damage: &Region) {
        let _ = damage;
        let el = element.pin();
        let color = &el.data.color;
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render without begin()!"
        );

        let c = vk::ClearColorValue {
            float32: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
        };

        let vkimpl = G_VULKAN.pin();
        let (render_damage, transform) = {
            let d = ctx.data.borrow();
            (d.damage.clone(), d.transform_damage)
        };
        if !render_damage.empty() {
            render_damage.for_each_rect(|rect| {
                vkimpl.scissor_pixman(ctx, Some(rect), transform);
                vkimpl.clear_color_attachment(0, c);
            });

            vkimpl.disable_scissor();
        } else {
            vkimpl.disable_scissor();
            vkimpl.clear_color_attachment(0, c);
        }
    }

    fn draw_clear_copy(&self, ctx: &RenderContext, color: &ColorRgba, damage: &Region) {
        let _ = damage;
        if crate::render::vulkan::global_features(ctx) & SH_FEAT_MIRROR == 0 {
            return;
        }
        // the copy is the second colour attachment of the frame's framebuffer
        let c = vk::ClearColorValue {
            float32: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
        };
        let vkimpl = G_VULKAN.pin();
        let (render_damage, transform) = {
            let d = ctx.data.borrow();
            (d.damage.clone(), d.transform_damage)
        };
        if !render_damage.empty() {
            render_damage.for_each_rect(|rect| {
                vkimpl.scissor_pixman(ctx, Some(rect), transform);
                vkimpl.clear_color_attachment(MIRROR_ATTACHMENT, c);
            });
        } else {
            vkimpl.disable_scissor();
            vkimpl.clear_color_attachment(MIRROR_ATTACHMENT, c);
        }
        vkimpl.disable_scissor();
    }

    fn draw_framebuffer(
        &self,
        ctx: &RenderContext,
        element: Wp<FramebufferElement>,
        damage: &Region,
    ) {
        let _ = (ctx, element, damage);
        log!(
            Err,
            "Deprecated FramebufferElement. Use ctx.data and TexPassElement instead"
        );
    }

    fn draw_pre_blur(&self, ctx: &RenderContext, element: Wp<PreBlurElement>, damage: &Region) {
        let _ = element;
        let dmg = damage.clone();
        G_RENDERER.pin().pre_blur_for_current_monitor(ctx, &dmg);
    }

    fn draw_rect(&self, ctx: &RenderContext, element: Wp<RectPassElement>, damage: &Region) {
        let el = element.pin();
        let data = el.data.borrow().clone();

        let vkimpl = G_VULKAN.pin();
        if data.color.a == 1.0 || !data.blur {
            vkimpl.render_rect(
                ctx,
                &data.box_,
                &data.color,
                RectRenderData {
                    damage: Some(damage.clone()),
                    round: data.round,
                    rounding_power: data.rounding_power,
                    workspace_presentation: data.workspace_presentation,
                    ..Default::default()
                },
            );
        } else {
            vkimpl.render_rect(
                ctx,
                &data.box_,
                &data.color,
                RectRenderData {
                    round: data.round,
                    rounding_power: data.rounding_power,
                    blur: true,
                    blur_a: data.blur_a,
                    xray: data.xray,
                    blur_pattern_box: data.blur_pattern_box,
                    blur_owner: data.blur_owner,
                    workspace_presentation: data.workspace_presentation,
                    ..Default::default()
                },
            );
        }
    }

    fn draw_shadow(&self, ctx: &RenderContext, element: Wp<ShadowPassElement>, damage: &Region) {
        let _ = damage;
        let el = element.pin();
        let data = &el.data;
        let Some(deco) = data.deco.try_pin() else {
            return;
        };
        let monitor = ctx.data.borrow().monitor.lock();
        deco.render(ctx, monitor, data.a, &data.presentation);
    }

    fn draw_inner_glow(
        &self,
        ctx: &RenderContext,
        element: Wp<InnerGlowPassElement>,
        damage: &Region,
    ) {
        let _ = damage;
        let el = element.pin();
        let data = &el.data;
        let Some(deco) = data.deco.try_pin() else {
            return;
        };
        let monitor = ctx.data.borrow().monitor.lock();
        deco.render(ctx, monitor, data.a, &data.presentation);
    }

    fn draw_tex(&self, ctx: &RenderContext, element: Wp<TexPassElement>, damage: &Region) {
        let el = element.pin();
        let data = el.data.borrow().clone();
        let (tl, br) = {
            let d = ctx.data.borrow();
            (
                d.primary_surface_uv_top_left,
                d.primary_surface_uv_bottom_right,
            )
        };

        G_VULKAN.pin().render_texture(
            ctx,
            data.tex.clone(),
            &data.box_,
            TextureRenderData {
                // blur settings for the blur render data
                blur: data.blur,
                force_blur_blend: data.force_blur_blend,
                blur_a: data.blur_a,
                overall_a: data.overall_a,
                block_blur_optimization: data.block_blur_optimization.unwrap_or(false),
                blurred_bg: data.blurred_bg.clone(),
                blur_alpha_matte: data.blur_alpha_matte.clone(),

                // common settings
                damage: Some(if data.damage.empty() {
                    damage.clone()
                } else {
                    data.damage.clone()
                }),
                surface: data.surface.clone(),
                a: data.a,
                round: data.round,
                rounding_power: data.rounding_power,
                discard_active: data.discard_active,
                allow_custom_uv: data.allow_custom_uv,
                wrap_x: data.wrap_x,
                wrap_y: data.wrap_y,
                cm_back_to_srgb: data.cm_back_to_srgb,
                discard_mode: if data.ignore_alpha.is_some() {
                    DISCARD_ALPHA
                } else {
                    data.discard_mode
                },
                discard_opacity: data.ignore_alpha.unwrap_or(data.discard_opacity),
                clip_region: data.clip_region.clone(),
                current_ls: data.current_ls.clone(),

                primary_surface_uv_top_left: tl,
                primary_surface_uv_bottom_right: br,
                motion_blur: data.motion_blur,
                ..Default::default()
            },
        );
    }

    fn draw_texture_matte(
        &self,
        ctx: &RenderContext,
        element: Wp<TextureMatteElement>,
        damage: &Region,
    ) {
        let _ = damage;
        let el = element.pin();
        let data = &el.data;

        G_VULKAN
            .pin()
            .render_texture_matte(ctx, data.tex.clone(), &data.box_, data.fb.clone());
    }
}
