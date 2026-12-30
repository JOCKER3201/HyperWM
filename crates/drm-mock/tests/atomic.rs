//! Atomic commits on the mock device: property validation, the modeset
//! rules, TEST_ONLY, NONBLOCK and EBUSY, page-flip events, out- and in-fences,
//! asynchronous flips and the recorded commits (include/uapi/drm/drm_mode.h:
//! DRM_IOCTL_MODE_ATOMIC and the KMS atomic documentation).

mod common;

use std::os::fd::{AsFd, FromRawFd, OwnedFd};

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

#[test]
fn a_modeset_lights_up_the_output() {
    let gpu = Gpu::single();
    let fb = gpu.modeset(0, 0);
    let state = gpu.drm.snapshot();
    let crtc = &state.crtcs[0];
    assert!(crtc.active && crtc.enabled);
    assert_eq!(
        crtc.mode.map(|m| (m.hdisplay, m.vdisplay)),
        Some((1920, 1080))
    );
    let plane = state.primary_plane(0).unwrap();
    assert_eq!(plane.fb_id, fb);
    assert_eq!(plane.crtc_id, crtc.id);
    assert_eq!(plane.src, [0, 0, 1920 << 16, 1080 << 16]);
    assert_eq!(plane.crtc_rect, (0, 0, 1920, 1080));
    assert_eq!(state.connectors[0].crtc_id, crtc.id);
    assert_eq!(state.connectors[0].encoder_id, state.encoders[0].id);
    assert!(state.framebuffer(fb).unwrap().in_use);
    // A blocking commit leaves no flip pending.
    assert!(!crtc.flip_pending);
}

#[test]
fn modesets_need_allow_modeset() {
    let gpu = Gpu::single();
    let (req, _) = gpu.modeset_req(0, 0);
    assert_errno(drm_mode_atomic_commit(gpu.fd(), &req, 0, 0), Errno::INVAL);
    assert!(!gpu.drm.snapshot().crtcs[0].active);
    drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0).unwrap();

    let crtc = gpu.crtc(0);
    // A page flip (new FB only) needs no modeset.
    let (fb2, _) = gpu.dumb_fb(1920, 1080);
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(gpu.primary(0), "FB_ID", fb2 as u64),
        0,
        0,
    )
    .unwrap();
    // A fresh blob with the same mode still changes MODE_ID: a modeset.
    let (blob, _) = gpu.mode_blob(0);
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(crtc, "MODE_ID", blob as u64), 0, 0),
        Errno::INVAL,
    );
    // So does turning the CRTC off (DPMS) ...
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(crtc, "ACTIVE", 0), 0, 0),
        Errno::INVAL,
    );
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(crtc, "ACTIVE", 0),
        DRM_MODE_ATOMIC_ALLOW_MODESET,
        0,
    )
    .unwrap();
    let state = gpu.drm.snapshot();
    // ... which keeps the mode and the planes (enabled but inactive).
    assert!(!state.crtcs[0].active && state.crtcs[0].enabled);
    assert_eq!(state.primary_plane(0).unwrap().fb_id, fb2);
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(crtc, "ACTIVE", 1),
        DRM_MODE_ATOMIC_ALLOW_MODESET,
        0,
    )
    .unwrap();
    // max bpc and Colorspace changes renegotiate the link.
    let conn = gpu.connector(0);
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(conn, "max bpc", 8), 0, 0),
        Errno::INVAL,
    );
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(conn, "max bpc", 8),
        DRM_MODE_ATOMIC_ALLOW_MODESET,
        0,
    )
    .unwrap();
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(conn, "Colorspace", 9), 0, 0),
        Errno::INVAL,
    );
    // Setting a property to its current value changes nothing.
    drm_mode_atomic_commit(gpu.fd(), &gpu.one(conn, "max bpc", 8), 0, 0).unwrap();
    // content type and HDR metadata need no modeset.
    drm_mode_atomic_commit(gpu.fd(), &gpu.one(conn, "content type", 4), 0, 0).unwrap();
    assert_eq!(gpu.drm.snapshot().connectors[0].content_type, Some(4));
}

#[test]
fn test_only_never_changes_state() {
    let gpu = Gpu::single();
    let before = format!("{:?}", gpu.drm.snapshot().crtcs);
    let (req, _) = gpu.modeset_req(0, 0);
    drm_mode_atomic_commit(
        gpu.fd(),
        &req,
        DRM_MODE_ATOMIC_TEST_ONLY | DRM_MODE_ATOMIC_ALLOW_MODESET,
        0,
    )
    .unwrap();
    assert_eq!(format!("{:?}", gpu.drm.snapshot().crtcs), before);
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_TEST_ONLY, 0),
        Errno::INVAL,
    );
    // TEST_ONLY with an event is a contradiction.
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &req,
            DRM_MODE_ATOMIC_TEST_ONLY | DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_ATOMIC_ALLOW_MODESET,
            0,
        ),
        Errno::INVAL,
    );
    let commits = gpu.drm.commits();
    assert!(commits[0].is_test_only() && commits[0].succeeded());
    assert_eq!(commits[1].error, Some(Errno::INVAL));
}

