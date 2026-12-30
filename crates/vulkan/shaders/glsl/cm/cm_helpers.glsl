// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The Rust counterparts (same names in snake case) are in
// crates/vulkan/src/cm.rs.
//
// No GL_ARB_shading_language_include preamble: `cargo xtask shaders` resolves the includes.
// Vulkan GLSL as naga reads it has no combined image samplers: the ICC LUT is a texture3D plus a sampler.
// applyIcc3DLut is compiled only with USE_ICC (its texture parameters need the ICC bindings of CM.glsl).
#ifndef CM_HELPERS_GLSL
#define CM_HELPERS_GLSL

#include "defines.h"
#include "constants.h"

// HyperWM: the tone-mapping modes (CmUniforms.tonemapMode; the window rule `tonemap` and the option
// render:cm_tonemap use the same values). LIMITED is the USE_ALT_TONEMAP variant; the others are chosen at run time.
#define CM_TONEMAP_OFF      0
#define CM_TONEMAP_REINHARD 1
#define CM_TONEMAP_CLAMP    2
#define CM_TONEMAP_LIMITED  3
#define CM_TONEMAP_BT2390   4

// HyperWM: HDR reference white (ITU-R BT.2408), the reference the unmodified copy uses for an HDR source when the
// draw has no tone-mapping uniforms (a module without USE_TONEMAP).
#define HDR_REF_LUMINANCE 203.0

#if USE_SDR_MOD
vec4 saturate(vec4 color, mat3 primaries, float saturation) {
    if (saturation == 1.0)
        return color;
    vec3  brightness = vec3(primaries[0][1], primaries[1][1], primaries[2][1]);
    float Y          = dot(color.rgb, brightness);
    return vec4(mix(vec3(Y), color.rgb, saturation), color[3]);
}
#endif

#if USE_ICC
vec3 applyIcc3DLut(vec3 linearRgb01, texture3D iccLut3D, sampler iccLutSampler, float iccLutSize) {
    vec3 x = clamp(linearRgb01, 0.0, 1.0);

    // Map [0..1] to texel centers to avoid edge issues
    float N     = iccLutSize;
    vec3  coord = (x * (N - 1.0) + 0.5) / N;

    // textureLod at level 0 instead of texture: the LUT has one level, and compute shaders may use the helper.
    return textureLod(sampler3D(iccLut3D, iccLutSampler), coord, 0.0).rgb;
}
#endif

vec3 xy2xyz(vec2 xy) {
    if (xy.y == 0.0)
        return vec3(0.0, 0.0, 0.0);

    return vec3(xy.x / xy.y, 1.0, (1.0 - xy.x - xy.y) / xy.y);
}

// The primary source for these transfer functions is https://www.itu.int/dms_pubrec/itu-r/rec/bt/R-REC-BT.1361-0-199802-W!!PDF-E.pdf
vec3 tfInvPQ(vec3 color) {
    vec3 E = pow(clamp(color.rgb, vec3(0.0), vec3(1.0)), vec3(PQ_INV_M2));
    return pow((max(E - PQ_C1, vec3(0.0))) / (PQ_C2 - PQ_C3 * E), vec3(PQ_INV_M1));
}

vec3 tfInvHLG(vec3 color) {
    bvec3 isLow = lessThanEqual(color.rgb, vec3(HLG_E_CUT));
    vec3  lo    = color.rgb * color.rgb / 3.0;
    vec3  hi    = (exp((color.rgb - HLG_C) / HLG_A) + HLG_B) / 12.0;
    return mix(hi, lo, isLow);
}

// Many transfer functions (including sRGB) follow the same pattern: a linear
// segment for small values and a power function for larger values. The
// following function implements this pattern from which sRGB, BT.1886, and
// others can be derived by plugging in the right constants.
vec3 tfInvLinPow(vec3 color, float gamma, float thres, float scale, float alpha) {
    bvec3 isLow = lessThanEqual(color.rgb, vec3(thres * scale));
    vec3  lo    = color.rgb / scale;
    vec3  hi    = pow((color.rgb + alpha - 1.0) / alpha, vec3(gamma));
    return mix(hi, lo, isLow);
}

vec3 tfInvSRGB(vec3 color) {
    return tfInvLinPow(color, SRGB_POW, SRGB_CUT, SRGB_SCALE, SRGB_ALPHA);
}

vec3 tfInvExtSRGB(vec3 color) {
    // EXT sRGB is the sRGB transfer function mirrored around 0.
    return sign(color) * tfInvSRGB(abs(color));
}

vec3 tfInvBT1886(vec3 color) {
    return tfInvLinPow(color, BT1886_POW, BT1886_CUT, BT1886_SCALE, BT1886_ALPHA);
}

