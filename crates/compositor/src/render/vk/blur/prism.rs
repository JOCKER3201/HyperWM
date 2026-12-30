// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// `new` returns the glass material and the dual Kawase provider that the prism blur configures.

use hyperwm_utils::memory::make_unique;
use hyperwm_utils::upcast;

use crate::render::blur::provider::BlurType;
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::glass::{GlassBlurMaterial, GlassBlurProvider};
use crate::render::vk::blur::kawase::DualKawaseBlurProvider;
use crate::render::vk::blur::material::IVkBlurMaterial;

/// The prism blur material.
pub struct PrismBlurMaterial;

impl PrismBlurMaterial {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> GlassBlurMaterial {
        GlassBlurMaterial::new(BlurType::Prism, FragShader::PrismFinish, true)
    }
}

/// The prism blur provider.
pub struct PrismBlurProvider;

impl PrismBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        GlassBlurProvider::with_material(upcast!(
            make_unique(PrismBlurMaterial::new()),
            dyn IVkBlurMaterial
        ))
    }
}
