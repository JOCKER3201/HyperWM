// HyperWM (mock-drm): the plane layout
// of the DRM fourcc formats as include/uapi/drm/drm_fourcc.h describes them
// (MIT, see LICENSES/linux-drm-uapi-MIT.txt): number of planes, bytes per
// pixel of each plane, chroma subsampling. No kernel code is translated.

//! Layout of the framebuffer formats the mock accepts.

use hyperwm_drm::*;

/// The memory layout of a format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatInfo {
    pub format: u32,
    /// Number of memory planes.
    pub num_planes: usize,
    /// Bytes per pixel of each plane.
    pub cpp: [u32; 3],
    /// Horizontal and vertical chroma subsampling of planes 1 and 2.
    pub hsub: u32,
    pub vsub: u32,
    /// Whether the format has an alpha channel.
    pub has_alpha: bool,
}

impl FormatInfo {
    /// The width of plane `plane` for a framebuffer `width` pixels wide.
    pub fn plane_width(&self, plane: usize, width: u32) -> u32 {
        if plane == 0 {
            width
        } else {
            width.div_ceil(self.hsub)
        }
    }

    /// The height of plane `plane` for a framebuffer `height` rows high.
    pub fn plane_height(&self, plane: usize, height: u32) -> u32 {
        if plane == 0 {
            height
        } else {
            height.div_ceil(self.vsub)
        }
    }
}

const fn rgb(format: u32, cpp: u32, has_alpha: bool) -> FormatInfo {
    FormatInfo {
        format,
        num_planes: 1,
        cpp: [cpp, 0, 0],
        hsub: 1,
        vsub: 1,
        has_alpha,
    }
}

const fn yuv(format: u32, num_planes: usize, cpp: [u32; 3], hsub: u32, vsub: u32) -> FormatInfo {
    FormatInfo {
        format,
        num_planes,
        cpp,
        hsub,
        vsub,
        has_alpha: false,
    }
}

