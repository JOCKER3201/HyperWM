// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of border/border{cm}{_mirror}.frag, which define the colour-management level (USE_CM, USE_TONEMAP,
// USE_ALT_TONEMAP, USE_SDR_MOD, USE_ICC) and USE_MIRROR before including this file.
//
// the uniforms are the members of BorderParams (common/layouts.glsl) and CmUniforms (cm/CM.glsl);
// `sourceTF`/`targetTF` and `targetPrimariesXYZ` are CmUniforms members (not compile-time constants per
// variant), so the module serves every transfer function pair.
// `#include "CM.glsl"` is conditional: without USE_CM the module does
// not declare set 0. xtask expands includes textually and once per shader, whatever the `#if` around them, so the
// helpers every variant needs (cm/cm_helpers.glsl) are included first and unconditionally.
#define LAYOUT_BORDER
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif
#include "border.glsl"

layout(location = 0) in vec2 v_texcoord;

layout(location = 0) out vec4 fragColor;
#if USE_MIRROR
layout(location = 1) out vec4 mirrorColor;
#endif
void main() {
#if USE_MIRROR
    vec4[2] pixColors =
#else
    fragColor =
#endif
        getBorder(v_texcoord, alpha, fullSizeUntransformed, radiusOuter, thick, radius, roundingPower, topLeft, fullSize, gradientLength, gradient, angle, gradient2Length,
                  gradient2, angle2, gradientLerp
#if USE_CM
                  ,
                  sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange
#if USE_ICC
                  ,
                  iccLut3D, iccLutSampler, iccLutSize
#else
#if USE_TONEMAP || USE_SDR_MOD
                  ,
                  targetPrimariesXYZ
#endif
#if USE_TONEMAP
                  ,
                  maxLuminance, dstMaxLuminance, dstRefLuminance, srcRefLuminance, tonemapMode
#endif
#if USE_SDR_MOD
                  ,
                  sdrSaturation, sdrBrightnessMultiplier
#endif
#endif
#endif
        );
#if USE_MIRROR
    fragColor   = pixColors[0];
    mirrorColor = pixColors[1];
#endif
}
