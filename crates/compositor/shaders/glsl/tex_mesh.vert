#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The vertex stage of mesh draws (`VulkanImpl::render_texture_mesh`, the wobble transformer), whose vertices stream
// through the same program as the unit-square draws.
//
// Mesh draws read mesh vertices `{ x, y, u, v }` from a vertex buffer (location 0: pos, location 1:
// texcoord; triangle list) instead of the unit-square strip of tex.vert, so this module has its own vertex
// inputs; the push constants and the outputs are tex.vert's (common/layouts.glsl): `TexPush.uvRect` does not
// apply, as the mesh carries its own UVs.
#include "common/layouts.glsl"

layout(location = 0) in vec2 pos;
layout(location = 1) in vec2 texcoord;

layout(location = 0) out vec2 v_texcoord;
layout(location = 1) out vec4 v_color;

void main() {
    gl_Position = vec4(pc.proj * vec3(pos, 1.0), 1.0);
    v_color     = pc.color;
    v_texcoord  = texcoord;
}
