// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// GLSL ES 3.00 becomes Vulkan GLSL 4.50: `tex` is a texture (set 0, binding 0)
// sampled through a separate sampler (binding 1). There is no external sampler
// (`samplerExternalOES`): Vulkan samples every imported image the same way.

#version 450

layout(set = 0, binding = 0) uniform texture2D tex;
layout(set = 0, binding = 1) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord;
layout(location = 0) out vec4 fragColor;

void main() {
    fragColor = texture(sampler2D(tex, texSampler), v_texcoord);
}
