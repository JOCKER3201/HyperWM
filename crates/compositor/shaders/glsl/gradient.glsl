// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The colour-management helpers come from hyperwm-vulkan's cm/cm_helpers.glsl, which provides `toLinearRGB`,
// `fromLinearRGB` and the transfer function constants.
//
// HyperWM (docs/PICTURE.md, "Decoration colours"): the gradient's OkLab stops are made from the configured colours
// with the sRGB transfer function (hyperwm-graphics' `Color::as_oklab`), so `okLabAToSrgb` encodes with the same
// function: a stop comes back as the configured code value, which the colour-managed paths then decode like any SDR
// pixel (upstream encodes with gamma 2.2, so dark stops came back lighter). `decorationColorToTarget` converts such a
// colour into the framebuffer the decoration is drawn into.
#ifndef GRADIENT_GLSL
#define GRADIENT_GLSL
#include "cm/cm_helpers.glsl"

vec4 okLabAToSrgb(vec4 lab) {
    float l_ = lab[0] + lab[1] * 0.3963377774 + lab[2] * 0.2158037573;
    float m_ = lab[0] + lab[1] * (-0.1055613458) + lab[2] * (-0.0638541728);
    float s_ = lab[0] + lab[1] * (-0.0894841775) + lab[2] * (-1.2914855480);

    float l = l_ * l_ * l_;
    float m = m_ * m_ * m_;
    float s = s_ * s_ * s_;

    return vec4(fromLinearRGB(vec3(l * 4.0767416621 + m * -3.3077115913 + s * 0.2309699292, l * (-1.2684380046) + m * 2.6097574011 + s * (-0.3413193965),
                                   l * (-0.0041960863) + m * (-0.7034186147) + s * 1.7076147010),
                              CM_TRANSFER_FUNCTION_SRGB),
                lab[3]);
}

// A decoration colour (straight alpha, encoded with srcTF: an SDR colour as configured) in the encoding of the target
// framebuffer (dstTF), with the uniforms of the default (SDR) description -> framebuffer conversion: decoded, converted
// to the target's primaries, placed in the SDR range (srcTFRange, the monitor's SDR luminances when SDR is shown on
// HDR), encoded for the target's range, then the SDR saturation and brightness of those settings (1.0 when they do
// not apply). The same steps, in the same order, as doColorManagement without a tone mapper, for one straight colour.
vec3 decorationColorToTarget(vec3 rgb, int srcTF, int dstTF, mat3 convertMatrix, vec2 srcTFRange, vec2 dstTFRange, mat3 dstXYZ, float sdrSaturation,
                             float sdrBrightnessMultiplier) {
    rgb = convertMatrix * toLinearRGB(rgb, srcTF);
    if (srcTF != CM_TRANSFER_FUNCTION_LINEAR)
        rgb = rgb * (srcTFRange[1] - srcTFRange[0]) + srcTFRange[0];
    if (dstTF != CM_TRANSFER_FUNCTION_LINEAR)
        rgb = fromLinearRGB((rgb - dstTFRange[0]) / (dstTFRange[1] - dstTFRange[0]), dstTF);
    if (sdrSaturation != 1.0) {
        float Y = dot(rgb, vec3(dstXYZ[0][1], dstXYZ[1][1], dstXYZ[2][1]));
        rgb     = mix(vec3(Y), rgb, sdrSaturation);
    }
    return rgb * sdrBrightnessMultiplier;
}

vec4 getOkColorForCoordArray1(vec2 normalizedCoord, int gradientLength, vec4 gradient[10], float angle) {
    if (gradientLength <= 0)
        return vec4(0.0);
    if (gradientLength < 2)
        return gradient[0];

    float finalAng = 0.0;

    if (angle > 4.71 /* 270 deg */) {
        normalizedCoord[1] = 1.0 - normalizedCoord[1];
        finalAng           = 6.28 - angle;
    } else if (angle > 3.14 /* 180 deg */) {
        normalizedCoord[0] = 1.0 - normalizedCoord[0];
        normalizedCoord[1] = 1.0 - normalizedCoord[1];
        finalAng           = angle - 3.14;
    } else if (angle > 1.57 /* 90 deg */) {
        normalizedCoord[0] = 1.0 - normalizedCoord[0];
        finalAng           = 3.14 - angle;
    } else {
        finalAng = angle;
    }

    float sine     = sin(finalAng);
    float progress = (normalizedCoord[1] * sine + normalizedCoord[0] * (1.0 - sine)) * float(gradientLength - 1);

    if (progress >= float(gradientLength - 1))
        return gradient[gradientLength - 1];

    int   bottom = int(floor(progress));
    int   top    = bottom + 1;

    return gradient[top] * (progress - float(bottom)) + gradient[bottom] * (float(top) - progress);
}

vec4 getOkColorForCoordArray2(vec2 normalizedCoord, int gradient2Length, vec4 gradient2[10], float angle2) {
    if (gradient2Length < 2)
        return gradient2[0];

    float finalAng = 0.0;

    if (angle2 > 4.71 /* 270 deg */) {
        normalizedCoord[1] = 1.0 - normalizedCoord[1];
        finalAng           = 6.28 - angle2;
    } else if (angle2 > 3.14 /* 180 deg */) {
        normalizedCoord[0] = 1.0 - normalizedCoord[0];
        normalizedCoord[1] = 1.0 - normalizedCoord[1];
        finalAng           = angle2 - 3.14;
    } else if (angle2 > 1.57 /* 90 deg */) {
        normalizedCoord[0] = 1.0 - normalizedCoord[0];
        finalAng           = 3.14 - angle2;
    } else {
        finalAng = angle2;
    }

    float sine     = sin(finalAng);
    float progress = (normalizedCoord[1] * sine + normalizedCoord[0] * (1.0 - sine)) * float(gradient2Length - 1);

    if (progress >= float(gradient2Length - 1))
        return gradient2[gradient2Length - 1];

    int   bottom = int(floor(progress));
    int   top    = bottom + 1;

    return gradient2[top] * (progress - float(bottom)) + gradient2[bottom] * (float(top) - progress);
}

vec4 getColorForCoord(vec2 normalizedCoord, int gradientLength, vec4 gradient[10], float angle, int gradient2Length, vec4 gradient2[10], float angle2, float gradientLerp) {
    vec4 result1 = getOkColorForCoordArray1(normalizedCoord, gradientLength, gradient, angle);

    if (gradient2Length <= 0)
        return okLabAToSrgb(result1);

    vec4 result2 = getOkColorForCoordArray2(normalizedCoord, gradient2Length, gradient2, angle2);

    return okLabAToSrgb(mix(result1, result2, gradientLerp));
}
#endif
