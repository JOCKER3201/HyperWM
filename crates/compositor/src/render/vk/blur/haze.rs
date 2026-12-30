// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// `HazeBlurProvider::new` returns the dual Kawase provider with the haze material.

use hyperwm_utils::memory::{Object, make_unique};
use hyperwm_utils::upcast;

use crate::helpers::cm::color_management::get_default_image_description;
use crate::render::blur::provider::BlurType;
use crate::render::context::RenderContext;
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::kawase::DualKawaseBlurProvider;
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float,
};

/// The haze blur material.
#[derive(Default)]
pub struct HazeBlurMaterial;

impl Object for HazeBlurMaterial {}
hyperwm_utils::impl_castable!(HazeBlurMaterial: dyn IVkBlurMaterial);

impl IVkBlurMaterial for HazeBlurMaterial {
    fn type_(&self) -> BlurType {
        BlurType::Haze
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements {
            finish_fragment: FragShader::HazeFinish,
            ..Default::default()
        }
    }

    fn blur_size_for_damage(&self, size: i64) -> i64 {
        size.clamp(1, 40)
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let _ = ctx;
        let phazeintensity = config_float("decoration:blur:haze:intensity");
        let phazeiridescence = config_float("decoration:blur:haze:iridescence");

        if let FinishParams::Haze(p) = &mut shader.params {
            p.haze_intensity = phazeintensity.clamp(0.0, 1.0) * context.strength.clamp(0.0, 1.0);
            p.haze_iridescence = phazeiridescence.clamp(0.0, 1.0);
            p.haze_transfer_function = get_default_image_description()
                .pin()
                .value()
                .transfer_function as i32;
        }
    }
}

/// The haze blur provider.
pub struct HazeBlurProvider;

impl HazeBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(upcast!(
            make_unique(HazeBlurMaterial),
            dyn IVkBlurMaterial
        ))
    }
}
