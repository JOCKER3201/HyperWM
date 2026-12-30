// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// `IVkBlurMaterial` keeps its state interior (`Mut`/`RefCell`), so every method takes `&self` (`prepare` is the only one that needs mutation).
// The finish program's uniforms are its std140 block (render::vk::shader_layouts) and its textures, `FinishUniforms`, which the material fills and the dual Kawase provider draws with through `VulkanImpl::draw_effect`. A uniform no material sets stays zero.
// `prepare_for_frame` is a provided trait method that implementations do not override.

use std::cell::RefCell;
use std::collections::HashMap;

use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Castable, Object, Sp};

use crate::config::config_value::ConfigValue;
use crate::render::blur::provider::{BlurContext, BlurType};
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::shader_loader::FragShader;
use crate::render::texture::ITexture;
use crate::render::vk::shader_layouts::{
    AcrylicParams, BlurFinishParams, FluidFinishParams, GlassParams, HazeParams, RippleParams,
    Std140Block, WaterFinishParams,
};

thread_local! {
    static INTEGER_VALUES: RefCell<HashMap<&'static str, ConfigValue<Integer>>> = RefCell::new(HashMap::new());
    static FLOAT_VALUES: RefCell<HashMap<&'static str, ConfigValue<Float>>> = RefCell::new(HashMap::new());
}

/// An integer (or colour, or boolean) option, bound once per thread.
pub(crate) fn config_int(name: &'static str) -> Integer {
    INTEGER_VALUES.with(|values| {
        values
            .borrow_mut()
            .entry(name)
            .or_insert_with(|| ConfigValue::new(name))
            .get()
    })
}

/// A float option, bound once per thread.
pub(crate) fn config_float(name: &'static str) -> Float {
    FLOAT_VALUES.with(|values| {
        values
            .borrow_mut()
            .entry(name)
            .or_insert_with(|| ConfigValue::new(name))
            .get()
    })
}

/// The blur material requirements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlurMaterialRequirements {
    pub finish_fragment: FragShader,
    pub prepared_input: bool,
    pub live_blur: bool,
}

impl Default for BlurMaterialRequirements {
    fn default() -> Self {
        BlurMaterialRequirements {
            finish_fragment: FragShader::BlurFinish,
            prepared_input: false,
            live_blur: false,
        }
    }
}

/// The blur material context.
#[derive(Clone, Copy)]
pub struct BlurMaterialContext<'a> {
    pub blur_context: &'a BlurContext,
    pub output_damage: &'a Region,
    pub strength: f32,
}

/// The std140 block of a finish program (the uniforms its GL program held).
#[derive(Clone, Debug, PartialEq)]
pub enum FinishParams {
    /// blurfinish.
    Blur(BlurFinishParams),
    /// frostfinish, heatshimmerfinish, prismfinish, dropsfinish, aurorafinish.
    Glass(GlassParams),
    /// hazefinish.
    Haze(HazeParams),
    /// acrylicfinish.
    Acrylic(AcrylicParams),
    /// ripplefinish (4 KiB of impulses, so boxed).
    Ripple(Box<RippleParams>),
    /// waterfinish.
    Water(WaterFinishParams),
    /// fluidjarfinish.
    Fluid(FluidFinishParams),
}

impl FinishParams {
    /// The zeroed block of `frag`'s program (`None` for a program that is no
    /// finish).
    pub fn for_shader(frag: FragShader) -> Option<FinishParams> {
        Some(match frag {
            FragShader::BlurFinish => FinishParams::Blur(BlurFinishParams::default()),
            FragShader::FrostFinish
            | FragShader::HeatShimmerFinish
            | FragShader::PrismFinish
            | FragShader::DropsFinish
            | FragShader::AuroraFinish => FinishParams::Glass(GlassParams::default()),
            FragShader::HazeFinish => FinishParams::Haze(HazeParams::default()),
            FragShader::AcrylicFinish => FinishParams::Acrylic(AcrylicParams::default()),
            FragShader::RippleFinish => FinishParams::Ripple(Box::default()),
            FragShader::WaterFinish => FinishParams::Water(WaterFinishParams::default()),
            FragShader::FluidJarFinish => FinishParams::Fluid(FluidFinishParams::default()),
            _ => return None,
        })
    }

