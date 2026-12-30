// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Contract (architect of the fleet Skeleton): signatures; owner: helpers.
//
// The pixel format table has no GL columns; formats are DRM fourccs and the Vulkan side maps them (hyperwm-vulkan's format table). `DrmFormat` is hyperwm-backend's.
// `is_shm_buffer_layout_valid` checks against the pixel formats of the table below, so it accepts exactly the listed formats.
// The DRM format and modifier names are hyperwm-drm's `drm_get_format_name` and `drm_get_format_modifier_name` (no allocation to free; an unknown modifier is "unknown").
// Every format the YUV check names is defined by hyperwm-drm.

use hyperwm_drm::*;
use hyperwm_utils::math::Vector2D;

/// A DRM fourcc format code.
pub type DrmFormatCode = u32;
/// A wl_shm format code.
pub type ShmFormat = u32;
/// A DRM format with its modifiers.
pub use hyperwm_backend::backend::misc::DrmFormat;

const WL_SHM_FORMAT_ARGB8888: u32 = 0;
const WL_SHM_FORMAT_XRGB8888: u32 = 1;

/// A pixel format: DRM fourcc, alpha, block size and bytes per block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelFormat {
    pub drm_format: u32,
    pub with_alpha: bool,
    pub alpha_stripped: u32,
    pub bytes_per_block: u32,
    pub block_size: Vector2D,
}

const fn pf(
    drm_format: u32,
    with_alpha: bool,
    alpha_stripped: u32,
    bytes_per_block: u32,
) -> PixelFormat {
    PixelFormat {
        drm_format,
        with_alpha,
        alpha_stripped,
        bytes_per_block,
        block_size: Vector2D { x: 0.0, y: 0.0 },
    }
}

/// The supported pixel formats (`with_alpha` defaults to true,
/// `alpha_stripped` to DRM_FORMAT_INVALID).
const PIXEL_FORMATS: [PixelFormat; 25] = [
    pf(DRM_FORMAT_ARGB8888, true, DRM_FORMAT_XRGB8888, 4),
    pf(DRM_FORMAT_XRGB8888, false, DRM_FORMAT_XRGB8888, 4),
    pf(DRM_FORMAT_XBGR8888, false, DRM_FORMAT_XBGR8888, 4),
    pf(DRM_FORMAT_ABGR8888, true, DRM_FORMAT_XBGR8888, 4),
    pf(DRM_FORMAT_BGR888, false, DRM_FORMAT_BGR888, 3),
    pf(DRM_FORMAT_RGBX4444, false, DRM_FORMAT_RGBX4444, 2),
    pf(DRM_FORMAT_RGBA4444, true, DRM_FORMAT_RGBX4444, 2),
    pf(DRM_FORMAT_RGBX5551, false, DRM_FORMAT_RGBX5551, 2),
    pf(DRM_FORMAT_RGBA5551, true, DRM_FORMAT_RGBX5551, 2),
    pf(DRM_FORMAT_RGB565, false, DRM_FORMAT_RGB565, 2),
    pf(DRM_FORMAT_XBGR2101010, false, DRM_FORMAT_XBGR2101010, 4),
    pf(DRM_FORMAT_ABGR2101010, true, DRM_FORMAT_XBGR2101010, 4),
    pf(DRM_FORMAT_XRGB2101010, false, DRM_FORMAT_XRGB2101010, 4),
    pf(DRM_FORMAT_ARGB2101010, true, DRM_FORMAT_XRGB2101010, 4),
    pf(DRM_FORMAT_XRGB16161616F, false, DRM_FORMAT_XRGB16161616F, 8),
    pf(DRM_FORMAT_ARGB16161616F, true, DRM_FORMAT_XRGB16161616F, 8),
    pf(DRM_FORMAT_XBGR16161616F, false, DRM_FORMAT_XBGR16161616F, 8),
    pf(DRM_FORMAT_ABGR16161616F, true, DRM_FORMAT_XBGR16161616F, 8),
    pf(DRM_FORMAT_XBGR16161616, false, DRM_FORMAT_XBGR16161616, 8),
    pf(DRM_FORMAT_ABGR16161616, true, DRM_FORMAT_XBGR16161616, 8),
    PixelFormat {
        drm_format: DRM_FORMAT_YVYU,
        with_alpha: true,
        alpha_stripped: DRM_FORMAT_INVALID,
        bytes_per_block: 4,
        block_size: Vector2D { x: 2.0, y: 1.0 },
    },
    PixelFormat {
        drm_format: DRM_FORMAT_VYUY,
        with_alpha: true,
        alpha_stripped: DRM_FORMAT_INVALID,
        bytes_per_block: 4,
        block_size: Vector2D { x: 2.0, y: 1.0 },
    },
    pf(DRM_FORMAT_R8, true, DRM_FORMAT_INVALID, 1),
    pf(DRM_FORMAT_GR88, true, DRM_FORMAT_INVALID, 2),
    pf(DRM_FORMAT_RGB888, true, DRM_FORMAT_INVALID, 3),
];

