// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// Every pass (prepare, the blur1 and blur2 passes, the finish) is one `VulkanImpl::draw_effect` over the monitor box, once per damage rectangle; the damage stays untransformed by drawing with the context's `transform_damage` off.
// The stencil test is disabled by clearing the enabled bit of the backend's stencil state; the draw's linear sampler gives the linear filter.
// The colour-management uniforms are the draw's `CmDraw` with the settings (the SDR saturation and brightness overridden); no ICC LUT, because the blur's CM variants are SH_FEAT_CM only.
// The finish's `effectSourceTF`/`effectTargetTF` (docs/PICTURE.md section 9) are the finish pass's transfer functions in the CM variants.

use hyperwm_utils::math::{CBox, Region};
use hyperwm_utils::memory::{Object, Sp, Up, dynamic_pointer_cast, make_unique};
use hyperwm_utils::upcast;

use crate::helpers::cm::color_management::{TransferFunction, get_default_image_description};
use crate::rassert;
use crate::render::blur::provider::{BlurContext, BlurType, IBlurProvider};
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderer::G_RENDERER;
use crate::render::shader_loader::{FragShader, SH_FEAT_CM, ShaderVariant};
use crate::render::types::CmSettings;
use crate::render::vk::blur::material::{
    BlurMaterialContext, DefaultBlurMaterial, FinishUniforms, IVkBlurMaterial, config_float,
    config_int,
};
use crate::render::vk::blur::provider::{IVkBlurProvider, vk_blur_provider_blur};
use crate::render::vk::shader_layouts::{Blur1Params, Blur2Params, BlurPrepareParams, Std140Block};
use crate::render::vk::vk_framebuffer::VkFramebuffer;
use crate::render::vulkan::{BlendMode, CmDraw, EffectDraw, G_VULKAN, SamplerState, VulkanImpl};

/// The settings between the work buffer and the blur's intermediate (the default image
/// description), whose range keeps the work buffer's peak.
fn blur_intermediate_cm_settings(ctx: &RenderContext, to_intermediate: bool) -> CmSettings {
    let renderer = G_RENDERER.pin();
    let workbuffer = renderer.work_buffer_image_description(ctx);
    let intermediate = get_default_image_description();

    let mut settings = if to_intermediate {
        renderer.get_cm_settings(
            ctx,
            workbuffer.clone(),
            intermediate,
            Sp::null(),
            false,
            -1.0,
            -1,
            false,
        )
    } else {
        renderer.get_cm_settings(
            ctx,
            intermediate,
            workbuffer.clone(),
            Sp::null(),
            false,
            -1.0,
            -1,
            false,
        )
    };
    let range = if to_intermediate {
        &mut settings.dst_tf_range
    } else {
        &mut settings.src_tf_range
    };
    range.max = range
        .max
        .max(workbuffer.pin().value().luminances.max as f32);
    settings
}

/// Draws `draw` once per rectangle of `damage` with that rectangle as an
/// untransformed scissor (`scissor(ctx, &RECT, false)` + `glDrawArrays`).
pub(crate) fn draw_untransformed(
    vkimpl: &VulkanImpl,
    ctx: &RenderContext,
    draw: &EffectDraw<'_>,
    damage: &Region,
) {
    let saved = std::mem::replace(&mut ctx.data.borrow_mut().transform_damage, false);
    vkimpl.draw_effect(ctx, draw, damage);
    ctx.data.borrow_mut().transform_damage = saved;
}

/// The projection's whole target as damage, for a draw with the scissor
/// disabled into a target of `w` x `h` pixels.
pub(crate) fn whole_target(w: f64, h: f64) -> Region {
    Region::from_rect(0.0, 0.0, w, h)
}

