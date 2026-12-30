#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A pass of the fluid jar blur effect, drawn as a full-target quad into a simulation framebuffer.
//
// the uniforms are the members of FluidHistoryParams (common/layouts.glsl). `fluidJarHistoryTex` is bound at
// set 1 (common/layouts.glsl); it is read through the main sampler (the draw sets its filter and wrap).
// The unused `in vec2 v_texcoord` is not declared.
#define LAYOUT_FLUID_HISTORY
#include "common/layouts.glsl"

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D fluidJarHistoryTex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) out vec4 fragColor;

void main() {
    vec2 oldPosition = gl_FragCoord.xy * fluidJarHistoryTransform.xy + fluidJarHistoryTransform.zw;
    if (any(lessThan(oldPosition, vec2(0.0))) || any(greaterThanEqual(oldPosition, fluidJarOldResolution))) {
        fragColor = fluidJarHistoryFallback;
        return;
    }

    fragColor = texture(sampler2D(fluidJarHistoryTex, texSampler), oldPosition / fluidJarOldResolution);
}