/// Returns the pixel format from drm.
pub fn get_pixel_format_from_drm(drm_format: u32) -> Option<&'static PixelFormat> {
    PIXEL_FORMATS
        .iter()
        .find(|fmt| fmt.drm_format == drm_format)
}

/// Returns whether it is drm format opaque.
pub fn is_drm_format_opaque(drm_format: u32) -> bool {
    let Some(fmt) = get_pixel_format_from_drm(drm_format) else {
        return false;
    };

    !fmt.with_alpha
}

pub fn pixels_per_block(fmt: &PixelFormat) -> i32 {
    if fmt.block_size.x * fmt.block_size.y > 0.0 {
        (fmt.block_size.x * fmt.block_size.y) as i32
    } else {
        1
    }
}

/// The minimum stride: `width * bytes_per_block` in unsigned
/// arithmetic, divided by the pixels per block (integer division).
pub fn min_stride(fmt: &PixelFormat, width: i32) -> i32 {
    ((width as u32).wrapping_mul(fmt.bytes_per_block) / pixels_per_block(fmt) as u32) as i32
}

pub fn drm_to_shm(drm: DrmFormatCode) -> ShmFormat {
    match drm {
        DRM_FORMAT_XRGB8888 => WL_SHM_FORMAT_XRGB8888,
        DRM_FORMAT_ARGB8888 => WL_SHM_FORMAT_ARGB8888,
        _ => drm,
    }
}

pub fn shm_to_drm(shm: ShmFormat) -> DrmFormatCode {
    match shm {
        WL_SHM_FORMAT_XRGB8888 => DRM_FORMAT_XRGB8888,
        WL_SHM_FORMAT_ARGB8888 => DRM_FORMAT_ARGB8888,
        _ => shm,
    }
}

