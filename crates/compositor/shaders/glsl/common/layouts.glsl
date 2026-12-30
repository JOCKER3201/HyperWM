// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Fleet Picture and tools' architect, docs/PICTURE.md section "Shaders and
// their variants": the descriptor sets, push constants and parameter blocks of the renderer's shaders. Their
// Rust twins are crates/compositor/src/render/vk/shader_layouts.rs (keep both in sync; its tests check sizes and
// offsets). The blocks hold the uniforms that the shader bodies
// read, under the names the bodies use.
//
// Owner (fleet Picture and tools): unit shaders (this file and its Rust twin, so that a block changes in one unit);
// unit render-vulkan builds the pipeline layout from the twin's constants.
//
// Every renderer pipeline has the same layout:
//   set 0 (CM_SET):   binding 0 CmUniforms (std140, dynamic offset; cm/CM.glsl), 1 iccLut3D (texture3D),
//                     2 iccLutSampler (sampler);
//   set 1 (DRAW_SET): binding 0 the draw's parameter block (std140, dynamic offset; one of the blocks below),
//                     1 to 4 the draw's textures (texture2D or utexture2D), 5 the main sampler (the draw's filter
//                     and wrap modes), 6 the auxiliary sampler (linear, clamp to edge);
//   push constants:   TexPush (vertex and fragment stages, 80 bytes).
// A shader defines exactly one LAYOUT_* switch before it includes this file, and declares the textures it reads
// with DRAW_TEX0_BINDING to DRAW_TEX3_BINDING.
//
// The vertex shaders (tex.vert, tex_mesh.vert) write v_texcoord (location 0, vec2) and v_color (location 1, vec4);
// the fragment shaders read the ones they need at the same locations. tex.vert has no vertex buffer: it draws the
// unit square as a four-vertex triangle strip ((0, 0), (0, 1), (1, 0), (1, 1) from gl_VertexIndex) through
// TexPush.proj and maps the texture coordinates onto TexPush.uvRect (push (0, 0, 1, 1) for the default UVs);
// tex_mesh.vert takes `vec2 pos` (location 0) and `vec2 texcoord` (location 1) from a vertex buffer and draws a
// triangle list. Every fragment shader's colour output is premultiplied, at location 0; modules whose name ends in
// _mirror write the same draw's mirror colour (premultiplied sRGB) to a second colour attachment at location 1.
//
// A draw binds a valid descriptor for every binding its module declares, whether or not the draw's flags read it
// (a descriptor of a declared binding must be valid): a module declares its textures as below, a dummy texture goes
// where a feature is off (surface: TEX1 blurredBG and TEX2 blurAlphaMatte without the blur flags).
//
//   module                              block              textures (set 1)                       samplers
//   quad{_mirror}                       QuadParams         none                                   none
//   passthru                            none               TEX0 tex                               main
//   rgbamatte{_mirror}                  none               TEX0 tex, TEX1 texMatte                main
//   surface/surface*                    SurfaceParams      TEX0 tex, TEX1 blurredBG,              main (tex), aux (the others)
//                                                          TEX2 blurAlphaMatte
//   border/border*                      BorderParams       none                                   none
//   shadow{_cm}{_mirror}                ShadowParams       none                                   none
//   inner_glow{_mirror}                 GlowParams         none                                   none
//   blur/blur1, blur/blur2              Blur1/Blur2Params  TEX0 tex                               main
//   blur/blurprepare{_cm}, blurfinish   BlurPrepare/BlurFinishParams  TEX0 tex                    main
//   blur/{frost,heatshimmer}finish*     GlassParams        TEX0 tex                               main
//   blur/{prism,drops}finish*           GlassParams        TEX0 tex, TEX1 sharpTex                main
//   blur/aurorafinish*                  GlassParams        TEX0 tex                               main
//   blur/hazefinish*                    HazeParams         TEX0 tex                               main
//   blur/acrylicfinish*                 AcrylicParams      TEX0 tex, TEX1 sharpTex                main
//   blur/ripplefinish*                  RippleParams       TEX0 tex                               main
//   blur/waterstep                      WaterStepParams    TEX0 waterStateTex                     main
//   blur/waterfinish*                   WaterFinishParams  TEX0 tex, TEX2 waterStateTex           main (tex), aux
//   blur/fluidjar{init,step,graph,      FluidSimParams     particles TEX0, graph TEX1 (uint),     none (texelFetch)
//     track,visual,resample}                               tracking TEX2 (uint), visual TEX3
//   blur/fluidjar{history,tracking}resample  FluidHistoryParams  TEX0 history (float or uint)     main (history only)
//   blur/fluidjarfinish*                FluidFinishParams  TEX0 tex, TEX1 sharpTex,               main (tex, sharpTex), aux
//                                                          TEX2 fluidJarVisualTex
//   glitch                              GlitchParams       TEX0 tex                               main
// A module with a colour-management level (_cm, _cm_tm, ...) declares set 0 (CmUniforms; the ICC level also iccLut3D
// and iccLutSampler); the others do not touch set 0.
#ifndef LAYOUTS_GLSL
#define LAYOUTS_GLSL

