// Pixel format fourcc codes, format modifiers and their names.
//
// The constants restate the kernel uapi header include/uapi/drm/drm_fourcc.h
// of Linux 7.3.4 (MIT, see LICENSES/linux-drm-uapi-MIT.txt). The naming
// functions follow libdrm's drmGetFormatName, drmGetFormatModifierName and
// drmGetFormatModifierVendor (MIT, see LICENSES/libdrm-MIT.txt).

/// `fourcc_code(a, b, c, d)`.
pub const fn fourcc_code(a: u8, b: u8, c: u8, d: u8) -> u32 {
    (a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
}

/// `DRM_FORMAT_BIG_ENDIAN`.
pub const DRM_FORMAT_BIG_ENDIAN: u32 = 1 << 31;

pub const DRM_FORMAT_MOD_VENDOR_NONE: u8 = 0;
pub const DRM_FORMAT_MOD_VENDOR_INTEL: u8 = 0x01;
pub const DRM_FORMAT_MOD_VENDOR_AMD: u8 = 0x02;
pub const DRM_FORMAT_MOD_VENDOR_NVIDIA: u8 = 0x03;
pub const DRM_FORMAT_MOD_VENDOR_SAMSUNG: u8 = 0x04;
pub const DRM_FORMAT_MOD_VENDOR_QCOM: u8 = 0x05;
pub const DRM_FORMAT_MOD_VENDOR_VIVANTE: u8 = 0x06;
pub const DRM_FORMAT_MOD_VENDOR_BROADCOM: u8 = 0x07;
pub const DRM_FORMAT_MOD_VENDOR_ARM: u8 = 0x08;
pub const DRM_FORMAT_MOD_VENDOR_ALLWINNER: u8 = 0x09;
pub const DRM_FORMAT_MOD_VENDOR_AMLOGIC: u8 = 0x0a;
pub const DRM_FORMAT_MOD_VENDOR_MTK: u8 = 0x0b;
pub const DRM_FORMAT_MOD_VENDOR_APPLE: u8 = 0x0c;

/// `DRM_FORMAT_RESERVED`.
pub const DRM_FORMAT_RESERVED: u64 = (1u64 << 56) - 1;

/// `fourcc_mod_code(vendor, val)`.
pub const fn fourcc_mod_code(vendor: u8, val: u64) -> u64 {
    ((vendor as u64) << 56) | (val & 0x00ff_ffff_ffff_ffff)
}

/// `fourcc_mod_get_vendor(modifier)`.
pub const fn fourcc_mod_get_vendor(modifier: u64) -> u8 {
    (modifier >> 56) as u8
}

/// `fourcc_mod_get_code(modifier)`.
pub const fn fourcc_mod_get_code(modifier: u64) -> u64 {
    modifier & 0x00ff_ffff_ffff_ffff
}

/// `DRM_FORMAT_MOD_INVALID`.
pub const DRM_FORMAT_MOD_INVALID: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_NONE, DRM_FORMAT_RESERVED);
/// `DRM_FORMAT_MOD_LINEAR`.
pub const DRM_FORMAT_MOD_LINEAR: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_NONE, 0);

