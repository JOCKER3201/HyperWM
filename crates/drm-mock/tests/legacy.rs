//! Legacy mode setting on the mock device: SETCRTC, PAGE_FLIP (with events,
//! async and targets), SETPLANE, CURSOR/CURSOR2, legacy gamma, SETPROPERTY
//! and the framebuffer removal rules (include/uapi/drm/drm_mode.h).

mod common;

use common::*;
use hyperwm_drm::*;
use hyperwm_drm_mock::*;
use rustix::io::Errno;

fn mode(gpu: &Gpu, connector: usize) -> DrmModeModeInfo {
    drm_mode_get_connector(gpu.fd(), gpu.connector(connector))
        .unwrap()
        .modes[0]
}

#[test]
fn setcrtc_sets_and_clears_a_mode() {
    let gpu = Gpu::single();
    let m = mode(&gpu, 0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let crtc = gpu.crtc(0);
    let conn = gpu.connector(0);
    drm_mode_set_crtc(gpu.fd(), crtc, fb, 0, 0, &[conn], Some(&m)).unwrap();
    let state = gpu.drm.snapshot();
    assert!(state.crtcs[0].active);
    assert_eq!(state.crtcs[0].mode, Some(m));
    assert_eq!(state.connectors[0].crtc_id, crtc);
    assert_eq!(state.primary_plane(0).unwrap().fb_id, fb);
    let info = drm_mode_get_crtc(gpu.fd(), crtc).unwrap();
    assert_eq!((info.buffer_id, info.mode_valid), (fb, true));
    // The mode blob SETCRTC made is the device's own.
    assert_eq!(state.blob(state.crtcs[0].mode_blob).unwrap().owner, None);

    // fb -1 keeps the current framebuffer; x/y pan inside a larger one.
    let (big, _) = gpu.dumb_fb(2000, 1200);
    drm_mode_set_crtc(gpu.fd(), crtc, big, 80, 120, &[conn], Some(&m)).unwrap();
    assert_eq!(
        gpu.drm.snapshot().primary_plane(0).unwrap().src,
        [80 << 16, 120 << 16, 1920 << 16, 1080 << 16]
    );
    drm_mode_set_crtc(gpu.fd(), crtc, u32::MAX, 0, 0, &[conn], Some(&m)).unwrap();
    assert_eq!(gpu.drm.snapshot().primary_plane(0).unwrap().fb_id, big);
    // The viewport must fit the framebuffer.
    assert_errno(
        drm_mode_set_crtc(gpu.fd(), crtc, big, 81, 121, &[conn], Some(&m)),
        Errno::NOSPC,
    );
    let (small, _) = gpu.dumb_fb(640, 480);
    assert_errno(
        drm_mode_set_crtc(gpu.fd(), crtc, small, 0, 0, &[conn], Some(&m)),
        Errno::NOSPC,
    );
    // Argument rules.
    assert_errno(
        drm_mode_set_crtc(gpu.fd(), crtc, fb, 0, 0, &[], Some(&m)),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_set_crtc(gpu.fd(), crtc, fb, 0, 0, &[conn], None),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_set_crtc(gpu.fd(), crtc, 0xdead, 0, 0, &[conn], Some(&m)),
        Errno::NOENT,
    );
    assert_errno(
        drm_mode_set_crtc(gpu.fd(), crtc, fb, 0, 0, &[0xdead], Some(&m)),
        Errno::NOENT,
    );
    assert_errno(
        drm_mode_set_crtc(gpu.fd(), 0xdead, fb, 0, 0, &[conn], Some(&m)),
        Errno::NOENT,
    );

    drm_mode_set_crtc(gpu.fd(), crtc, 0, 0, 0, &[], None).unwrap();
    let state = gpu.drm.snapshot();
    assert!(!state.crtcs[0].active && !state.crtcs[0].enabled);
    assert_eq!(state.connectors[0].crtc_id, 0);
    assert_eq!(state.primary_plane(0).unwrap().fb_id, 0);
    let records: Vec<MockCommitKind> = gpu.drm.commits().iter().map(|c| c.kind).collect();
    assert!(records.iter().all(|k| *k == MockCommitKind::SetCrtc));
    assert_eq!(gpu.drm.commits()[0].connectors, vec![conn]);
}

#[test]
fn setcrtc_moves_a_connector_and_turns_off_its_old_crtc() {
    let gpu = Gpu::dual();
    let m = mode(&gpu, 1);
    let (fb, _) = gpu.dumb_fb(2560, 1440);
    drm_mode_set_crtc(
        gpu.fd(),
        gpu.crtc(0),
        fb,
        0,
        0,
        &[gpu.connector(1)],
        Some(&m),
    )
    .unwrap();
    drm_mode_set_crtc(
        gpu.fd(),
        gpu.crtc(1),
        fb,
        0,
        0,
        &[gpu.connector(1)],
        Some(&m),
    )
    .unwrap();
    let state = gpu.drm.snapshot();
    assert_eq!(state.connectors[1].crtc_id, gpu.crtc(1));
    assert!(!state.crtcs[0].active && !state.crtcs[0].enabled);
    assert!(state.crtcs[1].active);
}

#[test]
fn legacy_page_flips() {
    let gpu = Gpu::single();
    let m = mode(&gpu, 0);
    let crtc = gpu.crtc(0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    let (fb2, _) = gpu.dumb_fb(1920, 1080);
    // No flip on an inactive CRTC.
    assert_errno(
        drm_mode_page_flip(gpu.fd(), crtc, fb2, DRM_MODE_PAGE_FLIP_EVENT, 1),
        Errno::INVAL,
    );
    drm_mode_set_crtc(gpu.fd(), crtc, fb, 0, 0, &[gpu.connector(0)], Some(&m)).unwrap();
    // Flags 0 and unknown flags are refused.
    assert_errno(drm_mode_page_flip(gpu.fd(), crtc, fb2, 0, 1), Errno::INVAL);
    assert_errno(
        drm_mode_page_flip(gpu.fd(), crtc, fb2, 0x100, 1),
        Errno::INVAL,
    );
    drm_mode_page_flip(gpu.fd(), crtc, fb2, DRM_MODE_PAGE_FLIP_EVENT, 77).unwrap();
    assert_eq!(gpu.drm.snapshot().primary_plane(0).unwrap().fb_id, fb2);
    assert_errno(
        drm_mode_page_flip(gpu.fd(), crtc, fb, DRM_MODE_PAGE_FLIP_EVENT, 78),
        Errno::BUSY,
    );
    gpu.drm.complete_page_flips();
    let events = read_events(gpu.fd());
    assert_eq!(events.len(), 1);
    let event = vblank_event(&events[0]);
    assert_eq!(
        (event.base.type_, event.user_data, event.crtc_id),
        (DRM_EVENT_FLIP_COMPLETE, 77, crtc)
    );
    // Async flips.
    drm_mode_page_flip(
        gpu.fd(),
        crtc,
        fb,
        DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_ASYNC,
        79,
    )
    .unwrap();
    gpu.drm.complete_page_flips();
    // A flip may not change the format.
    let (argb, _) = gpu.dumb_fb_format(1920, 1080, DRM_FORMAT_ARGB8888);
    assert_errno(
        drm_mode_page_flip(gpu.fd(), crtc, argb, DRM_MODE_PAGE_FLIP_EVENT, 80),
        Errno::INVAL,
    );
    let record = gpu
        .drm
        .commits()
        .into_iter()
        .rfind(|c| c.kind == MockCommitKind::PageFlip && c.succeeded())
        .unwrap();
    assert_eq!(
        (record.crtc_id, record.fb_id, record.user_data),
        (crtc, fb, 79)
    );

    let mut config = MockDrmConfig::single_output();
    config.caps.async_page_flip = false;
    let gpu = Gpu::new(config);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    drm_mode_set_crtc(
        gpu.fd(),
        gpu.crtc(0),
        fb,
        0,
        0,
        &[gpu.connector(0)],
        Some(&m),
    )
    .unwrap();
    assert_errno(
        drm_mode_page_flip(
            gpu.fd(),
            gpu.crtc(0),
            fb,
            DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_ASYNC,
            1,
        ),
        Errno::INVAL,
    );
}

#[test]
fn targeted_page_flips() {
    let gpu = Gpu::single();
    let m = mode(&gpu, 0);
    let crtc = gpu.crtc(0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    drm_mode_set_crtc(gpu.fd(), crtc, fb, 0, 0, &[gpu.connector(0)], Some(&m)).unwrap();
    gpu.drm.complete_page_flips();
    let seq = gpu.drm.snapshot().crtcs[0].sequence as u32;
    let flip = |flags, sequence| {
        let mut req = DrmModeCrtcPageFlipTarget {
            crtc_id: crtc,
            fb_id: fb,
            flags,
            sequence,
            user_data: 3,
        };
        // SAFETY: the target variant has the layout and number of DRM_IOCTL_MODE_PAGE_FLIP.
        unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_PAGE_FLIP, &mut req) }
    };
    // Only the current or the next vblank can be targeted.
    assert_errno(
        flip(
            DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_TARGET_RELATIVE,
            2,
        ),
        Errno::INVAL,
    );
    assert_errno(
        flip(
            DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_TARGET_ABSOLUTE,
            seq + 5,
        ),
        Errno::INVAL,
    );
    assert_errno(
        flip(
            DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_TARGET,
            seq + 1,
        ),
        Errno::INVAL,
    );
    flip(
        DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_TARGET_ABSOLUTE,
        seq + 1,
    )
    .unwrap();
    gpu.drm.complete_page_flips();
    flip(
        DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_TARGET_RELATIVE,
        1,
    )
    .unwrap();
    // Without a target the field is reserved.
    gpu.drm.complete_page_flips();
    assert_errno(flip(DRM_MODE_PAGE_FLIP_EVENT, 1), Errno::INVAL);

    let mut config = MockDrmConfig::single_output();
    config.caps.page_flip_target = false;
    let gpu = Gpu::new(config);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    drm_mode_set_crtc(
        gpu.fd(),
        gpu.crtc(0),
        fb,
        0,
        0,
        &[gpu.connector(0)],
        Some(&m),
    )
    .unwrap();
    let mut req = DrmModeCrtcPageFlipTarget {
        crtc_id: gpu.crtc(0),
        fb_id: fb,
        flags: DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_TARGET_RELATIVE,
        sequence: 1,
        user_data: 0,
    };
    // SAFETY: as above.
    assert_errno(
        unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_PAGE_FLIP, &mut req) },
        Errno::INVAL,
    );
}

