// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of blur/ripplefinish{_cm}.frag, which define USE_CM (0 or 1; USE_TONEMAP, USE_ALT_TONEMAP, USE_SDR_MOD, USE_ICC
// and USE_MIRROR are 0) before including this file.
//
// the uniforms (`noise`, `brightness`, `rippleCount`, `rippleImpulses`, `rippleParams`) are members of
// RippleParams (common/layouts.glsl), whose `MAX_RIPPLE_IMPULSES` (256) is the array size; `tex`
// is TEX0 through the main sampler; `sourceTF`/`targetTF` are `effectSourceTF`/`effectTargetTF` (see
// glassFinish.glsl). The renderer never sets `rippleCount` above 256: the loop reads the block's array
// dynamically and an out-of-range read is undefined.
#define LAYOUT_RIPPLE
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;

layout(location = 0) in vec2 v_texcoord;

#include "blurFinish.glsl"

layout(location = 0) out vec4 fragColor;

void main() {
    vec2 texSize = vec2(textureSize(tex, 0));
    vec2 position = v_texcoord * texSize;
    vec2 displacement = vec2(0.0);

    float duration = max(rippleParams.x, 0.001);
    float maximumRadius = max(rippleParams.y, 1.0);
    float waveWidth = max(rippleParams.z, 1.0);
    float amplitude = max(rippleParams.w, 0.0);

    for (int i = 0; i < MAX_RIPPLE_IMPULSES; ++i) {
        if (i >= rippleCount)
            break;

        float progress = clamp(rippleImpulses[i].z / duration, 0.0, 1.0);
        vec2 delta = position - rippleImpulses[i].xy;
        float distance = length(delta);
        vec2 direction = delta / max(distance, 1.0);

        float waveRadius = maximumRadius * progress;
        float signedDistance = distance - waveRadius;
        float distanceFromWave = abs(signedDistance);
        if (distanceFromWave >= waveWidth)
            continue;

        float envelope = 0.5 + 0.5 * cos(3.14159265359 * distanceFromWave / waveWidth);
        float wave = cos(6.28318530718 * signedDistance / waveWidth);
        displacement += direction * wave * envelope * (1.0 - progress);
    }

    float displacementLength = length(displacement);
    if (displacementLength > 1.0)
        displacement /= displacementLength;
    displacement *= amplitude;

    vec2 displacedUV = clamp(v_texcoord + displacement / texSize, vec2(0.0), vec2(1.0));
    vec4 pixColor = texture(sampler2D(tex, texSampler), displacedUV);

    fragColor = blurFinish(pixColor, v_texcoord, noise, brightness
#if USE_CM
                           ,
                           effectSourceTF, effectTargetTF, convertMatrix, srcTFRange, dstTFRange
#endif
    );
}