#[test]
fn crtc_and_connector_rules() {
    let gpu = Gpu::dual();
    let crtc0 = gpu.crtc(0);
    let (blob, _) = gpu.mode_blob(0);
    // ACTIVE without a mode.
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &gpu.one(crtc0, "ACTIVE", 1),
            DRM_MODE_ATOMIC_ALLOW_MODESET,
            0,
        ),
        Errno::INVAL,
    );
    // A mode without a connector.
    let mut req = gpu.one(crtc0, "MODE_ID", blob as u64);
    drm_mode_atomic_add_property(&mut req, crtc0, gpu.prop(crtc0, "ACTIVE"), 1).unwrap();
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0),
        Errno::INVAL,
    );
    // Two connectors on one CRTC (no cloning).
    let mut both = drm_mode_atomic_alloc();
    for (obj, name, value) in [
        (crtc0, "MODE_ID", blob as u64),
        (crtc0, "ACTIVE", 1),
        (gpu.connector(0), "CRTC_ID", crtc0 as u64),
        (gpu.connector(1), "CRTC_ID", crtc0 as u64),
    ] {
        drm_mode_atomic_add_property(&mut both, obj, gpu.prop(obj, name), value).unwrap();
    }
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &both, DRM_MODE_ATOMIC_ALLOW_MODESET, 0),
        Errno::INVAL,
    );

    // A connector whose encoder cannot drive the CRTC.
    let mut config = MockDrmConfig::dual_output();
    config.connectors[1].possible_crtcs = 0b10;
    let gpu = Gpu::new(config);
    let (mut req, _) = gpu.modeset_req(1, 1);
    drm_mode_atomic_commit(
        gpu.fd(),
        &req,
        DRM_MODE_ATOMIC_ALLOW_MODESET | DRM_MODE_ATOMIC_TEST_ONLY,
        0,
    )
    .unwrap();
    drm_mode_atomic_add_property(
        &mut req,
        gpu.connector(1),
        gpu.prop(gpu.connector(1), "CRTC_ID"),
        gpu.crtc(0) as u64,
    )
    .unwrap();
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0),
        Errno::INVAL,
    );
}

#[test]
fn property_values_are_validated() {
    let gpu = Gpu::single();
    let crtc = gpu.crtc(0);
    let plane = gpu.primary(0);
    let conn = gpu.connector(0);
    let commit = |obj, prop, value| {
        let mut req = drm_mode_atomic_alloc();
        drm_mode_atomic_add_property(&mut req, obj, prop, value).unwrap();
        drm_mode_atomic_commit(
            gpu.fd(),
            &req,
            DRM_MODE_ATOMIC_ALLOW_MODESET | DRM_MODE_ATOMIC_TEST_ONLY,
            0,
        )
    };
    // Unknown object, property not on the object.
    assert_errno(commit(0xdead, gpu.prop(crtc, "ACTIVE"), 1), Errno::NOENT);
    assert_errno(commit(crtc, gpu.prop(plane, "FB_ID"), 0), Errno::NOENT);
    // An encoder has no atomic properties.
    assert_errno(
        commit(gpu.resources().encoders[0], gpu.prop(crtc, "ACTIVE"), 0),
        Errno::INVAL,
    );
    // Immutable properties, DPMS through atomic.
    assert_errno(commit(plane, gpu.prop(plane, "type"), 1), Errno::INVAL);
    assert_errno(commit(conn, gpu.prop(conn, "EDID"), 0), Errno::INVAL);
    assert_errno(commit(conn, gpu.prop(conn, "DPMS"), 0), Errno::INVAL);
    // Out of range, unknown enum value, bad bitmask, two rotations at once.
    assert_errno(commit(crtc, gpu.prop(crtc, "ACTIVE"), 2), Errno::INVAL);
    assert_errno(commit(conn, gpu.prop(conn, "max bpc"), 12), Errno::INVAL);
    assert_errno(
        commit(conn, gpu.prop(conn, "content type"), 9),
        Errno::INVAL,
    );
    assert_errno(
        commit(plane, gpu.prop(plane, "rotation"), 1 << 7),
        Errno::INVAL,
    );
    assert_errno(
        commit(plane, gpu.prop(plane, "rotation"), 0b11),
        Errno::INVAL,
    );
    // References to missing objects and blobs.
    assert_errno(
        commit(plane, gpu.prop(plane, "FB_ID"), 0xdead),
        Errno::INVAL,
    );
    assert_errno(
        commit(plane, gpu.prop(plane, "CRTC_ID"), conn as u64),
        Errno::INVAL,
    );
    assert_errno(
        commit(crtc, gpu.prop(crtc, "MODE_ID"), 0xdead),
        Errno::INVAL,
    );
    // Blob sizes: a mode, a CTM, LUT entries, HDR metadata, damage rectangles.
    let small = drm_mode_create_property_blob(gpu.fd(), &[0u8; 12]).unwrap() as u64;
    assert_errno(commit(crtc, gpu.prop(crtc, "MODE_ID"), small), Errno::INVAL);
    assert_errno(commit(crtc, gpu.prop(crtc, "CTM"), small), Errno::INVAL);
    assert_errno(
        commit(
            crtc,
            gpu.prop(crtc, "GAMMA_LUT"),
            drm_mode_create_property_blob(gpu.fd(), &[0u8; 12]).unwrap() as u64,
        ),
        Errno::INVAL,
    );
    assert_errno(
        commit(plane, gpu.prop(plane, "FB_DAMAGE_CLIPS"), small),
        Errno::INVAL,
    );
    let bad_mode = DrmModeModeInfo {
        clock: 1000,
        hdisplay: 100,
        hsync_start: 90,
        ..Default::default()
    };
    let bad = drm_mode_create_property_blob(gpu.fd(), struct_bytes(&bad_mode)).unwrap() as u64;
    assert_errno(commit(crtc, gpu.prop(crtc, "MODE_ID"), bad), Errno::INVAL);
    // A valid CTM blob is accepted (the CRTC stays off, so nothing else changes).
    let ctm = drm_mode_create_property_blob(gpu.fd(), struct_bytes(&DrmColorCtm { matrix: [0; 9] }))
        .unwrap() as u64;
    commit(crtc, gpu.prop(crtc, "CTM"), ctm).unwrap();
}

