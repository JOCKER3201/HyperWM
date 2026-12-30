#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Variant: no colour management. Shared code: heatshimmerfinish_frag.glsl.
#define USE_CM          0
#define USE_TONEMAP     0
#define USE_ALT_TONEMAP 0
#define USE_SDR_MOD     0
#define USE_ICC         0
#define USE_MIRROR      0
#include "heatshimmerfinish_frag.glsl"
