// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Fleet Picture and tools' architect,
// docs/PICTURE.md section "Shaders and their variants"): the Rust twins of the
// parameter blocks and push constants in
// crates/compositor/shaders/glsl/common/layouts.glsl (keep both in sync), and
// the descriptor bindings every renderer pipeline shares. The fields are the
// uniforms the shaders read and the renderer sets.
//
// Owner (fleet Picture and tools): unit shaders, with layouts.glsl, so that a
// block changes in one unit; unit render-vulkan builds the pipeline layout
// from these constants; docs/PICTURE.md.

//! Descriptor bindings, push constants and std140 parameter blocks of the
//! renderer's shaders.
//!
//! Every block is `#[repr(C)]` with its std140 padding written out, so its
//! bytes ([`Std140Block::as_bytes`]) are what the shader reads; the tests
//! check each size and offset against layouts.glsl.

use std::mem::size_of;

/// The set of the colour-management block (cm/CM.glsl's `CM_SET`).
pub const CM_SET: u32 = 0;
/// `CmUniforms` (std140, dynamic offset; hyperwm_vulkan::cm::CmUniforms).
pub const CM_UNIFORMS_BINDING: u32 = 0;
/// The ICC profile's 3D LUT (`texture3D`).
pub const CM_ICC_LUT_BINDING: u32 = 1;
/// The ICC LUT's sampler.
pub const CM_ICC_SAMPLER_BINDING: u32 = 2;

/// The set of the draw's parameters and textures.
pub const DRAW_SET: u32 = 1;
/// The draw's parameter block (std140, dynamic offset).
pub const DRAW_PARAMS_BINDING: u32 = 0;
/// The draw's first texture (`tex`, `waterStateTex` in the water step, the
/// particles in the fluid simulation, the history in the resamples).
pub const DRAW_TEX0_BINDING: u32 = 1;
/// The second texture (`blurredBG`, `texMatte`, `sharpTex`, the graph).
pub const DRAW_TEX1_BINDING: u32 = 2;
/// The third texture (`blurAlphaMatte`, `waterStateTex` in the water
/// finish, `fluidJarVisualTex` in the fluid finish, the tracking).
pub const DRAW_TEX2_BINDING: u32 = 3;
/// The fourth texture (the previous visual of the fluid simulation).
pub const DRAW_TEX3_BINDING: u32 = 4;
/// The main sampler (the draw's filter and wrap modes).
pub const DRAW_SAMPLER_BINDING: u32 = 5;
/// The auxiliary sampler (linear, clamp to edge).
pub const DRAW_AUX_SAMPLER_BINDING: u32 = 6;

/// `surface.frag`'s run-time feature flags ([`SurfaceParams::flags`]).
pub const SURFACE_RGBA: i32 = 1 << 0;
pub const SURFACE_DISCARD_OPAQUE: i32 = 1 << 1;
pub const SURFACE_DISCARD_ALPHA: i32 = 1 << 2;
pub const SURFACE_TINT: i32 = 1 << 3;
pub const SURFACE_ROUNDING: i32 = 1 << 4;
pub const SURFACE_BLUR: i32 = 1 << 5;
pub const SURFACE_BLUR_MATTE: i32 = 1 << 6;
pub const SURFACE_BLUR_ALPHA_MASK: i32 = 1 << 7;
pub const SURFACE_BLUR_PROPORTIONAL: i32 = 1 << 8;
pub const SURFACE_MOTION_BLUR: i32 = 1 << 9;
/// HyperWM: the texture's colour is not premultiplied by alpha (an image of
/// the embedded shell with `premultiplied: false`); the shader premultiplies
/// it after sampling.
pub const SURFACE_STRAIGHT_ALPHA: i32 = 1 << 10;

/// `quad.frag`'s run-time feature flags ([`QuadParams::flags`]).
pub const QUAD_ROUNDING: i32 = 1 << 0;

/// `MAX_RIPPLE_IMPULSES` (ripplefinish.frag).
pub const MAX_RIPPLE_IMPULSES: usize = 256;
/// `MAX_WATER_IMPULSES` (waterstep.frag).
pub const MAX_WATER_IMPULSES: usize = 16;

