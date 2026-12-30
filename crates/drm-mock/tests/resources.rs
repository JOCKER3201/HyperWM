//! Mode object queries of the mock device: version, caps, client caps,
//! resources, CRTCs, encoders, connectors, planes, properties and blobs, as
//! include/uapi/drm/drm.h and drm_mode.h define them.

mod common;

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

#[test]
fn version_reports_the_configured_driver() {
    let gpu = Gpu::single();
    let v = drm_get_version(gpu.fd()).unwrap();
    assert_eq!(v.name, "i915");
    assert_eq!(
        (v.version_major, v.version_minor, v.version_patchlevel),
        (1, 6, 0)
    );
    assert_eq!(v.date, "20230929");
    assert_eq!(v.desc, "Intel Graphics");

    // A short buffer gets the first bytes; the length reports the whole string.
    let mut name = [0u8; 2];
    let mut raw = DrmVersion {
        name_len: 2,
        name: name.as_mut_ptr(),
        ..Default::default()
    };
    // SAFETY: `name` holds `name_len` bytes; the other buffers are empty.
    unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_VERSION, &mut raw).unwrap() };
    assert_eq!(&name, b"i9");
    assert_eq!(raw.name_len, 4);
}

#[test]
fn caps_follow_the_configuration() {
    let gpu = Gpu::single();
    let cap = |c| drm_get_cap(gpu.fd(), c).unwrap();
    assert_eq!(cap(DRM_CAP_DUMB_BUFFER), 1);
    assert_eq!(
        cap(DRM_CAP_PRIME),
        DRM_PRIME_CAP_IMPORT | DRM_PRIME_CAP_EXPORT
    );
    assert_eq!(cap(DRM_CAP_TIMESTAMP_MONOTONIC), 1);
    assert_eq!(cap(DRM_CAP_ASYNC_PAGE_FLIP), 1);
    assert_eq!(cap(DRM_CAP_CURSOR_WIDTH), 64);
    assert_eq!(cap(DRM_CAP_CURSOR_HEIGHT), 64);
    assert_eq!(cap(DRM_CAP_ADDFB2_MODIFIERS), 1);
    assert_eq!(cap(DRM_CAP_CRTC_IN_VBLANK_EVENT), 1);
    assert_eq!(cap(DRM_CAP_SYNCOBJ), 1);
    assert_eq!(cap(DRM_CAP_SYNCOBJ_TIMELINE), 1);
    assert_eq!(cap(DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP), 1);
    assert_eq!(cap(DRM_CAP_DUMB_PREFERRED_DEPTH), 24);
    assert_errno(drm_get_cap(gpu.fd(), 0xffff), Errno::INVAL);

    let mut config = MockDrmConfig::single_output();
    config.caps.dumb_buffer = false;
    config.caps.prime_export = false;
    config.caps.cursor_width = 256;
    config.caps.addfb2_modifiers = false;
    let other = MockDrm::new(config);
    let fd = other.open_primary().unwrap();
    assert_eq!(drm_get_cap(&fd, DRM_CAP_DUMB_BUFFER).unwrap(), 0);
    assert_eq!(
        drm_get_cap(&fd, DRM_CAP_PRIME).unwrap(),
        DRM_PRIME_CAP_IMPORT
    );
    assert_eq!(drm_get_cap(&fd, DRM_CAP_CURSOR_WIDTH).unwrap(), 256);
    assert_eq!(drm_get_cap(&fd, DRM_CAP_ADDFB2_MODIFIERS).unwrap(), 0);
}

