#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A pass of the fluid jar blur effect, drawn as a full-target quad into a simulation framebuffer.
//
// the uniforms are the members of FluidSimParams (common/layouts.glsl). `fluidJarParticleTex` is bound at set 1
// (common/layouts.glsl); read with `texelFetch`, which needs no sampler. The unused `in vec2 v_texcoord`
// is not declared.
#define LAYOUT_FLUID_SIM
#include "common/layouts.glsl"

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D fluidJarParticleTex;

#include "fluidJar.glsl"

layout(location = 0) out vec4 fragColor;

void main() {
    ivec2 pixel = ivec2(gl_FragCoord.xy);
    ivec2 gridSize = ivec2(fluidJarGridSize);
    ivec2 storageSize = FLUID_JAR_STATE_SLOT_SIZE * gridSize;
    if (any(greaterThanEqual(pixel, storageSize))) {
        fragColor = vec4(-1.0);
        return;
    }

    ivec2 cell = pixel / FLUID_JAR_STATE_SLOT_SIZE;
    int id = cell.x + cell.y * gridSize.x;
    int field = pixel.x % FLUID_JAR_STATE_SLOT_SIZE.x;
    if (id >= fluidJarParticleCount || id >= fluidJarOldParticleCount) {
        fragColor = vec4(-1.0);
        return;
    }

    FluidJarParticle particle = fluidJarLoadParticle(fluidJarParticleTex, id, ivec2(fluidJarOldGridSize));
    particle.position = particle.position * fluidJarTransform.xy + fluidJarTransform.zw;
    particle.velocity *= fluidJarVelocityScale;
    if (any(greaterThan(abs(fluidJarTransform.xy - vec2(1.0)), vec2(0.001)))) {
        particle.pressure = 0.0;
        particle.divergence = 0.0;
    }
    fluidJarResolveBoundaries(particle, fluidJarResolution, fluidJarWallVelocities, fluidJarMass);
    fragColor = fluidJarSaveParticle(particle, field);
}