/// The colour-managed variant of `frag` with `settings`, and its CM draw;
/// with the SDR saturation and brightness of the monitor when the work
/// buffer is PQ (`SHADER_SDR_SATURATION`, `SHADER_SDR_BRIGHTNESS`).
fn cm_variant(ctx: &RenderContext, frag_settings: CmSettings) -> (ShaderVariant, CmDraw) {
    let renderer = G_RENDERER.pin();
    let monitor = ctx.data.borrow().monitor.pin();
    let pq = renderer
        .work_buffer_image_description(ctx)
        .pin()
        .value()
        .transfer_function
        == TransferFunction::St2084Pq;
    let mut settings = frag_settings;
    settings.sdr_saturation = if monitor.sdr_saturation.get() > 0.0 && pq {
        monitor.sdr_saturation.get()
    } else {
        1.0
    };
    settings.sdr_brightness_multiplier = if monitor.sdr_brightness.get() > 0.0 && pq {
        monitor.sdr_brightness.get()
    } else {
        1.0
    };
    (
        ShaderVariant {
            features: SH_FEAT_CM,
            source_tf: settings.source_tf,
            target_tf: settings.target_tf,
        },
        CmDraw {
            settings,
            icc_lut: Sp::null(),
        },
    )
}

/// Restores the blend state on drop.
struct RestoreBlend<'a> {
    vkimpl: &'a VulkanImpl,
    before: bool,
}

impl Drop for RestoreBlend<'_> {
    fn drop(&mut self) {
        self.vkimpl.blend(self.before);
    }
}

/// A work buffer as the Vulkan framebuffer it is
/// (the renderer's work buffer).
fn work_buffer(ctx: &RenderContext) -> Sp<VkFramebuffer> {
    let fb = G_RENDERER.pin().get_work_buffer(ctx, None);
    dynamic_pointer_cast::<VkFramebuffer, _>(&fb)
}

/// The dual kawase blur provider.
pub struct DualKawaseBlurProvider {
    material: Up<dyn IVkBlurMaterial>,
}

impl Object for DualKawaseBlurProvider {}
hyperwm_utils::impl_castable!(DualKawaseBlurProvider: dyn IBlurProvider, dyn IVkBlurProvider);

impl Default for DualKawaseBlurProvider {
    fn default() -> Self {
        DualKawaseBlurProvider::new()
    }
}

impl DualKawaseBlurProvider {
    /// Creates a new instance.
    pub fn new() -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(upcast!(
            make_unique(DefaultBlurMaterial),
            dyn IVkBlurMaterial
        ))
    }

    pub fn with_material(material: Up<dyn IVkBlurMaterial>) -> DualKawaseBlurProvider {
        rassert!(
            material.valid(),
            "Cannot create a dual Kawase blur provider without a material"
        );
        DualKawaseBlurProvider { material }
    }

    /// The material.
    pub fn material(&self) -> &dyn IVkBlurMaterial {
        &*self.material
    }

    fn damage_radius(&self) -> f32 {
        let pblursize = config_int("decoration:blur:size");
        let pblurpasses = config_int("decoration:blur:passes");

        dual_kawase_damage_radius(self.material.blur_size_for_damage(pblursize), pblurpasses)
            + self.material.sample_radius()
    }
}

pub fn dual_kawase_damage_radius(size: i64, passes: i64) -> f32 {
    let blur_passes = passes.clamp(1, 8);
    let accumulated_scale = (1i64 << blur_passes) - 1;
    2.0 * size.max(1) as f32 * accumulated_scale as f32
}

impl IBlurProvider for DualKawaseBlurProvider {
    fn type_(&self) -> BlurType {
        self.material.type_()
    }

    fn is_animated(&self, ctx: &RenderContext) -> bool {
        self.material.is_animated(ctx)
    }

    fn requires_live_blur(&self) -> bool {
        self.material.requirements().live_blur
    }

    fn expand_damage(&self, damage: &mut Region, multiplier: f32) {
        damage.expand((self.damage_radius() * multiplier) as f64);
    }