pub const DRM_FORMAT_INVALID: u32 = 0;
pub const DRM_FORMAT_C1: u32 = fourcc_code(b'C', b'1', b' ', b' ');
pub const DRM_FORMAT_C2: u32 = fourcc_code(b'C', b'2', b' ', b' ');
pub const DRM_FORMAT_C4: u32 = fourcc_code(b'C', b'4', b' ', b' ');
pub const DRM_FORMAT_C8: u32 = fourcc_code(b'C', b'8', b' ', b' ');
pub const DRM_FORMAT_D1: u32 = fourcc_code(b'D', b'1', b' ', b' ');
pub const DRM_FORMAT_D2: u32 = fourcc_code(b'D', b'2', b' ', b' ');
pub const DRM_FORMAT_D4: u32 = fourcc_code(b'D', b'4', b' ', b' ');
pub const DRM_FORMAT_D8: u32 = fourcc_code(b'D', b'8', b' ', b' ');
pub const DRM_FORMAT_R1: u32 = fourcc_code(b'R', b'1', b' ', b' ');
pub const DRM_FORMAT_R2: u32 = fourcc_code(b'R', b'2', b' ', b' ');
pub const DRM_FORMAT_R4: u32 = fourcc_code(b'R', b'4', b' ', b' ');
pub const DRM_FORMAT_R8: u32 = fourcc_code(b'R', b'8', b' ', b' ');
pub const DRM_FORMAT_R10: u32 = fourcc_code(b'R', b'1', b'0', b' ');
pub const DRM_FORMAT_R12: u32 = fourcc_code(b'R', b'1', b'2', b' ');
pub const DRM_FORMAT_R16: u32 = fourcc_code(b'R', b'1', b'6', b' ');
pub const DRM_FORMAT_RG88: u32 = fourcc_code(b'R', b'G', b'8', b'8');
pub const DRM_FORMAT_GR88: u32 = fourcc_code(b'G', b'R', b'8', b'8');
pub const DRM_FORMAT_RG1616: u32 = fourcc_code(b'R', b'G', b'3', b'2');
pub const DRM_FORMAT_GR1616: u32 = fourcc_code(b'G', b'R', b'3', b'2');
pub const DRM_FORMAT_RGB332: u32 = fourcc_code(b'R', b'G', b'B', b'8');
pub const DRM_FORMAT_BGR233: u32 = fourcc_code(b'B', b'G', b'R', b'8');
pub const DRM_FORMAT_XRGB4444: u32 = fourcc_code(b'X', b'R', b'1', b'2');
pub const DRM_FORMAT_XBGR4444: u32 = fourcc_code(b'X', b'B', b'1', b'2');
pub const DRM_FORMAT_RGBX4444: u32 = fourcc_code(b'R', b'X', b'1', b'2');
pub const DRM_FORMAT_BGRX4444: u32 = fourcc_code(b'B', b'X', b'1', b'2');
pub const DRM_FORMAT_ARGB4444: u32 = fourcc_code(b'A', b'R', b'1', b'2');
pub const DRM_FORMAT_ABGR4444: u32 = fourcc_code(b'A', b'B', b'1', b'2');
pub const DRM_FORMAT_RGBA4444: u32 = fourcc_code(b'R', b'A', b'1', b'2');
pub const DRM_FORMAT_BGRA4444: u32 = fourcc_code(b'B', b'A', b'1', b'2');
pub const DRM_FORMAT_XRGB1555: u32 = fourcc_code(b'X', b'R', b'1', b'5');
pub const DRM_FORMAT_XBGR1555: u32 = fourcc_code(b'X', b'B', b'1', b'5');
pub const DRM_FORMAT_RGBX5551: u32 = fourcc_code(b'R', b'X', b'1', b'5');
pub const DRM_FORMAT_BGRX5551: u32 = fourcc_code(b'B', b'X', b'1', b'5');
pub const DRM_FORMAT_ARGB1555: u32 = fourcc_code(b'A', b'R', b'1', b'5');
pub const DRM_FORMAT_ABGR1555: u32 = fourcc_code(b'A', b'B', b'1', b'5');
pub const DRM_FORMAT_RGBA5551: u32 = fourcc_code(b'R', b'A', b'1', b'5');
pub const DRM_FORMAT_BGRA5551: u32 = fourcc_code(b'B', b'A', b'1', b'5');
pub const DRM_FORMAT_RGB565: u32 = fourcc_code(b'R', b'G', b'1', b'6');
pub const DRM_FORMAT_BGR565: u32 = fourcc_code(b'B', b'G', b'1', b'6');
pub const DRM_FORMAT_RGB888: u32 = fourcc_code(b'R', b'G', b'2', b'4');
pub const DRM_FORMAT_BGR888: u32 = fourcc_code(b'B', b'G', b'2', b'4');
pub const DRM_FORMAT_XRGB8888: u32 = fourcc_code(b'X', b'R', b'2', b'4');
pub const DRM_FORMAT_XBGR8888: u32 = fourcc_code(b'X', b'B', b'2', b'4');
pub const DRM_FORMAT_RGBX8888: u32 = fourcc_code(b'R', b'X', b'2', b'4');
pub const DRM_FORMAT_BGRX8888: u32 = fourcc_code(b'B', b'X', b'2', b'4');
pub const DRM_FORMAT_ARGB8888: u32 = fourcc_code(b'A', b'R', b'2', b'4');
pub const DRM_FORMAT_ABGR8888: u32 = fourcc_code(b'A', b'B', b'2', b'4');
pub const DRM_FORMAT_RGBA8888: u32 = fourcc_code(b'R', b'A', b'2', b'4');
pub const DRM_FORMAT_BGRA8888: u32 = fourcc_code(b'B', b'A', b'2', b'4');
pub const DRM_FORMAT_XRGB2101010: u32 = fourcc_code(b'X', b'R', b'3', b'0');
pub const DRM_FORMAT_XBGR2101010: u32 = fourcc_code(b'X', b'B', b'3', b'0');
pub const DRM_FORMAT_RGBX1010102: u32 = fourcc_code(b'R', b'X', b'3', b'0');
pub const DRM_FORMAT_BGRX1010102: u32 = fourcc_code(b'B', b'X', b'3', b'0');
pub const DRM_FORMAT_ARGB2101010: u32 = fourcc_code(b'A', b'R', b'3', b'0');
pub const DRM_FORMAT_ABGR2101010: u32 = fourcc_code(b'A', b'B', b'3', b'0');
pub const DRM_FORMAT_RGBA1010102: u32 = fourcc_code(b'R', b'A', b'3', b'0');
pub const DRM_FORMAT_BGRA1010102: u32 = fourcc_code(b'B', b'A', b'3', b'0');
pub const DRM_FORMAT_RGB161616: u32 = fourcc_code(b'R', b'G', b'4', b'8');
pub const DRM_FORMAT_BGR161616: u32 = fourcc_code(b'B', b'G', b'4', b'8');
pub const DRM_FORMAT_XRGB16161616: u32 = fourcc_code(b'X', b'R', b'4', b'8');
pub const DRM_FORMAT_XBGR16161616: u32 = fourcc_code(b'X', b'B', b'4', b'8');
pub const DRM_FORMAT_ARGB16161616: u32 = fourcc_code(b'A', b'R', b'4', b'8');
pub const DRM_FORMAT_ABGR16161616: u32 = fourcc_code(b'A', b'B', b'4', b'8');
pub const DRM_FORMAT_XRGB16161616F: u32 = fourcc_code(b'X', b'R', b'4', b'H');
pub const DRM_FORMAT_XBGR16161616F: u32 = fourcc_code(b'X', b'B', b'4', b'H');
pub const DRM_FORMAT_ARGB16161616F: u32 = fourcc_code(b'A', b'R', b'4', b'H');
pub const DRM_FORMAT_ABGR16161616F: u32 = fourcc_code(b'A', b'B', b'4', b'H');
pub const DRM_FORMAT_R16F: u32 = fourcc_code(b'R', b' ', b' ', b'H');
pub const DRM_FORMAT_GR1616F: u32 = fourcc_code(b'G', b'R', b' ', b'H');
pub const DRM_FORMAT_BGR161616F: u32 = fourcc_code(b'B', b'G', b'R', b'H');
pub const DRM_FORMAT_R32F: u32 = fourcc_code(b'R', b' ', b' ', b'F');
pub const DRM_FORMAT_GR3232F: u32 = fourcc_code(b'G', b'R', b' ', b'F');
pub const DRM_FORMAT_BGR323232F: u32 = fourcc_code(b'B', b'G', b'R', b'F');
pub const DRM_FORMAT_ABGR32323232F: u32 = fourcc_code(b'A', b'B', b'8', b'F');
pub const DRM_FORMAT_AXBXGXRX106106106106: u32 = fourcc_code(b'A', b'B', b'1', b'0');
pub const DRM_FORMAT_YUYV: u32 = fourcc_code(b'Y', b'U', b'Y', b'V');
pub const DRM_FORMAT_YVYU: u32 = fourcc_code(b'Y', b'V', b'Y', b'U');
pub const DRM_FORMAT_UYVY: u32 = fourcc_code(b'U', b'Y', b'V', b'Y');
pub const DRM_FORMAT_VYUY: u32 = fourcc_code(b'V', b'Y', b'U', b'Y');
pub const DRM_FORMAT_AYUV: u32 = fourcc_code(b'A', b'Y', b'U', b'V');
pub const DRM_FORMAT_AVUY8888: u32 = fourcc_code(b'A', b'V', b'U', b'Y');
pub const DRM_FORMAT_XYUV8888: u32 = fourcc_code(b'X', b'Y', b'U', b'V');
pub const DRM_FORMAT_XVUY8888: u32 = fourcc_code(b'X', b'V', b'U', b'Y');
pub const DRM_FORMAT_VUY888: u32 = fourcc_code(b'V', b'U', b'2', b'4');
pub const DRM_FORMAT_VUY101010: u32 = fourcc_code(b'V', b'U', b'3', b'0');
pub const DRM_FORMAT_XVUY2101010: u32 = fourcc_code(b'X', b'Y', b'3', b'0');
pub const DRM_FORMAT_Y210: u32 = fourcc_code(b'Y', b'2', b'1', b'0');
pub const DRM_FORMAT_Y212: u32 = fourcc_code(b'Y', b'2', b'1', b'2');
pub const DRM_FORMAT_Y216: u32 = fourcc_code(b'Y', b'2', b'1', b'6');
pub const DRM_FORMAT_Y410: u32 = fourcc_code(b'Y', b'4', b'1', b'0');
pub const DRM_FORMAT_Y412: u32 = fourcc_code(b'Y', b'4', b'1', b'2');
pub const DRM_FORMAT_Y416: u32 = fourcc_code(b'Y', b'4', b'1', b'6');
pub const DRM_FORMAT_XVYU2101010: u32 = fourcc_code(b'X', b'V', b'3', b'0');
pub const DRM_FORMAT_XVYU12_16161616: u32 = fourcc_code(b'X', b'V', b'3', b'6');
pub const DRM_FORMAT_XVYU16161616: u32 = fourcc_code(b'X', b'V', b'4', b'8');
pub const DRM_FORMAT_Y0L0: u32 = fourcc_code(b'Y', b'0', b'L', b'0');
pub const DRM_FORMAT_X0L0: u32 = fourcc_code(b'X', b'0', b'L', b'0');
pub const DRM_FORMAT_Y0L2: u32 = fourcc_code(b'Y', b'0', b'L', b'2');
pub const DRM_FORMAT_X0L2: u32 = fourcc_code(b'X', b'0', b'L', b'2');
pub const DRM_FORMAT_YUV420_8BIT: u32 = fourcc_code(b'Y', b'U', b'0', b'8');
pub const DRM_FORMAT_YUV420_10BIT: u32 = fourcc_code(b'Y', b'U', b'1', b'0');
pub const DRM_FORMAT_XRGB8888_A8: u32 = fourcc_code(b'X', b'R', b'A', b'8');
pub const DRM_FORMAT_XBGR8888_A8: u32 = fourcc_code(b'X', b'B', b'A', b'8');
pub const DRM_FORMAT_RGBX8888_A8: u32 = fourcc_code(b'R', b'X', b'A', b'8');
pub const DRM_FORMAT_BGRX8888_A8: u32 = fourcc_code(b'B', b'X', b'A', b'8');
pub const DRM_FORMAT_RGB888_A8: u32 = fourcc_code(b'R', b'8', b'A', b'8');
pub const DRM_FORMAT_BGR888_A8: u32 = fourcc_code(b'B', b'8', b'A', b'8');
pub const DRM_FORMAT_RGB565_A8: u32 = fourcc_code(b'R', b'5', b'A', b'8');
pub const DRM_FORMAT_BGR565_A8: u32 = fourcc_code(b'B', b'5', b'A', b'8');
pub const DRM_FORMAT_NV12: u32 = fourcc_code(b'N', b'V', b'1', b'2');
pub const DRM_FORMAT_NV21: u32 = fourcc_code(b'N', b'V', b'2', b'1');
pub const DRM_FORMAT_NV16: u32 = fourcc_code(b'N', b'V', b'1', b'6');
pub const DRM_FORMAT_NV61: u32 = fourcc_code(b'N', b'V', b'6', b'1');
pub const DRM_FORMAT_NV24: u32 = fourcc_code(b'N', b'V', b'2', b'4');
pub const DRM_FORMAT_NV42: u32 = fourcc_code(b'N', b'V', b'4', b'2');
pub const DRM_FORMAT_NV15: u32 = fourcc_code(b'N', b'V', b'1', b'5');
pub const DRM_FORMAT_NV20: u32 = fourcc_code(b'N', b'V', b'2', b'0');
pub const DRM_FORMAT_NV30: u32 = fourcc_code(b'N', b'V', b'3', b'0');
pub const DRM_FORMAT_P210: u32 = fourcc_code(b'P', b'2', b'1', b'0');
pub const DRM_FORMAT_P010: u32 = fourcc_code(b'P', b'0', b'1', b'0');
pub const DRM_FORMAT_P012: u32 = fourcc_code(b'P', b'0', b'1', b'2');
pub const DRM_FORMAT_P016: u32 = fourcc_code(b'P', b'0', b'1', b'6');
pub const DRM_FORMAT_P030: u32 = fourcc_code(b'P', b'0', b'3', b'0');
pub const DRM_FORMAT_P230: u32 = fourcc_code(b'P', b'2', b'3', b'0');
pub const DRM_FORMAT_Q410: u32 = fourcc_code(b'Q', b'4', b'1', b'0');
pub const DRM_FORMAT_Q401: u32 = fourcc_code(b'Q', b'4', b'0', b'1');
pub const DRM_FORMAT_T430: u32 = fourcc_code(b'T', b'4', b'3', b'0');
pub const DRM_FORMAT_S010: u32 = fourcc_code(b'S', b'0', b'1', b'0');
pub const DRM_FORMAT_S210: u32 = fourcc_code(b'S', b'2', b'1', b'0');
pub const DRM_FORMAT_S410: u32 = fourcc_code(b'S', b'4', b'1', b'0');
pub const DRM_FORMAT_S012: u32 = fourcc_code(b'S', b'0', b'1', b'2');
pub const DRM_FORMAT_S212: u32 = fourcc_code(b'S', b'2', b'1', b'2');
pub const DRM_FORMAT_S412: u32 = fourcc_code(b'S', b'4', b'1', b'2');
pub const DRM_FORMAT_S016: u32 = fourcc_code(b'S', b'0', b'1', b'6');
pub const DRM_FORMAT_S216: u32 = fourcc_code(b'S', b'2', b'1', b'6');
pub const DRM_FORMAT_S416: u32 = fourcc_code(b'S', b'4', b'1', b'6');
pub const DRM_FORMAT_YUV410: u32 = fourcc_code(b'Y', b'U', b'V', b'9');
pub const DRM_FORMAT_YVU410: u32 = fourcc_code(b'Y', b'V', b'U', b'9');
pub const DRM_FORMAT_YUV411: u32 = fourcc_code(b'Y', b'U', b'1', b'1');
pub const DRM_FORMAT_YVU411: u32 = fourcc_code(b'Y', b'V', b'1', b'1');
pub const DRM_FORMAT_YUV420: u32 = fourcc_code(b'Y', b'U', b'1', b'2');
pub const DRM_FORMAT_YVU420: u32 = fourcc_code(b'Y', b'V', b'1', b'2');
pub const DRM_FORMAT_YUV422: u32 = fourcc_code(b'Y', b'U', b'1', b'6');
pub const DRM_FORMAT_YVU422: u32 = fourcc_code(b'Y', b'V', b'1', b'6');
pub const DRM_FORMAT_YUV444: u32 = fourcc_code(b'Y', b'U', b'2', b'4');
pub const DRM_FORMAT_YVU444: u32 = fourcc_code(b'Y', b'V', b'2', b'4');
pub const DRM_FORMAT_Y8: u32 = fourcc_code(b'G', b'R', b'E', b'Y');
pub const DRM_FORMAT_XYYY2101010: u32 = fourcc_code(b'Y', b'P', b'A', b'4');

