// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the pixel format helpers in helpers::format: the pixel format of a DRM format, `is_drm_format_opaque`, `pixels_per_block` and `min_stride`.

use hyperwm_compositor::helpers::format::*;
use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_NV12, DRM_FORMAT_NV21,
    DRM_FORMAT_XBGR8888, DRM_FORMAT_XRGB8888, DRM_FORMAT_YUYV,
};
use hyperwm_utils::math::Vector2D;

/// `WL_SHM_FORMAT_ARGB8888` and `WL_SHM_FORMAT_XRGB8888` (wayland.xml).
const WL_SHM_FORMAT_ARGB8888: u32 = 0;
const WL_SHM_FORMAT_XRGB8888: u32 = 1;

#[test]
fn helpers_format_drm_to_shm() {
    assert_eq!(drm_to_shm(DRM_FORMAT_XRGB8888), WL_SHM_FORMAT_XRGB8888);
    assert_eq!(drm_to_shm(DRM_FORMAT_ARGB8888), WL_SHM_FORMAT_ARGB8888);
}

#[test]
fn helpers_format_shm_to_drm() {
    assert_eq!(shm_to_drm(WL_SHM_FORMAT_XRGB8888), DRM_FORMAT_XRGB8888);
    assert_eq!(shm_to_drm(WL_SHM_FORMAT_ARGB8888), DRM_FORMAT_ARGB8888);
}

#[test]
fn helpers_format_drm_shm_round_trip() {
    assert_eq!(
        shm_to_drm(drm_to_shm(DRM_FORMAT_XRGB8888)),
        DRM_FORMAT_XRGB8888
    );
    assert_eq!(
        shm_to_drm(drm_to_shm(DRM_FORMAT_ARGB8888)),
        DRM_FORMAT_ARGB8888
    );
}

#[test]
fn helpers_format_is_format_yuv() {
    assert!(is_format_yuv(DRM_FORMAT_YUYV));
    assert!(is_format_yuv(DRM_FORMAT_NV12));
    assert!(is_format_yuv(DRM_FORMAT_NV21));
    assert!(!is_format_yuv(DRM_FORMAT_XRGB8888));
    assert!(!is_format_yuv(DRM_FORMAT_ARGB8888));
}

#[test]
fn helpers_format_get_pixel_format_from_drm() {
    let xrgb = get_pixel_format_from_drm(DRM_FORMAT_XRGB8888).expect("XRGB8888");
    assert_eq!(xrgb.drm_format, DRM_FORMAT_XRGB8888);
    assert!(!xrgb.with_alpha);

    let argb = get_pixel_format_from_drm(DRM_FORMAT_ARGB8888).expect("ARGB8888");
    assert_eq!(argb.drm_format, DRM_FORMAT_ARGB8888);
    assert!(argb.with_alpha);

    assert!(get_pixel_format_from_drm(0).is_none());
}

#[test]
fn helpers_format_is_format_opaque() {
    assert!(is_drm_format_opaque(DRM_FORMAT_XRGB8888));
    assert!(!is_drm_format_opaque(DRM_FORMAT_ARGB8888));
}

#[test]
fn helpers_format_pixels_per_block() {
    let fmt = get_pixel_format_from_drm(DRM_FORMAT_XRGB8888).expect("XRGB8888");
    assert!(pixels_per_block(fmt) > 0);
}

#[test]
fn helpers_format_min_stride() {
    let fmt = get_pixel_format_from_drm(DRM_FORMAT_XRGB8888).expect("XRGB8888");
    // XRGB8888 = 4 bytes per pixel, 1920 wide = 7680 bytes stride
    assert_eq!(min_stride(fmt, 1920), 1920 * 4);
    assert_eq!(min_stride(fmt, 0), 0);
}

#[test]
fn helpers_format_shm_buffer_layout_valid() {
    let fmt = get_pixel_format_from_drm(DRM_FORMAT_XRGB8888).expect("XRGB8888");

    let stride = min_stride(fmt, 64);
    let size = stride as usize * 64;
    let v64 = Vector2D::new(64.0, 64.0);

    assert!(is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &v64,
        stride,
        0,
        size
    ));
    assert!(is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &v64,
        stride,
        16,
        size + 16
    ));

    assert!(!is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &v64,
        stride - 1,
        0,
        size
    ));
    assert!(!is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &v64,
        stride,
        1,
        size
    ));
    assert!(!is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &v64,
        stride,
        -1,
        size
    ));
    assert!(!is_shm_buffer_layout_valid(0, &v64, stride, 0, size));
    assert!(!is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &Vector2D::new(0.0, 64.0),
        stride,
        0,
        size
    ));
    assert!(!is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &v64,
        i32::MAX,
        i32::MAX,
        0
    ));
}