#[test]
fn injected_failures_hit_legacy_commits() {
    let gpu = Gpu::single();
    let m = mode(&gpu, 0);
    let (fb, _) = gpu.dumb_fb(1920, 1080);
    gpu.drm.fail_next_commits(1, Errno::NOSPC);
    assert_errno(
        drm_mode_set_crtc(
            gpu.fd(),
            gpu.crtc(0),
            fb,
            0,
            0,
            &[gpu.connector(0)],
            Some(&m),
        ),
        Errno::NOSPC,
    );
    drm_mode_set_crtc(
        gpu.fd(),
        gpu.crtc(0),
        fb,
        0,
        0,
        &[gpu.connector(0)],
        Some(&m),
    )
    .unwrap();
    gpu.drm.fail_next_commits(1, Errno::INVAL);
    assert_errno(
        drm_mode_page_flip(gpu.fd(), gpu.crtc(0), fb, DRM_MODE_PAGE_FLIP_EVENT, 0),
        Errno::INVAL,
    );
    drm_mode_page_flip(gpu.fd(), gpu.crtc(0), fb, DRM_MODE_PAGE_FLIP_EVENT, 0).unwrap();
}

#[test]
fn setplane_places_an_overlay() {
    let gpu = Gpu::dual();
    gpu.modeset(0, 0);
    let overlay = gpu.planes(DRM_PLANE_TYPE_OVERLAY, 0)[0];
    let (fb, _) = gpu.dumb_fb(256, 128);
    drm_mode_set_plane(
        gpu.fd(),
        overlay,
        gpu.crtc(0),
        fb,
        0,
        10,
        20,
        256,
        128,
        0,
        0,
        256 << 16,
        128 << 16,
    )
    .unwrap();
    let state = gpu.drm.snapshot();
    let plane = state.plane(overlay).unwrap();
    assert_eq!((plane.crtc_id, plane.fb_id), (gpu.crtc(0), fb));
    assert_eq!(plane.crtc_rect, (10, 20, 256, 128));
    assert_eq!(plane.src, [0, 0, 256 << 16, 128 << 16]);
    // Source outside the framebuffer.
    assert_errno(
        drm_mode_set_plane(
            gpu.fd(),
            overlay,
            gpu.crtc(0),
            fb,
            0,
            0,
            0,
            256,
            128,
            0,
            0,
            512 << 16,
            128 << 16,
        ),
        Errno::NOSPC,
    );
    // fb 0 disables the plane.
    drm_mode_set_plane(gpu.fd(), overlay, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0).unwrap();
    assert_eq!(gpu.drm.snapshot().plane(overlay).unwrap().fb_id, 0);
    assert_errno(
        drm_mode_set_plane(
            gpu.fd(),
            0xdead,
            gpu.crtc(0),
            fb,
            0,
            0,
            0,
            1,
            1,
            0,
            0,
            1 << 16,
            1 << 16,
        ),
        Errno::NOENT,
    );
    assert!(
        gpu.drm
            .commits()
            .iter()
            .any(|c| c.kind == MockCommitKind::SetPlane && c.plane_id == overlay)
    );
}

