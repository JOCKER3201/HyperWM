//! Mode timings and presets of the mock configuration (VESA CVT 1.2,
//! reduced blanking version 1).

use hyperwm_drm::*;
use hyperwm_drm_mock::*;

#[test]
fn cvt_reduced_blanking_timings() {
    // 1920x1080@60: the CVT-RB timing published as 138.50 MHz, 2080 x 1111.
    let m = cvt_rb_mode(1920, 1080, 60);
    assert_eq!(m.clock, 138_500);
    assert_eq!(
        (m.hdisplay, m.hsync_start, m.hsync_end, m.htotal),
        (1920, 1968, 2000, 2080)
    );
    assert_eq!(
        (m.vdisplay, m.vsync_start, m.vsync_end, m.vtotal),
        (1080, 1083, 1088, 1111)
    );
    assert_eq!(m.flags, DRM_MODE_FLAG_PHSYNC | DRM_MODE_FLAG_NVSYNC);
    assert_eq!(m.vrefresh, 60);
    assert_eq!(m.name(), "1920x1080");
    // 138.5 MHz / (2080 * 1111) = 59.934 Hz.
    assert_eq!(mode_refresh_mhz(&m), 59_934);
    // 2560x1440@144: 103 lines of blanking, 604.25 MHz.
    let m = cvt_rb_mode(2560, 1440, 144);
    assert_eq!((m.clock, m.htotal, m.vtotal), (604_250, 2720, 1543));
    assert_eq!(m.vrefresh, 144);
    // 1280x1024 is 5:4 (7 lines of vsync), 1680x1050 16:10 (6), 1024x768 4:3 (4).
    assert_eq!(
        cvt_rb_mode(1280, 1024, 60).vsync_end - cvt_rb_mode(1280, 1024, 60).vsync_start,
        7
    );
    assert_eq!(
        cvt_rb_mode(1680, 1050, 60).vsync_end - cvt_rb_mode(1680, 1050, 60).vsync_start,
        6
    );
    assert_eq!(
        cvt_rb_mode(1024, 768, 60).vsync_end - cvt_rb_mode(1024, 768, 60).vsync_start,
        4
    );
    assert_eq!(mode_refresh_mhz(&DrmModeModeInfo::default()), 0);
}

#[test]
fn presets_match_their_description() {
    let single = MockDrmConfig::single_output();
    assert_eq!(
        (single.crtcs, single.planes.len(), single.connectors.len()),
        (1, 2, 1)
    );
    assert_eq!(single.planes[0].type_, MockPlaneType::Primary);
    assert_eq!(single.planes[1].type_, MockPlaneType::Cursor);
    let edp = &single.connectors[0];
    assert_eq!(edp.connector_type, DRM_MODE_CONNECTOR_EDP);
    assert!(edp.connected);
    assert_eq!(
        (
            edp.modes[0].hdisplay,
            edp.modes[0].vdisplay,
            edp.modes[0].vrefresh
        ),
        (1920, 1080, 60)
    );
    assert!(edp.modes[0].type_ & DRM_MODE_TYPE_PREFERRED != 0);

    let dual = MockDrmConfig::dual_output();
    assert_eq!(dual.crtcs, 2);
    let dp = &dual.connectors[1];
    assert_eq!(dp.connector_type, DRM_MODE_CONNECTOR_DISPLAY_PORT);
    assert_eq!(
        (
            dp.modes[0].hdisplay,
            dp.modes[0].vdisplay,
            dp.modes[0].vrefresh
        ),
        (2560, 1440, 144)
    );
    assert_eq!(dp.vrr_capable, Some(true));
    assert!(dp.hdr_output_metadata);
    assert_eq!(
        dual.planes
            .iter()
            .filter(|p| p.type_ == MockPlaneType::Primary)
            .count(),
        2
    );
    let disconnected = MockConnectorConfig::disconnected(DRM_MODE_CONNECTOR_HDMIA);
    assert!(
        !disconnected.connected && disconnected.edid.is_none() && disconnected.modes.is_empty()
    );
}

#[test]
fn format_layouts() {
    use hyperwm_drm_mock::formats::{format_info, legacy_format};
    let nv12 = format_info(DRM_FORMAT_NV12).unwrap();
    assert_eq!(
        (nv12.num_planes, nv12.cpp, nv12.hsub, nv12.vsub),
        (2, [1, 2, 0], 2, 2)
    );
    assert_eq!(
        (nv12.plane_width(1, 65), nv12.plane_height(1, 33)),
        (33, 17)
    );
    assert_eq!(format_info(DRM_FORMAT_XRGB16161616F).unwrap().cpp[0], 8);
    assert!(format_info(DRM_FORMAT_ARGB8888).unwrap().has_alpha);
    assert_eq!(format_info(DRM_FORMAT_YUV420).unwrap().num_planes, 3);
    assert!(format_info(0x2020_2020).is_none());
    assert_eq!(legacy_format(32, 24), Some(DRM_FORMAT_XRGB8888));
    assert_eq!(legacy_format(16, 16), Some(DRM_FORMAT_RGB565));
    assert_eq!(legacy_format(12, 12), None);
}

#[test]
fn universal_planes_cap_follows_the_config() {
    // A device without universal planes refuses the client cap.
    let mut config = MockDrmConfig::single_output();
    config.caps.universal_planes = false;
    let drm = MockDrm::new(config);
    let fd = drm.open_primary().unwrap();
    let err = drm_set_client_cap(&fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1).unwrap_err();
    assert_eq!(
        err.raw_os_error(),
        Some(rustix::io::Errno::OPNOTSUPP.raw_os_error())
    );
    assert!(!drm.snapshot().files[0].universal_planes);

    // The default configuration accepts it.
    let drm = MockDrm::new(MockDrmConfig::single_output());
    let fd = drm.open_primary().unwrap();
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1).unwrap();
    assert!(drm.snapshot().files[0].universal_planes);
}
