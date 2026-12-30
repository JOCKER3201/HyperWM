// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// the `sampler2D tex` parameter of `blur2` is a `texture2D` and a `sampler` (naga's GLSL has no combined image
// samplers); the body is otherwise unchanged.
vec4 blur2(vec2 v_texcoord, texture2D tex, sampler texSampler, float radius, vec2 halfpixel) {
    vec2 uv = v_texcoord / 2.0;

    vec4 sum = texture(sampler2D(tex, texSampler), uv + vec2(-halfpixel.x * 2.0, 0.0) * radius);

    sum += texture(sampler2D(tex, texSampler), uv + vec2(-halfpixel.x,  halfpixel.y) * radius) * 2.0;
    sum += texture(sampler2D(tex, texSampler), uv + vec2(0.0,           halfpixel.y * 2.0) * radius);
    sum += texture(sampler2D(tex, texSampler), uv + vec2(halfpixel.x,   halfpixel.y) * radius) * 2.0;
    sum += texture(sampler2D(tex, texSampler), uv + vec2(halfpixel.x * 2.0, 0.0) * radius);
    sum += texture(sampler2D(tex, texSampler), uv + vec2(halfpixel.x,  -halfpixel.y) * radius) * 2.0;
    sum += texture(sampler2D(tex, texSampler), uv + vec2(0.0,          -halfpixel.y * 2.0) * radius);
    sum += texture(sampler2D(tex, texSampler), uv + vec2(-halfpixel.x, -halfpixel.y) * radius) * 2.0;

    return sum / 12.0;
}