static FORMATS: &[FormatInfo] = &[
    rgb(DRM_FORMAT_C8, 1, false),
    rgb(DRM_FORMAT_R8, 1, false),
    rgb(DRM_FORMAT_R16, 2, false),
    rgb(DRM_FORMAT_RG88, 2, false),
    rgb(DRM_FORMAT_GR88, 2, false),
    rgb(DRM_FORMAT_RGB332, 1, false),
    rgb(DRM_FORMAT_BGR233, 1, false),
    rgb(DRM_FORMAT_XRGB4444, 2, false),
    rgb(DRM_FORMAT_XBGR4444, 2, false),
    rgb(DRM_FORMAT_RGBX4444, 2, false),
    rgb(DRM_FORMAT_BGRX4444, 2, false),
    rgb(DRM_FORMAT_ARGB4444, 2, true),
    rgb(DRM_FORMAT_ABGR4444, 2, true),
    rgb(DRM_FORMAT_RGBA4444, 2, true),
    rgb(DRM_FORMAT_BGRA4444, 2, true),
    rgb(DRM_FORMAT_XRGB1555, 2, false),
    rgb(DRM_FORMAT_XBGR1555, 2, false),
    rgb(DRM_FORMAT_RGBX5551, 2, false),
    rgb(DRM_FORMAT_BGRX5551, 2, false),
    rgb(DRM_FORMAT_ARGB1555, 2, true),
    rgb(DRM_FORMAT_ABGR1555, 2, true),
    rgb(DRM_FORMAT_RGBA5551, 2, true),
    rgb(DRM_FORMAT_BGRA5551, 2, true),
    rgb(DRM_FORMAT_RGB565, 2, false),
    rgb(DRM_FORMAT_BGR565, 2, false),
    rgb(DRM_FORMAT_RGB888, 3, false),
    rgb(DRM_FORMAT_BGR888, 3, false),
    rgb(DRM_FORMAT_XRGB8888, 4, false),
    rgb(DRM_FORMAT_XBGR8888, 4, false),
    rgb(DRM_FORMAT_RGBX8888, 4, false),
    rgb(DRM_FORMAT_BGRX8888, 4, false),
    rgb(DRM_FORMAT_ARGB8888, 4, true),
    rgb(DRM_FORMAT_ABGR8888, 4, true),
    rgb(DRM_FORMAT_RGBA8888, 4, true),
    rgb(DRM_FORMAT_BGRA8888, 4, true),
    rgb(DRM_FORMAT_XRGB2101010, 4, false),
    rgb(DRM_FORMAT_XBGR2101010, 4, false),
    rgb(DRM_FORMAT_RGBX1010102, 4, false),
    rgb(DRM_FORMAT_BGRX1010102, 4, false),
    rgb(DRM_FORMAT_ARGB2101010, 4, true),
    rgb(DRM_FORMAT_ABGR2101010, 4, true),
    rgb(DRM_FORMAT_RGBA1010102, 4, true),
    rgb(DRM_FORMAT_BGRA1010102, 4, true),
    rgb(DRM_FORMAT_RG1616, 4, false),
    rgb(DRM_FORMAT_GR1616, 4, false),
    rgb(DRM_FORMAT_RGB161616, 6, false),
    rgb(DRM_FORMAT_BGR161616, 6, false),
    rgb(DRM_FORMAT_XRGB16161616, 8, false),
    rgb(DRM_FORMAT_XBGR16161616, 8, false),
    rgb(DRM_FORMAT_ARGB16161616, 8, true),
    rgb(DRM_FORMAT_ABGR16161616, 8, true),
    rgb(DRM_FORMAT_XRGB16161616F, 8, false),
    rgb(DRM_FORMAT_XBGR16161616F, 8, false),
    rgb(DRM_FORMAT_ARGB16161616F, 8, true),
    rgb(DRM_FORMAT_ABGR16161616F, 8, true),
    rgb(DRM_FORMAT_AYUV, 4, true),
    rgb(DRM_FORMAT_XYUV8888, 4, false),
    rgb(DRM_FORMAT_VUY888, 3, false),
    rgb(DRM_FORMAT_Y410, 4, true),
    rgb(DRM_FORMAT_XVYU2101010, 4, false),
    yuv(DRM_FORMAT_YUYV, 1, [2, 0, 0], 2, 1),
    yuv(DRM_FORMAT_YVYU, 1, [2, 0, 0], 2, 1),
    yuv(DRM_FORMAT_UYVY, 1, [2, 0, 0], 2, 1),
    yuv(DRM_FORMAT_VYUY, 1, [2, 0, 0], 2, 1),
    yuv(DRM_FORMAT_Y210, 1, [4, 0, 0], 2, 1),
    yuv(DRM_FORMAT_NV12, 2, [1, 2, 0], 2, 2),
    yuv(DRM_FORMAT_NV21, 2, [1, 2, 0], 2, 2),
    yuv(DRM_FORMAT_NV16, 2, [1, 2, 0], 2, 1),
    yuv(DRM_FORMAT_NV61, 2, [1, 2, 0], 2, 1),
    yuv(DRM_FORMAT_NV24, 2, [1, 2, 0], 1, 1),
    yuv(DRM_FORMAT_NV42, 2, [1, 2, 0], 1, 1),
    yuv(DRM_FORMAT_P010, 2, [2, 4, 0], 2, 2),
    yuv(DRM_FORMAT_P012, 2, [2, 4, 0], 2, 2),
    yuv(DRM_FORMAT_P016, 2, [2, 4, 0], 2, 2),
    yuv(DRM_FORMAT_P210, 2, [2, 4, 0], 2, 1),
    yuv(DRM_FORMAT_YUV420, 3, [1, 1, 1], 2, 2),
    yuv(DRM_FORMAT_YVU420, 3, [1, 1, 1], 2, 2),
    yuv(DRM_FORMAT_YUV422, 3, [1, 1, 1], 2, 1),
    yuv(DRM_FORMAT_YVU422, 3, [1, 1, 1], 2, 1),
    yuv(DRM_FORMAT_YUV444, 3, [1, 1, 1], 1, 1),
    yuv(DRM_FORMAT_YVU444, 3, [1, 1, 1], 1, 1),
];

/// The layout of `format`, if the mock knows it.
pub fn format_info(format: u32) -> Option<&'static FormatInfo> {
    FORMATS.iter().find(|f| f.format == format)
}

/// The format `DRM_IOCTL_MODE_ADDFB` uses for a legacy `bpp`/`depth` pair
/// (as libdrm and the kernel document the legacy mapping).
pub fn legacy_format(bpp: u32, depth: u32) -> Option<u32> {
    Some(match (bpp, depth) {
        (8, 8) => DRM_FORMAT_C8,
        (16, 15) => DRM_FORMAT_XRGB1555,
        (16, 16) => DRM_FORMAT_RGB565,
        (24, 24) => DRM_FORMAT_RGB888,
        (32, 24) => DRM_FORMAT_XRGB8888,
        (32, 30) => DRM_FORMAT_XRGB2101010,
        (32, 32) => DRM_FORMAT_ARGB8888,
        _ => return None,
    })
}