vec3 tfInvXVYCC(vec3 color) {
    // The inverse transfer function for XVYCC is the BT1886 transfer function mirrored around 0,
    // same as what EXT sRGB is to sRGB.
    return sign(color) * tfInvBT1886(abs(color));
}

vec3 tfInvST240(vec3 color) {
    return tfInvLinPow(color, ST240_POW, ST240_CUT, ST240_SCALE, ST240_ALPHA);
}

// Forward transfer functions corresponding to the inverse functions above.
vec3 tfPQ(vec3 color) {
    vec3 E = pow(clamp(color.rgb, vec3(0.0), vec3(1.0)), vec3(PQ_M1));
    return pow((vec3(PQ_C1) + PQ_C2 * E) / (vec3(1.0) + PQ_C3 * E), vec3(PQ_M2));
}

vec3 tfHLG(vec3 color) {
    bvec3 isLow = lessThanEqual(color.rgb, vec3(HLG_D_CUT));
    vec3  lo    = sqrt(max(color.rgb, vec3(0.0)) * 3.0);
    vec3  hi    = HLG_A * log(max(12.0 * color.rgb - HLG_B, vec3(0.0001))) + HLG_C;
    return mix(hi, lo, isLow);
}

vec3 tfLinPow(vec3 color, float gamma, float thres, float scale, float alpha) {
    bvec3 isLow = lessThanEqual(color.rgb, vec3(thres));
    vec3  lo    = color.rgb * scale;
    vec3  hi    = pow(color.rgb, vec3(1.0 / gamma)) * alpha - (alpha - 1.0);
    return mix(hi, lo, isLow);
}

vec3 tfSRGB(vec3 color) {
    return tfLinPow(color, SRGB_POW, SRGB_CUT, SRGB_SCALE, SRGB_ALPHA);
}

vec3 tfExtSRGB(vec3 color) {
    // EXT sRGB is the sRGB transfer function mirrored around 0.
    return sign(color) * tfSRGB(abs(color));
}

vec3 tfBT1886(vec3 color) {
    return tfLinPow(color, BT1886_POW, BT1886_CUT, BT1886_SCALE, BT1886_ALPHA);
}

vec3 tfXVYCC(vec3 color) {
    // The transfer function for XVYCC is the BT1886 transfer function mirrored around 0,
    // same as what EXT sRGB is to sRGB.
    return sign(color) * tfBT1886(abs(color));
}

vec3 tfST240(vec3 color) {
    return tfLinPow(color, ST240_POW, ST240_CUT, ST240_SCALE, ST240_ALPHA);
}

vec3 toLinearRGB(vec3 color, int tf) {
    switch (tf) {
        case CM_TRANSFER_FUNCTION_LINEAR: return color;
        case CM_TRANSFER_FUNCTION_EXT_LINEAR: return color;
        case CM_TRANSFER_FUNCTION_ST2084_PQ: return tfInvPQ(color);
        case CM_TRANSFER_FUNCTION_GAMMA22: return pow(max(color, vec3(0.0)), vec3(2.2));
        case CM_TRANSFER_FUNCTION_GAMMA28: return pow(max(color, vec3(0.0)), vec3(2.8));
        case CM_TRANSFER_FUNCTION_HLG: return tfInvHLG(color);
        case CM_TRANSFER_FUNCTION_EXT_SRGB: return tfInvExtSRGB(color);
        case CM_TRANSFER_FUNCTION_BT1886: return tfInvBT1886(color);
        case CM_TRANSFER_FUNCTION_ST240: return tfInvST240(color);
        case CM_TRANSFER_FUNCTION_LOG_100: return mix(exp((color - 1.0) * 2.0 * log(10.0)), vec3(0.0), lessThanEqual(color, vec3(0.0)));
        case CM_TRANSFER_FUNCTION_LOG_316: return mix(exp((color - 1.0) * 2.5 * log(10.0)), vec3(0.0), lessThanEqual(color, vec3(0.0)));
        case CM_TRANSFER_FUNCTION_XVYCC: return tfInvXVYCC(color);
        case CM_TRANSFER_FUNCTION_ST428: return pow(max(color, vec3(0.0)), vec3(ST428_POW)) * ST428_SCALE;
        case CM_TRANSFER_FUNCTION_SRGB:
        default: return tfInvSRGB(color);
    }
}

vec4 toLinear(vec4 color, int tf) {
    if (tf == CM_TRANSFER_FUNCTION_EXT_LINEAR)
        return color;

    color.rgb /= max(color.a, 0.001);
    color.rgb = toLinearRGB(color.rgb, tf);
    color.rgb *= color.a;
    return color;
}

