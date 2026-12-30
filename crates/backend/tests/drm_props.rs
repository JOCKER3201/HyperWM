// HyperWM tests of the property lookups of the DRM backend on the mock DRM
// device. Expected property ids, values, enum names and ranges are what the
// device reports for the KMS properties as the kernel documents them
// (include/uapi/drm/drm_mode.h and the KMS property documentation), read back
// from the mock's own tables, never from the code under test.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;

use hyperwm_backend::backend::drm::props::{
    get_drm_connector_colorspace, get_drm_connector_props, get_drm_crtc_props,
    get_drm_plane_color_range, get_drm_plane_props, get_drm_prop, get_drm_prop_blob,
    get_drm_prop_enum, introspect_drm_prop_range,
};
use hyperwm_backend::backend::drm::{
    DrmConnectorColorspace, DrmConnectorProps, DrmCrtcProps, DrmPlaneColorRange, DrmPlaneProps,
};
use hyperwm_drm::{DRM_CLIENT_CAP_ATOMIC, DRM_CLIENT_CAP_UNIVERSAL_PLANES, drm_set_client_cap};
use hyperwm_drm_mock::{MockDrm, MockDrmConfig, MockPlaneType};

/// An atomic client of `config`'s device, as `DrmBackend::check_features`
/// sets it up (universal planes, then atomic).
fn atomic_client(config: MockDrmConfig) -> (Arc<MockDrm>, OwnedFd) {
    let gpu = MockDrm::new(config);
    let fd = gpu.open_primary().expect("open the mock primary node");
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1).expect("universal planes");
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_ATOMIC, 1).expect("atomic");
    (gpu, fd)
}

fn id_of(gpu: &MockDrm, object: u32, name: &str) -> u32 {
    gpu.property_id(object, name).unwrap_or(0)
}

#[test]
fn connector_props_are_found_by_name() {
    let (gpu, fd) = atomic_client(MockDrmConfig::single_output());
    let connector = gpu.snapshot().connectors[0].id;

    let mut props = DrmConnectorProps::default();
    assert!(get_drm_connector_props(
        fd.as_raw_fd(),
        connector,
        &mut props
    ));

    let v = props.values;
    assert_eq!(v.edid, id_of(&gpu, connector, "EDID"));
    assert_eq!(v.dpms, id_of(&gpu, connector, "DPMS"));
    assert_eq!(v.link_status, id_of(&gpu, connector, "link-status"));
    assert_eq!(v.non_desktop, id_of(&gpu, connector, "non-desktop"));
    assert_eq!(
        v.panel_orientation,
        id_of(&gpu, connector, "panel orientation")
    );
    assert_eq!(v.content_type, id_of(&gpu, connector, "content type"));
    assert_eq!(v.max_bpc, id_of(&gpu, connector, "max bpc"));
    assert_eq!(v.colorspace, id_of(&gpu, connector, "Colorspace"));
    assert_eq!(v.crtc_id, id_of(&gpu, connector, "CRTC_ID"));
    for id in [
        v.edid,
        v.dpms,
        v.link_status,
        v.non_desktop,
        v.panel_orientation,
        v.content_type,
        v.max_bpc,
        v.colorspace,
        v.crtc_id,
    ] {
        assert_ne!(id, 0);
    }

    // not on this connector: no PATH, subconnector, vrr_capable, HDR_OUTPUT_METADATA or TILE property
    assert_eq!(v.path, 0);
    assert_eq!(v.subconnector, 0);
    assert_eq!(v.vrr_capable, 0);
    assert_eq!(v.hdr_output_metadata, 0);
    assert_eq!(v.tile, 0);
}

#[test]
fn atomic_only_props_stay_zero_for_a_legacy_client() {
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    let fd = gpu.open_primary().unwrap();
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1).unwrap();
    let state = gpu.snapshot();

    // CRTC_ID of connectors and ACTIVE/MODE_ID of RTCs are atomic properties (DRM_MODE_PROP_ATOMIC)
    let mut connector = DrmConnectorProps::default();
    assert!(get_drm_connector_props(
        fd.as_raw_fd(),
        state.connectors[0].id,
        &mut connector
    ));
    assert_eq!(connector.values.crtc_id, 0);
    assert_ne!(connector.values.edid, 0);

    let mut crtc = DrmCrtcProps::default();
    assert!(get_drm_crtc_props(
        fd.as_raw_fd(),
        state.crtcs[0].id,
        &mut crtc
    ));
    assert_eq!(crtc.values.active, 0);
    assert_eq!(crtc.values.mode_id, 0);
    assert_ne!(crtc.values.gamma_lut, 0);
}

