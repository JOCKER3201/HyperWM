// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of surface/surface{cm}{_mirror}.frag, which define the colour-management level (USE_CM, USE_TONEMAP,
// USE_ALT_TONEMAP, USE_SDR_MOD, USE_ICC) and USE_MIRROR before including this file.
//
// Only the colour-management level and MIRROR are compile-time. USE_RGBA, USE_DISCARD, USE_TINT, USE_ROUNDING,
// USE_BLUR, USE_BLUR_MATTE, USE_BLUR_ALPHA_MASK, USE_BLUR_PROPORTIONAL and USE_MOTION_BLUR are the SURFACE_*
// bits of SurfaceParams.flags (common/layouts.glsl); `bool discardOpaque/discardAlpha` are the SURFACE_DISCARD_*
// bits and `discardAlphaValue` is SurfaceParams.tint.a. The block holds `uvSize`, `uvOffset`, `blurAlpha`,
// `alpha`, `radius`, `roundingPower`, `topLeft`, `fullSize` and the motion blur's boxes under those names.
// the draw always binds TEX1 (blurredBG) and TEX2 (blurAlphaMatte), with a dummy texture when the flags that
// read them are off (a descriptor of a declared binding must be valid).
// `sourceTF`, `targetTF` and `targetPrimariesXYZ` are CmUniforms members, so one module serves every transfer
// function pair.
// `blurredBG` and `blurAlphaMatte` are read through the auxiliary sampler (linear, clamp to edge: the filter and
// wrap of a texture that has not been given others), `tex` through the main sampler.
// the blur composition is one function for both colours; `float t` is declared once (declaring it
// twice in one scope, as MIRROR with BLUR and BLUR_PROPORTIONAL would, cannot compile). The mirror's proportional
// term uses the mirror colour's own alpha, not `pixColor.a`, which the blur composition has already changed.
// xtask expands includes textually and once per shader, whatever the `#if` around them: nothing but CM.glsl is
// included conditionally, and CM.glsl is included last.
// SURFACE_STRAIGHT_ALPHA (HyperWM) premultiplies a texture whose colour is not premultiplied (an image of the
// embedded shell); with motion blur the averaged sample is premultiplied.
#define LAYOUT_SURFACE
#include "common/layouts.glsl"
#include "rounding.glsl"
#include "motion_blur.glsl"
#if USE_CM
#include "cm/CM.glsl"
#endif

layout(location = 0) in vec2 v_texcoord;

layout(set = DRAW_SET, binding = DRAW_TEX0_BINDING) uniform texture2D tex;
layout(set = DRAW_SET, binding = DRAW_TEX1_BINDING) uniform texture2D blurredBG;
layout(set = DRAW_SET, binding = DRAW_TEX2_BINDING) uniform texture2D blurAlphaMatte;
layout(set = DRAW_SET, binding = DRAW_SAMPLER_BINDING) uniform sampler texSampler;
layout(set = DRAW_SET, binding = DRAW_AUX_SAMPLER_BINDING) uniform sampler auxSampler;

layout(location = 0) out vec4 fragColor;
#if USE_MIRROR
layout(location = 1) out vec4 mirrorColor;
#endif

// The blurred background composited behind `color` (premultiplied, "over"). `mirror` selects the mirror colour's
// variant of the transformed-window case: it is cleared where the main colour is discarded.
vec4 composeBlur(vec4 color, vec2 blurUV, float blurAlphaMask, bool mirror) {
    bool discardAlpha = (flags & SURFACE_DISCARD_ALPHA) != 0;
    float discardAlphaValue = tint.a;
    float pixBlurAlphaMask;

    if ((flags & SURFACE_BLUR_MATTE) != 0) {
        pixBlurAlphaMask = blurAlphaMask * blurAlpha;
        if (discardAlpha && color.a <= discardAlphaValue)
            pixBlurAlphaMask = 0.0;
    } else {
        if ((flags & SURFACE_BLUR_ALPHA_MASK) != 0 && color.a <= 0.0) {
            if (mirror)
                return vec4(0.0);
            discard;
        }
        pixBlurAlphaMask = discardAlpha && (color.a <= discardAlphaValue) ? 0.0 : 1.0;
    }

    vec4  blurredPixColor = texture(sampler2D(blurredBG, auxSampler), blurUV);
    float blurredPixAlpha = 1.0;
    if ((flags & SURFACE_BLUR_PROPORTIONAL) != 0) {
        float t         = 1.0 - color.a;
        blurredPixAlpha = 1.0 - t * t * t;
    }
    float pixBlurBgAlpha = (1.0 - color.a) * pixBlurAlphaMask * blurredPixAlpha;
    return color + blurredPixColor * pixBlurBgAlpha;
}