vec4 toNit(vec4 color, vec2 range) {
    color.rgb = color.rgb * (range[1] - range[0]) + range[0];
    return color;
}

vec3 fromLinearRGB(vec3 color, int tf) {
    switch (tf) {
        case CM_TRANSFER_FUNCTION_EXT_LINEAR: return color;
        case CM_TRANSFER_FUNCTION_ST2084_PQ: return tfPQ(color);
        case CM_TRANSFER_FUNCTION_GAMMA22: return pow(max(color, vec3(0.0)), vec3(1.0 / 2.2));
        case CM_TRANSFER_FUNCTION_GAMMA28: return pow(max(color, vec3(0.0)), vec3(1.0 / 2.8));
        case CM_TRANSFER_FUNCTION_HLG: return tfHLG(color);
        case CM_TRANSFER_FUNCTION_EXT_SRGB: return tfExtSRGB(color);
        case CM_TRANSFER_FUNCTION_BT1886: return tfBT1886(color);
        case CM_TRANSFER_FUNCTION_ST240: return tfST240(color);
        case CM_TRANSFER_FUNCTION_LOG_100: return mix(1.0 + log(color) / log(10.0) / 2.0, vec3(0.0), lessThanEqual(color, vec3(0.01)));
        case CM_TRANSFER_FUNCTION_LOG_316: return mix(1.0 + log(color) / log(10.0) / 2.5, vec3(0.0), lessThanEqual(color, vec3(sqrt(10.0) / 1000.0)));
        case CM_TRANSFER_FUNCTION_XVYCC: return tfXVYCC(color);
        case CM_TRANSFER_FUNCTION_ST428: return pow(max(color, vec3(0.0)) / ST428_SCALE, vec3(1.0 / ST428_POW));
        case CM_TRANSFER_FUNCTION_SRGB:
        default: return tfSRGB(color);
    }
}

vec4 fromLinear(vec4 color, int tf) {
    if (tf == CM_TRANSFER_FUNCTION_EXT_LINEAR || tf == CM_TRANSFER_FUNCTION_LINEAR)
        return color;

    color.rgb /= max(color.a, 0.001);
    color.rgb = fromLinearRGB(color.rgb, tf);
    color.rgb *= color.a;
    return color;
}

vec4 fromLinearNit(vec4 color, int tf, vec2 range) {
    if (tf == CM_TRANSFER_FUNCTION_LINEAR)
        return color;

    color.rgb = (color.rgb - range[0] * color.a) / (range[1] - range[0]); // @gulafaran
    color.rgb /= max(color.a, 0.001);
    color.rgb = fromLinearRGB(color.rgb, tf);
    color.rgb *= color.a;
    return color;
}

// HyperWM: the HLG OOTF of ITU-R BT.2100 (Lb = 0): scene light (0..1, after the inverse OETF) to display light
// (0..1 of the display's peak), F = Ys^(gamma - 1) * E with the system gamma 1.2 + 0.42 * log10(peak / 1000) for a
// display of `peak` cd/m². Ys uses the BT.2020 luminance weights, HLG's own primaries.
vec3 hlgOOTF(vec3 sceneLinear, float peak) {
    float gamma = 1.2 + 0.42 * log(max(peak, 1.0) / HLG_MAX_LUMINANCE) / log(10.0);
    float ys    = dot(max(sceneLinear, vec3(0.0)), vec3(0.2627, 0.6780, 0.0593));
    if (ys <= 0.0)
        return vec3(0.0);
    return sceneLinear * pow(ys, gamma - 1.0);
}

#if USE_MIRROR
// HyperWM: the display light (cd/m²) of HLG's reference white, the signal 0.75 (ITU-R BT.2408), after the OOTF for
// the display peak range[1] (203 cd/m² at 1000 cd/m², less on a dimmer display), over the source range.
float hlgReferenceWhite(vec2 range) {
    vec3 scene = tfInvHLG(vec3(0.75));
    return toNit(vec4(hlgOOTF(scene, range[1]), 1.0), range).g;
}

