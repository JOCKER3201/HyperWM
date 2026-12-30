// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// GLSL ES 3.00 becomes Vulkan GLSL 4.50: the `proj` uniform is a push constant
// and the vertex attributes `pos` and `texcoord` (both the unit square of the
// full-screen vertices) come from gl_VertexIndex instead of a vertex buffer.

#version 450

layout(push_constant) uniform Proj {
    mat3 proj;
} u;

layout(location = 0) out vec2 v_texcoord;

void main() {
    // fullVerts: (1, 0) top right, (0, 0) top left, (1, 1) bottom right, (0, 1) bottom left; drawn as a triangle strip.
    vec2 pos = vec2(float(1 - (gl_VertexIndex & 1)), float(gl_VertexIndex >> 1));
    vec2 texcoord = pos;

    gl_Position = vec4(u.proj * vec3(pos, 1.0), 1.0);
    v_texcoord = texcoord;
}
