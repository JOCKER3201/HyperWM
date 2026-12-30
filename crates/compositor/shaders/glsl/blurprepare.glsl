// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The include path of gain.glsl is hyperwm-vulkan's cm/gain.glsl; with USE_CM the including file has included cm/cm_helpers.glsl first (xtask expands includes
// textually and once per shader, whatever the `#if` around them).
#include "cm/gain.glsl"

vec4 blurPrepare(vec4 pixColor, float contrast, float brightness
#if USE_CM
                 ,
                 int sourceTF, int targetTF, mat3 convertMatrix, vec2 srcTFRange, vec2 dstTFRange, float srcRefLuminance, float sdrBrightnessMultiplier
#endif
) {
    if (pixColor.a <= 0.0)
        return vec4(0.0);

#if USE_CM
    pixColor.rgb /= pixColor.a;
    if (sourceTF == CM_TRANSFER_FUNCTION_ST2084_PQ) {
        pixColor.rgb /= sdrBrightnessMultiplier;
    }
    pixColor.rgb = convertMatrix * toLinearRGB(pixColor.rgb, sourceTF);
    pixColor     = toNit(pixColor, srcTFRange);
    pixColor.rgb *= pixColor.a;
    pixColor = fromLinearNit(pixColor, targetTF, dstTFRange);
#endif

    // contrast
    if (contrast != 1.0)
        pixColor.rgb = gain(pixColor.rgb / pixColor.a, contrast) * pixColor.a;

    // brightness
    pixColor.rgb *= max(1.0, brightness);

    return pixColor;
}