#[test]
fn crtc_props_are_found_by_name() {
    let (gpu, fd) = atomic_client(MockDrmConfig::single_output());
    let crtc = gpu.snapshot().crtcs[0].id;

    let mut props = DrmCrtcProps::default();
    assert!(get_drm_crtc_props(fd.as_raw_fd(), crtc, &mut props));
    let v = props.values;
    let expected = [
        (v.vrr_enabled, "VRR_ENABLED"),
        (v.gamma_lut, "GAMMA_LUT"),
        (v.gamma_lut_size, "GAMMA_LUT_SIZE"),
        (v.ctm, "CTM"),
        (v.degamma_lut, "DEGAMMA_LUT"),
        (v.degamma_lut_size, "DEGAMMA_LUT_SIZE"),
        (v.active, "ACTIVE"),
        (v.mode_id, "MODE_ID"),
        (v.out_fence_ptr, "OUT_FENCE_PTR"),
    ];
    for (got, name) in expected {
        assert_eq!(got, id_of(&gpu, crtc, name), "{name}");
        assert_ne!(got, 0, "{name}");
    }

    // a device without colour management has none of those properties
    let mut config = MockDrmConfig::single_output();
    config.gamma_size = 0;
    config.degamma_size = 0;
    config.ctm = false;
    let (gpu, fd) = atomic_client(config);
    let crtc = gpu.snapshot().crtcs[0].id;
    let mut props = DrmCrtcProps::default();
    assert!(get_drm_crtc_props(fd.as_raw_fd(), crtc, &mut props));
    assert_eq!(
        (
            props.values.gamma_lut,
            props.values.gamma_lut_size,
            props.values.ctm
        ),
        (0, 0, 0)
    );
    assert_eq!(
        (props.values.degamma_lut, props.values.degamma_lut_size),
        (0, 0)
    );
    assert_ne!(props.values.mode_id, 0);
}

#[test]
fn plane_props_and_color_range() {
    let (gpu, fd) = atomic_client(MockDrmConfig::dual_output());
    let state = gpu.snapshot();

    let primary = state
        .planes
        .iter()
        .find(|p| p.type_ == MockPlaneType::Primary)
        .unwrap()
        .id;
    let mut props = DrmPlaneProps::default();
    assert!(get_drm_plane_props(fd.as_raw_fd(), primary, &mut props));
    let v = props.values;
    let expected = [
        (v.type_, "type"),
        (v.rotation, "rotation"),
        (v.in_formats, "IN_FORMATS"),
        (v.src_x, "SRC_X"),
        (v.src_y, "SRC_Y"),
        (v.src_w, "SRC_W"),
        (v.src_h, "SRC_H"),
        (v.crtc_x, "CRTC_X"),
        (v.crtc_y, "CRTC_Y"),
        (v.crtc_w, "CRTC_W"),
        (v.crtc_h, "CRTC_H"),
        (v.fb_id, "FB_ID"),
        (v.crtc_id, "CRTC_ID"),
        (v.fb_damage_clips, "FB_DAMAGE_CLIPS"),
        (v.in_fence_fd, "IN_FENCE_FD"),
    ];
    for (got, name) in expected {
        assert_eq!(got, id_of(&gpu, primary, name), "{name}");
        assert_ne!(got, 0, "{name}");
    }
    // the primary plane has no COLOR_RANGE and no cursor hotspot
    assert_eq!((v.color_range, v.hotspot_x, v.hotspot_y), (0, 0, 0));

    // getDRMPlaneColorRange on the overlay's COLOR_RANGE: enum drm_color_range
    let overlay = state
        .planes
        .iter()
        .find(|p| p.type_ == MockPlaneType::Overlay)
        .unwrap()
        .id;
    let mut props = DrmPlaneProps::default();
    assert!(get_drm_plane_props(fd.as_raw_fd(), overlay, &mut props));
    assert_eq!(
        props.values.color_range,
        id_of(&gpu, overlay, "COLOR_RANGE")
    );
    let mut range = DrmPlaneColorRange::default();
    assert!(get_drm_plane_color_range(
        fd.as_raw_fd(),
        props.values.color_range,
        &mut range
    ));
    // DRM_COLOR_YCBCR_LIMITED_RANGE = 0, DRM_COLOR_YCBCR_FULL_RANGE = 1
    assert_eq!(range.values.limited_ycbcr, 0);
    assert_eq!(range.values.full_ycbcr, 1);

    // the property id of a non-enum property has no enum entries
    let mut range = DrmPlaneColorRange::default();
    assert!(get_drm_plane_color_range(
        fd.as_raw_fd(),
        props.values.fb_id,
        &mut range
    ));
    assert_eq!(range, DrmPlaneColorRange::default());
}