pub const I915_FORMAT_MOD_X_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 1);
pub const I915_FORMAT_MOD_Y_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 2);
#[allow(non_upper_case_globals)]
pub const I915_FORMAT_MOD_Yf_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 3);
pub const I915_FORMAT_MOD_Y_TILED_CCS: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 4);
#[allow(non_upper_case_globals)]
pub const I915_FORMAT_MOD_Yf_TILED_CCS: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 5);
pub const I915_FORMAT_MOD_Y_TILED_GEN12_RC_CCS: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 6);
pub const I915_FORMAT_MOD_Y_TILED_GEN12_MC_CCS: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 7);
pub const I915_FORMAT_MOD_Y_TILED_GEN12_RC_CCS_CC: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 8);
pub const I915_FORMAT_MOD_4_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 9);
pub const I915_FORMAT_MOD_4_TILED_DG2_RC_CCS: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 10);
pub const I915_FORMAT_MOD_4_TILED_DG2_MC_CCS: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 11);
pub const I915_FORMAT_MOD_4_TILED_DG2_RC_CCS_CC: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 12);
pub const I915_FORMAT_MOD_4_TILED_MTL_RC_CCS: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 13);
pub const I915_FORMAT_MOD_4_TILED_MTL_MC_CCS: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 14);
pub const I915_FORMAT_MOD_4_TILED_MTL_RC_CCS_CC: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 15);
pub const I915_FORMAT_MOD_4_TILED_LNL_CCS: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 16);
pub const I915_FORMAT_MOD_4_TILED_BMG_CCS: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 17);
pub const DRM_FORMAT_MOD_SAMSUNG_64_32_TILE: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_SAMSUNG, 1);
pub const DRM_FORMAT_MOD_SAMSUNG_16_16_TILE: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_SAMSUNG, 2);
pub const DRM_FORMAT_MOD_QCOM_COMPRESSED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_QCOM, 1);
pub const DRM_FORMAT_MOD_QCOM_TILED3: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_QCOM, 3);
pub const DRM_FORMAT_MOD_QCOM_TILED2: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_QCOM, 2);
pub const DRM_FORMAT_MOD_VIVANTE_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_VIVANTE, 1);
pub const DRM_FORMAT_MOD_VIVANTE_SUPER_TILED: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_VIVANTE, 2);
pub const DRM_FORMAT_MOD_VIVANTE_SPLIT_TILED: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_VIVANTE, 3);
pub const DRM_FORMAT_MOD_VIVANTE_SPLIT_SUPER_TILED: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_VIVANTE, 4);
pub const DRM_FORMAT_MOD_NVIDIA_TEGRA_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_NVIDIA, 1);
pub const DRM_FORMAT_MOD_BROADCOM_VC4_T_TILED: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_BROADCOM, 1);
pub const DRM_FORMAT_MOD_BROADCOM_UIF: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_BROADCOM, 6);
pub const DRM_FORMAT_MOD_ALLWINNER_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_ALLWINNER, 1);
pub const DRM_FORMAT_MOD_APPLE_GPU_TILED: u64 = fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_APPLE, 1);
pub const DRM_FORMAT_MOD_APPLE_GPU_TILED_COMPRESSED: u64 =
    fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_APPLE, 2);

