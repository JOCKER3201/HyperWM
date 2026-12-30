// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of blur/blurfinish{_cm}.frag, which define USE_CM (0 or 1; USE_TONEMAP, USE_ALT_TONEMAP, USE_SDR_MOD,
// USE_ICC and USE_MIRROR are 0: blurFinish calls doColorManagement without the tone mapping and SDR arguments) before
// including this file.
//
// `noise` and `brightness` are the members of BlurFinishParams (common/layouts.glsl); with USE_CM `sourceTF` and
// `targetTF` are CmUniforms members (cm/CM.glsl), so one module serves every transfer function pair.
// `tex` is TEX0 through the main sampler.
#define LAYOUT_BLUR_FINISH
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord; // is in 0-1

#include "blurFinish.glsl"

layout(location = 0) out vec4 fragColor;
void main() {
    vec4 pixColor = texture(sampler2D(tex, texSampler), v_texcoord);

    fragColor = blurFinish(pixColor, v_texcoord, noise, brightness
#if USE_CM
                           ,
                           sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange
#endif
    );
}