#[test]
fn plane_rules() {
    let gpu = Gpu::dual();
    gpu.modeset(0, 0);
    let crtc0 = gpu.crtc(0);
    let crtc1 = gpu.crtc(1);
    let primary0 = gpu.primary(0);
    let primary1 = gpu.primary(1);
    let try_plane = |plane: u32, props: &[(&str, u64)]| {
        let mut req = drm_mode_atomic_alloc();
        for (name, value) in props {
            drm_mode_atomic_add_property(&mut req, plane, gpu.prop(plane, name), *value).unwrap();
        }
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_TEST_ONLY, 0)
    };
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    // A framebuffer without a CRTC, and a CRTC without a framebuffer.
    assert_errno(try_plane(primary0, &[("CRTC_ID", 0)]), Errno::INVAL);
    assert_errno(try_plane(primary0, &[("FB_ID", 0)]), Errno::INVAL);
    // A plane on a CRTC it cannot drive, and on a CRTC that is off.
    assert_errno(
        try_plane(primary1, &[("FB_ID", fb as u64), ("CRTC_ID", crtc0 as u64)]),
        Errno::INVAL,
    );
    assert_errno(
        try_plane(primary1, &[("FB_ID", fb as u64), ("CRTC_ID", crtc1 as u64)]),
        Errno::INVAL,
    );
    // The source rectangle must lie inside the framebuffer.
    assert_errno(try_plane(primary0, &[("SRC_X", 1 << 16)]), Errno::NOSPC);
    assert_errno(try_plane(primary0, &[("SRC_H", 1081 << 16)]), Errno::NOSPC);
    // A format the plane cannot scan out.
    let (argb64, _) = gpu.dumb_fb_format(64, 64, DRM_FORMAT_ARGB8888);
    let overlay = gpu.planes(DRM_PLANE_TYPE_OVERLAY, 0)[0];
    try_plane(
        overlay,
        &[
            ("FB_ID", argb64 as u64),
            ("CRTC_ID", crtc0 as u64),
            ("SRC_W", 64 << 16),
            ("SRC_H", 64 << 16),
            ("CRTC_W", 64),
            ("CRTC_H", 64),
        ],
    )
    .unwrap();
    let (rgb565, _) = gpu.dumb_fb_format(64, 64, DRM_FORMAT_RGB565);
    assert_errno(
        try_plane(
            overlay,
            &[("FB_ID", rgb565 as u64), ("CRTC_ID", crtc0 as u64)],
        ),
        Errno::INVAL,
    );
    // Positions that overflow.
    assert_errno(
        try_plane(primary0, &[("CRTC_X", i32::MAX as u64)]),
        Errno::RANGE,
    );
    // Cursors: no larger than the cursor cap, no scaling.
    let cursor = gpu.cursor(0);
    let (big, _) = gpu.dumb_fb_format(128, 128, DRM_FORMAT_ARGB8888);
    let cursor_props = |size: u64, src: u64| {
        vec![
            ("FB_ID", if size == 128 { big } else { argb64 } as u64),
            ("CRTC_ID", crtc0 as u64),
            ("SRC_W", src << 16),
            ("SRC_H", src << 16),
            ("CRTC_W", size),
            ("CRTC_H", size),
        ]
    };
    try_plane(cursor, &cursor_props(64, 64)).unwrap();
    assert_errno(try_plane(cursor, &cursor_props(128, 128)), Errno::INVAL);
    assert_errno(try_plane(cursor, &cursor_props(32, 64)), Errno::INVAL);
}