#[test]
fn client_caps_are_validated() {
    let drm = MockDrm::new(MockDrmConfig::single_output());
    let fd = drm.open_primary().unwrap();
    assert_errno(
        drm_set_client_cap(&fd, DRM_CLIENT_CAP_ATOMIC, 3),
        Errno::INVAL,
    );
    assert_errno(
        drm_set_client_cap(&fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 2),
        Errno::INVAL,
    );
    assert_errno(drm_set_client_cap(&fd, 99, 1), Errno::INVAL);
    // Writeback connectors and cursor hotspots need the atomic cap first.
    assert_errno(
        drm_set_client_cap(&fd, DRM_CLIENT_CAP_WRITEBACK_CONNECTORS, 1),
        Errno::INVAL,
    );
    // A device that is not virtualized has no cursor hotspots.
    assert_errno(
        drm_set_client_cap(&fd, DRM_CLIENT_CAP_CURSOR_PLANE_HOTSPOT, 1),
        Errno::OPNOTSUPP,
    );
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_ATOMIC, 1).unwrap();
    // The atomic cap implies universal planes.
    let state = drm.snapshot();
    assert!(state.files[0].atomic && state.files[0].universal_planes);
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_WRITEBACK_CONNECTORS, 1).unwrap();

    let mut legacy = MockDrmConfig::single_output();
    legacy.caps.atomic = false;
    let drm = MockDrm::new(legacy);
    let fd = drm.open_primary().unwrap();
    assert_errno(
        drm_set_client_cap(&fd, DRM_CLIENT_CAP_ATOMIC, 1),
        Errno::OPNOTSUPP,
    );
    drm_set_client_cap(&fd, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1).unwrap();
}

#[test]
fn resources_list_the_configured_objects() {
    let gpu = Gpu::dual();
    let res = gpu.resources();
    assert_eq!(res.crtcs.len(), 2);
    assert_eq!(res.connectors.len(), 2);
    assert_eq!(res.encoders.len(), 2);
    assert!(res.fbs.is_empty());
    assert_eq!(
        (res.min_width, res.min_height, res.max_width, res.max_height),
        (0, 0, 16384, 16384)
    );
    assert!(drm_is_kms(gpu.fd()) || drm_get_node_type_from_fd(gpu.fd()).is_err());

    // Framebuffers are listed only to the file that created them.
    let (fb, _) = gpu.dumb_fb(64, 64);
    assert_eq!(gpu.resources().fbs, vec![fb]);
    let other = gpu.drm.open_primary().unwrap();
    assert!(drm_mode_get_resources(&other).unwrap().fbs.is_empty());

    // A short id buffer is filled as far as it goes; the counts are complete.
    let mut crtcs = [0u32; 1];
    let mut raw = DrmModeCardRes {
        crtc_id_ptr: crtcs.as_mut_ptr() as u64,
        count_crtcs: 1,
        ..Default::default()
    };
    // SAFETY: `crtcs` holds `count_crtcs` ids; the other counts are zero.
    unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_GETRESOURCES, &mut raw).unwrap() };
    assert_eq!(raw.count_crtcs, 2);
    assert_eq!(crtcs[0], res.crtcs[0]);
}

#[test]
fn connectors_report_status_modes_and_edid() {
    let config = MockDrmConfig::single_output();
    let edid = config.connectors[0].edid.clone().unwrap();
    let gpu = Gpu::new(config);
    let conn = drm_mode_get_connector(gpu.fd(), gpu.connector(0)).unwrap();
    assert_eq!(conn.connector_type, DRM_MODE_CONNECTOR_EDP);
    assert_eq!(conn.connector_type_id, 1);
    assert_eq!(conn.connection, DRM_MODE_CONNECTED);
    assert_eq!((conn.mm_width, conn.mm_height), (344, 194));
    assert_eq!(conn.subpixel, DRM_MODE_SUBPIXEL_UNKNOWN);
    assert_eq!(conn.encoders, gpu.resources().encoders);
    assert_eq!(conn.encoder_id, 0);
    assert_eq!(conn.modes.len(), 1);
    let mode = conn.modes[0];
    assert_eq!(mode, {
        let mut m = cvt_rb_mode(1920, 1080, 60);
        m.type_ |= DRM_MODE_TYPE_PREFERRED;
        m
    });
    assert_eq!(mode.name(), "1920x1080");
    let blob = gpu.value(gpu.connector(0), "EDID");
    assert_eq!(
        drm_mode_get_property_blob(gpu.fd(), blob as u32)
            .unwrap()
            .data,
        edid
    );
    assert_eq!(gpu.value(gpu.connector(0), "max bpc"), 10);
    assert_eq!(
        gpu.value(gpu.connector(0), "link-status"),
        DRM_MODE_LINK_STATUS_GOOD as u64
    );
    assert_eq!(gpu.value(gpu.connector(0), "non-desktop"), 0);
    assert_errno(drm_mode_get_connector(gpu.fd(), 0xdead), Errno::NOENT);
}