#[test]
fn legacy_cursor() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let crtc = gpu.crtc(0);
    let dumb = drm_mode_create_dumb_buffer(gpu.fd(), 64, 64, 32, 0).unwrap();
    drm_mode_move_cursor(gpu.fd(), crtc, 100, 200).unwrap();
    drm_mode_set_cursor2(gpu.fd(), crtc, dumb.handle, 64, 64, 3, 4).unwrap();
    let cursor = gpu.drm.snapshot().crtcs[0].cursor.unwrap();
    assert_eq!(
        (cursor.handle, cursor.width, cursor.height),
        (dumb.handle, 64, 64)
    );
    assert_eq!(
        (cursor.x, cursor.y, cursor.hot_x, cursor.hot_y),
        (100, 200, 3, 4)
    );
    // The cursor plane shows it: an ARGB8888 framebuffer of the device.
    let state = gpu.drm.snapshot();
    let plane = state.cursor_plane(0).unwrap();
    assert_eq!(
        (plane.crtc_id, plane.crtc_rect, plane.src),
        (crtc, (100, 200, 64, 64), [0, 0, 64 << 16, 64 << 16])
    );
    let fb = state.framebuffer(plane.fb_id).unwrap();
    assert_eq!(
        (fb.format, fb.pitches[0], fb.owner),
        (DRM_FORMAT_ARGB8888, 256, None)
    );
    drm_mode_move_cursor(gpu.fd(), crtc, -5, 7).unwrap();
    let state = gpu.drm.snapshot();
    assert_eq!(state.crtcs[0].cursor.map(|c| (c.x, c.y)), Some((-5, 7)));
    assert_eq!(state.cursor_plane(0).unwrap().crtc_rect, (-5, 7, 64, 64));
    // Larger than the cursor cap, unknown handle.
    assert_errno(
        drm_mode_set_cursor(gpu.fd(), crtc, dumb.handle, 128, 128),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_set_cursor(gpu.fd(), crtc, 0xdead, 64, 64),
        Errno::NOENT,
    );
    // Handle 0 hides it.
    drm_mode_set_cursor(gpu.fd(), crtc, 0, 0, 0).unwrap();
    let state = gpu.drm.snapshot();
    assert!(state.crtcs[0].cursor.is_none());
    assert_eq!(state.cursor_plane(0).unwrap().fb_id, 0);
    // The device's cursor framebuffer is gone with it.
    assert_eq!(state.framebuffers.len(), 1);
    // A cursor needs a CRTC that is on.
    drm_mode_set_crtc(gpu.fd(), crtc, 0, 0, 0, &[], None).unwrap();
    assert_errno(
        drm_mode_set_cursor(gpu.fd(), crtc, dumb.handle, 64, 64),
        Errno::INVAL,
    );
    assert!(gpu.drm.snapshot().crtcs[0].cursor.is_none());
    let mut raw = DrmModeCursor {
        flags: 0,
        crtc_id: crtc,
        ..Default::default()
    };
    // SAFETY: `DrmModeCursor` is the argument of DRM_IOCTL_MODE_CURSOR.
    assert_errno(
        unsafe { drm_ioctl(gpu.fd(), DRM_IOCTL_MODE_CURSOR, &mut raw) },
        Errno::INVAL,
    );
    let records: Vec<_> = gpu
        .drm
        .commits()
        .into_iter()
        .filter(|c| c.kind == MockCommitKind::Cursor)
        .collect();
    assert_eq!(records[1].hot_x, 3);
}