#[test]
fn nonblocking_flips_send_events_and_block_further_flips() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let plane = gpu.primary(0);
    let crtc = gpu.crtc(0);
    let (fb2, _) = gpu.dumb_fb(1920, 1080);
    let (fb3, _) = gpu.dumb_fb(1920, 1080);
    let flags = DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT;
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(plane, "FB_ID", fb2 as u64),
        flags,
        0x1234_5678_9abc,
    )
    .unwrap();
    let state = gpu.drm.snapshot();
    assert!(state.crtcs[0].flip_pending);
    assert_eq!(state.crtcs[0].pending_events, 1);
    // The state is already the new one.
    assert_eq!(state.primary_plane(0).unwrap().fb_id, fb2);
    // Nothing is written before the vblank.
    assert!(!readable(gpu.fd()));
    // A second non-blocking commit on the CRTC is EBUSY; TEST_ONLY is not.
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(plane, "FB_ID", fb3 as u64), flags, 0),
        Errno::BUSY,
    );
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(plane, "FB_ID", fb3 as u64),
        DRM_MODE_ATOMIC_TEST_ONLY,
        0,
    )
    .unwrap();

    let sequence = gpu.drm.snapshot().crtcs[0].sequence;
    assert_eq!(gpu.drm.complete_page_flips(), 1);
    let events = read_events(gpu.fd());
    assert_eq!(events.len(), 1);
    let event = vblank_event(&events[0]);
    assert_eq!(event.base.type_, DRM_EVENT_FLIP_COMPLETE);
    assert_eq!(event.base.length, 32);
    assert_eq!(event.user_data, 0x1234_5678_9abc);
    assert_eq!(event.crtc_id, crtc);
    assert_eq!(event.sequence as u64, sequence + 1);
    let state = gpu.drm.snapshot();
    let ns = state.crtcs[0].last_vblank_ns;
    assert_eq!(
        (event.tv_sec as i64, event.tv_usec as i64),
        (ns / 1_000_000_000, ns % 1_000_000_000 / 1000)
    );
    assert!(!state.crtcs[0].flip_pending);

    // The next flip goes through, and libdrm's handler sees the event.
    drm_mode_atomic_commit(gpu.fd(), &gpu.one(plane, "FB_ID", fb3 as u64), flags, 7).unwrap();
    gpu.drm.complete_page_flips();
    let seen = std::cell::RefCell::new(Vec::new());
    let mut ctx = DrmEventContext {
        page_flip_handler2: Some(Box::new(|seq, _, _, crtc_id, data| {
            seen.borrow_mut().push((seq, crtc_id, data))
        })),
        ..Default::default()
    };
    drm_handle_event(gpu.fd(), &mut ctx).unwrap();
    drop(ctx);
    assert_eq!(seen.into_inner(), vec![(sequence as u32 + 2, crtc, 7)]);
}

#[test]
fn events_are_queued_per_open_file_and_written_whole() {
    let gpu = Gpu::dual();
    gpu.modeset(0, 0);
    gpu.modeset(1, 1);
    let flags = DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT;
    // One commit touching both CRTCs gets one event per CRTC.
    let (fb0, _) = gpu.dumb_fb(1920, 1080);
    let (fb1, _) = gpu.dumb_fb(2560, 1440);
    let mut req = gpu.one(gpu.primary(0), "FB_ID", fb0 as u64);
    drm_mode_atomic_add_property(
        &mut req,
        gpu.primary(1),
        gpu.prop(gpu.primary(1), "FB_ID"),
        fb1 as u64,
    )
    .unwrap();
    drm_mode_atomic_commit(gpu.fd(), &req, flags, 42).unwrap();
    assert_eq!(gpu.drm.complete_page_flips(), 2);
    let events = read_events(gpu.fd());
    assert_eq!(events.len(), 2);
    let crtcs: Vec<u32> = events.iter().map(|e| vblank_event(e).crtc_id).collect();
    assert_eq!(crtcs, vec![gpu.crtc(0), gpu.crtc(1)]);
    assert!(events.iter().all(|e| vblank_event(e).user_data == 42));
    // Both events of a vblank come in one read: one drmHandleEvent sees both.
    let (fb0, _) = gpu.dumb_fb(1920, 1080);
    let (fb1, _) = gpu.dumb_fb(2560, 1440);
    let mut req = gpu.one(gpu.primary(0), "FB_ID", fb0 as u64);
    drm_mode_atomic_add_property(
        &mut req,
        gpu.primary(1),
        gpu.prop(gpu.primary(1), "FB_ID"),
        fb1 as u64,
    )
    .unwrap();
    drm_mode_atomic_commit(gpu.fd(), &req, flags, 43).unwrap();
    gpu.drm.complete_page_flips();
    let seen = std::cell::RefCell::new(Vec::new());
    let mut ctx = DrmEventContext {
        page_flip_handler2: Some(Box::new(|_, _, _, crtc_id, data| {
            seen.borrow_mut().push((crtc_id, data))
        })),
        ..Default::default()
    };
    drm_handle_event(gpu.fd(), &mut ctx).unwrap();
    drop(ctx);
    assert_eq!(
        seen.into_inner(),
        vec![(gpu.crtc(0), 43), (gpu.crtc(1), 43)]
    );
    assert!(!readable(gpu.fd()));
    // Without CRTC_IN_VBLANK_EVENT the CRTC id stays 0.
    let mut config = MockDrmConfig::single_output();
    config.caps.crtc_in_vblank_event = false;
    let gpu = Gpu::new(config);
    gpu.modeset(0, 0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(gpu.primary(0), "FB_ID", fb as u64),
        flags,
        1,
    )
    .unwrap();
    gpu.drm.complete_page_flips();
    assert_eq!(vblank_event(&read_events(gpu.fd())[0]).crtc_id, 0);
}

