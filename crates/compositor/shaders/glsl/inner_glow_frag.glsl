// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of inner_glow{_mirror}.frag, which define USE_MIRROR (0 or 1; USE_CM is 0: there is no colour-managed
// variant) before including this file.
//
// the uniforms are the members of GlowParams (common/layouts.glsl) and CmUniforms (cm/CM.glsl, set 0, which every
// draw binds): the renderer always passes the default description -> framebuffer conversion, or an identity
// conversion when colour management is off (HyperWM, docs/PICTURE.md, "Decoration colours"). `v_color` is at
// location 1 and `v_texcoord` at 0 (tex.vert).
#define LAYOUT_GLOW
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#include "cm/CM.glsl"
#include "inner_glow.glsl"

layout(location = 0) in vec2 v_texcoord;
layout(location = 1) in vec4 v_color;

layout(location = 0) out vec4 fragColor;
#if USE_MIRROR
layout(location = 1) out vec4 mirrorColor;
#endif
void main() {
    vec4 pixColor = v_color;
#if USE_MIRROR
    vec4[2] pixColors =
#else
    fragColor =
#endif
    getInnerGlow(pixColor, colorSRGB, v_texcoord, radius, roundingPower, topLeft, fullSize, range, shadowPower, bottomRight,
                 gradientLength, gradient, angle, gradient2Length, gradient2, angle2, gradientLerp, alpha, sourceTF, targetTF, convertMatrix, srcTFRange,
                 dstTFRange, targetPrimariesXYZ, sdrSaturation, sdrBrightnessMultiplier);
#if USE_MIRROR
    fragColor   = pixColors[0];
    mirrorColor = pixColors[1];
#endif
}