#[test]
fn legacy_gamma_ramps() {
    let gpu = Gpu::single();
    let crtc = gpu.crtc(0);
    let n = 1024usize;
    let (mut r, mut g, mut b) = (vec![0u16; n], vec![0u16; n], vec![0u16; n]);
    drm_mode_crtc_get_gamma(gpu.fd(), crtc, &mut r, &mut g, &mut b).unwrap();
    // A linear ramp until something else is set.
    assert_eq!(
        (r[0], r[n - 1], g[512]),
        (0, 0xffff, (512 * 0xffff / (n - 1)) as u16)
    );
    let red: Vec<u16> = (0..n as u16).collect();
    let green = vec![7u16; n];
    let blue = vec![0xffffu16; n];
    drm_mode_crtc_set_gamma(gpu.fd(), crtc, &red, &green, &blue).unwrap();
    drm_mode_crtc_get_gamma(gpu.fd(), crtc, &mut r, &mut g, &mut b).unwrap();
    assert_eq!((r, g, b), (red.clone(), green.clone(), blue.clone()));
    // On an atomic device the ramps become GAMMA_LUT.
    let state = gpu.drm.snapshot();
    let lut = state.crtcs[0].gamma_lut.clone().unwrap();
    assert_eq!(lut.len(), n);
    assert_eq!(
        lut[5],
        DrmColorLut {
            red: 5,
            green: 7,
            blue: 0xffff,
            reserved: 0
        }
    );
    assert_eq!(state.crtcs[0].legacy_gamma[0], red);
    // The size must be the CRTC's.
    assert_errno(
        drm_mode_crtc_set_gamma(gpu.fd(), crtc, &red[..16], &green[..16], &blue[..16]),
        Errno::INVAL,
    );
    let (mut r, mut g, mut b) = (vec![0u16; 16], vec![0u16; 16], vec![0u16; 16]);
    assert_errno(
        drm_mode_crtc_get_gamma(gpu.fd(), crtc, &mut r, &mut g, &mut b),
        Errno::INVAL,
    );
}

