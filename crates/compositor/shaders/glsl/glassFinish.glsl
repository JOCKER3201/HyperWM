// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// This file reads globals of the including shader: `v_texcoord`, `tex`, `glassRefraction`,
// `glassRoughness`, `noise`, `brightness`, and (USE_CM) `convertMatrix`, `srcTFRange`, `dstTFRange`.
//
// `tex` is read through `texSampler`, the main sampler (common/layouts.glsl).
// The finish effects' `sourceTF` and `targetTF` are the members `effectSourceTF` and `effectTargetTF` of the effect's parameter block (their name
// cannot be CmUniforms' `sourceTF`/`targetTF`). The renderer sets them to the finish pass's CmUniforms
// `sourceTF` and `targetTF`, the pair blurfinish.frag uses, so that an effect finish colour-manages like the
// plain finish (docs/PICTURE.md section 9).
#include "blurFinish.glsl"

vec4 glassFinish(vec2 normal) {
    normal /= max(1.0, length(normal));

    vec2 uvStep = normal.x * dFdx(v_texcoord) + normal.y * dFdy(v_texcoord);
    vec2 displacedUV = clamp(v_texcoord + glassRefraction * uvStep, vec2(0.0), vec2(1.0));
    vec4 pixColor = texture(sampler2D(tex, texSampler), displacedUV);

    const vec2 LIGHT_DIRECTION = vec2(-0.451219, 0.892413);
    float emboss = dot(normal, LIGHT_DIRECTION);
    pixColor.rgb *= 1.0 + emboss * glassRoughness * 0.12;

    return blurFinish(pixColor, v_texcoord, noise, brightness
#if USE_CM
                      ,
                      effectSourceTF, effectTargetTF, convertMatrix, srcTFRange, dstTFRange
#endif
    );
}
