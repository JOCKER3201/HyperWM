// HyperWM (vulkan-core): copies a texture
// (set 0, binding 0) through a sampler (binding 1) at the interpolated
// texture coordinates.
#version 450

layout(set = 0, binding = 0) uniform texture2D u_texture;
layout(set = 0, binding = 1) uniform sampler u_sampler;

layout(location = 0) in vec2 v_texcoord;
layout(location = 0) out vec4 o_color;

void main() {
    o_color = texture(sampler2D(u_texture, u_sampler), v_texcoord);
}