#[test]
fn legacy_properties_and_dpms() {
    let gpu = Gpu::single();
    gpu.modeset(0, 0);
    let conn = gpu.connector(0);
    drm_mode_connector_set_property(
        gpu.fd(),
        conn,
        gpu.prop(conn, "DPMS"),
        DRM_MODE_DPMS_OFF as u64,
    )
    .unwrap();
    let state = gpu.drm.snapshot();
    assert_eq!(state.connectors[0].dpms, DRM_MODE_DPMS_OFF as u64);
    assert!(!state.crtcs[0].active && state.crtcs[0].enabled);
    drm_mode_connector_set_property(
        gpu.fd(),
        conn,
        gpu.prop(conn, "DPMS"),
        DRM_MODE_DPMS_ON as u64,
    )
    .unwrap();
    assert!(gpu.drm.snapshot().crtcs[0].active);
    // A legacy property set may modeset (max bpc) and is checked like atomic.
    drm_mode_object_set_property(
        gpu.fd(),
        conn,
        DRM_MODE_OBJECT_CONNECTOR,
        gpu.prop(conn, "max bpc"),
        8,
    )
    .unwrap();
    assert_eq!(gpu.value(conn, "max bpc"), 8);
    assert_errno(
        drm_mode_object_set_property(
            gpu.fd(),
            conn,
            DRM_MODE_OBJECT_CONNECTOR,
            gpu.prop(conn, "max bpc"),
            99,
        ),
        Errno::INVAL,
    );
    assert_errno(
        drm_mode_object_set_property(
            gpu.fd(),
            conn,
            DRM_MODE_OBJECT_CRTC,
            gpu.prop(conn, "max bpc"),
            8,
        ),
        Errno::NOENT,
    );
    assert_errno(
        drm_mode_object_set_property(
            gpu.fd(),
            conn,
            DRM_MODE_OBJECT_CONNECTOR,
            gpu.prop(conn, "EDID"),
            0,
        ),
        Errno::INVAL,
    );
    let records: Vec<_> = gpu
        .drm
        .commits()
        .into_iter()
        .filter(|c| c.kind == MockCommitKind::SetProperty)
        .collect();
    assert_eq!(records[0].props[0].name, "DPMS");
}

