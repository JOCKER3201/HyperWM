#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// the uniforms (`radius`, `halfpixel`, `passes`, `vibrancy`, `vibrancy_darkness`) are the members of Blur1Params
// (common/layouts.glsl); `tex` is TEX0 read through the main sampler (the draw's filter: linear, clamp to edge).
#define LAYOUT_BLUR1
#include "common/layouts.glsl"

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord;
layout(location = 0) out vec4 fragColor;

#include "blur1.glsl"

void main() {
    fragColor = blur1(v_texcoord, tex, texSampler, radius, halfpixel, passes, vibrancy, vibrancy_darkness);
}