/// A parameter block or push constant range whose bytes the shader reads.
pub trait Std140Block: Copy + Default + 'static {
    /// The block's bytes.
    fn as_bytes(&self) -> &[u8] {
        // SAFETY: every implementor is a `#[repr(C)]` struct of `f32`, `i32`
        // and arrays of them with its padding written out as fields (the
        // tests check that the size is the sum of the fields), so it has no
        // uninitialised bytes, and a `u8` slice has no alignment needs.
        unsafe { std::slice::from_raw_parts((self as *const Self).cast::<u8>(), size_of::<Self>()) }
    }
}

macro_rules! block {
    ($(#[$meta:meta])* $name:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty,)* }) => {
        $(#[$meta])*
        #[repr(C)]
        #[derive(Clone, Copy, Debug, Default, PartialEq)]
        pub struct $name {
            $($(#[$fmeta])* pub $field: $ty,)*
        }
        impl Std140Block for $name {}
        impl $name {
            /// The fields in declaration order with their byte offsets
            /// (padding fields included: their names start with `_pad`).
            pub const FIELDS: &'static [(&'static str, usize)] =
                &[$((stringify!($field), std::mem::offset_of!($name, $field)),)*];
        }
    };
}

block!(
    /// `TexPush`: tex300.vert's `proj` (column-major, three `vec4` columns),
    /// `color`, and the custom UVs (u0, v0, u1, v1).
    TexPush {
        proj: [[f32; 4]; 3],
        color: [f32; 4],
        uv_rect: [f32; 4],
    }
);

block!(
    /// `SurfaceParams` (surface.frag).
    SurfaceParams {
        top_left: [f32; 2],
        full_size: [f32; 2],
        radius: f32,
        rounding_power: f32,
        alpha: f32,
        blur_alpha: f32,
        uv_offset: [f32; 2],
        uv_size: [f32; 2],
        /// rgb: tint; a: discardAlphaValue.
        tint: [f32; 4],
        /// `SURFACE_*`.
        flags: i32,
        motion_samples: i32,
        motion_source_tex_origin: [f32; 2],
        motion_source_tex_size: [f32; 2],
        _pad0: [f32; 2],
        motion_prev_box: [f32; 4],
        motion_curr_box: [f32; 4],
        motion_source_box: [f32; 4],
    }
);

block!(
    /// `QuadParams` (quad.frag).
    QuadParams {
        color_srgb: [f32; 4],
        top_left: [f32; 2],
        full_size: [f32; 2],
        radius: f32,
        rounding_power: f32,
        /// `QUAD_*`.
        flags: i32,
        _pad0: f32,
    }
);

/// The gradient arrays of the border, shadow and glow (`vec4 gradient[10]`,
/// OkLabA per entry).
pub type GradientArray = [[f32; 4]; 10];

block!(
    /// `BorderParams` (border.frag).
    BorderParams {
        gradient: GradientArray,
        gradient2: GradientArray,
        full_size_untransformed: [f32; 2],
        top_left: [f32; 2],
        full_size: [f32; 2],
        radius_outer: f32,
        radius: f32,
        rounding_power: f32,
        thick: f32,
        angle: f32,
        angle2: f32,
        gradient_lerp: f32,
        alpha: f32,
        gradient_length: i32,
        gradient2_length: i32,
    }
);

block!(
    /// `ShadowParams` (shadow.frag).
    ShadowParams {
        gradient: GradientArray,
        gradient2: GradientArray,
        color_srgb: [f32; 4],
        top_left: [f32; 2],
        bottom_right: [f32; 2],
        window_top_left: [f32; 2],
        window_bottom_right: [f32; 2],
        full_size: [f32; 2],
        radius: f32,
        rounding_power: f32,
        range: f32,
        shadow_power: f32,
        thick: f32,
        angle: f32,
        angle2: f32,
        gradient_lerp: f32,
        alpha: f32,
        gradient_length: i32,
        gradient2_length: i32,
        _pad0: [f32; 3],
    }
);

block!(
    /// `GlowParams` (inner_glow.frag).
    GlowParams {
        gradient: GradientArray,
        gradient2: GradientArray,
        color_srgb: [f32; 4],
        top_left: [f32; 2],
        bottom_right: [f32; 2],
        full_size: [f32; 2],
        radius: f32,
        rounding_power: f32,
        range: f32,
        shadow_power: f32,
        angle: f32,
        angle2: f32,
        gradient_lerp: f32,
        alpha: f32,
        gradient_length: i32,
        gradient2_length: i32,
    }
);

block!(
    /// `Blur1Params` (blur1.frag).
    Blur1Params {
        halfpixel: [f32; 2],
        radius: f32,
        passes: i32,
        vibrancy: f32,
        vibrancy_darkness: f32,
        _pad0: [f32; 2],
    }
);

block!(
    /// `Blur2Params` (blur2.frag).
    Blur2Params {
        halfpixel: [f32; 2],
        radius: f32,
        _pad0: f32,
    }
);

block!(
    /// `BlurPrepareParams` (blurprepare.frag).
    BlurPrepareParams {
        contrast: f32,
        brightness: f32,
        _pad0: [f32; 2],
    }
);

block!(
    /// `BlurFinishParams` (blurfinish.frag).
    BlurFinishParams {
        noise: f32,
        brightness: f32,
        _pad0: [f32; 2],
    }
);

block!(
    /// `GlassParams` (frost, heat shimmer, prism, drops and aurora
    /// finishes).
    GlassParams {
        noise: f32,
        brightness: f32,
        glass_refraction: f32,
        glass_size: f32,
        glass_roughness: f32,
        _pad0: f32,
        glass_position: [f32; 2],
        time: f32,
        aurora_intensity: f32,
        drops_position: [f32; 2],
        aurora_color1: [f32; 4],
        aurora_color2: [f32; 4],
        aurora_transfer_function: i32,
        effect_source_tf: i32,
        effect_target_tf: i32,
        _pad1: f32,
    }
);

block!(
    /// `HazeParams` (hazefinish.frag).
    HazeParams {
        noise: f32,
        brightness: f32,
        haze_intensity: f32,
        haze_iridescence: f32,
        haze_transfer_function: i32,
        effect_source_tf: i32,
        effect_target_tf: i32,
        _pad0: f32,
    }
);

block!(
    /// `AcrylicParams` (acrylicfinish.frag).
    AcrylicParams {
        acrylic_extent: [f32; 4],
        acrylic_tint: [f32; 4],
        acrylic_radius: f32,
        acrylic_rounding_power: f32,
        acrylic_refraction: f32,
        acrylic_bulb: f32,
        acrylic_clarity: f32,
        acrylic_aberration: f32,
        acrylic_strength: f32,
        acrylic_luminance_scale: f32,
        acrylic_transfer_function: i32,
        acrylic_enabled: i32,
        noise: f32,
        brightness: f32,
        effect_source_tf: i32,
        effect_target_tf: i32,
        _pad0: [f32; 2],
    }
);

/// `RippleParams` (ripplefinish.frag): too large for `Default` derive on the
/// array, so it is written out.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RippleParams {
    pub ripple_params: [f32; 4],
    pub ripple_count: i32,
    pub noise: f32,
    pub brightness: f32,
    pub effect_source_tf: i32,
    pub effect_target_tf: i32,
    pub _pad0: [f32; 3],
    pub ripple_impulses: [[f32; 4]; MAX_RIPPLE_IMPULSES],
}

impl Default for RippleParams {
    fn default() -> Self {
        RippleParams {
            ripple_params: [0.0; 4],
            ripple_count: 0,
            noise: 0.0,
            brightness: 0.0,
            effect_source_tf: 0,
            effect_target_tf: 0,
            _pad0: [0.0; 3],
            ripple_impulses: [[0.0; 4]; MAX_RIPPLE_IMPULSES],
        }
    }
}

impl Std140Block for RippleParams {}

impl RippleParams {
    /// The fields in declaration order with their byte offsets (see the
    /// `FIELDS` constant of the other blocks).
    pub const FIELDS: &'static [(&'static str, usize)] = &[
        (
            "ripple_params",
            std::mem::offset_of!(RippleParams, ripple_params),
        ),
        (
            "ripple_count",
            std::mem::offset_of!(RippleParams, ripple_count),
        ),
        ("noise", std::mem::offset_of!(RippleParams, noise)),
        ("brightness", std::mem::offset_of!(RippleParams, brightness)),
        (
            "effect_source_tf",
            std::mem::offset_of!(RippleParams, effect_source_tf),
        ),
        (
            "effect_target_tf",
            std::mem::offset_of!(RippleParams, effect_target_tf),
        ),
        ("_pad0", std::mem::offset_of!(RippleParams, _pad0)),
        (
            "ripple_impulses",
            std::mem::offset_of!(RippleParams, ripple_impulses),
        ),
    ];
}