    /// `SHADER_NOISE` and `SHADER_BRIGHTNESS`, which every finish reads.
    pub fn set_noise_brightness(&mut self, noise: f32, brightness: f32) {
        match self {
            FinishParams::Blur(p) => (p.noise, p.brightness) = (noise, brightness),
            FinishParams::Glass(p) => (p.noise, p.brightness) = (noise, brightness),
            FinishParams::Haze(p) => (p.noise, p.brightness) = (noise, brightness),
            FinishParams::Acrylic(p) => (p.noise, p.brightness) = (noise, brightness),
            FinishParams::Ripple(p) => (p.noise, p.brightness) = (noise, brightness),
            FinishParams::Water(p) => (p.noise, p.brightness) = (noise, brightness),
            FinishParams::Fluid(p) => (p.noise, p.brightness) = (noise, brightness),
        }
    }

    /// And `effectTargetTF` of the effect finishes (the plain finish reads `CmUniforms`' pair;
    /// docs/PICTURE.md section 9).
    pub fn set_effect_transfer_functions(&mut self, source: i32, target: i32) {
        match self {
            FinishParams::Blur(_) => {}
            FinishParams::Glass(p) => (p.effect_source_tf, p.effect_target_tf) = (source, target),
            FinishParams::Haze(p) => (p.effect_source_tf, p.effect_target_tf) = (source, target),
            FinishParams::Acrylic(p) => (p.effect_source_tf, p.effect_target_tf) = (source, target),
            FinishParams::Ripple(p) => (p.effect_source_tf, p.effect_target_tf) = (source, target),
            FinishParams::Water(p) => (p.effect_source_tf, p.effect_target_tf) = (source, target),
            FinishParams::Fluid(p) => (p.effect_source_tf, p.effect_target_tf) = (source, target),
        }
    }

    /// The block's bytes.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            FinishParams::Blur(p) => p.as_bytes(),
            FinishParams::Glass(p) => p.as_bytes(),
            FinishParams::Haze(p) => p.as_bytes(),
            FinishParams::Acrylic(p) => p.as_bytes(),
            FinishParams::Ripple(p) => p.as_bytes(),
            FinishParams::Water(p) => p.as_bytes(),
            FinishParams::Fluid(p) => p.as_bytes(),
        }
    }
}

/// The finish program's uniforms: its block and its textures
/// (`DRAW_TEX0_BINDING` to `DRAW_TEX3_BINDING`).
pub struct FinishUniforms {
    pub params: FinishParams,
    pub textures: [Sp<dyn ITexture>; 4],
}

impl FinishUniforms {
    /// The zeroed uniforms of `frag`'s program; a program that is no finish
    /// gets the plain finish's block.
    pub fn new(frag: FragShader) -> FinishUniforms {
        FinishUniforms {
            params: FinishParams::for_shader(frag)
                .unwrap_or(FinishParams::Blur(BlurFinishParams::default())),
            textures: [Sp::null(), Sp::null(), Sp::null(), Sp::null()],
        }
    }
}

/// The framebuffer's texture when it is allocated and usable, null otherwise. Never binds,
/// allocates or reads.
pub fn material_texture(framebuffer: &Sp<dyn IFramebuffer>) -> Sp<dyn ITexture> {
    if !framebuffer.valid() || !framebuffer.is_allocated() {
        return Sp::null();
    }

    let texture = framebuffer.get_texture();
    if texture.valid() && texture.ok() {
        texture
    } else {
        Sp::null()
    }
}

/// The ivk blur material.
pub trait IVkBlurMaterial: Castable {
    fn type_(&self) -> BlurType;
    fn requirements(&self) -> BlurMaterialRequirements;

    /// Whether this is animated.
    fn is_animated(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    fn blur_size_for_damage(&self, size: i64) -> i64 {
        size
    }

    fn sample_radius(&self) -> f32 {
        0.0
    }

    /// Prepares the material for a frame (not overridden).
    fn prepare_for_frame(&self, ctx: &RenderContext, context: &BlurMaterialContext<'_>) {
        // Isolated renders may sample live effects, but must not advance or maintain them.
        if ctx.read_only_effects() {
            return;
        }

        self.prepare(ctx, context);
    }

    fn prepare(&self, ctx: &RenderContext, context: &BlurMaterialContext<'_>) {
        let _ = (ctx, context);
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let _ = (ctx, shader, context);
    }
}

/// The default blur material.
#[derive(Default)]
pub struct DefaultBlurMaterial;

impl Object for DefaultBlurMaterial {}
hyperwm_utils::impl_castable!(DefaultBlurMaterial: dyn IVkBlurMaterial);

impl IVkBlurMaterial for DefaultBlurMaterial {
    fn type_(&self) -> BlurType {
        BlurType::DualKawase
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements {
            finish_fragment: FragShader::BlurFinish,
            ..Default::default()
        }
    }

    fn blur_size_for_damage(&self, size: i64) -> i64 {
        size.clamp(1, 40)
    }
}
