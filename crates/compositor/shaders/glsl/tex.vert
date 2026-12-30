#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM compiles user screen shaders against this one module.
//
// No vertex buffers. `pos` is the unit square (a four-vertex triangle strip: (0, 0),
// (0, 1), (1, 0), (1, 1)) generated from gl_VertexIndex, and `texcoord` is that square mapped onto the custom UV
// rectangle `TexPush.uvRect` (u0, v0, u1, v1; the renderer pushes (0, 0, 1, 1) when a draw has no custom UVs),
// which serves draws that need custom UVs without a second vertex buffer.
// `proj` and `color` are push constants (common/layouts.glsl). `v_texcoordMatte` is dropped: no fragment shader
// reads it.
// Outputs have explicit locations (naga defaults every unqualified one to 0): v_texcoord at 0, v_color at 1;
// the fragment shaders declare the inputs they read at the same locations.
#include "common/layouts.glsl"

layout(location = 0) out vec2 v_texcoord;
layout(location = 1) out vec4 v_color;

void main() {
    vec2 pos = vec2(float(gl_VertexIndex >> 1), float(gl_VertexIndex & 1));

    gl_Position = vec4(pc.proj * vec3(pos, 1.0), 1.0);
    v_color     = pc.color;
    v_texcoord  = mix(pc.uvRect.xy, pc.uvRect.zw, pos);
}
