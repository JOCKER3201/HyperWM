// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The renderer computes these matrices on the CPU and uploads the result;
// HyperWM also offers them as GLSL for shaders that convert between primaries themselves. The Rust
// counterparts are cm::Primaries::to_xyz, cm::Primaries::convert_matrix and cm::adapt_white.
// GLSL matrices are column-major: primariesToXYZ(...) * rgb is XYZ.
#ifndef PRIMARIES_GLSL
#define PRIMARIES_GLSL
#include "cm_helpers.glsl"

const mat3 Bradford = mat3(    //
    0.8951, -0.7502, 0.0389,   //
    0.2664, 1.7135, -0.0685,   //
    -0.1614, 0.0367, 1.0296    //
);

// RGB with primaries red, green, blue and white point white to XYZ.
mat3 primariesToXYZ(vec2 red, vec2 green, vec2 blue, vec2 white) {
    vec3 r = xy2xyz(red);
    vec3 g = xy2xyz(green);
    vec3 b = xy2xyz(blue);
    vec3 w = xy2xyz(white);

    vec3 s = inverse(mat3(r, g, b)) * w;

    return mat3(s.x * r, s.y * g, s.z * b);
}

// The Bradford chromatic adaptation from white src to white dst.
mat3 adaptWhite(vec2 src, vec2 dst) {
    if (src == dst)
        return mat3(1.0);

    vec3 factors = (Bradford * xy2xyz(dst)) / (Bradford * xy2xyz(src));

    return inverse(Bradford) * mat3(factors.x, 0.0, 0.0, 0.0, factors.y, 0.0, 0.0, 0.0, factors.z) * Bradford;
}

// RGB with the source primaries to RGB with the destination primaries.
mat3 primariesConvertMatrix(vec2 srcRed, vec2 srcGreen, vec2 srcBlue, vec2 srcWhite, vec2 dstRed, vec2 dstGreen, vec2 dstBlue, vec2 dstWhite) {
    return inverse(primariesToXYZ(dstRed, dstGreen, dstBlue, dstWhite)) * adaptWhite(srcWhite, dstWhite) * primariesToXYZ(srcRed, srcGreen, srcBlue, srcWhite);
}
#endif
