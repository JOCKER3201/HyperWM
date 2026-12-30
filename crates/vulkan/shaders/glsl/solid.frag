// HyperWM (vulkan-core): fills with the colour of
// the push constant block (a vec4 at offset 0).
#version 450

layout(push_constant) uniform Push {
    vec4 color;
} push;

layout(location = 0) out vec4 o_color;

void main() {
    o_color = push.color;
}
