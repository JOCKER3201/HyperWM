// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md. The
// feature bits, the variant key and the variant-to-module map are the
// architect's contract with the unit shaders (complete; docs/PICTURE.md
// section "Shaders and their variants").
//
// There is no run-time preprocessing or compilation of the built-in shaders: every variant is a SPIR-V module that `cargo xtask shaders` builds from crates/compositor/shaders/glsl and the build script embeds (`spirv`).
// The compile-time switches are the structural ones (the colour-management level: CM, TONEMAP, ALT_TONEMAP, SDR_MOD, ICC; and MIRROR, a second colour attachment); the others (RGBA, DISCARD, TINT, ROUNDING, BLUR, BLUR_MATTE, BLUR_ALPHA_MASK, BLUR_PROPORTIONAL, MOTION_BLUR) are run-time flags in the draw's parameter block, and the transfer functions are run-time values of `CmUniforms` (`sourceTF`, `targetTF`).
// The external-texture fragment shader has no module: no texture is ever of the external kind.

use crate::helpers::cm::color_management::TransferFunction;

/// The feature bits of a variant.
pub type ShaderFeatureFlags = u16;

/// `SH_FEAT_UNKNOWN`.
pub const SH_FEAT_UNKNOWN: ShaderFeatureFlags = 0;
/// RGBA/RGBX texture sampling.
pub const SH_FEAT_RGBA: ShaderFeatureFlags = 1 << 0;
/// Discarding opaque or transparent pixels.
pub const SH_FEAT_DISCARD: ShaderFeatureFlags = 1 << 1;
/// uniforms: tint; condition: applyTint.
pub const SH_FEAT_TINT: ShaderFeatureFlags = 1 << 2;
/// uniforms: radius, roundingPower, topLeft, fullSize; condition: radius > 0.
pub const SH_FEAT_ROUNDING: ShaderFeatureFlags = 1 << 3;
/// uniforms: srcTFRange, dstTFRange, srcRefLuminance, convertMatrix;
/// condition: !skipCM.
pub const SH_FEAT_CM: ShaderFeatureFlags = 1 << 4;
/// uniforms: maxLuminance, dstMaxLuminance, dstRefLuminance; condition:
/// maxLuminance < dstMaxLuminance * 1.01.
pub const SH_FEAT_TONEMAP: ShaderFeatureFlags = 1 << 5;
/// uniforms: sdrSaturation, sdrBrightnessMultiplier; condition: SDR <-> HDR.
pub const SH_FEAT_SDR_MOD: ShaderFeatureFlags = 1 << 6;
/// condition: render:use_shader_blur_blend.
pub const SH_FEAT_BLUR: ShaderFeatureFlags = 1 << 7;
/// An ICC profile's 3D LUT.
pub const SH_FEAT_ICC: ShaderFeatureFlags = 1 << 8;
/// condition: mirror or screenshare (a second colour attachment).
pub const SH_FEAT_MIRROR: ShaderFeatureFlags = 1 << 9;
/// condition: decoration:motion_blur:enabled.
pub const SH_FEAT_MOTION_BLUR: ShaderFeatureFlags = 1 << 10;
/// condition: transformed-window shader blur blend.
pub const SH_FEAT_BLUR_ALPHA_MASK: ShaderFeatureFlags = 1 << 11;
/// condition: transformed-window blur matte.
pub const SH_FEAT_BLUR_MATTE: ShaderFeatureFlags = 1 << 12;
/// condition: tonemapMode == 3.
pub const SH_FEAT_ALT_TONEMAP: ShaderFeatureFlags = 1 << 13;
/// condition: decoration:blur:proportional.
pub const SH_FEAT_BLUR_PROPORTIONAL: ShaderFeatureFlags = 1 << 14;

/// The features that select a SPIR-V module; the rest are run-time flags
/// (see the notes at the top of the file).
pub const COMPILE_TIME_FEATURES: ShaderFeatureFlags = SH_FEAT_CM
    | SH_FEAT_TONEMAP
    | SH_FEAT_SDR_MOD
    | SH_FEAT_ICC
    | SH_FEAT_MIRROR
    | SH_FEAT_ALT_TONEMAP;

/// The colour-management features (cleared when `render:cm_enabled` is
/// off, as `ShaderVariant::normalized` does).
pub const CM_FEATURES: ShaderFeatureFlags =
    SH_FEAT_CM | SH_FEAT_TONEMAP | SH_FEAT_SDR_MOD | SH_FEAT_ALT_TONEMAP;

/// `SHADER_DEFAULT_TF`.
pub const SHADER_DEFAULT_TF: TransferFunction = TransferFunction::Srgb;

/// One shader variant (keyed in a `HashMap` through `Hash`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShaderVariant {
    pub features: ShaderFeatureFlags,
    pub source_tf: TransferFunction,
    pub target_tf: TransferFunction,
}

