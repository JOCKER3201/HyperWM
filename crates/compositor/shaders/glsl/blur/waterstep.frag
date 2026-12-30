#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The water simulation step of the water blur effect, drawn as a full-target quad.
//
// the uniforms (`waterTexelSize`, `waterParams`, `waterImpulseCount`, `waterImpulses`) are members of
// WaterStepParams (common/layouts.glsl), whose `MAX_WATER_IMPULSES` (16) is the array size;
// `waterStateTex` is TEX0 through the main sampler (the draw sets nearest, clamp to edge). The renderer never
// sets `waterImpulseCount` above 16: the loop reads the block's array dynamically.
#define LAYOUT_WATER_STEP
#include "common/layouts.glsl"

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D waterStateTex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord;

layout(location = 0) out vec4 fragColor;

float decodeState(float value) {
    return value * 2.0 - 1.0;
}

float encodeState(float value) {
    return clamp(value * 0.5 + 0.5, 0.0, 1.0);
}

void main() {
    vec2 state = texture(sampler2D(waterStateTex, texSampler), v_texcoord).rg;
    float height = decodeState(state.r);
    float velocity = decodeState(state.g);

    float left = decodeState(texture(sampler2D(waterStateTex, texSampler), v_texcoord - vec2(waterTexelSize.x, 0.0)).r);
    float right = decodeState(texture(sampler2D(waterStateTex, texSampler), v_texcoord + vec2(waterTexelSize.x, 0.0)).r);
    float up = decodeState(texture(sampler2D(waterStateTex, texSampler), v_texcoord - vec2(0.0, waterTexelSize.y)).r);
    float down = decodeState(texture(sampler2D(waterStateTex, texSampler), v_texcoord + vec2(0.0, waterTexelSize.y)).r);

    float frameStep = clamp(waterParams.x * 60.0, 0.0, 3.0);
    float propagation = waterParams.y * 0.24;
    float damping = pow(waterParams.z, frameStep);
    float laplacian = left + right + up + down - 4.0 * height;

    velocity = (velocity + laplacian * propagation * frameStep) * damping;
    height += velocity * frameStep;

    float edgeDistance = min(min(v_texcoord.x, 1.0 - v_texcoord.x), min(v_texcoord.y, 1.0 - v_texcoord.y));
    float edgeFade = smoothstep(0.0, 0.04, edgeDistance);
    velocity *= edgeFade;
    height *= mix(0.9, 1.0, edgeFade);

    for (int i = 0; i < MAX_WATER_IMPULSES; ++i) {
        if (i >= waterImpulseCount)
            break;

        vec2 delta = v_texcoord - waterImpulses[i].xy;
        float radius = max(waterImpulses[i].z, 0.0001);
        float influence = exp(-dot(delta, delta) / (radius * radius));
        height += influence * waterImpulses[i].w;
    }

    fragColor = vec4(encodeState(height), encodeState(velocity), 0.0, 1.0);
}