#define DRAW_SET 1
#define DRAW_PARAMS_BINDING 0
#define DRAW_TEX0_BINDING 1
#define DRAW_TEX1_BINDING 2
#define DRAW_TEX2_BINDING 3
#define DRAW_TEX3_BINDING 4
#define DRAW_SAMPLER_BINDING 5
#define DRAW_AUX_SAMPLER_BINDING 6

// tex300.vert's `proj` and `color`, and the custom UVs of the second vertex buffer (u0, v0, u1, v1; default
// (0, 0, 1, 1)). `proj` is uploaded column-major.
layout(push_constant) uniform TexPush {
    mat3 proj;
    vec4 color;
    vec4 uvRect;
} pc;

// The run-time feature flags of surface.frag (SurfaceParams.flags).
#define SURFACE_RGBA              (1 << 0)
#define SURFACE_DISCARD_OPAQUE    (1 << 1)
#define SURFACE_DISCARD_ALPHA     (1 << 2)
#define SURFACE_TINT              (1 << 3)
#define SURFACE_ROUNDING          (1 << 4)
#define SURFACE_BLUR              (1 << 5)
#define SURFACE_BLUR_MATTE        (1 << 6)
#define SURFACE_BLUR_ALPHA_MASK   (1 << 7)
#define SURFACE_BLUR_PROPORTIONAL (1 << 8)
#define SURFACE_MOTION_BLUR       (1 << 9)
// HyperWM: `tex` is not premultiplied (an image of the embedded shell with `premultiplied: false`).
#define SURFACE_STRAIGHT_ALPHA    (1 << 10)

// The run-time feature flags of quad.frag (QuadParams.flags).
#define QUAD_ROUNDING (1 << 0)

#ifdef LAYOUT_SURFACE
// surface.frag: tex = TEX0, blurredBG = TEX1, blurAlphaMatte = TEX2.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform SurfaceParams {
    vec2  topLeft;
    vec2  fullSize;
    float radius;
    float roundingPower;
    float alpha;
    float blurAlpha;
    vec2  uvOffset;
    vec2  uvSize;
    vec4  tint;  // rgb: tint; a: discardAlphaValue
    int   flags; // SURFACE_*
    int   motionSamples;
    vec2  motionSourceTexOrigin;
    vec2  motionSourceTexSize;
    vec4  motionPrevBox;
    vec4  motionCurrBox;
    vec4  motionSourceBox;
};
#endif

#ifdef LAYOUT_QUAD
// quad.frag.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform QuadParams {
    vec4  colorSRGB;
    vec2  topLeft;
    vec2  fullSize;
    float radius;
    float roundingPower;
    int   flags; // QUAD_*
};
#endif