impl Default for ShaderVariant {
    fn default() -> Self {
        ShaderVariant {
            features: 0,
            source_tf: SHADER_DEFAULT_TF,
            target_tf: SHADER_DEFAULT_TF,
        }
    }
}

impl ShaderVariant {
    /// The normalisation: without `render:cm_enabled` the CM features go; without the CM bit both
    /// transfer functions are the default, so identical modules are not cached twice.
    pub fn normalized(self, cm_enabled: bool) -> ShaderVariant {
        let mut v = self;
        if !cm_enabled {
            v.features &= !CM_FEATURES;
        }
        if v.features & SH_FEAT_CM == 0 {
            v.source_tf = SHADER_DEFAULT_TF;
            v.target_tf = SHADER_DEFAULT_TF;
        }
        v
    }
}

/// The frag shader.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FragShader {
    Quad = 0,
    PassthruRgba,
    Matte,
    Ext,
    Blur1,
    Blur2,
    BlurPrepare,
    BlurFinish,
    Shadow,
    InnerGlow,
    Surface,
    Border1,
    Glitch,
    FrostFinish,
    RippleFinish,
    DropsFinish,
    WaterStep,
    WaterFinish,
    FluidJarInit,
    FluidJarStep,
    FluidJarGraph,
    FluidJarTrack,
    FluidJarVisual,
    FluidJarResample,
    FluidJarHistoryResample,
    FluidJarTrackingResample,
    FluidJarFinish,
    PrismFinish,
    HeatShimmerFinish,
    AcrylicFinish,
    AuroraFinish,
    HazeFinish,
}

/// `SH_FRAG_LAST`: the number of fragment programs.
pub const SH_FRAG_LAST: usize = 32;

/// Every fragment program, in enum order.
pub const ALL_FRAG_SHADERS: [FragShader; SH_FRAG_LAST] = [
    FragShader::Quad,
    FragShader::PassthruRgba,
    FragShader::Matte,
    FragShader::Ext,
    FragShader::Blur1,
    FragShader::Blur2,
    FragShader::BlurPrepare,
    FragShader::BlurFinish,
    FragShader::Shadow,
    FragShader::InnerGlow,
    FragShader::Surface,
    FragShader::Border1,
    FragShader::Glitch,
    FragShader::FrostFinish,
    FragShader::RippleFinish,
    FragShader::DropsFinish,
    FragShader::WaterStep,
    FragShader::WaterFinish,
    FragShader::FluidJarInit,
    FragShader::FluidJarStep,
    FragShader::FluidJarGraph,
    FragShader::FluidJarTrack,
    FragShader::FluidJarVisual,
    FragShader::FluidJarResample,
    FragShader::FluidJarHistoryResample,
    FragShader::FluidJarTrackingResample,
    FragShader::FluidJarFinish,
    FragShader::PrismFinish,
    FragShader::HeatShimmerFinish,
    FragShader::AcrylicFinish,
    FragShader::AuroraFinish,
    FragShader::HazeFinish,
];

/// The vertex shader of every quad draw (`tex300.vert`): the module
/// `tex.vert`.
pub const TEX_VERTEX_MODULE: &str = "tex.vert";
/// The vertex shader of mesh draws (`render_texture_mesh`, the wobble): the
/// module `tex_mesh.vert`.
pub const TEX_MESH_VERTEX_MODULE: &str = "tex_mesh.vert";

/// The colour-management level of a variant as a module name suffix:
/// `""` (no CM), `_cm_icc`, or `_cm` followed by `_tm` (TONEMAP), `_alt`
/// (ALT_TONEMAP, only with TONEMAP) and `_sdr` (SDR_MOD).
pub fn cm_suffix(features: ShaderFeatureFlags) -> &'static str {
    if features & SH_FEAT_CM == 0 {
        return "";
    }
    if features & SH_FEAT_ICC != 0 {
        return "_cm_icc";
    }
    let tm = features & SH_FEAT_TONEMAP != 0;
    let alt = tm && features & SH_FEAT_ALT_TONEMAP != 0;
    let sdr = features & SH_FEAT_SDR_MOD != 0;
    match (tm, alt, sdr) {
        (false, _, false) => "_cm",
        (false, _, true) => "_cm_sdr",
        (true, false, false) => "_cm_tm",
        (true, false, true) => "_cm_tm_sdr",
        (true, true, false) => "_cm_tm_alt",
        (true, true, true) => "_cm_tm_alt_sdr",
    }
}