#[test]
fn connector_colorspace_enum() {
    let (gpu, fd) = atomic_client(MockDrmConfig::single_output());
    let connector = gpu.snapshot().connectors[0].id;
    let colorspace = id_of(&gpu, connector, "Colorspace");

    let mut values = DrmConnectorColorspace::default();
    assert!(get_drm_connector_colorspace(
        fd.as_raw_fd(),
        colorspace,
        &mut values
    ));
    // enum drm_colorspace: DRM_MODE_COLORIMETRY_DEFAULT 0, BT2020_RGB 9, BT2020_YCC 10
    assert_eq!(values.values.default, 0);
    assert_eq!(values.values.bt2020_rgb, 9);
    assert_eq!(values.values.bt2020_ycc, 10);

    // an id that is no property fails
    let mut values = DrmConnectorColorspace::default();
    assert!(!get_drm_connector_colorspace(
        fd.as_raw_fd(),
        0xdead,
        &mut values
    ));
}

#[test]
fn prop_values_blobs_and_enum_names() {
    let config = MockDrmConfig::single_output();
    let edid = config.connectors[0].edid.clone().unwrap();
    let (gpu, fd) = atomic_client(config);
    let state = gpu.snapshot();
    let connector = state.connectors[0].id;
    let fd = fd.as_raw_fd();

    // values as the device reports them: DPMS off, link-status good, non-desktop 0, max bpc at its maximum
    assert_eq!(
        get_drm_prop(fd, connector, id_of(&gpu, connector, "DPMS")),
        state.connectors[0].props.get("DPMS").copied()
    );
    assert_eq!(
        get_drm_prop(fd, connector, id_of(&gpu, connector, "non-desktop")),
        Some(0)
    );
    assert_eq!(
        get_drm_prop(fd, connector, id_of(&gpu, connector, "max bpc")),
        Some(10)
    );
    // a property the object does not have, and an object that does not exist
    assert_eq!(
        get_drm_prop(fd, connector, id_of(&gpu, state.crtcs[0].id, "GAMMA_LUT")),
        None
    );
    assert_eq!(get_drm_prop(fd, connector, 0), None);
    assert_eq!(
        get_drm_prop(fd, 0xdead, id_of(&gpu, connector, "DPMS")),
        None
    );

    // getDRMPropBlob: the EDID blob of the connected panel
    assert_eq!(
        get_drm_prop_blob(fd, connector, id_of(&gpu, connector, "EDID")),
        Some(edid)
    );
    // MODE_ID of an inactive CRTC is blob 0, which does not exist
    let crtc = state.crtcs[0].id;
    assert_eq!(
        get_drm_prop_blob(fd, crtc, id_of(&gpu, crtc, "MODE_ID")),
        None
    );

    // getDRMPropEnum: the name of the current value
    assert_eq!(
        get_drm_prop_enum(fd, connector, id_of(&gpu, connector, "link-status")).as_deref(),
        Some("Good")
    );
    assert_eq!(
        get_drm_prop_enum(fd, connector, id_of(&gpu, connector, "DPMS")).as_deref(),
        Some("Off")
    );
    assert_eq!(
        get_drm_prop_enum(fd, connector, id_of(&gpu, connector, "panel orientation")).as_deref(),
        Some("Normal")
    );
    // a range property has no enum names
    assert_eq!(
        get_drm_prop_enum(fd, connector, id_of(&gpu, connector, "max bpc")),
        None
    );
}

#[test]
fn prop_ranges() {
    let (gpu, fd) = atomic_client(MockDrmConfig::dual_output());
    let state = gpu.snapshot();
    let fd = fd.as_raw_fd();

    // max bpc of the eDP panel (6..10) and of the DP monitor (8..12)
    let edp = state.connectors[0].id;
    let dp = state.connectors[1].id;
    assert_eq!(
        introspect_drm_prop_range(fd, id_of(&gpu, edp, "max bpc")),
        Some((6, 10))
    );
    assert_eq!(
        introspect_drm_prop_range(fd, id_of(&gpu, dp, "max bpc")),
        Some((8, 12))
    );
    // enum, blob and unknown properties are no ranges
    assert_eq!(
        introspect_drm_prop_range(fd, id_of(&gpu, edp, "DPMS")),
        None
    );
    assert_eq!(
        introspect_drm_prop_range(fd, id_of(&gpu, edp, "EDID")),
        None
    );
    assert_eq!(introspect_drm_prop_range(fd, 0xdead), None);
}

#[test]
fn tile_blob_is_read_back() {
    let mut config = MockDrmConfig::single_output();
    config.connectors[0].tile = Some(b"7:1:2:1:0:0:1920:2160\0".to_vec());
    let (gpu, fd) = atomic_client(config);
    let connector = gpu.snapshot().connectors[0].id;

    let mut props = DrmConnectorProps::default();
    assert!(get_drm_connector_props(
        fd.as_raw_fd(),
        connector,
        &mut props
    ));
    assert_eq!(props.values.tile, id_of(&gpu, connector, "TILE"));
    assert_eq!(
        get_drm_prop_blob(fd.as_raw_fd(), connector, props.values.tile),
        Some(b"7:1:2:1:0:0:1920:2160\0".to_vec())
    );
}
