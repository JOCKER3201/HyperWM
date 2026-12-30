#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Variant: no colour management, second colour attachment (MIRROR). Shared code: inner_glow_frag.glsl.
#define USE_CM          0
#define USE_TONEMAP     0
#define USE_ALT_TONEMAP 0
#define USE_SDR_MOD     0
#define USE_ICC         0
#define USE_MIRROR      1
#include "inner_glow_frag.glsl"
