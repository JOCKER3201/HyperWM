// HyperWM (vulkan-core): the DRM fourcc <-> VkFormat table. It covers the pixel
// formats a GLES3 renderer supports with the Vulkan format of the same memory
// layout instead of the GL format/type pair, plus the single-plane RGB formats
// that map onto a core Vulkan format exactly. Layouts follow the kernel uapi
// drm_fourcc.h and the Vulkan specification's format definitions.

//! DRM fourcc formats and their Vulkan equivalents.
//!
//! DRM formats are named by their bit layout in a little-endian word
//! (`ARGB8888` is `[31:0] A:R:G:B`, so its bytes are B, G, R, A), Vulkan's
//! packed formats by bit order from the most significant bit and its
//! byte formats by byte order. Each entry pairs a fourcc with the Vulkan
//! format that has the same bytes in memory; [`FormatInfo::swizzle`] says
//! how a view presents the texel as RGBA (alpha forced to one for the
//! formats whose fourth channel is padding, colour channels exchanged where
//! no Vulkan format has the DRM channel order).

use ash::vk;
use hyperwm_drm::*;

/// One DRM format the crate can map to Vulkan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatInfo {
    /// The DRM fourcc.
    pub drm: u32,
    /// The Vulkan format with the same memory layout.
    pub vk: vk::Format,
    /// The DRM fourcc of the same layout with the alpha channel ignored or
    /// used (the opaque or alpha twin), if any.
    pub alpha_twin: Option<u32>,
    /// Bytes per pixel of the first plane.
    pub bytes_per_pixel: u32,
    /// Whether the format has an alpha channel.
    pub has_alpha: bool,
    /// The component mapping (`r`, `g`, `b`, `a`) of a sampled view that
    /// presents a texel of `vk` as the RGBA colour the DRM format means
    /// (the format's swizzle). Render targets need the identity mapping:
    /// see [`FormatInfo::swaps_channels`].
    pub swizzle: [vk::ComponentSwizzle; 4],
}

impl FormatInfo {
    /// The [`FormatInfo::swizzle`] as a `VkComponentMapping`.
    pub fn component_mapping(&self) -> vk::ComponentMapping {
        vk::ComponentMapping {
            r: self.swizzle[0],
            g: self.swizzle[1],
            b: self.swizzle[2],
            a: self.swizzle[3],
        }
    }

    /// Whether the mapping exchanges colour channels (not only forcing
    /// alpha or unused channels to a constant). Such formats can be sampled
    /// through a view with [`FormatInfo::component_mapping`], but a render
    /// pass writing them as `vk` stores the channels exchanged.
    pub fn swaps_channels(&self) -> bool {
        const OWN: [vk::ComponentSwizzle; 4] = [
            vk::ComponentSwizzle::R,
            vk::ComponentSwizzle::G,
            vk::ComponentSwizzle::B,
            vk::ComponentSwizzle::A,
        ];
        self.swizzle.iter().zip(OWN).any(|(&s, own)| {
            s != own
                && s != vk::ComponentSwizzle::IDENTITY
                && s != vk::ComponentSwizzle::ONE
                && s != vk::ComponentSwizzle::ZERO
        })
    }

    /// Whether the mapping is the identity (the view needs no swizzle).
    pub fn is_identity(&self) -> bool {
        self.swizzle
            == [
                vk::ComponentSwizzle::R,
                vk::ComponentSwizzle::G,
                vk::ComponentSwizzle::B,
                vk::ComponentSwizzle::A,
            ]
    }
}

use vk::ComponentSwizzle as S;

/// Colour and alpha as stored (`SWIZZLE_RGBA`).
const RGBA: [S; 4] = [S::R, S::G, S::B, S::A];
/// Colour as stored, alpha one (`SWIZZLE_RGB1`).
const RGB1: [S; 4] = [S::R, S::G, S::B, S::ONE];
/// Red and blue exchanged (`SWIZZLE_BGRA` relative to the stored order).
const BGRA: [S; 4] = [S::B, S::G, S::R, S::A];
/// Red and blue exchanged, alpha one (`SWIZZLE_BGR1`).
const BGR1: [S; 4] = [S::B, S::G, S::R, S::ONE];
/// One channel (`SWIZZLE_R001`).
const R001: [S; 4] = [S::R, S::ZERO, S::ZERO, S::ONE];
/// Two channels (`SWIZZLE_RG01`).
const RG01: [S; 4] = [S::R, S::G, S::ZERO, S::ONE];