/// Vendor names of the modifier vendor byte (libdrm's vendor table).
const MODIFIER_VENDORS: &[(u8, &str)] = &[
    (DRM_FORMAT_MOD_VENDOR_NONE, "NONE"),
    (DRM_FORMAT_MOD_VENDOR_INTEL, "INTEL"),
    (DRM_FORMAT_MOD_VENDOR_AMD, "AMD"),
    (DRM_FORMAT_MOD_VENDOR_NVIDIA, "NVIDIA"),
    (DRM_FORMAT_MOD_VENDOR_SAMSUNG, "SAMSUNG"),
    (DRM_FORMAT_MOD_VENDOR_QCOM, "QCOM"),
    (DRM_FORMAT_MOD_VENDOR_VIVANTE, "VIVANTE"),
    (DRM_FORMAT_MOD_VENDOR_BROADCOM, "BROADCOM"),
    (DRM_FORMAT_MOD_VENDOR_ARM, "ARM"),
    (DRM_FORMAT_MOD_VENDOR_ALLWINNER, "ALLWINNER"),
    (DRM_FORMAT_MOD_VENDOR_AMLOGIC, "AMLOGIC"),
    (DRM_FORMAT_MOD_VENDOR_MTK, "MTK"),
    (DRM_FORMAT_MOD_VENDOR_APPLE, "APPLE"),
];

