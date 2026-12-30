// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The SPIR-V is compiled ahead of time (cargo xtask shaders), so a variant defines the switches it needs
// before its first include and every switch below is only a default (#ifndef).
//
// 1 assumes that a shader either supports this feature or doesn't use any code supporting it
// 0 assumes that shader uses some code supporting the feature but will never have this feature enabled
#ifndef DEFINES_H
#define DEFINES_H
#ifndef USE_RGBA
#define USE_RGBA 1
#endif
#ifndef USE_DISCARD
#define USE_DISCARD 1
#endif
#ifndef USE_TINT
#define USE_TINT 1
#endif
#ifndef USE_ROUNDING
#define USE_ROUNDING 1
#endif
#ifndef USE_CM
#define USE_CM 1
#endif
#ifndef USE_TONEMAP
#define USE_TONEMAP 1
#endif
#ifndef USE_ALT_TONEMAP
#define USE_ALT_TONEMAP 0
#endif
#ifndef USE_SDR_MOD
#define USE_SDR_MOD 1
#endif
#ifndef USE_BLUR
#define USE_BLUR 1
#endif
#ifndef USE_ICC
#define USE_ICC 0
#endif
#ifndef USE_MIRROR
#define USE_MIRROR 0
#endif
#ifndef USE_BLUR_MATTE
#define USE_BLUR_MATTE 0
#endif
#ifndef SOURCE_TF
#define SOURCE_TF 9 // eTransferFunction, compiled in per variant. 9 is CM_TRANSFER_FUNCTION_SRGB
#endif
#ifndef TARGET_TF
#define TARGET_TF 9
#endif
#endif