#[test]
fn hotplug_updates_status_at_once_and_modes_at_the_next_probe() {
    let gpu = Gpu::single();
    let id = gpu.connector(0);
    gpu.drm.disconnect(0);
    // Status and EDID change on hotplug; the mode list waits for a probe.
    let current = drm_mode_get_connector_current(gpu.fd(), id).unwrap();
    assert_eq!(current.connection, DRM_MODE_DISCONNECTED);
    assert_eq!(current.modes.len(), 1);
    assert_eq!(gpu.value(id, "EDID"), 0);
    let probed = drm_mode_get_connector(gpu.fd(), id).unwrap();
    assert!(probed.modes.is_empty());
    assert_eq!((probed.mm_width, probed.mm_height), (0, 0));

    let modes = vec![cvt_rb_mode(1280, 720, 60), cvt_rb_mode(1024, 768, 60)];
    let edid = edid::build(&EdidSpec {
        manufacturer: "ABC".into(),
        timings: vec![(1280, 720, 60_000)],
        ..Default::default()
    });
    gpu.drm.connect(0, Some(edid.clone()), modes.clone());
    assert_eq!(
        drm_mode_get_connector_current(gpu.fd(), id)
            .unwrap()
            .modes
            .len(),
        0
    );
    // A probe by a client that is not master is demoted to a plain query.
    let other = gpu.drm.open_primary().unwrap();
    assert_eq!(drm_mode_get_connector(&other, id).unwrap().modes.len(), 0);
    let probed = drm_mode_get_connector(gpu.fd(), id).unwrap();
    assert_eq!(probed.connection, DRM_MODE_CONNECTED);
    assert_eq!(probed.modes, modes);
    let blob = gpu.value(id, "EDID");
    assert_eq!(
        drm_mode_get_property_blob(gpu.fd(), blob as u32)
            .unwrap()
            .data,
        edid
    );
    assert_eq!(drm_mode_get_connector(&other, id).unwrap().modes, modes);
}

#[test]
fn encoders_and_crtcs() {
    let gpu = Gpu::dual();
    let res = gpu.resources();
    let enc = drm_mode_get_encoder(gpu.fd(), res.encoders[0]).unwrap();
    assert_eq!(enc.encoder_type, DRM_MODE_ENCODER_TMDS);
    assert_eq!(enc.possible_crtcs, 0b11);
    assert_eq!(enc.crtc_id, 0);
    let crtc = drm_mode_get_crtc(gpu.fd(), res.crtcs[1]).unwrap();
    assert_eq!(crtc.crtc_id, res.crtcs[1]);
    assert_eq!(crtc.buffer_id, 0);
    assert!(!crtc.mode_valid);
    assert_eq!(crtc.gamma_size, 1024);

    let fb = gpu.modeset(1, 1);
    let enc = drm_mode_get_encoder(gpu.fd(), res.encoders[1]).unwrap();
    assert_eq!(enc.crtc_id, res.crtcs[1]);
    let crtc = drm_mode_get_crtc(gpu.fd(), res.crtcs[1]).unwrap();
    assert!(crtc.mode_valid);
    assert_eq!(crtc.buffer_id, fb);
    assert_eq!((crtc.mode.hdisplay, crtc.mode.vdisplay), (2560, 1440));
    assert_eq!(
        drm_mode_get_connector(gpu.fd(), res.connectors[1])
            .unwrap()
            .encoder_id,
        res.encoders[1]
    );
    assert_errno(drm_mode_get_crtc(gpu.fd(), res.connectors[0]), Errno::NOENT);
    assert_errno(drm_mode_get_encoder(gpu.fd(), res.crtcs[0]), Errno::NOENT);
}

#[test]
fn planes_are_listed_by_client_caps() {
    let drm = MockDrm::new(MockDrmConfig::dual_output());
    let plain = drm.open_primary().unwrap();
    // Without universal planes only overlays are listed.
    let overlays = drm_mode_get_plane_resources(&plain).unwrap().planes;
    assert_eq!(overlays.len(), 1);
    let overlay = drm_mode_get_plane(&plain, overlays[0]).unwrap();
    assert_eq!(overlay.possible_crtcs, 0b11);
    assert_eq!(
        overlay.formats,
        vec![DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_NV12]
    );
    drm_set_client_cap(&plain, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1).unwrap();
    let all = drm_mode_get_plane_resources(&plain).unwrap().planes;
    assert_eq!(all.len(), 5);
    let primary = drm_mode_get_plane(&plain, all[0]).unwrap();
    assert_eq!(primary.possible_crtcs, 0b01);
    assert_eq!(primary.formats.len(), 11);
    assert_eq!(
        (primary.crtc_id, primary.fb_id, primary.gamma_size),
        (0, 0, 0)
    );
}

