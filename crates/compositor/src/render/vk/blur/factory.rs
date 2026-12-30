// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// `create_blur_provider` returns the provider as the `Up<dyn IBlurProvider>` that `VkRenderer` holds (every provider is a `DualKawaseBlurProvider`, which also implements `IVkBlurProvider`), and the backend is the global `G_VULKAN` instead of a parameter.
// The blur type is a closed Rust enum, so the fallback for an unknown value lives where the option's integer becomes the enum (`VkRenderer`'s `blur_type_from`, which maps unknown values to dual Kawase).

use hyperwm_utils::memory::{Up, make_unique};
use hyperwm_utils::upcast;

use crate::render::blur::provider::{BlurType, IBlurProvider};
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::acrylic::AcrylicBlurProvider;
use crate::render::vk::blur::aurora::AuroraBlurProvider;
use crate::render::vk::blur::drops::DropsBlurProvider;
use crate::render::vk::blur::fluid_jar::FluidJarBlurProvider;
use crate::render::vk::blur::glass::GlassBlurProvider;
use crate::render::vk::blur::haze::HazeBlurProvider;
use crate::render::vk::blur::heat_shimmer::HeatShimmerBlurProvider;
use crate::render::vk::blur::kawase::DualKawaseBlurProvider;
use crate::render::vk::blur::prism::PrismBlurProvider;
use crate::render::vk::blur::ripple::RippleBlurProvider;
use crate::render::vk::blur::water::WaterBlurProvider;

pub fn create_blur_provider(type_: BlurType) -> Up<dyn IBlurProvider> {
    let provider = match type_ {
        BlurType::DualKawase => DualKawaseBlurProvider::new(),
        BlurType::Frost => GlassBlurProvider::new(type_, FragShader::FrostFinish),
        BlurType::Ripple => RippleBlurProvider::new(),
        BlurType::Drops => DropsBlurProvider::new(),
        BlurType::Water => WaterBlurProvider::new(),
        BlurType::FluidJar => FluidJarBlurProvider::new(),
        BlurType::Prism => PrismBlurProvider::new(),
        BlurType::HeatShimmer => HeatShimmerBlurProvider::new(),
        BlurType::Acrylic => AcrylicBlurProvider::new(),
        BlurType::Aurora => AuroraBlurProvider::new(),
        BlurType::Haze => HazeBlurProvider::new(),
    };
    upcast!(make_unique(provider), dyn IBlurProvider)
}
