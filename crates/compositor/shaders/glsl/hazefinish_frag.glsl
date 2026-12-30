// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of blur/hazefinish{_cm}.frag, which define USE_CM (0 or 1; USE_TONEMAP, USE_ALT_TONEMAP, USE_SDR_MOD, USE_ICC
// and USE_MIRROR are 0) before including this file.
//
// the uniforms (`noise`, `brightness`, `hazeIntensity`, `hazeIridescence`, `hazeTransferFunction`) are members
// of HazeParams (common/layouts.glsl); `tex` is TEX0 through the main sampler; `sourceTF`/`targetTF` are
// `effectSourceTF`/`effectTargetTF` (see glassFinish.glsl).
#define LAYOUT_HAZE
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

const vec3 BT709_LUMA = vec3(0.2126, 0.7152, 0.0722);
const vec3 PEARL_COOL = vec3(0.55, 1.08, 1.35);
const vec3 PEARL_MID  = vec3(1.28, 0.86, 1.30);
const vec3 PEARL_WARM = vec3(1.40, 0.92, 0.58);

vec3 pearlColor(float phase) {
    float position = phase * 0.5 + 0.5;
    vec3 color;
    if (position < 0.5)
        color = mix(PEARL_COOL, PEARL_MID, position * 2.0);
    else
        color = mix(PEARL_MID, PEARL_WARM, (position - 0.5) * 2.0);
    return color / max(dot(color, BT709_LUMA), 0.001);
}

vec4 applyHaze(vec4 color) {
    float intensity = clamp(hazeIntensity, 0.0, 1.0);
    if (intensity <= 0.0 || color.a <= 0.001)
        return color;

    float alpha        = color.a;
    vec3 linearColor   = toLinearRGB(max(color.rgb / alpha, vec3(0.0)), hazeTransferFunction);
    float luminance    = max(dot(linearColor, BT709_LUMA), 0.0);
    float phase        = clamp(dot(v_texcoord - vec2(0.5), vec2(1.28, -0.72)), -1.0, 1.0);
    float iridescence  = clamp(hazeIridescence, 0.0, 1.0);
    vec3 spectralShift = luminance * (pearlColor(phase) - vec3(1.0)) * iridescence * 0.65;
    float sheen        = 1.0 + (1.0 - abs(phase)) * 0.08;
    vec3 filmColor     = max((linearColor + spectralShift) * sheen, vec3(0.0));

    linearColor = mix(linearColor, filmColor, intensity);
    return fromLinear(vec4(max(linearColor, vec3(0.0)) * alpha, alpha), hazeTransferFunction);
}

void main() {
    vec4 color = applyHaze(texture(sampler2D(tex, texSampler), v_texcoord));

    fragColor = blurFinish(color, v_texcoord, noise, brightness
#if USE_CM
                           ,
                           effectSourceTF, effectTargetTF, convertMatrix, srcTFRange, dstTFRange
#endif
    );
}