block!(
    /// `WaterStepParams` (waterstep.frag).
    WaterStepParams {
        water_params: [f32; 4],
        water_texel_size: [f32; 2],
        water_impulse_count: i32,
        _pad0: f32,
        water_impulses: [[f32; 4]; MAX_WATER_IMPULSES],
    }
);

block!(
    /// `WaterFinishParams` (waterfinish.frag).
    WaterFinishParams {
        water_extent: [f32; 4],
        water_texel_size: [f32; 2],
        water_refraction: f32,
        water_enabled: i32,
        noise: f32,
        brightness: f32,
        effect_source_tf: i32,
        effect_target_tf: i32,
    }
);

block!(
    /// `FluidSimParams` (the fluid jar's simulation passes).
    FluidSimParams {
        fluid_jar_resolution: [f32; 2],
        fluid_jar_grid_size: [f32; 2],
        fluid_jar_old_grid_size: [f32; 2],
        fluid_jar_particle_count: i32,
        fluid_jar_old_particle_count: i32,
        fluid_jar_transform: [f32; 4],
        fluid_jar_wall_velocities: [f32; 4],
        fluid_jar_velocity_scale: [f32; 2],
        fluid_jar_dt: f32,
        fluid_jar_mass: f32,
        fluid_jar_frame: i32,
        fluid_jar_visual_response: f32,
        _pad0: [f32; 2],
    }
);

