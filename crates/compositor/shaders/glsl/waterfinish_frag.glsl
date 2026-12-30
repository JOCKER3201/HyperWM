// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of blur/waterfinish{_cm}.frag, which define USE_CM (0 or 1; USE_TONEMAP, USE_ALT_TONEMAP, USE_SDR_MOD, USE_ICC
// and USE_MIRROR are 0) before including this file.
//
// the uniforms (`waterEnabled`, `waterTexelSize`, `waterExtent`, `waterRefraction`, `noise`, `brightness`) are
// members of WaterFinishParams (common/layouts.glsl); `tex` is TEX0 through the main sampler and `waterStateTex`
// TEX2 through the auxiliary sampler (linear, clamp to edge: the filter and wrap of the state texture);
// `sourceTF`/`targetTF` are `effectSourceTF`/`effectTargetTF` (see glassFinish.glsl). The unused TEX1 binding
// of the block's draw is not declared.
#define LAYOUT_WATER_FINISH
#include "common/layouts.glsl"
#include "cm/cm_helpers.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_TEX2_BINDING) uniform texture2D waterStateTex;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;
layout(set = DRAW_SET, binding = DRAW_AUX_SAMPLER_BINDING) uniform sampler auxSampler;

layout(location = 0) in vec2 v_texcoord;

#include "blurFinish.glsl"

layout(location = 0) out vec4 fragColor;

float waterHeight(vec2 uv) {
    return texture(sampler2D(waterStateTex, auxSampler), clamp(uv, vec2(0.0), vec2(1.0))).r * 2.0 - 1.0;
}

void main() {
    vec2 displacedUV = v_texcoord;
    if (waterEnabled != 0) {
        vec2 position = v_texcoord * vec2(textureSize(tex, 0));
        vec2 waterUV = (position - waterExtent.xy) / waterExtent.zw;
        if (all(greaterThanEqual(waterUV, vec2(0.0))) && all(lessThanEqual(waterUV, vec2(1.0)))) {
            float left = waterHeight(waterUV - vec2(waterTexelSize.x, 0.0));
            float right = waterHeight(waterUV + vec2(waterTexelSize.x, 0.0));
            float up = waterHeight(waterUV - vec2(0.0, waterTexelSize.y));
            float down = waterHeight(waterUV + vec2(0.0, waterTexelSize.y));
            vec2 gradient = vec2(left - right, up - down);
            float gradientLength = length(gradient);
            if (gradientLength > 1.0)
                gradient /= gradientLength;
            vec2 texSize = vec2(textureSize(tex, 0));
            displacedUV = clamp(v_texcoord + gradient * waterRefraction / texSize, vec2(0.0), vec2(1.0));
        }
    }

    fragColor = blurFinish(texture(sampler2D(tex, texSampler), displacedUV), v_texcoord, noise, brightness
#if USE_CM
                           ,
                           effectSourceTF, effectTargetTF, convertMatrix, srcTFRange, dstTFRange
#endif
    );
}