const fn entry(
    drm: u32,
    vk: vk::Format,
    alpha_twin: u32,
    bytes_per_pixel: u32,
    has_alpha: bool,
    swizzle: [S; 4],
) -> FormatInfo {
    FormatInfo {
        drm,
        vk,
        alpha_twin: if alpha_twin == 0 {
            None
        } else {
            Some(alpha_twin)
        },
        bytes_per_pixel,
        has_alpha,
        swizzle,
    }
}

/// The table. Within one Vulkan format, the entry with alpha and the
/// identity mapping comes first: [`fourcc_for_vk_format`] returns it.
// YVYU and VYUY have no single-plane Vulkan format (they need a sampler
// Y'CbCr conversion); they are not in the table.
// ABGR16161616/XBGR16161616 are GL_RGBA16UI (integer) in GLES;
// Vulkan samples them as R16G16B16A16_UNORM, the normalised colour DRM means.
static FORMATS: [FormatInfo; 34] = [
    // 8 bits per channel.
    entry(
        DRM_FORMAT_ARGB8888,
        vk::Format::B8G8R8A8_UNORM,
        DRM_FORMAT_XRGB8888,
        4,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_XRGB8888,
        vk::Format::B8G8R8A8_UNORM,
        DRM_FORMAT_ARGB8888,
        4,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_ABGR8888,
        vk::Format::R8G8B8A8_UNORM,
        DRM_FORMAT_XBGR8888,
        4,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_XBGR8888,
        vk::Format::R8G8B8A8_UNORM,
        DRM_FORMAT_ABGR8888,
        4,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_BGR888,
        vk::Format::R8G8B8_UNORM,
        0,
        3,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_RGB888,
        vk::Format::B8G8R8_UNORM,
        0,
        3,
        false,
        RGB1,
    ),
    // 16-bit packed.
    entry(
        DRM_FORMAT_RGBA4444,
        vk::Format::R4G4B4A4_UNORM_PACK16,
        DRM_FORMAT_RGBX4444,
        2,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_RGBX4444,
        vk::Format::R4G4B4A4_UNORM_PACK16,
        DRM_FORMAT_RGBA4444,
        2,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_BGRA4444,
        vk::Format::B4G4R4A4_UNORM_PACK16,
        DRM_FORMAT_BGRX4444,
        2,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_BGRX4444,
        vk::Format::B4G4R4A4_UNORM_PACK16,
        DRM_FORMAT_BGRA4444,
        2,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_RGBA5551,
        vk::Format::R5G5B5A1_UNORM_PACK16,
        DRM_FORMAT_RGBX5551,
        2,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_RGBX5551,
        vk::Format::R5G5B5A1_UNORM_PACK16,
        DRM_FORMAT_RGBA5551,
        2,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_BGRA5551,
        vk::Format::B5G5R5A1_UNORM_PACK16,
        DRM_FORMAT_BGRX5551,
        2,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_BGRX5551,
        vk::Format::B5G5R5A1_UNORM_PACK16,
        DRM_FORMAT_BGRA5551,
        2,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_ARGB1555,
        vk::Format::A1R5G5B5_UNORM_PACK16,
        DRM_FORMAT_XRGB1555,
        2,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_XRGB1555,
        vk::Format::A1R5G5B5_UNORM_PACK16,
        DRM_FORMAT_ARGB1555,
        2,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_RGB565,
        vk::Format::R5G6B5_UNORM_PACK16,
        0,
        2,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_BGR565,
        vk::Format::B5G6R5_UNORM_PACK16,
        0,
        2,
        false,
        RGB1,
    ),
    // 10 bits per channel.
    entry(
        DRM_FORMAT_ABGR2101010,
        vk::Format::A2B10G10R10_UNORM_PACK32,
        DRM_FORMAT_XBGR2101010,
        4,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_XBGR2101010,
        vk::Format::A2B10G10R10_UNORM_PACK32,
        DRM_FORMAT_ABGR2101010,
        4,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_ARGB2101010,
        vk::Format::A2R10G10B10_UNORM_PACK32,
        DRM_FORMAT_XRGB2101010,
        4,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_XRGB2101010,
        vk::Format::A2R10G10B10_UNORM_PACK32,
        DRM_FORMAT_ARGB2101010,
        4,
        false,
        RGB1,
    ),
    // 16 bits per channel, half float.
    entry(
        DRM_FORMAT_ABGR16161616F,
        vk::Format::R16G16B16A16_SFLOAT,
        DRM_FORMAT_XBGR16161616F,
        8,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_XBGR16161616F,
        vk::Format::R16G16B16A16_SFLOAT,
        DRM_FORMAT_ABGR16161616F,
        8,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_ARGB16161616F,
        vk::Format::R16G16B16A16_SFLOAT,
        DRM_FORMAT_XRGB16161616F,
        8,
        true,
        BGRA,
    ),
    entry(
        DRM_FORMAT_XRGB16161616F,
        vk::Format::R16G16B16A16_SFLOAT,
        DRM_FORMAT_ARGB16161616F,
        8,
        false,
        BGR1,
    ),
    // 16 bits per channel, normalised.
    entry(
        DRM_FORMAT_ABGR16161616,
        vk::Format::R16G16B16A16_UNORM,
        DRM_FORMAT_XBGR16161616,
        8,
        true,
        RGBA,
    ),
    entry(
        DRM_FORMAT_XBGR16161616,
        vk::Format::R16G16B16A16_UNORM,
        DRM_FORMAT_ABGR16161616,
        8,
        false,
        RGB1,
    ),
    entry(
        DRM_FORMAT_ARGB16161616,
        vk::Format::R16G16B16A16_UNORM,
        DRM_FORMAT_XRGB16161616,
        8,
        true,
        BGRA,
    ),
    entry(
        DRM_FORMAT_XRGB16161616,
        vk::Format::R16G16B16A16_UNORM,
        DRM_FORMAT_ARGB16161616,
        8,
        false,
        BGR1,
    ),
    // One and two channels.
    entry(DRM_FORMAT_R8, vk::Format::R8_UNORM, 0, 1, false, R001),
    entry(DRM_FORMAT_GR88, vk::Format::R8G8_UNORM, 0, 2, false, RG01),
    entry(DRM_FORMAT_R16, vk::Format::R16_UNORM, 0, 2, false, R001),
    entry(
        DRM_FORMAT_GR1616,
        vk::Format::R16G16_UNORM,
        0,
        4,
        false,
        RG01,
    ),
];

