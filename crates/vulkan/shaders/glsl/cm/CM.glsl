// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// No GL_ARB_shading_language_include preamble: `cargo xtask shaders` resolves the includes.
// Vulkan GLSL has no loose uniforms: they form one std140 block whose Rust twin is cm::CmUniforms
// (crates/vulkan/src/cm.rs; keep both in sync). The block always holds every member; USE_TONEMAP,
// USE_SDR_MOD and USE_ICC only decide what the shader reads. targetPrimariesXYZ, sourceTF and targetTF
// are members too.
// The ICC LUT is a texture3D plus a sampler (no combined image samplers in naga's GLSL).
//
// A shader defines its USE_* switches (defines.h has the defaults), optionally CM_SET, CM_BINDING,
// CM_ICC_LUT_BINDING and CM_ICC_SAMPLER_BINDING, and includes this file.
#ifndef CM_GLSL
#define CM_GLSL
#include "cm_helpers.glsl"

#ifndef CM_SET
#define CM_SET 0
#endif
#ifndef CM_BINDING
#define CM_BINDING 0
#endif

layout(std140, set = CM_SET, binding = CM_BINDING) uniform CmUniforms {
    vec2  srcTFRange;
    vec2  dstTFRange;

    float srcRefLuminance;
    float dstRefLuminance;
    float maxLuminance;
    float dstMaxLuminance;
    int   tonemapMode;

    float sdrSaturation;
    float sdrBrightnessMultiplier;

    int   sourceTF;
    int   targetTF;

    float iccLutSize;

    mat3  convertMatrix;
    mat3  targetPrimariesXYZ;
};

#if USE_ICC
#ifndef CM_ICC_LUT_BINDING
#define CM_ICC_LUT_BINDING (CM_BINDING + 1)
#endif
#ifndef CM_ICC_SAMPLER_BINDING
#define CM_ICC_SAMPLER_BINDING (CM_BINDING + 2)
#endif
layout(set = CM_SET, binding = CM_ICC_LUT_BINDING) uniform texture3D iccLut3D;
layout(set = CM_SET, binding = CM_ICC_SAMPLER_BINDING) uniform sampler iccLutSampler;
#endif
#endif