#[test]
fn event_rules() {
    let gpu = Gpu::single();
    let flags = DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT;
    // An event needs a CRTC in the commit ...
    let conn = gpu.connector(0);
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(conn, "content type", 1), flags, 0),
        Errno::INVAL,
    );
    // ... that is on, or turns on or off.
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(gpu.crtc(0), "VRR_ENABLED", 1), flags, 0),
        Errno::INVAL,
    );
    let (req, _) = gpu.modeset_req(0, 0);
    drm_mode_atomic_commit(gpu.fd(), &req, flags | DRM_MODE_ATOMIC_ALLOW_MODESET, 3).unwrap();
    gpu.drm.complete_page_flips();
    assert_eq!(read_events(gpu.fd()).len(), 1);
    // Unknown flags and a non-zero reserved field.
    let mut raw = DrmModeAtomic {
        flags: 0x8000,
        ..Default::default()
    };
    // SAFETY: no objects, so no arrays are read.
    assert_errno(
        unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_ATOMIC, &mut raw) },
        Errno::INVAL,
    );
    let mut raw = DrmModeAtomic {
        reserved: 1,
        ..Default::default()
    };
    // SAFETY: as above.
    assert_errno(
        unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_ATOMIC, &mut raw) },
        Errno::INVAL,
    );
}

#[test]
fn atomic_needs_the_client_cap() {
    let gpu = Gpu::single();
    let legacy = gpu.drm.open_primary().unwrap();
    // Closing the master fd leaves the device without master; the legacy
    // client takes it.
    drop(gpu.fd);
    drm_set_master(&legacy).unwrap();
    let mut raw = DrmModeAtomic::default();
    // SAFETY: no objects, so no arrays are read.
    assert_errno(
        unsafe { drm_ioctl(&legacy, DRM_IOCTL_MODE_ATOMIC, &mut raw) },
        Errno::INVAL,
    );
}

#[test]
fn out_fences_signal_at_the_flip() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let crtc = gpu.crtc(0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let mut fence_fd: i32 = 1234;
    let mut req = gpu.one(gpu.primary(0), "FB_ID", fb as u64);
    drm_mode_atomic_add_property(
        &mut req,
        crtc,
        gpu.prop(crtc, "OUT_FENCE_PTR"),
        &mut fence_fd as *mut i32 as u64,
    )
    .unwrap();
    // TEST_ONLY writes -1.
    drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_TEST_ONLY, 0).unwrap();
    assert_eq!(fence_fd, -1);
    drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_NONBLOCK, 0).unwrap();
    assert!(fence_fd >= 0);
    // SAFETY: the device created this fd for us.
    let fence_file = unsafe { OwnedFd::from_raw_fd(fence_fd) };
    let fence = MockFence::from_sync_file(&fence_file).unwrap();
    assert!(!fence.is_signaled());
    assert!(!readable(&fence_file));
    // The property reads back as 0.
    assert_eq!(gpu.value(crtc, "OUT_FENCE_PTR"), 0);
    gpu.drm.complete_page_flips();
    assert!(fence.is_signaled());
    assert!(readable(&fence_file));
    // A failing commit writes -1 as well.
    let mut req = gpu.one(gpu.primary(0), "SRC_X", 1 << 16);
    let mut fence_fd: i32 = 99;
    drm_mode_atomic_add_property(
        &mut req,
        crtc,
        gpu.prop(crtc, "OUT_FENCE_PTR"),
        &mut fence_fd as *mut i32 as u64,
    )
    .unwrap();
    assert_errno(drm_mode_atomic_commit(gpu.fd(), &req, 0, 0), Errno::NOSPC);
    assert_eq!(fence_fd, -1);
}

#[test]
fn in_fences_take_sync_files() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let plane = gpu.primary(0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let fence = MockFence::new();
    let file = fence.sync_file().unwrap();
    let raw = std::os::fd::AsRawFd::as_raw_fd(&file);
    let mut req = gpu.one(plane, "FB_ID", fb as u64);
    drm_mode_atomic_add_property(&mut req, plane, gpu.prop(plane, "IN_FENCE_FD"), raw as u64)
        .unwrap();
    drm_mode_atomic_commit(gpu.fd(), &req, 0, 0).unwrap();
    assert_eq!(
        gpu.drm.snapshot().primary_plane(0).unwrap().in_fence,
        Some(false)
    );
    assert_eq!(gpu.value(plane, "IN_FENCE_FD"), -1i64 as u64);
    fence.signal();
    assert_eq!(
        gpu.drm.snapshot().primary_plane(0).unwrap().in_fence,
        Some(true)
    );
    // An fd that is not a sync_file is refused.
    let not_a_fence = std::fs::File::open(env!("CARGO_MANIFEST_DIR")).unwrap();
    let raw = std::os::fd::AsRawFd::as_raw_fd(&not_a_fence);
    let req = gpu.one(plane, "IN_FENCE_FD", raw as u64);
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_TEST_ONLY, 0),
        Errno::INVAL,
    );
}