/// The table entry for a DRM fourcc.
pub fn format_info(fourcc: u32) -> Option<FormatInfo> {
    FORMATS.iter().find(|info| info.drm == fourcc).copied()
}

/// Every format in the table.
pub fn formats() -> &'static [FormatInfo] {
    &FORMATS
}

/// The DRM fourcc of a Vulkan format: the entry with that format, alpha and
/// the identity mapping (`B8G8R8A8_UNORM` is `ARGB8888`, not `XRGB8888`), else
/// the first entry with identity mapping.
pub fn fourcc_for_vk_format(format: vk::Format) -> Option<u32> {
    let mut candidates = FORMATS
        .iter()
        .filter(|info| info.vk == format && !info.swaps_channels());
    let first = candidates.clone().next()?;
    Some(
        candidates
            .find(|info| info.has_alpha && info.is_identity())
            .unwrap_or(first)
            .drm,
    )
}

/// The format with alpha of the eight opaque formats it lists, `0` for
/// every other format (formats with alpha, and opaque formats such as
/// RGBX4444 that it does not list, even when the table knows their
/// alpha twin).
pub fn alpha_format(prev_format: u32) -> u32 {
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

/// Whether the format is in the table and
/// has no alpha channel.
pub fn is_drm_format_opaque(drm_format: u32) -> bool {
    format_info(drm_format).is_some_and(|info| !info.has_alpha)
}

/// The smallest row
/// pitch of an image `width` pixels wide.
pub fn min_stride(info: &FormatInfo, width: u32) -> u64 {
    u64::from(info.bytes_per_pixel) * u64::from(width)
}

// Added for the renderer of fleet Picture and tools (unit render-vulkan):
// formats addressed as raw Vulkan formats (render targets of integer and
// half-float formats, depth-stencil attachments, 3D LUTs).

/// The optimal-tiling features of a Vulkan format on the context's device.
pub fn format_features(context: &crate::Context, format: vk::Format) -> vk::FormatFeatureFlags2 {
    crate::framebuffer::optimal_features(context, format)
}

/// Whether `format` can be a sampled colour attachment with transfers in
/// and out (what the renderer's framebuffers are).
pub fn supports_render_target(context: &crate::Context, format: vk::Format) -> bool {
    format_features(context, format).contains(
        vk::FormatFeatureFlags2::COLOR_ATTACHMENT
            | vk::FormatFeatureFlags2::SAMPLED_IMAGE
            | vk::FormatFeatureFlags2::TRANSFER_SRC
            | vk::FormatFeatureFlags2::TRANSFER_DST,
    )
}

/// The depth-stencil formats tried by [`depth_stencil_format`], in order
/// (`GL_DEPTH24_STENCIL8` first; Vulkan requires one of the first two).
pub const DEPTH_STENCIL_FORMATS: [vk::Format; 3] = [
    vk::Format::D24_UNORM_S8_UINT,
    vk::Format::D32_SFLOAT_S8_UINT,
    vk::Format::D16_UNORM_S8_UINT,
];

/// The first of [`DEPTH_STENCIL_FORMATS`] the device can use as a
/// depth-stencil attachment.
pub fn depth_stencil_format(context: &crate::Context) -> Option<vk::Format> {
    DEPTH_STENCIL_FORMATS.into_iter().find(|&format| {
        format_features(context, format).contains(vk::FormatFeatureFlags2::DEPTH_STENCIL_ATTACHMENT)
    })
}

/// The bytes of one texel of the uncompressed colour formats the renderer
/// uses as raw Vulkan formats (every format of the DRM table, the
/// half-float, integer and float RGBA formats); `None` for others.
pub fn texel_size(format: vk::Format) -> Option<u32> {
    if let Some(info) = FORMATS.iter().find(|info| info.vk == format) {
        return Some(info.bytes_per_pixel);
    }
    match format {
        vk::Format::R8_UNORM | vk::Format::R8_UINT => Some(1),
        vk::Format::R8G8_UNORM | vk::Format::R16_UNORM | vk::Format::R16_SFLOAT => Some(2),
        vk::Format::R8G8B8A8_UNORM
        | vk::Format::B8G8R8A8_UNORM
        | vk::Format::R8G8B8A8_SRGB
        | vk::Format::B8G8R8A8_SRGB
        | vk::Format::R32_SFLOAT
        | vk::Format::R32_UINT => Some(4),
        vk::Format::R16G16B16A16_UNORM
        | vk::Format::R16G16B16A16_SFLOAT
        | vk::Format::R16G16B16A16_UINT
        | vk::Format::R32G32_SFLOAT => Some(8),
        vk::Format::R32G32B32A32_SFLOAT | vk::Format::R32G32B32A32_UINT => Some(16),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fourcc_is_listed_once() {
        for (i, a) in FORMATS.iter().enumerate() {
            for b in &FORMATS[i + 1..] {
                assert_ne!(a.drm, b.drm, "{:#x} twice", a.drm);
            }
        }
    }

    #[test]
    fn alpha_twins_are_symmetric() {
        for info in formats() {
            if let Some(twin) = info.alpha_twin {
                let other = format_info(twin).expect("the twin is in the table");
                assert_eq!(other.alpha_twin, Some(info.drm));
                assert_eq!(other.vk, info.vk, "twins share the memory layout");
                assert_ne!(other.has_alpha, info.has_alpha);
                assert_eq!(other.bytes_per_pixel, info.bytes_per_pixel);
            }
        }
    }

    #[test]
    fn alpha_format_maps_opaque_formats_to_their_alpha_twin() {
        assert_eq!(alpha_format(DRM_FORMAT_XRGB8888), DRM_FORMAT_ARGB8888);
        assert_eq!(alpha_format(DRM_FORMAT_XBGR8888), DRM_FORMAT_ABGR8888);
        assert_eq!(alpha_format(DRM_FORMAT_XRGB2101010), DRM_FORMAT_ARGB2101010);
        assert_eq!(alpha_format(DRM_FORMAT_XBGR2101010), DRM_FORMAT_ABGR2101010);
        assert_eq!(alpha_format(DRM_FORMAT_ARGB8888), 0);
        assert_eq!(alpha_format(DRM_FORMAT_RGB565), 0);
        assert_eq!(alpha_format(DRM_FORMAT_NV12), 0);
        // It also maps formats the Vulkan table has no entry for...
        assert_eq!(alpha_format(DRM_FORMAT_BGRX8888), DRM_FORMAT_BGRA8888);
        assert_eq!(alpha_format(DRM_FORMAT_RGBX8888), DRM_FORMAT_RGBA8888);
        assert_eq!(alpha_format(DRM_FORMAT_RGBX1010102), DRM_FORMAT_RGBA1010102);
        assert_eq!(alpha_format(DRM_FORMAT_BGRX1010102), DRM_FORMAT_BGRA1010102);
        // ...and returns 0 for opaque formats it does not list, although the table knows their alpha twin.
        assert_eq!(alpha_format(DRM_FORMAT_RGBX4444), 0);
        assert_eq!(alpha_format(DRM_FORMAT_XRGB1555), 0);
        assert_eq!(alpha_format(DRM_FORMAT_XBGR16161616F), 0);
        assert_eq!(alpha_format(DRM_FORMAT_XRGB16161616), 0);
    }

    #[test]
    fn opaque_formats() {
        assert!(is_drm_format_opaque(DRM_FORMAT_XRGB8888));
        assert!(is_drm_format_opaque(DRM_FORMAT_RGB565));
        assert!(!is_drm_format_opaque(DRM_FORMAT_ARGB8888));
        assert!(
            !is_drm_format_opaque(DRM_FORMAT_NV12),
            "unknown formats are not opaque"
        );
    }

    #[test]
    fn reverse_lookup_prefers_alpha_and_identity() {
        assert_eq!(
            fourcc_for_vk_format(vk::Format::B8G8R8A8_UNORM),
            Some(DRM_FORMAT_ARGB8888)
        );
        assert_eq!(
            fourcc_for_vk_format(vk::Format::R8G8B8A8_UNORM),
            Some(DRM_FORMAT_ABGR8888)
        );
        assert_eq!(
            fourcc_for_vk_format(vk::Format::R16G16B16A16_SFLOAT),
            Some(DRM_FORMAT_ABGR16161616F)
        );
        assert_eq!(
            fourcc_for_vk_format(vk::Format::R16G16B16A16_UNORM),
            Some(DRM_FORMAT_ABGR16161616)
        );
        assert_eq!(
            fourcc_for_vk_format(vk::Format::R8_UNORM),
            Some(DRM_FORMAT_R8)
        );
        assert_eq!(
            fourcc_for_vk_format(vk::Format::R5G6B5_UNORM_PACK16),
            Some(DRM_FORMAT_RGB565)
        );
        assert_eq!(fourcc_for_vk_format(vk::Format::D32_SFLOAT), None);
    }

    #[test]
    fn swizzles() {
        let argb16f = format_info(DRM_FORMAT_ARGB16161616F).unwrap();
        assert!(argb16f.swaps_channels());
        let xrgb = format_info(DRM_FORMAT_XRGB8888).unwrap();
        assert!(!xrgb.swaps_channels());
        assert!(!xrgb.is_identity());
        assert_eq!(xrgb.component_mapping().a, vk::ComponentSwizzle::ONE);
        assert!(format_info(DRM_FORMAT_ARGB8888).unwrap().is_identity());
        assert!(!format_info(DRM_FORMAT_R8).unwrap().swaps_channels());
    }

    #[test]
    fn min_stride_is_bytes_times_width() {
        assert_eq!(
            min_stride(&format_info(DRM_FORMAT_ARGB8888).unwrap(), 1920),
            7680
        );
        assert_eq!(min_stride(&format_info(DRM_FORMAT_RGB888).unwrap(), 3), 9);
    }
}