block!(
    /// `FluidHistoryParams` (the fluid jar's history resamples).
    FluidHistoryParams {
        fluid_jar_old_resolution: [f32; 2],
        _pad0: [f32; 2],
        fluid_jar_history_transform: [f32; 4],
        fluid_jar_history_fallback: [f32; 4],
    }
);

block!(
    /// `FluidFinishParams` (fluidjarfinish.frag).
    FluidFinishParams {
        fluid_jar_extent: [f32; 4],
        fluid_jar_output_transform: [f32; 4],
        fluid_jar_color: [f32; 4],
        fluid_jar_output_offset: [f32; 2],
        fluid_jar_logical_size: [f32; 2],
        fluid_jar_refraction: f32,
        fluid_jar_strength: f32,
        fluid_jar_turbulence: f32,
        fluid_jar_distortion: f32,
        time: f32,
        fluid_jar_transfer_function: i32,
        fluid_jar_enabled: i32,
        noise: f32,
        brightness: f32,
        effect_source_tf: i32,
        effect_target_tf: i32,
        _pad0: f32,
    }
);

block!(
    /// `GlitchParams` (glitch.frag).
    GlitchParams {
        time: f32,
        distort: f32,
        full_size: [f32; 2],
    }
);

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;

    /// Sizes and offsets from std140's rules over layouts.glsl (vec2 aligned
    /// to 8, vec4 and arrays of vec4 to 16, blocks padded to 16), worked out
    /// by hand in docs/PICTURE.md.
    #[test]
    fn blocks_follow_std140() {
        assert_eq!(size_of::<TexPush>(), 80);
        assert_eq!(offset_of!(TexPush, color), 48);
        assert_eq!(offset_of!(TexPush, uv_rect), 64);

        assert_eq!(size_of::<SurfaceParams>(), 144);
        assert_eq!(offset_of!(SurfaceParams, tint), 48);
        assert_eq!(offset_of!(SurfaceParams, flags), 64);
        assert_eq!(offset_of!(SurfaceParams, motion_source_tex_origin), 72);
        assert_eq!(offset_of!(SurfaceParams, motion_source_tex_size), 80);
        assert_eq!(offset_of!(SurfaceParams, motion_prev_box), 96);
        assert_eq!(offset_of!(SurfaceParams, motion_source_box), 128);

        assert_eq!(size_of::<QuadParams>(), 48);
        assert_eq!(offset_of!(QuadParams, radius), 32);
        assert_eq!(offset_of!(QuadParams, flags), 40);

        assert_eq!(size_of::<BorderParams>(), 384);
        assert_eq!(offset_of!(BorderParams, full_size_untransformed), 320);
        assert_eq!(offset_of!(BorderParams, radius_outer), 344);
        assert_eq!(offset_of!(BorderParams, gradient2_length), 380);

        assert_eq!(size_of::<ShadowParams>(), 432);
        assert_eq!(offset_of!(ShadowParams, color_srgb), 320);
        assert_eq!(offset_of!(ShadowParams, radius), 376);
        assert_eq!(offset_of!(ShadowParams, gradient2_length), 416);

        assert_eq!(size_of::<GlowParams>(), 400);
        assert_eq!(offset_of!(GlowParams, full_size), 352);
        assert_eq!(offset_of!(GlowParams, gradient2_length), 396);

        assert_eq!(size_of::<Blur1Params>(), 32);
        assert_eq!(offset_of!(Blur1Params, vibrancy_darkness), 20);
        assert_eq!(size_of::<Blur2Params>(), 16);
        assert_eq!(size_of::<BlurPrepareParams>(), 16);
        assert_eq!(size_of::<BlurFinishParams>(), 16);

        assert_eq!(size_of::<GlassParams>(), 96);
        assert_eq!(offset_of!(GlassParams, glass_position), 24);
        assert_eq!(offset_of!(GlassParams, drops_position), 40);
        assert_eq!(offset_of!(GlassParams, aurora_color1), 48);
        assert_eq!(offset_of!(GlassParams, aurora_transfer_function), 80);
        assert_eq!(offset_of!(GlassParams, effect_target_tf), 88);

        assert_eq!(size_of::<HazeParams>(), 32);
        assert_eq!(size_of::<AcrylicParams>(), 96);
        assert_eq!(offset_of!(AcrylicParams, acrylic_transfer_function), 64);
        assert_eq!(offset_of!(AcrylicParams, effect_target_tf), 84);

        assert_eq!(size_of::<RippleParams>(), 48 + 16 * MAX_RIPPLE_IMPULSES);
        assert_eq!(offset_of!(RippleParams, ripple_impulses), 48);
        assert_eq!(size_of::<WaterStepParams>(), 32 + 16 * MAX_WATER_IMPULSES);
        assert_eq!(offset_of!(WaterStepParams, water_impulses), 32);
        assert_eq!(size_of::<WaterFinishParams>(), 48);

        assert_eq!(size_of::<FluidSimParams>(), 96);
        assert_eq!(offset_of!(FluidSimParams, fluid_jar_transform), 32);
        assert_eq!(offset_of!(FluidSimParams, fluid_jar_velocity_scale), 64);
        assert_eq!(offset_of!(FluidSimParams, fluid_jar_visual_response), 84);
        assert_eq!(size_of::<FluidHistoryParams>(), 48);
        assert_eq!(
            offset_of!(FluidHistoryParams, fluid_jar_history_transform),
            16
        );
        assert_eq!(size_of::<FluidFinishParams>(), 112);
        assert_eq!(offset_of!(FluidFinishParams, fluid_jar_refraction), 64);
        assert_eq!(offset_of!(FluidFinishParams, effect_target_tf), 104);

        assert_eq!(size_of::<GlitchParams>(), 16);
    }

    #[test]
    fn bytes_are_the_fields() {
        let quad = QuadParams {
            color_srgb: [1.0, 0.0, 0.0, 1.0],
            flags: QUAD_ROUNDING,
            ..Default::default()
        };
        let bytes = quad.as_bytes();
        assert_eq!(bytes.len(), 48);
        assert_eq!(&bytes[0..4], &1.0f32.to_ne_bytes());
        assert_eq!(&bytes[40..44], &QUAD_ROUNDING.to_ne_bytes());
    }
}