#[test]
fn async_flips_change_only_the_framebuffer() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let plane = gpu.primary(0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let flags = DRM_MODE_PAGE_FLIP_ASYNC | DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT;
    let mut req = gpu.one(plane, "FB_ID", fb as u64);
    // Unchanged values may come along.
    drm_mode_atomic_add_property(&mut req, plane, gpu.prop(plane, "CRTC_X"), 0).unwrap();
    drm_mode_atomic_commit(gpu.fd(), &req, flags, 0).unwrap();
    gpu.drm.complete_page_flips();
    let (fb2, _) = gpu.dumb_fb(1920, 1080);
    let mut req = gpu.one(plane, "FB_ID", fb2 as u64);
    drm_mode_atomic_add_property(&mut req, plane, gpu.prop(plane, "CRTC_X"), 5).unwrap();
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &req, flags, 0),
        Errno::INVAL,
    );
    // Cursor planes cannot flip asynchronously.
    let cursor = gpu.cursor(0);
    let (cfb, _) = gpu.dumb_fb_format(64, 64, DRM_FORMAT_ARGB8888);
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &gpu.one(cursor, "FB_ID", cfb as u64), flags, 0),
        Errno::INVAL,
    );
    // Without the cap, PAGE_FLIP_ASYNC is refused outright.
    let mut config = MockDrmConfig::single_output();
    config.caps.atomic_async_page_flip = false;
    let gpu = Gpu::new(config);
    gpu.modeset(0, 0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &gpu.one(gpu.primary(0), "FB_ID", fb as u64),
            flags,
            0,
        ),
        Errno::INVAL,
    );
}

#[test]
fn color_management_properties() {
    let gpu = Gpu::dual();
    gpu.modeset(1, 1);
    let crtc = gpu.crtc(1);
    let conn = gpu.connector(1);
    let lut: Vec<DrmColorLut> = (0..1024u16)
        .map(|i| DrmColorLut {
            red: i,
            green: i * 2,
            blue: i * 3,
            reserved: 0,
        })
        .collect();
    let lut_blob = drm_mode_create_property_blob(gpu.fd(), slice_bytes(&lut)).unwrap();
    let short_blob = drm_mode_create_property_blob(gpu.fd(), slice_bytes(&lut[..16])).unwrap();
    let ctm = DrmColorCtm {
        matrix: [1 << 32, 0, 0, 0, 1 << 32, 0, 0, 0, 1 << 32],
    };
    let ctm_blob = drm_mode_create_property_blob(gpu.fd(), struct_bytes(&ctm)).unwrap();
    let hdr = HdrOutputMetadata {
        metadata_type: 0,
        hdmi_metadata_type1: HdrMetadataInfoframe {
            eotf: 2,
            max_cll: 1000,
            max_fall: 400,
            ..Default::default()
        },
        pad: 0,
    };
    let hdr_blob = drm_mode_create_property_blob(gpu.fd(), struct_bytes(&hdr)).unwrap();
    // A LUT must have GAMMA_LUT_SIZE entries.
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &gpu.one(crtc, "GAMMA_LUT", short_blob as u64),
            0,
            0,
        ),
        Errno::INVAL,
    );
    let mut req = gpu.one(crtc, "GAMMA_LUT", lut_blob as u64);
    for (obj, name, value) in [
        (crtc, "DEGAMMA_LUT", lut_blob as u64),
        (crtc, "CTM", ctm_blob as u64),
        (crtc, "VRR_ENABLED", 1),
        (conn, "HDR_OUTPUT_METADATA", hdr_blob as u64),
    ] {
        drm_mode_atomic_add_property(&mut req, obj, gpu.prop(obj, name), value).unwrap();
    }
    drm_mode_atomic_commit(gpu.fd(), &req, 0, 0).unwrap();
    let state = gpu.drm.snapshot();
    assert_eq!(state.crtcs[1].gamma_lut.as_deref(), Some(&lut[..]));
    assert_eq!(state.crtcs[1].degamma_lut.as_deref(), Some(&lut[..]));
    assert_eq!(state.crtcs[1].ctm, Some(ctm));
    assert!(state.crtcs[1].vrr_enabled);
    assert_eq!(state.connectors[1].hdr_output_metadata, Some(hdr));
    assert_eq!(state.connectors[1].vrr_capable, Some(true));
    // The connector's Colorspace for wide gamut, with a modeset.
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(conn, "Colorspace", 9),
        DRM_MODE_ATOMIC_ALLOW_MODESET,
        0,
    )
    .unwrap();
    assert_eq!(gpu.drm.snapshot().connectors[1].colorspace, Some(9));
}