#[test]
fn virtualized_cursor_planes_need_the_hotspot_cap() {
    let mut config = MockDrmConfig::single_output();
    config.caps.cursor_plane_hotspot = true;
    config.planes[1].has_hotspot = true;
    let gpu = Gpu::new(config);
    assert_eq!(
        drm_mode_get_plane_resources(gpu.fd()).unwrap().planes.len(),
        1
    );
    drm_set_client_cap(gpu.fd(), DRM_CLIENT_CAP_CURSOR_PLANE_HOTSPOT, 1).unwrap();
    let planes = drm_mode_get_plane_resources(gpu.fd()).unwrap().planes;
    assert_eq!(planes.len(), 2);
    let cursor = gpu.cursor(0);
    assert_eq!(gpu.value(cursor, "HOTSPOT_X"), 0);
    let hotspot = drm_mode_get_property(gpu.fd(), gpu.prop(cursor, "HOTSPOT_Y")).unwrap();
    assert_eq!(
        hotspot.flags,
        DRM_MODE_PROP_SIGNED_RANGE | DRM_MODE_PROP_ATOMIC
    );
}

#[test]
fn property_types_follow_the_uapi() {
    let gpu = Gpu::single();
    let plane = gpu.primary(0);
    let crtc = gpu.crtc(0);
    let conn = gpu.connector(0);
    let get = |obj, name| drm_mode_get_property(gpu.fd(), gpu.prop(obj, name)).unwrap();

    let type_ = get(plane, "type");
    assert_eq!(type_.flags, DRM_MODE_PROP_ENUM | DRM_MODE_PROP_IMMUTABLE);
    assert_eq!(type_.values, vec![0, 1, 2]);
    let names: Vec<&str> = type_.enums.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["Overlay", "Primary", "Cursor"]);
    assert_eq!(gpu.value(plane, "type"), DRM_PLANE_TYPE_PRIMARY);

    let crtc_x = get(plane, "CRTC_X");
    assert_eq!(
        crtc_x.flags,
        DRM_MODE_PROP_SIGNED_RANGE | DRM_MODE_PROP_ATOMIC
    );
    assert_eq!(crtc_x.values, vec![i32::MIN as i64 as u64, i32::MAX as u64]);
    assert_eq!(get(plane, "SRC_W").values, vec![0, u32::MAX as u64]);
    assert_eq!(get(plane, "CRTC_W").values, vec![0, i32::MAX as u64]);
    assert_eq!(
        get(plane, "IN_FENCE_FD").values,
        vec![-1i64 as u64, i32::MAX as u64]
    );
    assert_eq!(gpu.value(plane, "IN_FENCE_FD"), -1i64 as u64);

    let rotation = get(plane, "rotation");
    assert_eq!(rotation.flags, DRM_MODE_PROP_BITMASK);
    assert_eq!(rotation.values, vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(gpu.value(plane, "rotation"), 1);

    let fb_id = get(plane, "FB_ID");
    assert_eq!(fb_id.flags, DRM_MODE_PROP_OBJECT | DRM_MODE_PROP_ATOMIC);
    assert_eq!(fb_id.values, vec![DRM_MODE_OBJECT_FB as u64]);
    assert_eq!(
        get(plane, "CRTC_ID").values,
        vec![DRM_MODE_OBJECT_CRTC as u64]
    );
    // The connector's CRTC_ID is the same property object as the plane's.
    assert_eq!(gpu.prop(conn, "CRTC_ID"), gpu.prop(plane, "CRTC_ID"));

    let mode_id = get(crtc, "MODE_ID");
    assert_eq!(mode_id.flags, DRM_MODE_PROP_BLOB | DRM_MODE_PROP_ATOMIC);
    assert!(mode_id.values.is_empty() && mode_id.enums.is_empty());
    assert_eq!(get(crtc, "ACTIVE").values, vec![0, 1]);
    assert_eq!(
        get(crtc, "GAMMA_LUT_SIZE").flags,
        DRM_MODE_PROP_RANGE | DRM_MODE_PROP_IMMUTABLE
    );
    assert_eq!(gpu.value(crtc, "GAMMA_LUT_SIZE"), 1024);
    assert_eq!(gpu.value(crtc, "DEGAMMA_LUT_SIZE"), 1024);
    assert_eq!(get(crtc, "OUT_FENCE_PTR").values, vec![0, u64::MAX]);

    assert_eq!(
        get(conn, "EDID").flags,
        DRM_MODE_PROP_BLOB | DRM_MODE_PROP_IMMUTABLE
    );
    assert_eq!(get(conn, "max bpc").values, vec![6, 10]);
    let dpms: Vec<String> = get(conn, "DPMS")
        .enums
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(dpms, ["On", "Standby", "Suspend", "Off"]);
    let colorspace = get(conn, "Colorspace");
    assert!(
        colorspace
            .enums
            .iter()
            .any(|e| e.name == "BT2020_RGB" && e.value == 9)
    );
    assert!(
        colorspace
            .enums
            .iter()
            .any(|e| e.name == "Default" && e.value == 0)
    );
    let content: Vec<String> = get(conn, "content type")
        .enums
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(content, ["No Data", "Graphics", "Photo", "Cinema", "Game"]);
    assert_eq!(
        get(conn, "panel orientation").flags,
        DRM_MODE_PROP_ENUM | DRM_MODE_PROP_IMMUTABLE
    );

    assert_errno(drm_mode_get_property(gpu.fd(), crtc), Errno::NOENT);
}

