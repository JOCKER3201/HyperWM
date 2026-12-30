#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `tex` is a texture plus the main sampler (common/layouts.glsl: TEX0 and DRAW_SAMPLER_BINDING); the
// draw has no parameter block.
#include "common/layouts.glsl"

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord; // is in 0-1

layout(location = 0) out vec4 fragColor;
void main() {
    fragColor = texture(sampler2D(tex, texSampler), v_texcoord);
}