#[test]
fn helpers_format_drm_format_name() {
    assert!(!drm_format_name(DRM_FORMAT_XRGB8888).is_empty());
    assert!(!drm_format_name(DRM_FORMAT_ARGB8888).is_empty());
    assert_eq!(drm_format_name(0), "INVALID");
}

#[test]
fn helpers_format_alpha_format() {
    assert_eq!(alpha_format(DRM_FORMAT_XRGB8888), DRM_FORMAT_ARGB8888);
    assert_eq!(alpha_format(DRM_FORMAT_XBGR8888), DRM_FORMAT_ABGR8888);
    // Format without alpha stripped entry returns DRM_FORMAT_INVALID (0)
    assert_eq!(alpha_format(DRM_FORMAT_ARGB8888), 0u32);
}

// Further tests (expected values: drm_fourcc.h, the GLES3 format table, the
// libdrm format names).

#[test]
fn format_yuv_ignores_big_endian_bit() {
    assert!(is_format_yuv(
        DRM_FORMAT_NV12 | hyperwm_drm::DRM_FORMAT_BIG_ENDIAN
    ));
    assert!(is_format_yuv(hyperwm_drm::DRM_FORMAT_P010));
    assert!(is_format_yuv(hyperwm_drm::DRM_FORMAT_YVU444));
    assert!(!is_format_yuv(DRM_FORMAT_ABGR8888));
}

#[test]
fn format_shm_layout_block_formats() {
    // YVYU: 4 bytes per 2x1 block, so 2 bytes per pixel.
    let yvyu = get_pixel_format_from_drm(hyperwm_drm::DRM_FORMAT_YVYU).expect("YVYU");
    assert_eq!(pixels_per_block(yvyu), 2);
    assert_eq!(min_stride(yvyu, 64), 128);
    assert!(is_shm_buffer_layout_valid(
        hyperwm_drm::DRM_FORMAT_YVYU,
        &Vector2D::new(64.0, 2.0),
        128,
        0,
        256
    ));
    assert!(!is_shm_buffer_layout_valid(
        hyperwm_drm::DRM_FORMAT_YVYU,
        &Vector2D::new(64.0, 2.0),
        127,
        0,
        256
    ));
    // NV12 is not in the format table: never a valid shm layout.
    assert!(!is_shm_buffer_layout_valid(
        DRM_FORMAT_NV12,
        &Vector2D::new(64.0, 64.0),
        64,
        0,
        1 << 20
    ));
    // Sizes past uint32_t are rejected.
    assert!(!is_shm_buffer_layout_valid(
        DRM_FORMAT_XRGB8888,
        &Vector2D::new(5e9, 1.0),
        4,
        0,
        usize::MAX
    ));
}

#[test]
fn format_names() {
    assert_eq!(drm_format_name(DRM_FORMAT_XRGB8888), "XR24");
    assert_eq!(drm_format_name(DRM_FORMAT_ARGB8888), "AR24");
    assert_eq!(drm_modifier_name(0), "LINEAR");
    assert_eq!(drm_modifier_name((1u64 << 56) | 1), "X_TILED");
    assert_eq!(drm_modifier_name(0x00ff_ffff_ffff_fffe), "unknown");
}

#[test]
fn format_alpha_format_all_listed() {
    use hyperwm_drm::*;
    assert_eq!(alpha_format(DRM_FORMAT_BGRX8888), DRM_FORMAT_BGRA8888);
    assert_eq!(alpha_format(DRM_FORMAT_RGBX8888), DRM_FORMAT_RGBA8888);
    assert_eq!(alpha_format(DRM_FORMAT_XRGB2101010), DRM_FORMAT_ARGB2101010);
    assert_eq!(alpha_format(DRM_FORMAT_XBGR2101010), DRM_FORMAT_ABGR2101010);
    assert_eq!(alpha_format(DRM_FORMAT_RGBX1010102), DRM_FORMAT_RGBA1010102);
    assert_eq!(alpha_format(DRM_FORMAT_BGRX1010102), DRM_FORMAT_BGRA1010102);
    assert_eq!(alpha_format(DRM_FORMAT_RGBX4444), 0);
}

#[test]
fn format_pass_through_of_other_shm_formats() {
    assert_eq!(drm_to_shm(DRM_FORMAT_ABGR8888), DRM_FORMAT_ABGR8888);
    assert_eq!(shm_to_drm(DRM_FORMAT_ABGR8888), DRM_FORMAT_ABGR8888);
}
