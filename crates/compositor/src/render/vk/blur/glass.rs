// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// The materials built on the glass material (prism, drops, heat shimmer, aurora) hold a `GlassBlurMaterial` and call its methods; the glass blur provider (a dual Kawase provider with a glass material) is `GlassBlurProvider::new`, which returns that provider.

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Object, Up, make_unique};
use hyperwm_utils::upcast;

use crate::render::blur::provider::BlurType;
use crate::render::context::RenderContext;
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::kawase::{DualKawaseBlurProvider, dual_kawase_damage_radius};
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float,
};

/// `MAX_GLASS_REFRACTION`.
const MAX_GLASS_REFRACTION: f32 = 20.0;

/// The glass blur material.
pub struct GlassBlurMaterial {
    type_: BlurType,
    finish_fragment: FragShader,
    prepared_input: bool,
}

impl Object for GlassBlurMaterial {}
hyperwm_utils::impl_castable!(GlassBlurMaterial: dyn IVkBlurMaterial);

impl GlassBlurMaterial {
    /// Creates a new instance.
    pub fn new(
        type_: BlurType,
        finish_fragment: FragShader,
        prepared_input: bool,
    ) -> GlassBlurMaterial {
        GlassBlurMaterial {
            type_,
            finish_fragment,
            prepared_input,
        }
    }
}

impl IVkBlurMaterial for GlassBlurMaterial {
    fn type_(&self) -> BlurType {
        self.type_
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements {
            finish_fragment: self.finish_fragment,
            prepared_input: self.prepared_input,
            ..Default::default()
        }
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let _ = ctx;
        let pglassrefraction = config_float("decoration:blur:glass:refraction");
        let pglasssize = config_float("decoration:blur:glass:size");
        let pglassroughness = config_float("decoration:blur:glass:roughness");

        let clamped_strength = context.strength.clamp(0.0, 1.0);

        let pattern_box = context.blur_context.pattern_box.unwrap_or_default();

        if let FinishParams::Glass(p) = &mut shader.params {
            p.glass_refraction =
                pglassrefraction.clamp(0.0, MAX_GLASS_REFRACTION) * clamped_strength;
            p.glass_size = pglasssize.clamp(4.0, 512.0);
            p.glass_roughness = pglassroughness.clamp(0.0, 1.0) * clamped_strength;
            p.glass_position = [pattern_box.x as f32, pattern_box.y as f32];
        }
    }

    fn sample_radius(&self) -> f32 {
        let pglassrefraction = config_float("decoration:blur:glass:refraction");

        pglassrefraction.clamp(0.0, MAX_GLASS_REFRACTION).ceil()
    }
}

/// The glass blur provider.
pub struct GlassBlurProvider;

impl GlassBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new(type_: BlurType, finish_fragment: FragShader) -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(upcast!(
            make_unique(GlassBlurMaterial::new(type_, finish_fragment, false)),
            dyn IVkBlurMaterial
        ))
    }

    /// Builds the dual Kawase provider that uses the given glass material.
    pub fn with_material(material: Up<dyn IVkBlurMaterial>) -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(material)
    }
}

pub fn glass_damage_radius(size: i64, passes: i64, refraction: f32) -> f32 {
    dual_kawase_damage_radius(size, passes) + refraction.clamp(0.0, MAX_GLASS_REFRACTION).ceil()
}

/// The pattern box's origin (a missing box counts as the default `CBox`).
pub(crate) fn pattern_origin(pattern_box: Option<CBox>) -> [f32; 2] {
    let b = pattern_box.unwrap_or_default();
    [b.x as f32, b.y as f32]
}
