// HyperWM: the body of the cm_check*.comp test shaders, which evaluate the
// colour-management helpers of this directory on a buffer of inputs so that
// crates/vulkan/tests/interop.rs can compare them with the Rust counterparts in crates/vulkan/src/cm.rs.
// A including shader defines its USE_* switches first.
#ifndef CM_CHECK_BODY_GLSL
#define CM_CHECK_BODY_GLSL
#include "CM.glsl"
#include "gain.glsl"
#include "primaries.glsl"

layout(local_size_x = 64) in;

layout(std430, set = 0, binding = 3) readonly buffer CmCheckInputs {
    vec4 inputs[];
};
layout(std430, set = 0, binding = 4) buffer CmCheckOutputs {
    vec4 outputs[];
};

// mode: 0 toLinearRGB, 1 fromLinearRGB, 2 toLinear, 3 fromLinear, 4 fromLinearNit (dstTFRange),
// 5 tonemap (targetTF decides whether the target is extended), 6 doColorManagement (additionalAlpha = param), 7 gain (k = param), 8 saturate (param),
// 9 primaries: output 0..2 the columns of primariesToXYZ(inputs[0].xy, inputs[0].zw, inputs[1].xy, inputs[1].zw),
// 3..5 the columns of primariesConvertMatrix from those primaries to (inputs[2].xy, inputs[2].zw, inputs[3].xy, inputs[3].zw),
// 6..8 the columns of adaptWhite(inputs[1].zw, inputs[3].zw), 9 xy2xyz(inputs[0].xy).
layout(push_constant) uniform CmCheckPush {
    int   mode;
    int   tf;
    float param;
    int   count;
} pc;

vec4 cmCheckPrimaries(uint i) {
    mat3 toXYZ   = primariesToXYZ(inputs[0].xy, inputs[0].zw, inputs[1].xy, inputs[1].zw);
    mat3 convert = primariesConvertMatrix(inputs[0].xy, inputs[0].zw, inputs[1].xy, inputs[1].zw, inputs[2].xy, inputs[2].zw, inputs[3].xy, inputs[3].zw);
    mat3 adapt   = adaptWhite(inputs[1].zw, inputs[3].zw);
    if (i < 3u)
        return vec4(toXYZ[i], 0.0);
    if (i < 6u)
        return vec4(convert[i - 3u], 0.0);
    if (i < 9u)
        return vec4(adapt[i - 6u], 0.0);
    return vec4(xy2xyz(inputs[0].xy), 0.0);
}

vec4 cmCheckColorManagement(vec4 c) {
#if USE_ICC
    return doColorManagement(c, pc.param, sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange, 0.0, iccLut3D, iccLutSampler, iccLutSize);
#elif USE_MIRROR
    vec4 colors[2] = doColorManagement(c, pc.param, sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange, 0.0, targetPrimariesXYZ, maxLuminance,
                                       dstMaxLuminance, dstRefLuminance, srcRefLuminance, tonemapMode, sdrSaturation, sdrBrightnessMultiplier);
    // The mirror colour goes to the second half of the output buffer.
    outputs[gl_GlobalInvocationID.x + uint(pc.count)] = colors[1];
    return colors[0];
#else
    return doColorManagement(c, pc.param, sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange, 0.0, targetPrimariesXYZ, maxLuminance, dstMaxLuminance,
                             dstRefLuminance, srcRefLuminance, tonemapMode, sdrSaturation, sdrBrightnessMultiplier);
#endif
}

void main() {
    uint i = gl_GlobalInvocationID.x;
    if (i >= uint(pc.count))
        return;
    vec4 c = inputs[i];
    vec4 r = c;
    if (pc.mode == 0)
        r = vec4(toLinearRGB(c.rgb, pc.tf), c.a);
    else if (pc.mode == 1)
        r = vec4(fromLinearRGB(c.rgb, pc.tf), c.a);
    else if (pc.mode == 2)
        r = toLinear(c, pc.tf);
    else if (pc.mode == 3)
        r = fromLinear(c, pc.tf);
    else if (pc.mode == 4)
        r = fromLinearNit(c, pc.tf, dstTFRange);
#if USE_TONEMAP
    else if (pc.mode == 5)
        r = tonemap(c, targetPrimariesXYZ, maxLuminance, dstMaxLuminance, dstRefLuminance, srcRefLuminance, tonemapMode, targetTF);
#endif
    else if (pc.mode == 6)
        r = cmCheckColorManagement(c);
    else if (pc.mode == 7)
        r = vec4(gain(c.rgb, pc.param), c.a);
#if USE_SDR_MOD
    else if (pc.mode == 8)
        r = saturate(c, targetPrimariesXYZ, pc.param);
#endif
    else if (pc.mode == 9)
        r = cmCheckPrimaries(i);
    outputs[i] = r;
}
#endif