#[test]
fn link_status_is_never_downgraded_by_userspace() {
    let gpu = Gpu::single();
    let conn = gpu.connector(0);
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(conn, "link-status", DRM_MODE_LINK_STATUS_BAD as u64),
        0,
        0,
    )
    .unwrap();
    assert_eq!(
        gpu.value(conn, "link-status"),
        DRM_MODE_LINK_STATUS_GOOD as u64
    );
    // The hardware reports a bad link; userspace retrains it.
    assert!(
        gpu.drm
            .set_property(conn, "link-status", DRM_MODE_LINK_STATUS_BAD as u64)
    );
    assert_eq!(
        gpu.value(conn, "link-status"),
        DRM_MODE_LINK_STATUS_BAD as u64
    );
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(conn, "link-status", DRM_MODE_LINK_STATUS_GOOD as u64),
        0,
        0,
    )
    .unwrap();
    assert_eq!(
        gpu.value(conn, "link-status"),
        DRM_MODE_LINK_STATUS_GOOD as u64
    );
}

#[test]
fn injected_failures_and_records() {
    let gpu = Gpu::single();
    let (req, _) = gpu.modeset_req(0, 0);
    gpu.drm.fail_next_commits(2, Errno::NOMEM);
    // TEST_ONLY commits are not counted.
    drm_mode_atomic_commit(
        gpu.fd(),
        &req,
        DRM_MODE_ATOMIC_TEST_ONLY | DRM_MODE_ATOMIC_ALLOW_MODESET,
        0,
    )
    .unwrap();
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0),
        Errno::NOMEM,
    );
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 0),
        Errno::NOMEM,
    );
    gpu.drm.fail_next_test_commits(1, Errno::INVAL);
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &req,
            DRM_MODE_ATOMIC_TEST_ONLY | DRM_MODE_ATOMIC_ALLOW_MODESET,
            0,
        ),
        Errno::INVAL,
    );
    drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_ALLOW_MODESET, 99).unwrap();
    let commits = gpu.drm.commits();
    assert_eq!(commits.len(), 5);
    let last = commits.last().unwrap();
    assert_eq!(last.kind, MockCommitKind::Atomic);
    assert_eq!(last.flags, DRM_MODE_ATOMIC_ALLOW_MODESET);
    assert_eq!(last.user_data, 99);
    assert!(last.succeeded());
    assert_eq!(last.value(gpu.crtc(0), "ACTIVE"), Some(1));
    assert!(last.sets("MODE_ID"));
    assert_eq!(last.props.len(), req.len());
    assert_eq!(commits[1].error, Some(Errno::NOMEM));
    gpu.drm.clear_commits();
    assert!(gpu.drm.commits().is_empty());
}

#[test]
fn the_device_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<MockDrm>();
    assert_send_sync::<std::sync::Arc<MockDrm>>();
}

#[test]
fn commits_from_another_thread() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let req = gpu.one(gpu.primary(0), "FB_ID", fb as u64);
    let fd = gpu.fd.try_clone().unwrap();
    std::thread::spawn(move || {
        drm_mode_atomic_commit(
            &fd,
            &req,
            DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT,
            5,
        )
        .unwrap()
    })
    .join()
    .unwrap();
    gpu.drm.complete_page_flips();
    assert_eq!(vblank_event(&read_events(gpu.fd.as_fd())[0]).user_data, 5);
}

/// A request that shows `fb` on the primary plane of CRTC 0 at `(x, y)` with a
/// `w`x`h` source and a `cw`x`ch` destination.
fn place(
    gpu: &Gpu,
    fb: u32,
    (x, y): (i32, i32),
    (w, h): (u64, u64),
    (cw, ch): (u64, u64),
) -> DrmModeAtomicReq {
    let plane = gpu.primary(0);
    let mut req = drm_mode_atomic_alloc();
    for (name, value) in [
        ("FB_ID", fb as u64),
        ("SRC_W", w << 16),
        ("SRC_H", h << 16),
        ("CRTC_X", x as i64 as u64),
        ("CRTC_Y", y as i64 as u64),
        ("CRTC_W", cw),
        ("CRTC_H", ch),
    ] {
        drm_mode_atomic_add_property(&mut req, plane, gpu.prop(plane, name), value).unwrap();
    }
    req
}

