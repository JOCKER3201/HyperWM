#version 450
// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Variant: colour management with the alternative tone mapping and the SDR modification, second colour attachment (MIRROR). Shared code: surface_frag.glsl.
#define USE_CM          1
#define USE_TONEMAP     1
#define USE_ALT_TONEMAP 1
#define USE_SDR_MOD     1
#define USE_ICC         0
#define USE_MIRROR      1
#include "surface_frag.glsl"