#ifdef LAYOUT_BORDER
// border.frag.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform BorderParams {
    vec4  gradient[10];
    vec4  gradient2[10];
    vec2  fullSizeUntransformed;
    vec2  topLeft;
    vec2  fullSize;
    float radiusOuter;
    float radius;
    float roundingPower;
    float thick;
    float angle;
    float angle2;
    float gradientLerp;
    float alpha;
    int   gradientLength;
    int   gradient2Length;
};
#endif

#ifdef LAYOUT_SHADOW
// shadow.frag.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform ShadowParams {
    vec4  gradient[10];
    vec4  gradient2[10];
    vec4  colorSRGB;
    vec2  topLeft;
    vec2  bottomRight;
    vec2  windowTopLeft;
    vec2  windowBottomRight;
    vec2  fullSize;
    float radius;
    float roundingPower;
    float range;
    float shadowPower;
    float thick;
    float angle;
    float angle2;
    float gradientLerp;
    float alpha;
    int   gradientLength;
    int   gradient2Length;
};
#endif

#ifdef LAYOUT_GLOW
// inner_glow.frag.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform GlowParams {
    vec4  gradient[10];
    vec4  gradient2[10];
    vec4  colorSRGB;
    vec2  topLeft;
    vec2  bottomRight;
    vec2  fullSize;
    float radius;
    float roundingPower;
    float range;
    float shadowPower;
    float angle;
    float angle2;
    float gradientLerp;
    float alpha;
    int   gradientLength;
    int   gradient2Length;
};
#endif

#ifdef LAYOUT_BLUR1
// blur1.frag: tex = TEX0.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform Blur1Params {
    vec2  halfpixel;
    float radius;
    int   passes;
    float vibrancy;
    float vibrancy_darkness;
};
#endif

#ifdef LAYOUT_BLUR2
// blur2.frag: tex = TEX0.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform Blur2Params {
    vec2  halfpixel;
    float radius;
};
#endif

#ifdef LAYOUT_BLUR_PREPARE
// blurprepare.frag: tex = TEX0; the CM uniforms come from CmUniforms.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform BlurPrepareParams {
    float contrast;
    float brightness;
};
#endif

#ifdef LAYOUT_BLUR_FINISH
// blurfinish.frag: tex = TEX0.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform BlurFinishParams {
    float noise;
    float brightness;
};
#endif

// The effect finishes need a transfer function pair of their own: a loose `uniform int sourceTF, targetTF` would stay 0
// (CM_TRANSFER_FUNCTION_LINEAR), and the colour management would then skip the transfer functions; they are
// effectSourceTF and effectTargetTF (CmUniforms already has sourceTF and targetTF). The renderer sets
// them, in the _cm variants of the effect finishes, to the finish pass's CmUniforms sourceTF and targetTF (the pair
// blur/blurfinish_cm uses), so that an effect colour-manages like the plain finish; without colour management
// (the non-_cm modules) they are not read. docs/PICTURE.md section 9 records the decision.

#ifdef LAYOUT_GLASS
// frostfinish, heatshimmerfinish, prismfinish, dropsfinish and aurorafinish: tex = TEX0, sharpTex = TEX1.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform GlassParams {
    float noise;
    float brightness;
    float glassRefraction;
    float glassSize;
    float glassRoughness;
    vec2  glassPosition;
    float time;
    float auroraIntensity;
    vec2  dropsPosition;
    vec4  auroraColor1;
    vec4  auroraColor2;
    int   auroraTransferFunction;
    int   effectSourceTF;
    int   effectTargetTF;
};
#endif

#ifdef LAYOUT_HAZE
// hazefinish.frag: tex = TEX0.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform HazeParams {
    float noise;
    float brightness;
    float hazeIntensity;
    float hazeIridescence;
    int   hazeTransferFunction;
    int   effectSourceTF;
    int   effectTargetTF;
};
#endif