#[test]
fn atomic_properties_are_hidden_from_legacy_clients() {
    let gpu = Gpu::single();
    let legacy = gpu.drm.open_primary().unwrap();
    let crtc = gpu.crtc(0);
    let atomic_props =
        drm_mode_object_get_properties(gpu.fd(), crtc, DRM_MODE_OBJECT_CRTC).unwrap();
    let legacy_props = drm_mode_object_get_properties(&legacy, crtc, DRM_MODE_OBJECT_CRTC).unwrap();
    let names = |fd, props: &DrmModeObjectProperties| -> Vec<String> {
        props
            .props
            .iter()
            .map(|p| drm_mode_get_property(fd, *p).unwrap().name)
            .collect()
    };
    let atomic_names = names(gpu.fd(), &atomic_props);
    let legacy_names = names(std::os::fd::AsFd::as_fd(&legacy), &legacy_props);
    for name in ["ACTIVE", "MODE_ID", "OUT_FENCE_PTR"] {
        assert!(atomic_names.iter().any(|n| n == name));
        assert!(!legacy_names.iter().any(|n| n == name));
    }
    assert!(legacy_names.iter().any(|n| n == "GAMMA_LUT"));
    assert_errno(
        drm_mode_object_get_properties(gpu.fd(), crtc, DRM_MODE_OBJECT_PLANE),
        Errno::NOENT,
    );
    assert_errno(
        drm_mode_object_get_properties(gpu.fd(), 0xdead, DRM_MODE_OBJECT_ANY),
        Errno::NOENT,
    );
}

#[test]
fn in_formats_lists_the_formats_with_modifiers() {
    let mut config = MockDrmConfig::single_output();
    config.planes[0].formats = vec![
        (
            DRM_FORMAT_XRGB8888,
            vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED],
        ),
        (DRM_FORMAT_RGB565, vec![]),
        (DRM_FORMAT_ARGB8888, vec![DRM_FORMAT_MOD_LINEAR]),
    ];
    let gpu = Gpu::new(config);
    let blob = gpu.value(gpu.primary(0), "IN_FORMATS");
    let blob = drm_mode_get_property_blob(gpu.fd(), blob as u32).unwrap();
    let mut iter = DrmModeFormatModifierIterator::default();
    let mut pairs = Vec::new();
    while drm_mode_format_modifier_blob_iter_next(&blob, &mut iter) {
        pairs.push((iter.fmt, iter.mod_));
    }
    pairs.sort_unstable();
    let mut expected = vec![
        (DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR),
        (DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED),
        (DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR),
    ];
    expected.sort_unstable();
    assert_eq!(pairs, expected);
    // The plane still offers the format without modifiers.
    let plane = drm_mode_get_plane(gpu.fd(), gpu.primary(0)).unwrap();
    assert_eq!(
        plane.formats,
        vec![DRM_FORMAT_XRGB8888, DRM_FORMAT_RGB565, DRM_FORMAT_ARGB8888]
    );

    let mut config = MockDrmConfig::single_output();
    config.caps.addfb2_modifiers = false;
    let gpu = Gpu::new(config);
    let names: Vec<String> =
        drm_mode_object_get_properties(gpu.fd(), gpu.primary(0), DRM_MODE_OBJECT_PLANE)
            .unwrap()
            .props
            .iter()
            .map(|p| drm_mode_get_property(gpu.fd(), *p).unwrap().name)
            .collect();
    assert!(!names.iter().any(|n| n == "IN_FORMATS"));
}

