// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The body of quad.frag and quad_mirror.frag, which define USE_MIRROR (0 or 1) before including this file.
//
// USE_ROUNDING is the run-time flag QUAD_ROUNDING of QuadParams.flags (common/layouts.glsl); `radius`,
// `roundingPower`, `topLeft`, `fullSize` and `colorSRGB` are members of that block.
// `v_color` (the vertex shader's push-constant colour) is at location 1, `v_texcoord` is not read.
#define LAYOUT_QUAD
#include "common/layouts.glsl"
#include "rounding.glsl"

layout(location = 1) in vec4 v_color;

layout(location = 0) out vec4 fragColor;
#if USE_MIRROR
layout(location = 1) out vec4 mirrorColor;
#endif
void main() {
    vec4 pixColor = v_color;

    bool useRounding = (flags & QUAD_ROUNDING) != 0;
    if (useRounding)
        pixColor = rounding(pixColor, radius, roundingPower, topLeft, fullSize);

    fragColor = pixColor;
#if USE_MIRROR
    if (useRounding)
        mirrorColor = rounding(colorSRGB, radius, roundingPower, topLeft, fullSize);
    else
        mirrorColor = colorSRGB;
#endif
}
