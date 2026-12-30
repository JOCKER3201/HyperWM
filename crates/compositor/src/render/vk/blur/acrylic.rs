// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// `AcrylicBlurProvider::new` returns the dual Kawase provider with the acrylic material.

use hyperwm_utils::memory::{Object, make_unique};
use hyperwm_utils::upcast;

use crate::helpers::cm::color_management::get_default_image_description;
use crate::helpers::color::ColorRgba;
use crate::render::blur::provider::BlurType;
use crate::render::context::RenderContext;
use crate::render::renderer::G_RENDERER;
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::kawase::{DualKawaseBlurProvider, dual_kawase_damage_radius};
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float, config_int,
};

const MAX_ACRYLIC_REFRACTION: f32 = 48.0;
const MIN_ACRYLIC_BULB: f32 = 4.0;
const MAX_ACRYLIC_BULB: f32 = 256.0;

fn acrylic_sample_radius(refraction: f32) -> f32 {
    let clamped = refraction.clamp(0.0, MAX_ACRYLIC_REFRACTION);
    if clamped > 0.0 {
        (clamped + 1.0).ceil()
    } else {
        0.0
    }
}

pub(crate) fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// The intermediate's luminance range over the range that also holds the work buffer's peak.
pub(crate) fn intermediate_luminance_scale(ctx: &RenderContext) -> f32 {
    let intermediate = get_default_image_description();
    let Some(renderer) = G_RENDERER.try_pin() else {
        return 1.0;
    };
    let workbuffer = renderer.work_buffer_image_description(ctx);
    let Some(workbuffer) = workbuffer.try_pin() else {
        return 1.0;
    };

    let intermediate = intermediate.pin();
    let minimum = intermediate.value().get_tf_min_luminance(-1.0);
    let maximum = intermediate.value().get_tf_max_luminance(-1);
    let range = maximum.max(workbuffer.value().luminances.max as f32) - minimum;
    (maximum - minimum) / range.max(0.001)
}

/// The acrylic blur material.
#[derive(Default)]
pub struct AcrylicBlurMaterial;

impl Object for AcrylicBlurMaterial {}
hyperwm_utils::impl_castable!(AcrylicBlurMaterial: dyn IVkBlurMaterial);

impl IVkBlurMaterial for AcrylicBlurMaterial {
    fn type_(&self) -> BlurType {
        BlurType::Acrylic
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements {
            finish_fragment: FragShader::AcrylicFinish,
            prepared_input: true,
            live_blur: true,
        }
    }

    fn sample_radius(&self) -> f32 {
        let pacrylicrefraction = config_float("decoration:blur:acrylic:refraction");
        acrylic_sample_radius(pacrylicrefraction)
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let FinishParams::Acrylic(p) = &mut shader.params else {
            return;
        };
        p.acrylic_enabled = 0;

        let Some(shape) = context.blur_context.shape else {
            return;
        };

        let extent = shape.box_;
        if extent.w <= 0.0 || extent.h <= 0.0 {
            return;
        }

        let pacrylicrefraction = config_float("decoration:blur:acrylic:refraction");
        let pacrylicbulb = config_float("decoration:blur:acrylic:bulb");
        let pacrylicclarity = config_float("decoration:blur:acrylic:clarity");
        let pacrylicaberration = config_float("decoration:blur:acrylic:aberration");
        let pacrylictint = config_int("decoration:blur:acrylic:tint");

        let tint = ColorRgba::from_hex(pacrylictint as u64);
        let tint_alpha = (tint.a as f32).clamp(0.0, 1.0);
        let tint_depth = -(1.0 - tint_alpha).max(0.0001).ln();
        let luminance_scale = intermediate_luminance_scale(ctx);

        p.acrylic_enabled = 1;
        p.acrylic_extent = [
            extent.x as f32,
            extent.y as f32,
            extent.w as f32,
            extent.h as f32,
        ];
        p.acrylic_radius = shape.radius.max(0.0);
        p.acrylic_rounding_power = shape.rounding_power.max(1.0);
        p.acrylic_refraction = pacrylicrefraction.clamp(0.0, MAX_ACRYLIC_REFRACTION);
        p.acrylic_bulb = pacrylicbulb.clamp(MIN_ACRYLIC_BULB, MAX_ACRYLIC_BULB);
        p.acrylic_clarity = pacrylicclarity.clamp(0.0, 1.0);
        p.acrylic_aberration = pacrylicaberration.clamp(0.0, 0.25);
        p.acrylic_tint = [
            srgb_to_linear(tint.r as f32) * luminance_scale,
            srgb_to_linear(tint.g as f32) * luminance_scale,
            srgb_to_linear(tint.b as f32) * luminance_scale,
            tint_depth,
        ];
        p.acrylic_strength = context.strength.clamp(0.0, 1.0);
        p.acrylic_transfer_function = get_default_image_description()
            .pin()
            .value()
            .transfer_function as i32;
        p.acrylic_luminance_scale = luminance_scale;
    }
}

/// The acrylic blur provider.
pub struct AcrylicBlurProvider;

impl AcrylicBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(upcast!(
            make_unique(AcrylicBlurMaterial),
            dyn IVkBlurMaterial
        ))
    }
}

pub fn acrylic_damage_radius(size: i64, passes: i64, refraction: f32) -> f32 {
    dual_kawase_damage_radius(size, passes) + acrylic_sample_radius(refraction)
}
