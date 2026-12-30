// HyperWM (vulkan-core): one triangle that covers
// the viewport, generated from gl_VertexIndex 0..3 without a vertex buffer.
// The texture coordinates run from (0, 0) at the top left to (1, 1) at the
// bottom right of the viewport (Vulkan's framebuffer y points down).
#version 450

layout(location = 0) out vec2 v_texcoord;

void main() {
    // (0, 0), (2, 0), (0, 2): the corner (1, 1) of the viewport lies inside.
    vec2 corner = vec2(float((gl_VertexIndex << 1) & 2), float(gl_VertexIndex & 2));
    v_texcoord = corner;
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}
