// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of blur/blurprepare{_cm}.frag, which define USE_CM (0 or 1; USE_TONEMAP, USE_ALT_TONEMAP, USE_SDR_MOD,
// USE_ICC and USE_MIRROR are 0) before including this file.
//
// `contrast` and `brightness` are the members of BlurPrepareParams (common/layouts.glsl); with USE_CM the
// colour-management uniforms (`srcTFRange`, `dstTFRange`, `srcRefLuminance`, `convertMatrix`,
// `sdrBrightnessMultiplier`) and `sourceTF`/`targetTF` are CmUniforms members (cm/CM.glsl), so one module
// serves every transfer function pair.
// `tex` is TEX0 through the main sampler.
#define LAYOUT_BLUR_PREPARE
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord; // is in 0-1

#include "blurprepare.glsl"

layout(location = 0) out vec4 fragColor;
void main() {
    fragColor = blurPrepare(texture(sampler2D(tex, texSampler), v_texcoord), contrast, brightness
#if USE_CM
                            ,
                            sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange, srcRefLuminance, sdrBrightnessMultiplier
#endif
    );
}
