#version 450
// HyperWM: samples a texture and colour-manages it as a surface shader
// does with USE_CM, USE_TONEMAP and USE_SDR_MOD (the source and target transfer functions come from the
// uniform block instead of SOURCE_TF/TARGET_TF), for the render-pass test in crates/vulkan/tests/interop.rs.
#define USE_TONEMAP     1
#define USE_ALT_TONEMAP 0
#define USE_SDR_MOD     1
#define USE_ICC         0
#define USE_MIRROR      0
#include "CM.glsl"

layout(set = 0, binding = 1) uniform texture2D tex;
layout(set = 0, binding = 2) uniform sampler texSampler;

layout(push_constant) uniform CmPassPush {
    float alpha;
} pc;

layout(location = 0) in vec2 v_texcoord;
layout(location = 0) out vec4 fragColor;

void main() {
    vec4 pixColor = texture(sampler2D(tex, texSampler), v_texcoord);
    fragColor     = doColorManagement(pixColor, pc.alpha, sourceTF, targetTF, convertMatrix, srcTFRange, dstTFRange, 0.0, targetPrimariesXYZ, maxLuminance,
                                      dstMaxLuminance, dstRefLuminance, srcRefLuminance, tonemapMode, sdrSaturation, sdrBrightnessMultiplier);
}