#[test]
fn rmfb_turns_off_what_scans_it_out_and_closefb_does_not() {
    let gpu = Gpu::single();
    let fb = gpu.modeset(0, 0);
    let other = gpu.drm.open_primary().unwrap();
    // Only the owner may remove it.
    assert_errno(drm_mode_rm_fb(&other, fb), Errno::NOENT);
    drm_mode_rm_fb(gpu.fd(), fb).unwrap();
    let state = gpu.drm.snapshot();
    assert!(state.framebuffer(fb).is_none());
    assert_eq!(state.primary_plane(0).unwrap().fb_id, 0);
    assert!(!state.crtcs[0].active && !state.crtcs[0].enabled);
    assert_eq!(state.connectors[0].crtc_id, 0);

    let fb = gpu.modeset(0, 0);
    drm_mode_close_fb(gpu.fd(), fb).unwrap();
    let state = gpu.drm.snapshot();
    assert!(state.crtcs[0].active);
    assert_eq!(state.framebuffer(fb).unwrap().owner, None);
    assert!(!gpu.resources().fbs.contains(&fb));
    assert_errno(drm_mode_rm_fb(gpu.fd(), fb), Errno::NOENT);
    // Replaced by another framebuffer, the closed one goes away.
    let (fb2, _) = gpu.dumb_fb(1920, 1080);
    drm_mode_atomic_commit(
        gpu.fd(),
        &gpu.one(gpu.primary(0), "FB_ID", fb2 as u64),
        0,
        0,
    )
    .unwrap();
    assert!(gpu.drm.snapshot().framebuffer(fb).is_none());
}

#[test]
fn closing_the_file_removes_its_framebuffers_and_blobs() {
    let gpu = Gpu::single();
    let fb = gpu.modeset(0, 0);
    let blob = drm_mode_create_property_blob(gpu.fd(), b"data").unwrap();
    let observer = gpu.drm.open_primary().unwrap();
    drop(gpu.fd);
    let state = gpu.drm.snapshot();
    assert!(state.framebuffer(fb).is_none());
    assert!(state.blob(blob).is_none());
    assert!(!state.crtcs[0].active);
    assert_eq!(state.master, None);
    assert_eq!(state.files.len(), 1);
    drop(observer);
}