/// Names of the fixed (parameterless) modifiers: the constant, its vendor name
/// and the name without the vendor prefix.
const MODIFIER_NAMES: &[(u64, &str, &str)] = &[
    (I915_FORMAT_MOD_X_TILED, "INTEL", "X_TILED"),
    (I915_FORMAT_MOD_Y_TILED, "INTEL", "Y_TILED"),
    (I915_FORMAT_MOD_Yf_TILED, "INTEL", "Yf_TILED"),
    (I915_FORMAT_MOD_Y_TILED_CCS, "INTEL", "Y_TILED_CCS"),
    (I915_FORMAT_MOD_Yf_TILED_CCS, "INTEL", "Yf_TILED_CCS"),
    (
        I915_FORMAT_MOD_Y_TILED_GEN12_RC_CCS,
        "INTEL",
        "Y_TILED_GEN12_RC_CCS",
    ),
    (
        I915_FORMAT_MOD_Y_TILED_GEN12_MC_CCS,
        "INTEL",
        "Y_TILED_GEN12_MC_CCS",
    ),
    (
        I915_FORMAT_MOD_Y_TILED_GEN12_RC_CCS_CC,
        "INTEL",
        "Y_TILED_GEN12_RC_CCS_CC",
    ),
    (I915_FORMAT_MOD_4_TILED, "INTEL", "4_TILED"),
    (
        I915_FORMAT_MOD_4_TILED_DG2_RC_CCS,
        "INTEL",
        "4_TILED_DG2_RC_CCS",
    ),
    (
        I915_FORMAT_MOD_4_TILED_DG2_MC_CCS,
        "INTEL",
        "4_TILED_DG2_MC_CCS",
    ),
    (
        I915_FORMAT_MOD_4_TILED_DG2_RC_CCS_CC,
        "INTEL",
        "4_TILED_DG2_RC_CCS_CC",
    ),
    (
        I915_FORMAT_MOD_4_TILED_MTL_RC_CCS,
        "INTEL",
        "4_TILED_MTL_RC_CCS",
    ),
    (
        I915_FORMAT_MOD_4_TILED_MTL_MC_CCS,
        "INTEL",
        "4_TILED_MTL_MC_CCS",
    ),
    (
        I915_FORMAT_MOD_4_TILED_MTL_RC_CCS_CC,
        "INTEL",
        "4_TILED_MTL_RC_CCS_CC",
    ),
    (I915_FORMAT_MOD_4_TILED_LNL_CCS, "INTEL", "4_TILED_LNL_CCS"),
    (I915_FORMAT_MOD_4_TILED_BMG_CCS, "INTEL", "4_TILED_BMG_CCS"),
    (DRM_FORMAT_MOD_SAMSUNG_64_32_TILE, "SAMSUNG", "64_32_TILE"),
    (DRM_FORMAT_MOD_SAMSUNG_16_16_TILE, "SAMSUNG", "16_16_TILE"),
    (DRM_FORMAT_MOD_QCOM_COMPRESSED, "QCOM", "COMPRESSED"),
    (DRM_FORMAT_MOD_QCOM_TILED3, "QCOM", "TILED3"),
    (DRM_FORMAT_MOD_QCOM_TILED2, "QCOM", "TILED2"),
    (DRM_FORMAT_MOD_VIVANTE_TILED, "VIVANTE", "TILED"),
    (DRM_FORMAT_MOD_VIVANTE_SUPER_TILED, "VIVANTE", "SUPER_TILED"),
    (DRM_FORMAT_MOD_VIVANTE_SPLIT_TILED, "VIVANTE", "SPLIT_TILED"),
    (
        DRM_FORMAT_MOD_VIVANTE_SPLIT_SUPER_TILED,
        "VIVANTE",
        "SPLIT_SUPER_TILED",
    ),
    (DRM_FORMAT_MOD_NVIDIA_TEGRA_TILED, "NVIDIA", "TEGRA_TILED"),
    (
        DRM_FORMAT_MOD_BROADCOM_VC4_T_TILED,
        "BROADCOM",
        "VC4_T_TILED",
    ),
    (DRM_FORMAT_MOD_BROADCOM_UIF, "BROADCOM", "UIF"),
    (DRM_FORMAT_MOD_ALLWINNER_TILED, "ALLWINNER", "TILED"),
    (DRM_FORMAT_MOD_APPLE_GPU_TILED, "APPLE", "GPU_TILED"),
    (
        DRM_FORMAT_MOD_APPLE_GPU_TILED_COMPRESSED,
        "APPLE",
        "GPU_TILED_COMPRESSED",
    ),
];

