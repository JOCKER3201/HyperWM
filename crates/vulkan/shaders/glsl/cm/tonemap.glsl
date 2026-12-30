// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The Rust counterpart is cm::tonemap in crates/vulkan/src/cm.rs.
//
// No GL_ARB_shading_language_include preamble: `cargo xtask shaders` resolves the includes.
// Include guard: cm_helpers.glsl includes this file.
#ifndef TONEMAP_GLSL
#define TONEMAP_GLSL
#include "constants.h"

const mat3 BT2020toLMS = mat3( //
    0.3592, -0.1922, 0.0070,   //
    0.6976, 1.1004, 0.0749,    //
    -0.0358, 0.0755, 0.8434    //
);
//const mat3 LMStoBT2020 = inverse(BT2020toLMS);
const mat3 LMStoBT2020 = mat3(                                                //
    2.0701800566956135096, 0.36498825003265747974, -0.049595542238932107896,  //
    -1.3264568761030210255, 0.68046736285223514102, -0.049421161186757487412, //
    0.20661600684785517081, -0.045421753075853231409, 1.1879959417328034394   //
);

// const mat3 ICtCpPQ = transpose(mat3(
//     2048.0, 2048.0, 0.0,
//     6610.0, -13613.0, 7003.0,
//     17933.0, -17390.0, -543.0
// ) / 4096.0);
const mat3 ICtCpPQ = mat3(                //
    0.5, 1.61376953125, 4.378173828125,   //
    0.5, -3.323486328125, -4.24560546875, //
    0.0, 1.709716796875, -0.132568359375  //
);
//const mat3 ICtCpPQInv = inverse(ICtCpPQ);
const mat3 ICtCpPQInv = mat3(                                                //
    1.0, 1.0, 1.0,                                                           //
    0.0086090370379327566, -0.0086090370379327566, 0.560031335710679118,     //
    0.11102962500302595656, -0.11102962500302595656, -0.32062717498731885185 //
);

// unused for now
// const mat3 ICtCpHLG = transpose(mat3(
//     2048.0, 2048.0, 0.0,
//     3625.0, -7465.0, 3840.0,
//     9500.0, -9212.0, -288.0
// ) / 4096.0);
// const mat3 ICtCpHLGInv = inverse(ICtCpHLG);

// HyperWM: the PQ encoding of an absolute luminance (cd/m²).
float pqFromNits(float nits) {
    return tfPQ(vec3(nits / HDR_MAX_LUMINANCE)).x;
}

// HyperWM: the EETF of ITU-R BT.2390 (section 5.4) on a PQ-encoded value e, from a source whose peak is srcPeakPQ to
// a target whose peak is dstPeakPQ (both PQ-encoded), with black at 0 (no black-level lift). Below the knee
// KS = 1.5 * dstPeak / srcPeak - 0.5 (in PQ, relative to the source peak) the value is unchanged; above it a Hermite
// spline takes the source peak to the target peak. Values above the source peak map to the target peak. The spline's
// start slope is limited to 3 * (secant) so that the curve stays monotonic when the target is below a third of the
// source in PQ (KS would be negative there; BT.2390 does not define that case).
float eetfBT2390(float e, float srcPeakPQ, float dstPeakPQ) {
    if (srcPeakPQ <= dstPeakPQ || srcPeakPQ <= 0.0)
        return e;
    float e1     = clamp(e / srcPeakPQ, 0.0, 1.0);
    float maxLum = dstPeakPQ / srcPeakPQ;
    float ks     = max(1.5 * maxLum - 0.5, 0.0);
    if (e1 <= ks)
        return e1 * srcPeakPQ;
    float t     = (e1 - ks) / (1.0 - ks);
    float t2    = t * t;
    float t3    = t2 * t;
    float slope = min(1.0 - ks, 3.0 * (maxLum - ks));
    float e2    = (2.0 * t3 - 3.0 * t2 + 1.0) * ks + (t3 - 2.0 * t2 + t) * slope + (-2.0 * t3 + 3.0 * t2) * maxLum;
    return e2 * srcPeakPQ;
}

// HyperWM: whether the target keeps values outside [0, 1] (the scRGB-like work buffer of an HDR output). Such a
// target is not clamped here: colours outside its primaries stay negative until the final encode clamps them in the
// output's own primaries.
bool tonemapTargetIsExtended(int dstTF) {
    return dstTF == CM_TRANSFER_FUNCTION_EXT_LINEAR || dstTF == CM_TRANSFER_FUNCTION_LINEAR || dstTF == CM_TRANSFER_FUNCTION_EXT_SRGB ||
        dstTF == CM_TRANSFER_FUNCTION_XVYCC;
}

