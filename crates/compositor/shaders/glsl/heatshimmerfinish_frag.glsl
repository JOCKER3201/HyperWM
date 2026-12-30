// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of blur/heatshimmerfinish{_cm}.frag, which define USE_CM (0 or 1; USE_TONEMAP, USE_ALT_TONEMAP,
// USE_SDR_MOD, USE_ICC and USE_MIRROR are 0) before including this file.
//
// the uniforms (`noise`, `brightness`, `glassRefraction`, `glassSize`, `glassRoughness`, `glassPosition`,
// `time`) are members of GlassParams (common/layouts.glsl), `tex` is TEX0 through the main sampler;
// `sourceTF`/`targetTF` are `effectSourceTF`/`effectTargetTF` (see glassFinish.glsl).
#define LAYOUT_GLASS
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord;

#include "glassFinish.glsl"

layout(location = 0) out vec4 fragColor;

vec2 heatShimmerNormal(vec2 position) {
    vec2 warpedPosition = position;
    warpedPosition.x += sin(position.y * 0.73 - time) * 0.32;
    warpedPosition.y += sin(position.x * 0.41 + time) * 0.12;

    float broadPhase  = warpedPosition.y * 1.15 + warpedPosition.x * 0.22 + time;
    float detailPhase = warpedPosition.y * 2.37 - warpedPosition.x * 0.31 + time * 2.0;
    float crossPhase  = warpedPosition.x * 0.74 + warpedPosition.y * 0.41 - time;

    return vec2(cos(broadPhase) * 0.46 + cos(detailPhase) * 0.22 + sin(crossPhase) * 0.09,
                cos(crossPhase) * 0.09 + sin(detailPhase) * 0.05);
}

void main() {
    vec2 position = (gl_FragCoord.xy - glassPosition) / glassSize;
    fragColor = glassFinish(heatShimmerNormal(position));
}