#[test]
fn property_blobs_belong_to_their_file() {
    let gpu = Gpu::single();
    let id = drm_mode_create_property_blob(gpu.fd(), b"hello").unwrap();
    assert_eq!(
        drm_mode_get_property_blob(gpu.fd(), id).unwrap().data,
        b"hello"
    );
    let other = gpu.drm.open_primary().unwrap();
    // Any file reads a blob; only its creator destroys it.
    assert_eq!(
        drm_mode_get_property_blob(&other, id).unwrap().data,
        b"hello"
    );
    assert_errno(drm_mode_destroy_property_blob(&other, id), Errno::PERM);
    drm_mode_destroy_property_blob(gpu.fd(), id).unwrap();
    assert_errno(drm_mode_get_property_blob(gpu.fd(), id), Errno::NOENT);
    assert_errno(drm_mode_destroy_property_blob(gpu.fd(), id), Errno::NOENT);

    // A zero-length blob is refused by the device as well.
    let mut raw = DrmModeCreateBlob::default();
    // SAFETY: a zero length reads nothing.
    let err = unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_CREATEPROPBLOB, &mut raw) };
    assert_errno(err, Errno::INVAL);
}

#[test]
fn a_destroyed_blob_lives_while_a_property_refers_to_it() {
    let gpu = Gpu::single();
    let (req, _) = gpu.modeset_req(0, 0);
    let blob = req
        .items()
        .find(|(_, p, _)| *p == gpu.prop(gpu.crtc(0), "MODE_ID"))
        .unwrap()
        .2 as u32;
    drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0).unwrap();
    drm_mode_destroy_property_blob(gpu.fd(), blob).unwrap();
    // Still in MODE_ID: readable, but no longer the file's.
    assert_eq!(
        drm_mode_get_property_blob(gpu.fd(), blob)
            .unwrap()
            .data
            .len(),
        std::mem::size_of::<DrmModeModeInfo>()
    );
    assert_eq!(gpu.drm.snapshot().blob(blob).unwrap().owner, None);
    assert_errno(drm_mode_destroy_property_blob(gpu.fd(), blob), Errno::PERM);
    // Once the CRTC lets go of it, it is freed.
    let mut off = drm_mode_atomic_alloc();
    let crtc = gpu.crtc(0);
    let plane = gpu.primary(0);
    for (obj, name) in [
        (crtc, "MODE_ID"),
        (crtc, "ACTIVE"),
        (gpu.connector(0), "CRTC_ID"),
        (plane, "FB_ID"),
        (plane, "CRTC_ID"),
    ] {
        drm_mode_atomic_add_property(&mut off, obj, gpu.prop(obj, name), 0).unwrap();
    }
    drm_mode_atomic_commit(gpu.fd(), &off, DRM_MODE_ATOMIC_ALLOW_MODESET, 0).unwrap();
    assert_errno(drm_mode_get_property_blob(gpu.fd(), blob), Errno::NOENT);
}

#[test]
fn tile_blobs_describe_tiled_monitors() {
    let mut config = MockDrmConfig::single_output();
    config.connectors[0].tile = Some(b"1:1:2:1:0:0:1920:2160".to_vec());
    let gpu = Gpu::new(config);
    let tile = gpu.value(gpu.connector(0), "TILE");
    assert_ne!(tile, 0);
    assert_eq!(
        drm_mode_get_property_blob(gpu.fd(), tile as u32)
            .unwrap()
            .data,
        b"1:1:2:1:0:0:1920:2160"
    );
    let prop = drm_mode_get_property(gpu.fd(), gpu.prop(gpu.connector(0), "TILE")).unwrap();
    assert_eq!(prop.flags, DRM_MODE_PROP_BLOB | DRM_MODE_PROP_IMMUTABLE);
}