/// The module name of a fragment program's variant (its path below
/// `crates/compositor/shaders/glsl`, the key of [`spirv`]); `None` for
/// `SH_FRAG_EXT`. Features a program does not have are ignored, as
/// unset defines are (docs/PICTURE.md has the table).
pub fn module_name(frag: FragShader, variant: &ShaderVariant) -> Option<String> {
    let f = variant.features;
    let mirror = if f & SH_FEAT_MIRROR != 0 {
        "_mirror"
    } else {
        ""
    };
    let cm = if f & SH_FEAT_CM != 0 { "_cm" } else { "" };
    let name = match frag {
        FragShader::Quad => format!("quad{mirror}.frag"),
        FragShader::PassthruRgba => "passthru.frag".to_owned(),
        FragShader::Matte => format!("rgbamatte{mirror}.frag"),
        FragShader::Ext => return None,
        FragShader::Blur1 => "blur/blur1.frag".to_owned(),
        FragShader::Blur2 => "blur/blur2.frag".to_owned(),
        FragShader::BlurPrepare => format!("blur/blurprepare{cm}.frag"),
        FragShader::BlurFinish => format!("blur/blurfinish{cm}.frag"),
        FragShader::Shadow => format!("shadow{cm}{mirror}.frag"),
        FragShader::InnerGlow => format!("inner_glow{mirror}.frag"),
        FragShader::Surface => format!("surface/surface{}{mirror}.frag", cm_suffix(f)),
        FragShader::Border1 => format!("border/border{}{mirror}.frag", cm_suffix(f)),
        FragShader::Glitch => "glitch.frag".to_owned(),
        FragShader::FrostFinish => format!("blur/frostfinish{cm}.frag"),
        FragShader::RippleFinish => format!("blur/ripplefinish{cm}.frag"),
        FragShader::DropsFinish => format!("blur/dropsfinish{cm}.frag"),
        FragShader::WaterStep => "blur/waterstep.frag".to_owned(),
        FragShader::WaterFinish => format!("blur/waterfinish{cm}.frag"),
        FragShader::FluidJarInit => "blur/fluidjarinit.frag".to_owned(),
        FragShader::FluidJarStep => "blur/fluidjarstep.frag".to_owned(),
        FragShader::FluidJarGraph => "blur/fluidjargraph.frag".to_owned(),
        FragShader::FluidJarTrack => "blur/fluidjartrack.frag".to_owned(),
        FragShader::FluidJarVisual => "blur/fluidjarvisual.frag".to_owned(),
        FragShader::FluidJarResample => "blur/fluidjarresample.frag".to_owned(),
        FragShader::FluidJarHistoryResample => "blur/fluidjarhistoryresample.frag".to_owned(),
        FragShader::FluidJarTrackingResample => "blur/fluidjartrackingresample.frag".to_owned(),
        FragShader::FluidJarFinish => format!("blur/fluidjarfinish{cm}.frag"),
        FragShader::PrismFinish => format!("blur/prismfinish{cm}.frag"),
        FragShader::HeatShimmerFinish => format!("blur/heatshimmerfinish{cm}.frag"),
        FragShader::AcrylicFinish => format!("blur/acrylicfinish{cm}.frag"),
        FragShader::AuroraFinish => format!("blur/aurorafinish{cm}.frag"),
        FragShader::HazeFinish => format!("blur/hazefinish{cm}.frag"),
    };
    Some(name)
}

/// Every module the renderer may ask for: the two vertex shaders and every
/// fragment program's variants (the unit shaders builds each of them; a test
/// checks that [`spirv`] has all).
pub fn all_modules() -> Vec<String> {
    let cm_levels: [ShaderFeatureFlags; 8] = [
        0,
        SH_FEAT_CM,
        SH_FEAT_CM | SH_FEAT_TONEMAP,
        SH_FEAT_CM | SH_FEAT_TONEMAP | SH_FEAT_ALT_TONEMAP,
        SH_FEAT_CM | SH_FEAT_SDR_MOD,
        SH_FEAT_CM | SH_FEAT_TONEMAP | SH_FEAT_SDR_MOD,
        SH_FEAT_CM | SH_FEAT_TONEMAP | SH_FEAT_ALT_TONEMAP | SH_FEAT_SDR_MOD,
        SH_FEAT_CM | SH_FEAT_ICC,
    ];
    let mut out = vec![
        TEX_VERTEX_MODULE.to_owned(),
        TEX_MESH_VERTEX_MODULE.to_owned(),
    ];
    for frag in ALL_FRAG_SHADERS {
        for cm in cm_levels {
            for mirror in [0, SH_FEAT_MIRROR] {
                let variant = ShaderVariant {
                    features: cm | mirror,
                    ..ShaderVariant::default()
                };
                if let Some(name) = module_name(frag, &variant)
                    && !out.contains(&name)
                {
                    out.push(name);
                }
            }
        }
    }
    out
}

include!(concat!(env!("OUT_DIR"), "/embedded_shaders.rs"));

/// The SPIR-V of an embedded module (written by `cargo xtask shaders` below
/// crates/compositor/shaders/spv, embedded by the build script).
pub fn spirv(name: &str) -> Option<&'static [u8]> {
    EMBEDDED_SHADERS
        .iter()
        .find(|(path, _)| *path == name)
        .map(|(_, bytes)| *bytes)
}

/// The names of every embedded module.
pub fn embedded_modules() -> impl Iterator<Item = &'static str> {
    EMBEDDED_SHADERS.iter().map(|(name, _)| *name)
}
