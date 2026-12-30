#version 450
// HyperWM: a full-screen triangle for the colour-management render pass of
// crates/vulkan/tests/interop.rs (cm_pass.frag); v_texcoord covers the target once, (0, 0) top left.
layout(location = 0) out vec2 v_texcoord;

void main() {
    vec2 uv     = vec2(float((gl_VertexIndex << 1) & 2), float(gl_VertexIndex & 2));
    v_texcoord  = uv;
    gl_Position = vec4(uv * 2.0 - 1.0, 0.0, 1.0);
}