#[test]
fn planes_that_cannot_be_positioned_cover_their_crtc() {
    // drm_atomic_helper_check_plane_state with can_position = false and no scaling (virtio-gpu's
    // primary plane): a visible plane, clipped to the mode, must be the whole mode at 1:1.
    let mut config = MockDrmConfig::single_output();
    config.planes[0].can_position = false;
    let gpu = Gpu::new(config);
    gpu.modeset(0, 0);
    let flags = DRM_MODE_ATOMIC_TEST_ONLY;
    let (small, _) = gpu.dumb_fb(1280, 720);
    let (exact, _) = gpu.dumb_fb(1920, 1080);
    let (large, _) = gpu.dumb_fb(2560, 1440);

    // a buffer smaller than the mode leaves part of the CRTC uncovered
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &place(&gpu, small, (0, 0), (1280, 720), (1280, 720)),
            flags,
            0,
        ),
        Errno::INVAL,
    );
    // so does a buffer of the right size at an offset
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &place(&gpu, exact, (8, 0), (1920, 1080), (1920, 1080)),
            flags,
            0,
        ),
        Errno::INVAL,
    );
    // and scaling is refused before anything else
    assert_errno(
        drm_mode_atomic_commit(
            gpu.fd(),
            &place(&gpu, small, (0, 0), (1280, 720), (1920, 1080)),
            flags,
            0,
        ),
        Errno::RANGE,
    );
    // the mode's size at the origin is fine, and a larger buffer is clipped to the mode
    drm_mode_atomic_commit(
        gpu.fd(),
        &place(&gpu, exact, (0, 0), (1920, 1080), (1920, 1080)),
        flags,
        0,
    )
    .unwrap();
    drm_mode_atomic_commit(
        gpu.fd(),
        &place(&gpu, large, (0, 0), (2560, 1440), (2560, 1440)),
        flags,
        0,
    )
    .unwrap();
    // a plane pushed entirely off the CRTC is invisible, which needs no covering
    drm_mode_atomic_commit(
        gpu.fd(),
        &place(&gpu, small, (1920, 0), (1280, 720), (1280, 720)),
        flags,
        0,
    )
    .unwrap();

    // a plane that can be positioned (the default) takes the small buffer anywhere
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let (small, _) = gpu.dumb_fb(1280, 720);
    drm_mode_atomic_commit(
        gpu.fd(),
        &place(&gpu, small, (8, 8), (1280, 720), (1280, 720)),
        flags,
        0,
    )
    .unwrap();
}

#[test]
fn planes_cannot_switch_crtcs_in_one_commit() {
    // drm_atomic_plane_check: a plane enabled on one CRTC has to be disabled before another CRTC takes it.
    let gpu = Gpu::dual();
    gpu.modeset(0, 0);
    gpu.modeset(1, 1);
    let overlay = gpu.planes(DRM_PLANE_TYPE_OVERLAY, 0)[0];
    let (fb, _) = gpu.dumb_fb(256, 256);
    let show_on = |crtc: u32| {
        let mut req = drm_mode_atomic_alloc();
        for (name, value) in [
            ("FB_ID", fb as u64),
            ("CRTC_ID", crtc as u64),
            ("SRC_W", 256 << 16),
            ("SRC_H", 256 << 16),
            ("CRTC_W", 256),
            ("CRTC_H", 256),
        ] {
            drm_mode_atomic_add_property(&mut req, overlay, gpu.prop(overlay, name), value)
                .unwrap();
        }
        req
    };
    drm_mode_atomic_commit(gpu.fd(), &show_on(gpu.crtc(0)), 0, 0).unwrap();
    assert_errno(
        drm_mode_atomic_commit(gpu.fd(), &show_on(gpu.crtc(1)), 0, 0),
        Errno::INVAL,
    );
    assert_eq!(gpu.value(overlay, "CRTC_ID"), gpu.crtc(0) as u64);

    // disabled first, it moves
    let mut off = gpu.one(overlay, "FB_ID", 0);
    drm_mode_atomic_add_property(&mut off, overlay, gpu.prop(overlay, "CRTC_ID"), 0).unwrap();
    drm_mode_atomic_commit(gpu.fd(), &off, 0, 0).unwrap();
    drm_mode_atomic_commit(gpu.fd(), &show_on(gpu.crtc(1)), 0, 0).unwrap();
    assert_eq!(gpu.value(overlay, "CRTC_ID"), gpu.crtc(1) as u64);
}

#[test]
fn damage_clips_are_rectangles_inside_the_framebuffer() {
    // drm_atomic_plane_check: x1 < x2, y1 < y2, no negative coordinates, bounded by the framebuffer
    // (which the kernel compares in 16.16 units, as it does the source rectangle).
    let gpu = Gpu::single();
    let fb = gpu.modeset(0, 0);
    let plane = gpu.primary(0);
    let with_clips = |clips: &[DrmModeRect]| {
        let blob = drm_mode_create_property_blob(gpu.fd(), slice_bytes(clips)).unwrap();
        let mut req = gpu.one(plane, "FB_ID", fb as u64);
        drm_mode_atomic_add_property(
            &mut req,
            plane,
            gpu.prop(plane, "FB_DAMAGE_CLIPS"),
            blob as u64,
        )
        .unwrap();
        drm_mode_atomic_commit(gpu.fd(), &req, DRM_MODE_ATOMIC_TEST_ONLY, 0)
    };
    let rect = |x1, y1, x2, y2| DrmModeRect { x1, y1, x2, y2 };
    with_clips(&[rect(0, 0, 1920, 1080), rect(10, 10, 20, 20)]).unwrap();
    assert_errno(with_clips(&[rect(10, 10, 10, 20)]), Errno::INVAL);
    assert_errno(
        with_clips(&[rect(0, 0, 20, 20), rect(10, 30, 20, 20)]),
        Errno::INVAL,
    );
    assert_errno(with_clips(&[rect(-1, 0, 20, 20)]), Errno::INVAL);
    assert_errno(
        with_clips(&[rect(0, 0, (1920 << 16) + 1, 20)]),
        Errno::INVAL,
    );
}