#ifdef LAYOUT_ACRYLIC
// acrylicfinish.frag: tex = TEX0, sharpTex = TEX1.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform AcrylicParams {
    vec4  acrylicExtent;
    vec4  acrylicTint;
    float acrylicRadius;
    float acrylicRoundingPower;
    float acrylicRefraction;
    float acrylicBulb;
    float acrylicClarity;
    float acrylicAberration;
    float acrylicStrength;
    float acrylicLuminanceScale;
    int   acrylicTransferFunction;
    int   acrylicEnabled;
    float noise;
    float brightness;
    int   effectSourceTF;
    int   effectTargetTF;
};
#endif

#ifdef LAYOUT_RIPPLE
// ripplefinish.frag: tex = TEX0.
#define MAX_RIPPLE_IMPULSES 256
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform RippleParams {
    vec4  rippleParams;
    int   rippleCount;
    float noise;
    float brightness;
    int   effectSourceTF;
    int   effectTargetTF;
    vec4  rippleImpulses[MAX_RIPPLE_IMPULSES];
};
#endif

#ifdef LAYOUT_WATER_STEP
// waterstep.frag: waterStateTex = TEX0 (nearest: the main sampler).
#define MAX_WATER_IMPULSES 16
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform WaterStepParams {
    vec4  waterParams;
    vec2  waterTexelSize;
    int   waterImpulseCount;
    vec4  waterImpulses[MAX_WATER_IMPULSES];
};
#endif

#ifdef LAYOUT_WATER_FINISH
// waterfinish.frag: tex = TEX0, waterStateTex = TEX2 (linear: the auxiliary sampler).
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform WaterFinishParams {
    vec4  waterExtent;
    vec2  waterTexelSize;
    float waterRefraction;
    int   waterEnabled;
    float noise;
    float brightness;
    int   effectSourceTF;
    int   effectTargetTF;
};
#endif

#ifdef LAYOUT_FLUID_SIM
// fluidjarinit, step, graph, track, visual and resample: particles = TEX0, graph = TEX1 (utexture2D), tracking =
// TEX2 (utexture2D), visual = TEX3.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform FluidSimParams {
    vec2  fluidJarResolution;
    vec2  fluidJarGridSize;
    vec2  fluidJarOldGridSize;
    int   fluidJarParticleCount;
    int   fluidJarOldParticleCount;
    vec4  fluidJarTransform;
    vec4  fluidJarWallVelocities;
    vec2  fluidJarVelocityScale;
    float fluidJarDt;
    float fluidJarMass;
    int   fluidJarFrame;
    float fluidJarVisualResponse;
};
#endif

#ifdef LAYOUT_FLUID_HISTORY
// fluidjarhistoryresample and fluidjartrackingresample: history = TEX0 (texture2D or utexture2D).
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform FluidHistoryParams {
    vec2 fluidJarOldResolution;
    vec4 fluidJarHistoryTransform;
    vec4 fluidJarHistoryFallback;
};
#endif

#ifdef LAYOUT_FLUID_FINISH
// fluidjarfinish.frag: tex = TEX0, sharpTex = TEX1, fluidJarVisualTex = TEX2 (linear: the auxiliary sampler).
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform FluidFinishParams {
    vec4  fluidJarExtent;
    vec4  fluidJarOutputTransform;
    vec4  fluidJarColor;
    vec2  fluidJarOutputOffset;
    vec2  fluidJarLogicalSize;
    float fluidJarRefraction;
    float fluidJarStrength;
    float fluidJarTurbulence;
    float fluidJarDistortion;
    float time;
    int   fluidJarTransferFunction;
    int   fluidJarEnabled;
    float noise;
    float brightness;
    int   effectSourceTF;
    int   effectTargetTF;
};
#endif

#ifdef LAYOUT_GLITCH
// glitch.frag: tex = TEX0.
layout(std140, set = DRAW_SET, binding = DRAW_PARAMS_BINDING) uniform GlitchParams {
    float time;
    float distort;
    vec2  fullSize;
};
#endif

#endif