/// `drmGetFormatName`: the four character code of a format ("XR24"), with a
/// "_BE" suffix for big endian formats and trailing spaces trimmed. The
/// invalid format is named "INVALID".
pub fn drm_get_format_name(format: u32) -> String {
    if format == DRM_FORMAT_INVALID {
        return "INVALID".to_string();
    }
    let be = if format & DRM_FORMAT_BIG_ENDIAN != 0 {
        "_BE"
    } else {
        ""
    };
    let format = format & !DRM_FORMAT_BIG_ENDIAN;
    let mut code: Vec<u8> = (0..4).map(|i| ((format >> (8 * i)) & 0xff) as u8).collect();
    while code.len() > 1 && code.last() == Some(&b' ') {
        code.pop();
    }
    let mut out: String = code
        .iter()
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '?'
            }
        })
        .collect();
    out.push_str(be);
    out
}

/// `drmGetFormatModifierVendor`: the vendor name of a modifier, if the vendor
/// byte is known.
pub fn drm_get_format_modifier_vendor(modifier: u64) -> Option<&'static str> {
    let vendor = fourcc_mod_get_vendor(modifier);
    MODIFIER_VENDORS
        .iter()
        .find(|(v, _)| *v == vendor)
        .map(|(_, name)| *name)
}

/// `drmGetFormatModifierName`: the name of a modifier without its vendor
/// prefix ("LINEAR", "X_TILED"), or `None` for modifiers this table does not
/// know. Vendor modifiers that carry parameters in their code bits (AMD, ARM
/// AFBC, NVIDIA block linear, Broadcom SAND, MTK, Amlogic) are only named when
/// they are one of the fixed modifiers of the uapi header.
pub fn drm_get_format_modifier_name(modifier: u64) -> Option<String> {
    if modifier == DRM_FORMAT_MOD_INVALID {
        return Some("INVALID".to_string());
    }
    if modifier == DRM_FORMAT_MOD_LINEAR {
        return Some("LINEAR".to_string());
    }
    MODIFIER_NAMES
        .iter()
        .find(|(m, _, _)| *m == modifier)
        .map(|(_, _, name)| (*name).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fourcc_codes_match_the_header() {
        assert_eq!(DRM_FORMAT_XRGB8888, 0x3432_5258);
        assert_eq!(DRM_FORMAT_ARGB8888, 0x3432_5241);
        assert_eq!(DRM_FORMAT_XBGR8888, 0x3432_4258);
        assert_eq!(DRM_FORMAT_ABGR8888, 0x3432_4241);
        assert_eq!(DRM_FORMAT_XRGB2101010, 0x3033_5258);
        assert_eq!(DRM_FORMAT_NV12, 0x3231_564e);
        assert_eq!(DRM_FORMAT_C8, 0x2020_3843);
    }

    #[test]
    fn modifier_codes_match_the_header() {
        assert_eq!(DRM_FORMAT_MOD_LINEAR, 0);
        assert_eq!(DRM_FORMAT_MOD_INVALID, 0x00ff_ffff_ffff_ffff);
        assert_eq!(I915_FORMAT_MOD_X_TILED, 0x0100_0000_0000_0001);
        assert_eq!(I915_FORMAT_MOD_4_TILED, 0x0100_0000_0000_0009);
        assert_eq!(DRM_FORMAT_MOD_SAMSUNG_16_16_TILE, 0x0400_0000_0000_0002);
        assert_eq!(DRM_FORMAT_MOD_APPLE_GPU_TILED, 0x0c00_0000_0000_0001);
        assert_eq!(
            fourcc_mod_get_vendor(I915_FORMAT_MOD_Y_TILED),
            DRM_FORMAT_MOD_VENDOR_INTEL
        );
        assert_eq!(fourcc_mod_get_code(I915_FORMAT_MOD_Y_TILED), 2);
    }

    #[test]
    fn format_names() {
        assert_eq!(drm_get_format_name(DRM_FORMAT_XRGB8888), "XR24");
        assert_eq!(drm_get_format_name(DRM_FORMAT_ARGB8888), "AR24");
        assert_eq!(drm_get_format_name(DRM_FORMAT_C8), "C8");
        assert_eq!(
            drm_get_format_name(DRM_FORMAT_XRGB8888 | DRM_FORMAT_BIG_ENDIAN),
            "XR24_BE"
        );
        assert_eq!(drm_get_format_name(DRM_FORMAT_INVALID), "INVALID");
        assert_eq!(
            drm_get_format_name(fourcc_code(1, b'A', b'B', b'C')),
            "?ABC"
        );
    }

    #[test]
    fn modifier_names() {
        assert_eq!(
            drm_get_format_modifier_name(DRM_FORMAT_MOD_LINEAR).as_deref(),
            Some("LINEAR")
        );
        assert_eq!(
            drm_get_format_modifier_name(DRM_FORMAT_MOD_INVALID).as_deref(),
            Some("INVALID")
        );
        assert_eq!(
            drm_get_format_modifier_name(I915_FORMAT_MOD_X_TILED).as_deref(),
            Some("X_TILED")
        );
        assert_eq!(
            drm_get_format_modifier_name(DRM_FORMAT_MOD_SAMSUNG_64_32_TILE).as_deref(),
            Some("64_32_TILE")
        );
        assert_eq!(
            drm_get_format_modifier_name(fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_INTEL, 0xdead)),
            None
        );
    }

    #[test]
    fn modifier_vendors() {
        assert_eq!(
            drm_get_format_modifier_vendor(DRM_FORMAT_MOD_LINEAR),
            Some("NONE")
        );
        assert_eq!(
            drm_get_format_modifier_vendor(I915_FORMAT_MOD_X_TILED),
            Some("INTEL")
        );
        assert_eq!(
            drm_get_format_modifier_vendor(fourcc_mod_code(DRM_FORMAT_MOD_VENDOR_AMD, 1)),
            Some("AMD")
        );
        assert_eq!(drm_get_format_modifier_vendor(0xff00_0000_0000_0000), None);
    }

    #[test]
    fn modifier_table_has_no_duplicates() {
        for (i, (a, _, _)) in MODIFIER_NAMES.iter().enumerate() {
            for (b, _, _) in &MODIFIER_NAMES[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
