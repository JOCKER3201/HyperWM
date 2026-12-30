// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of rgbamatte{_mirror}.frag, which define USE_MIRROR (0 or 1) before including this file.
//
// `tex` is TEX0 and `texMatte` TEX1 (common/layouts.glsl), both read through the main sampler; the draw has
// no parameter block.
#include "common/layouts.glsl"

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_TEX1_BINDING) uniform texture2D texMatte;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord; // is in 0-1

layout(location = 0) out vec4 fragColor;
#if USE_MIRROR
layout(location = 1) out vec4 mirrorColor;
#endif
void main() {
    fragColor = texture(sampler2D(tex, texSampler), v_texcoord) * texture(sampler2D(texMatte, texSampler), v_texcoord)[0]; // I know it only uses R, but matte should be black/white anyways.
#if USE_MIRROR
    mirrorColor = fragColor;
#endif
}
