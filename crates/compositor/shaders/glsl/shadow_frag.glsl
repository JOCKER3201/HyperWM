// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of shadow{_cm}{_mirror}.frag, which define USE_CM (0 or 1; USE_TONEMAP, USE_ALT_TONEMAP, USE_SDR_MOD and
// USE_ICC are 0) and USE_MIRROR before including this file.
//
// the uniforms are the members of ShadowParams (common/layouts.glsl). With USE_CM the CmUniforms members (the
// default description -> framebuffer conversion: `sourceTF` the configured colours', `targetTF` the framebuffer's
// transfer function) are passed too; this module declares CmUniforms (set 0) only with USE_CM.
// `v_color` is at location 1, `v_texcoord` at 0 (tex.vert). Includes come first and unconditionally: xtask
// expands them once per shader whatever the `#if` around them.
#define LAYOUT_SHADOW
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif
#include "shadow.glsl"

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
        getShadow(pixColor, colorSRGB, v_texcoord, radius, roundingPower, topLeft, fullSize, range, shadowPower, bottomRight, windowTopLeft, windowBottomRight, thick,
                  gradientLength, gradient, angle, gradient2Length, gradient2, angle2, gradientLerp, alpha
#if USE_CM
                  ,
                  sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange, targetPrimariesXYZ, sdrSaturation, sdrBrightnessMultiplier
#endif
        );
#if USE_MIRROR
    fragColor   = pixColors[0];
    mirrorColor = pixColors[1];
#endif
}