// `color` is premultiplied, in cd/m² and the target's primaries (dstXYZ: their primaries-to-XYZ matrix). The curve
// works on the straight colour (HyperWM: un-premultiplied around it) and changes the intensity I of ICtCp only, so
// the hue is kept. maxLuminance is the content peak relative to the target's reference white; CM_TONEMAP_BT2390
// scales the colour by dstRefLuminance / srcRefLuminance first, so that the source's reference white lands on the
// target's.
vec4 tonemap(vec4 color, mat3 dstXYZ, float maxLuminance, float dstMaxLuminance, float dstRefLuminance, float srcRefLuminance, int tonemapMode, int dstTF) {
    float alpha    = color[3];
    vec3  rgb      = color.rgb / max(alpha, 0.001);
    bool  extended = tonemapTargetIsExtended(dstTF);
#if !USE_ALT_TONEMAP
    if (tonemapMode == CM_TONEMAP_BT2390 && srcRefLuminance > 0.0)
        rgb *= dstRefLuminance / srcRefLuminance;
#endif

    if (maxLuminance < dstMaxLuminance * 1.01 || tonemapMode == CM_TONEMAP_CLAMP) {
        // Clamp mode limits every channel to the target's peak; on an extended target negative values are kept.
        if (tonemapMode == CM_TONEMAP_CLAMP || !extended)
            rgb = min(rgb, vec3(dstMaxLuminance));
        if (!extended)
            rgb = max(rgb, vec3(0.0));
        return vec4(rgb * alpha, alpha);
    }

    mat3  toLMS   = BT2020toLMS * dstXYZ;
    mat3  fromLMS = inverse(dstXYZ) * LMStoBT2020;

    vec3  lms   = fromLinear(vec4((toLMS * rgb) / HDR_MAX_LUMINANCE, 1.0), CM_TRANSFER_FUNCTION_ST2084_PQ).rgb;
    vec3  ICtCp = ICtCpPQ * lms;

#if USE_ALT_TONEMAP
    float E         = pow(clamp(ICtCp[0], 0.0, 1.0), PQ_INV_M2);
    float luminance = pow((max(E - PQ_C1, 0.0)) / (PQ_C2 - PQ_C3 * E), PQ_INV_M1) * HDR_MAX_LUMINANCE;

    // suggested by LionHeartP
    float newLuminance = luminance;
    float kneeRatio    = clamp(dstMaxLuminance / maxLuminance, 0.5, 0.85);
    float knee         = dstMaxLuminance * kneeRatio;
    if (luminance > knee) {
        float kneeAlpha = (maxLuminance - dstMaxLuminance) / ((maxLuminance - knee) * (dstMaxLuminance - knee));
        newLuminance    = knee + (luminance - knee) / (1.0 + kneeAlpha * (luminance - knee));
    }

    E        = pow(clamp(newLuminance / HDR_MAX_LUMINANCE, 0.0, 1.0), PQ_M1);
    ICtCp[0] = pow((PQ_C1 + PQ_C2 * E) / (1.0 + PQ_C3 * E), PQ_M2);
#else
    if (tonemapMode == CM_TONEMAP_BT2390) {
        // HyperWM: BT.2390 on I (already PQ), and Ct, Cp scaled by min(I1 / I2, I2 / I1) as BT.2390 section 5.4.1
        // suggests, which keeps their ratio (the hue).
        float i1 = clamp(ICtCp[0], 0.0, 1.0);
        float i2 = eetfBT2390(i1, pqFromNits(maxLuminance), pqFromNits(dstMaxLuminance));
        if (i1 > 0.0 && i2 > 0.0)
            ICtCp.yz *= min(i1 / i2, i2 / i1);
        ICtCp[0] = i2;
    } else {
        float E         = pow(clamp(ICtCp[0], 0.0, 1.0), PQ_INV_M2);
        float luminance = pow((max(E - PQ_C1, 0.0)) / (PQ_C2 - PQ_C3 * E), PQ_INV_M1) * HDR_MAX_LUMINANCE;

        float luminanceRatio = max(luminance / dstRefLuminance, 0.0);
        float srcScale       = maxLuminance / dstRefLuminance;
        float dstScale       = dstMaxLuminance / dstRefLuminance;
        float v              = (dstScale * (1.0 + srcScale) - srcScale) / pow(srcScale, 2.0);
        float newLuminance   = (luminanceRatio * (1.0 + luminanceRatio * v) / (1.0 + luminanceRatio)) * dstRefLuminance;

        E        = pow(clamp(newLuminance / HDR_MAX_LUMINANCE, 0.0, 1.0), PQ_M1);
        ICtCp[0] = pow((PQ_C1 + PQ_C2 * E) / (1.0 + PQ_C3 * E), PQ_M2);
    }
#endif

    rgb = fromLMS * toLinear(vec4(ICtCpPQInv * ICtCp, 1.0), CM_TRANSFER_FUNCTION_ST2084_PQ).rgb * HDR_MAX_LUMINANCE;

    if (!extended) {
        // HyperWM: clamped in the target's primaries with the hue kept: negative channels (outside the target's
        // gamut) go to 0, then a colour whose brightest channel exceeds the target's peak is scaled down as a whole.
        rgb             = max(rgb, vec3(0.0));
        float brightest = max(max(rgb.r, rgb.g), rgb.b);
        if (brightest > dstMaxLuminance)
            rgb *= dstMaxLuminance / brightest;
    }
    return vec4(rgb * alpha, alpha);
}
#endif