/// Returns whether it is format yuv.
pub fn is_format_yuv(drm_format: u32) -> bool {
    matches!(
        drm_format & !DRM_FORMAT_BIG_ENDIAN,
        DRM_FORMAT_YUYV
            | DRM_FORMAT_YVYU
            | DRM_FORMAT_UYVY
            | DRM_FORMAT_VYUY
            | DRM_FORMAT_AYUV
            | DRM_FORMAT_AVUY8888
            | DRM_FORMAT_XYUV8888
            | DRM_FORMAT_XVUY8888
            | DRM_FORMAT_VUY888
            | DRM_FORMAT_VUY101010
            | DRM_FORMAT_XVUY2101010
            | DRM_FORMAT_Y210
            | DRM_FORMAT_Y212
            | DRM_FORMAT_Y216
            | DRM_FORMAT_Y410
            | DRM_FORMAT_Y412
            | DRM_FORMAT_Y416
            | DRM_FORMAT_XVYU2101010
            | DRM_FORMAT_XVYU12_16161616
            | DRM_FORMAT_XVYU16161616
            | DRM_FORMAT_Y0L0
            | DRM_FORMAT_X0L0
            | DRM_FORMAT_Y0L2
            | DRM_FORMAT_X0L2
            | DRM_FORMAT_YUV420_8BIT
            | DRM_FORMAT_YUV420_10BIT
            | DRM_FORMAT_NV12
            | DRM_FORMAT_NV21
            | DRM_FORMAT_NV16
            | DRM_FORMAT_NV61
            | DRM_FORMAT_NV24
            | DRM_FORMAT_NV42
            | DRM_FORMAT_NV15
            | DRM_FORMAT_NV20
            | DRM_FORMAT_NV30
            | DRM_FORMAT_P210
            | DRM_FORMAT_P010
            | DRM_FORMAT_P012
            | DRM_FORMAT_P016
            | DRM_FORMAT_P030
            | DRM_FORMAT_P230
            | DRM_FORMAT_Q410
            | DRM_FORMAT_Q401
            | DRM_FORMAT_T430
            | DRM_FORMAT_S010
            | DRM_FORMAT_S210
            | DRM_FORMAT_S410
            | DRM_FORMAT_S012
            | DRM_FORMAT_S212
            | DRM_FORMAT_S412
            | DRM_FORMAT_S016
            | DRM_FORMAT_S216
            | DRM_FORMAT_S416
            | DRM_FORMAT_YUV410
            | DRM_FORMAT_YVU410
            | DRM_FORMAT_YUV411
            | DRM_FORMAT_YVU411
            | DRM_FORMAT_YUV420
            | DRM_FORMAT_YVU420
            | DRM_FORMAT_YUV422
            | DRM_FORMAT_YVU422
            | DRM_FORMAT_YUV444
            | DRM_FORMAT_YVU444
    )
}

/// Returns whether it is shm buffer layout valid.
pub fn is_shm_buffer_layout_valid(
    drm_format: DrmFormatCode,
    size: &Vector2D,
    stride: i32,
    offset: i32,
    pool_size: usize,
) -> bool {
    if offset < 0 || size.x <= 0.0 || size.y <= 0.0 || stride <= 0 {
        return false;
    }

    if size.x > u32::MAX as f64 || size.y > u32::MAX as f64 {
        return false;
    }

    let Some(pformat) = get_pixel_format_from_drm(drm_format) else {
        return false;
    };

    let width = size.x as u32;
    let height = size.y as u32 as usize;
    let min_stride_val = min_stride(pformat, width as i32) as usize;

    if (stride as usize) < min_stride_val {
        return false;
    }

    let stride_bytes = stride as usize;
    if height > 0 && stride_bytes > usize::MAX / height {
        return false;
    }

    let data_size = stride_bytes * height;
    let offset_sz = offset as usize;
    if offset_sz > usize::MAX - data_size {
        return false;
    }

    offset_sz + data_size <= pool_size
}

pub fn drm_format_name(drm: DrmFormatCode) -> String {
    drm_get_format_name(drm)
}

pub fn drm_modifier_name(modifier: u64) -> String {
    match drm_get_format_modifier_name(modifier) {
        Some(name) => name,
        None => "unknown".to_string(),
    }
}

pub fn alpha_format(prev_format: DrmFormatCode) -> DrmFormatCode {
    match prev_format {
        DRM_FORMAT_XRGB8888 => DRM_FORMAT_ARGB8888,
        DRM_FORMAT_XBGR8888 => DRM_FORMAT_ABGR8888,
        DRM_FORMAT_BGRX8888 => DRM_FORMAT_BGRA8888,
        DRM_FORMAT_RGBX8888 => DRM_FORMAT_RGBA8888,
        DRM_FORMAT_XRGB2101010 => DRM_FORMAT_ARGB2101010,
        DRM_FORMAT_XBGR2101010 => DRM_FORMAT_ABGR2101010,
        DRM_FORMAT_RGBX1010102 => DRM_FORMAT_RGBA1010102,
        DRM_FORMAT_BGRX1010102 => DRM_FORMAT_BGRA1010102,
        _ => 0,
    }
}