void main() {
    bool useRGBA       = (flags & SURFACE_RGBA) != 0;
    bool useBlur       = (flags & SURFACE_BLUR) != 0;
    bool useMotionBlur = (flags & SURFACE_MOTION_BLUR) != 0;
    bool useRounding   = (flags & SURFACE_ROUNDING) != 0 && !useMotionBlur;

    vec4  pixColor;
    float blurAlphaMask = 1.0;
    if (useMotionBlur) {
        pixColor = motionBlurSample(tex, texSampler, motionPrevBox, motionCurrBox, motionSourceBox, motionSourceTexOrigin, motionSourceTexSize, motionSamples, useRGBA);
        if (useBlur && (flags & SURFACE_BLUR_MATTE) != 0)
            blurAlphaMask =
                clamp(motionBlurSample(blurAlphaMatte, auxSampler, motionPrevBox, motionCurrBox, motionSourceBox, motionSourceTexOrigin, motionSourceTexSize, motionSamples, true).r, 0.0, 1.0);
    } else {
        pixColor = texture(sampler2D(tex, texSampler), v_texcoord);
        if (!useRGBA)
            pixColor = vec4(pixColor.rgb, 1.0);
        if (useBlur && (flags & SURFACE_BLUR_MATTE) != 0)
            blurAlphaMask = clamp(texture(sampler2D(blurAlphaMatte, auxSampler), v_texcoord).r, 0.0, 1.0);
    }

    // A straight-alpha texture is premultiplied here, so that everything below sees the premultiplied colour
    // that compositor textures normally have.
    if ((flags & SURFACE_STRAIGHT_ALPHA) != 0)
        pixColor.rgb *= pixColor.a;

    if (!useBlur) {
        if ((flags & SURFACE_DISCARD_OPAQUE) != 0 && pixColor.a * alpha == 1.0)
            discard;

        if ((flags & SURFACE_DISCARD_ALPHA) != 0 && pixColor.a <= tint.a)
            discard;
    }

#if USE_CM
#if USE_MIRROR
    vec4[2] pixColors =
#else
    pixColor =
#endif
        doColorManagement(pixColor, alpha, sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange, 0.0
#if USE_ICC
                          ,
                          iccLut3D, iccLutSampler, iccLutSize
#else
#if USE_TONEMAP || USE_SDR_MOD
                          ,
                          targetPrimariesXYZ
#endif
#if USE_TONEMAP
                          ,
                          maxLuminance, dstMaxLuminance, dstRefLuminance, srcRefLuminance, tonemapMode
#endif
#if USE_SDR_MOD
                          ,
                          sdrSaturation, sdrBrightnessMultiplier
#endif
#endif
        );
#endif
#if USE_MIRROR
#if USE_CM
    pixColor    = pixColors[0];
    mirrorColor = pixColors[1];
#else
    mirrorColor = pixColor;
#endif
#endif

    if ((flags & SURFACE_TINT) != 0)
        pixColor.rgb = pixColor.rgb * tint.rgb;

    if (useRounding)
        pixColor = rounding(pixColor, radius, roundingPower, topLeft, fullSize);
#if !USE_CM
    pixColor *= alpha;
#endif

    vec2 blurUV = vec2(0.0);
    if (useBlur) {
        if (useMotionBlur)
            blurUV = gl_FragCoord.xy / vec2(textureSize(blurredBG, 0));
        else
            blurUV = v_texcoord * uvSize + uvOffset;
        pixColor = composeBlur(pixColor, blurUV, blurAlphaMask, false);
    }

    fragColor = pixColor;
#if USE_MIRROR
    if ((flags & SURFACE_TINT) != 0)
        mirrorColor.rgb = mirrorColor.rgb * tint.rgb;

    if (useRounding)
        mirrorColor = rounding(mirrorColor, radius, roundingPower, topLeft, fullSize);
#if !USE_CM
    mirrorColor *= alpha;
#endif
    if (useBlur)
        mirrorColor = composeBlur(mirrorColor, blurUV, blurAlphaMask, true);
#endif
}