    fn blur(
        &self,
        ctx: &RenderContext,
        source: Sp<dyn IFramebuffer>,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<dyn IFramebuffer> {
        vk_blur_provider_blur(self, ctx, source, strength, original_damage, context)
    }
}

impl IVkBlurProvider for DualKawaseBlurProvider {
    fn blur_vk(
        &self,
        ctx: &RenderContext,
        source: Sp<VkFramebuffer>,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<VkFramebuffer> {
        let vkimpl = G_VULKAN.pin();
        let renderer = G_RENDERER.pin();

        let _restore_blend = RestoreBlend {
            vkimpl: &vkimpl,
            before: vkimpl.blend_enabled(),
        };
        vkimpl.blend(false);
        let mut stencil = vkimpl.stencil_state();
        stencil.enabled = false;
        vkimpl.set_stencil_state(stencil);

        let ts = ctx.data.borrow().monitor.pin().transformed_size.get();
        let monitorbox = CBox::new(0.0, 0.0, ts.x, ts.y);

        let pblursize = config_int("decoration:blur:size");
        let pblurpasses = config_int("decoration:blur:passes");
        let pblurvibrancy = config_float("decoration:blur:vibrancy");
        let pblurvibrancydarkness = config_float("decoration:blur:vibrancy_darkness");

        let blur_passes = pblurpasses.clamp(1, 8);

        let output_damage = original_damage.copy();

        let material_context = BlurMaterialContext {
            blur_context: context,
            output_damage: &output_damage,
            strength,
        };
        self.material.prepare_for_frame(ctx, &material_context);

        let mut working_damage = output_damage.copy();
        self.expand_damage(&mut working_damage, 1.0);

        let material_requirements = self.material.requirements();
        let requires_prepared_input = material_requirements.prepared_input;

        let pmirrorfb = work_buffer(ctx);
        let pmirrorswapfb = work_buffer(ctx);
        if !pmirrorfb.valid() || !pmirrorswapfb.valid() {
            return Sp::null();
        }

        let ppreparedfb = if requires_prepared_input {
            work_buffer(ctx)
        } else {
            pmirrorswapfb.clone()
        };
        if !ppreparedfb.valid() {
            return Sp::null();
        }

        let skip_cm = || {
            !vkimpl.cm_supported()
                || !renderer
                    .work_buffer_image_description(ctx)
                    .pin()
                    .needs_cm(&get_default_image_description())
        };

        let linear = SamplerState::default();

        // Begin with base color adjustments - global brightness and contrast
        // TODO: make this a part of the first pass maybe to save on a drawcall?
        {
            let pblurcontrast = config_float("decoration:blur:contrast");
            let pblurbrightness = config_float("decoration:blur:brightness");

            ppreparedfb.bind();
            ppreparedfb.clear_after_invalidation();

            let current_tex = source.get_texture();

            let (variant, cm) = if !skip_cm() {
                let (variant, cm) = cm_variant(
                    ctx,
                    blur_intermediate_cm_settings(ctx, /* toIntermediate */ true),
                );
                (variant, Some(cm))
            } else {
                (ShaderVariant::default(), None)
            };

            let params = BlurPrepareParams {
                contrast: pblurcontrast,
                brightness: pblurbrightness,
                ..Default::default()
            };

            if !working_damage.empty() {
                draw_untransformed(
                    &vkimpl,
                    ctx,
                    &EffectDraw {
                        shader: FragShader::BlurPrepare,
                        variant,
                        params: params.as_bytes(),
                        textures: [current_tex, Sp::null(), Sp::null(), Sp::null()],
                        sampler: linear,
                        cm,
                        box_: monitorbox,
                        uv_rect: None,
                        color: [1.0; 4],
                        blend: BlendMode::None,
                    },
                    &working_damage,
                );
            }
        }
        let mut current_render_to_fb = ppreparedfb.clone();

        let draw_pass =
            |frag: FragShader, pass_damage: &Region, current: &mut Sp<VkFramebuffer>| {
                if *current == pmirrorfb {
                    pmirrorswapfb.bind();
                } else {
                    pmirrorfb.bind();
                }

                let current_tex = current.get_texture();

                let radius = pblursize as f32 * strength;
                let blur1;
                let blur2;
                let params: &[u8] = if frag == FragShader::Blur1 {
                    blur1 = Blur1Params {
                        halfpixel: [0.5 / (ts.x as f32 / 2.0), 0.5 / (ts.y as f32 / 2.0)],
                        radius,
                        passes: blur_passes as i32,
                        vibrancy: pblurvibrancy,
                        vibrancy_darkness: pblurvibrancydarkness,
                        ..Default::default()
                    };
                    blur1.as_bytes()
                } else {
                    blur2 = Blur2Params {
                        halfpixel: [0.5 / (ts.x as f32 * 2.0), 0.5 / (ts.y as f32 * 2.0)],
                        radius,
                        ..Default::default()
                    };
                    blur2.as_bytes()
                };

                if !pass_damage.empty() {
                    draw_untransformed(
                        &vkimpl,
                        ctx,
                        &EffectDraw {
                            shader: frag,
                            variant: ShaderVariant::default(),
                            params,
                            textures: [current_tex, Sp::null(), Sp::null(), Sp::null()],
                            sampler: linear,
                            cm: None,
                            box_: monitorbox,
                            uv_rect: None,
                            color: [1.0; 4],
                            blend: BlendMode::None,
                        },
                        pass_damage,
                    );
                }

                if *current != pmirrorfb {
                    *current = pmirrorfb.clone();
                } else {
                    *current = pmirrorswapfb.clone();
                }
            };

        pmirrorfb.bind();
        pmirrorfb.clear_after_invalidation();

        for i in 1..=blur_passes {
            let mut temp_damage = working_damage.copy();
            temp_damage.scale(1.0 / (1i64 << i) as f32);
            draw_pass(FragShader::Blur1, &temp_damage, &mut current_render_to_fb);
        }

        for i in (0..blur_passes).rev() {
            let mut temp_damage = working_damage.copy();
            temp_damage.scale(1.0 / (1i64 << i) as f32);
            draw_pass(FragShader::Blur2, &temp_damage, &mut current_render_to_fb);
        }

        {
            let pblurnoise = config_float("decoration:blur:noise");
            let pblurbrightness = config_float("decoration:blur:brightness");

            if current_render_to_fb == pmirrorfb {
                pmirrorswapfb.bind();
            } else {
                pmirrorfb.bind();
            }

            let current_tex = current_render_to_fb.get_texture();

            let mut shader = FinishUniforms::new(material_requirements.finish_fragment);
            shader.textures[0] = current_tex;
            if requires_prepared_input {
                shader.textures[1] = ppreparedfb.get_texture();
            }

            let (variant, cm) = if !skip_cm() {
                let (variant, cm) = cm_variant(
                    ctx,
                    blur_intermediate_cm_settings(ctx, /* toIntermediate */ false),
                );
                shader.params.set_effect_transfer_functions(
                    cm.settings.source_tf as i32,
                    cm.settings.target_tf as i32,
                );
                (variant, Some(cm))
            } else {
                (ShaderVariant::default(), None)
            };

            shader
                .params
                .set_noise_brightness(pblurnoise, pblurbrightness);
            self.material
                .bind_finish(ctx, &mut shader, &material_context);

            if !output_damage.empty() {
                draw_untransformed(
                    &vkimpl,
                    ctx,
                    &EffectDraw {
                        shader: material_requirements.finish_fragment,
                        variant,
                        params: shader.params.as_bytes(),
                        textures: shader.textures.clone(),
                        sampler: linear,
                        cm,
                        box_: monitorbox,
                        uv_rect: None,
                        color: [1.0; 4],
                        blend: BlendMode::None,
                    },
                    &output_damage, /* this region is already transformed */
                );
            }

            if current_render_to_fb != pmirrorfb {
                current_render_to_fb = pmirrorfb.clone();
            } else {
                current_render_to_fb = pmirrorswapfb.clone();
            }
        }

        current_render_to_fb
    }
}