// HyperWM: the colour of the unmodified SDR copy (screen sharing), from the premultiplied colour in cd/m² and the
// work buffer's primaries before the output's tone mapping. SDR content goes back to its own encoding, so it is
// captured exactly. HDR content is mapped to SDR with its reference white srcRef at sRGB white, as SDR content's white
// is: levels below reference white keep their ratio to it; above it, sRGB has no headroom, so a highlight is limited
// to white with its hue kept (max(R, G, B) scaled to 1, no channel clips on its own). HLG's reference white is the
// display light of its signal 0.75 for the display peak the OOTF used (hlgReferenceWhite), whatever srcRef says.
// Colours outside the copy's sRGB gamut are clipped to it.
vec4 mirrorColorOf(vec4 color, int srcTF, vec2 srcTFRange, float srcRef) {
    if (srcTF == CM_TRANSFER_FUNCTION_GAMMA22 || srcTF == CM_TRANSFER_FUNCTION_SRGB)
        return fromLinearNit(color, srcTF, srcTFRange);

    float a   = color.a;
    float ref = srcTF == CM_TRANSFER_FUNCTION_HLG ? hlgReferenceWhite(srcTFRange) : (srcRef > 0.0 ? srcRef : HDR_REF_LUMINANCE);
    vec3  rgb = max(color.rgb / max(a, 0.001), vec3(0.0)) / ref;
    float m   = max(max(rgb.r, rgb.g), rgb.b);
    if (m > 1.0)
        rgb /= m;
    return vec4(fromLinearRGB(rgb, CM_TRANSFER_FUNCTION_SRGB) * a, a);
}
#endif

#if USE_TONEMAP
#include "tonemap.glsl"
#endif

#if USE_MIRROR
vec4[2]
#else
vec4
#endif
    doColorManagement(vec4 pixColor, float additionalAlpha, int srcTF, int dstTF, mat3 convertMatrix, vec2 srcTFRange, vec2 dstTFRange, float linearNoise
#if USE_ICC
                      ,
                      texture3D iccLut3D, sampler iccLutSampler, float iccLutSize
#else
#if USE_TONEMAP || USE_SDR_MOD
                       ,
                       mat3 dstxyz
#endif
#if USE_TONEMAP
                       ,
                       float maxLuminance, float dstMaxLuminance, float dstRefLuminance, float srcRefLuminance, int tonemapMode
#endif
#if USE_SDR_MOD
                       ,
                       float sdrSaturation, float sdrBrightnessMultiplier
#endif
#endif
    ) {
    float sourceAlpha = pixColor.a;
    float finalAlpha  = sourceAlpha * additionalAlpha;

    pixColor.rgb /= max(sourceAlpha, 0.001);
    pixColor.rgb = toLinearRGB(pixColor.rgb, srcTF);
    // HyperWM: HLG is scene-referred; the OOTF for the display peak the renderer chose (the top of srcTFRange).
    if (srcTF == CM_TRANSFER_FUNCTION_HLG)
        pixColor.rgb = hlgOOTF(pixColor.rgb, srcTFRange[1]);
    pixColor.rgb += linearNoise;

#if USE_ICC
#if USE_MIRROR
    // The mirror colour is defined here because USE_ICC with USE_MIRROR could not compile otherwise.
    // The ICC path has no nit ranges: the mirror is the source in linear light, encoded as sRGB.
    vec4 mirrorColor = fromLinearNit(vec4(pixColor.rgb * finalAlpha, finalAlpha), CM_TRANSFER_FUNCTION_SRGB, vec2(0.0, 1.0));
#endif
    pixColor.rgb = applyIcc3DLut(pixColor.rgb, iccLut3D, iccLutSampler, iccLutSize);
    pixColor.a   = finalAlpha;
    pixColor.rgb *= pixColor.a;
#else
    pixColor.rgb = convertMatrix * pixColor.rgb;
    if (srcTF != CM_TRANSFER_FUNCTION_LINEAR)
        pixColor = toNit(pixColor, srcTFRange);
    pixColor.a   = finalAlpha;
    pixColor.rgb *= pixColor.a;
#if USE_MIRROR
    // HyperWM: the copy is taken before the output's tone mapping (mirrorColorOf).
#if USE_TONEMAP
    vec4 mirrorColor = mirrorColorOf(pixColor, srcTF, srcTFRange, srcRefLuminance);
#else
    vec4 mirrorColor = mirrorColorOf(pixColor, srcTF, srcTFRange, HDR_REF_LUMINANCE);
#endif
#endif
#if USE_TONEMAP
    pixColor = tonemap(pixColor, dstxyz, maxLuminance, dstMaxLuminance, dstRefLuminance, srcRefLuminance, tonemapMode, dstTF);
#endif
    pixColor = fromLinearNit(pixColor, dstTF, dstTFRange);
#if USE_SDR_MOD
    pixColor = saturate(pixColor, dstxyz, sdrSaturation);
    pixColor.rgb *= sdrBrightnessMultiplier;
#endif
#endif

#if USE_MIRROR
    vec4[2] pixColors;
    pixColors[0] = pixColor;
    pixColors[1] = mirrorColor;
    return pixColors;
#else
    return pixColor;
#endif
}

#endif
