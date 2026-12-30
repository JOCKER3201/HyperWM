// HyperWM tests of the synchronous commit and page-flip parts of the DRM
// backend: atomic commits (modeset, page flip, TEST_ONLY, blob lifetimes and
// rollback, the max bpc retry, restated heads, cached connector state, cursor,
// colour and fence properties), legacy commits, page-flip handling and present
// events, framebuffer rotation, mode calculation and the matrix helpers, on the
// mock DRM device through `TestEnv`. Expected values come from the backend's
// documented rules (which properties a commit carries and when), the kernel uapi
// (flags, S31.32 CTM coefficients, blob layouts), the VESA CVT standard
// (published CVT modelines) and the mock's configuration; never from the code
// under test.

mod common;
mod drm_commit_support;

use std::f32::consts::FRAC_PI_2;

use drm_commit_support::{
    Events, World, bring_up, last_commit, preferred_mode, stage_frame, stage_modeset,
    swapchain_buffer,
};
use hyperwm_backend::allocator::allocator::AllocatorBufferParams;
use hyperwm_backend::backend::drm::async_commit::DrmCursorPositionMailbox;
use hyperwm_backend::backend::drm::math::{
    matrix_identity, matrix_multiply, matrix_projection, matrix_rotate, matrix_scale,
    matrix_transform, matrix_translate, matrix_transpose, project_box,
};
use hyperwm_backend::backend::drm::{
    DrmConnector, DrmConnectorCommitData, DrmCrtc, IDrmImplementation,
};
use hyperwm_backend::output::output::{
    OUTPUT_PRESENT_HW_CLOCK, OUTPUT_PRESENT_HW_COMPLETION, OUTPUT_PRESENT_VSYNC,
    OUTPUT_PRESENT_ZEROCOPY, OutputMode, OutputPresentationMode,
};
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888, DRM_MODE_ATOMIC_ALLOW_MODESET,
    DRM_MODE_ATOMIC_NONBLOCK, DRM_MODE_ATOMIC_TEST_ONLY, DRM_MODE_CONTENT_TYPE_GAME,
    DRM_MODE_CONTENT_TYPE_GRAPHICS, DRM_MODE_CURSOR_BO, DRM_MODE_CURSOR_MOVE, DRM_MODE_FLAG_NHSYNC,
    DRM_MODE_FLAG_PVSYNC, DRM_MODE_PAGE_FLIP_ASYNC, DRM_MODE_PAGE_FLIP_EVENT, DrmColorLut,
    DrmModeModeInfo, HdrOutputMetadata,
};
use hyperwm_drm_mock::{MockCommitKind, MockDrmConfig, cvt_rb_mode, mode_refresh_mhz};
use hyperwm_utils::math::{CBox, Mat3x3, Region, Transform, Vector2D};
use hyperwm_utils::memory::{Sp, make_shared};
use rustix::io::Errno;

const EINVAL: Errno = Errno::INVAL;

/// Whether the client destroyed blob `id`: gone, or kept by the device only
/// because its state still references it (the kernel's own reference).
fn destroyed_by_client(state: &hyperwm_drm_mock::MockState, id: u32) -> bool {
    state.blob(id).is_none_or(|b| b.owner.is_none())
}

fn mode_bytes(mode: &DrmModeModeInfo) -> Vec<u8> {
    hyperwm_drm::struct_bytes(mode).to_vec()
}

// ------------------------------------------------------------------ matrix helpers (the math helpers)

fn assert_mat_eq(actual: &[f32; 9], expected: &[f32; 9]) {
    for i in 0..9 {
        assert!(
            (actual[i] - expected[i]).abs() <= 1e-5,
            "element {i}: {actual:?} != {expected:?}"
        );
    }
}

#[test]
fn matrix_identity_multiply_and_transpose() {
    let mut m = [7.0f32; 9];
    matrix_identity(&mut m);
    assert_eq!(m, [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    // row-major product written out by hand
    let a = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0];
    let b = [9.0, 8.0, 7.0, 6.0, 5.0, 4.0, 3.0, 2.0, 1.0];
    matrix_multiply(&mut m, &a, &b);
    assert_eq!(m, [30.0, 24.0, 18.0, 84.0, 69.0, 54.0, 138.0, 114.0, 90.0]);

    matrix_transpose(&mut m, &a);
    assert_eq!(m, [1.0, 4.0, 7.0, 2.0, 5.0, 8.0, 3.0, 6.0, 9.0]);
}

#[test]
fn matrix_translate_scale_rotate_compose_on_the_right() {
    let mut m = [0.0f32; 9];
    matrix_identity(&mut m);
    matrix_translate(&mut m, 10.0, 20.0);
    assert_eq!(m, [1.0, 0.0, 10.0, 0.0, 1.0, 20.0, 0.0, 0.0, 1.0]);
    matrix_scale(&mut m, 2.0, 3.0);
    assert_eq!(m, [2.0, 0.0, 10.0, 0.0, 3.0, 20.0, 0.0, 0.0, 1.0]);

    matrix_identity(&mut m);
    matrix_rotate(&mut m, FRAC_PI_2);
    // [cos -sin; sin cos] at 90 degrees
    assert_mat_eq(&m, &[0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
}

#[test]
fn matrix_transforms_match_wl_output_transform() {
    let expected: [(Transform, [f32; 9]); 8] = [
        (
            Transform::Normal,
            [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        ),
        (
            Transform::_90,
            [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        ),
        (
            Transform::_180,
            [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        ),
        (
            Transform::_270,
            [0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        ),
        (
            Transform::Flipped,
            [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        ),
        (
            Transform::Flipped90,
            [0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        ),
        (
            Transform::Flipped180,
            [1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        ),
        (
            Transform::Flipped270,
            [0.0, -1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        ),
    ];
    for (transform, matrix) in expected {
        let mut m = [0.0f32; 9];
        matrix_identity(&mut m);
        matrix_transform(&mut m, transform);
        assert_eq!(m, matrix, "{transform:?}");
    }
}

#[test]
fn matrix_projection_maps_pixels_to_clip_space() {
    let mut m = [5.0f32; 9];
    matrix_projection(&mut m, 1920, 1080, Transform::Normal);
    // x scale 2/w, y scale -2/h, translation (-1, 1)
    assert_mat_eq(
        &m,
        &[
            2.0 / 1920.0,
            0.0,
            -1.0,
            0.0,
            -2.0 / 1080.0,
            1.0,
            0.0,
            0.0,
            1.0,
        ],
    );

    matrix_projection(&mut m, 1920, 1080, Transform::_90);
    // t = [0 1; -1 0]: m[1] = x * 1, m[3] = y * 1; translations -copysign(1, sums)
    assert_mat_eq(
        &m,
        &[
            0.0,
            2.0 / 1920.0,
            -1.0,
            2.0 / 1080.0,
            0.0,
            -1.0,
            0.0,
            0.0,
            1.0,
        ],
    );
}

#[test]
fn project_box_translates_scales_and_transforms() {
    let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    let mut box_ = CBox {
        x: 10.0,
        y: 20.0,
        w: 100.0,
        h: 50.0,
        rot: 0.0,
    };
    let mut m = [0.0f32; 9];

    project_box(&mut m, &mut box_, Transform::Normal, 0.0, &identity);
    assert_mat_eq(&m, &[100.0, 0.0, 10.0, 0.0, 50.0, 20.0, 0.0, 0.0, 1.0]);

    // T(10,20) S(100,50) T(.5,.5) R90 T(-.5,-.5), multiplied out by hand
    project_box(&mut m, &mut box_, Transform::_90, 0.0, &identity);
    assert_mat_eq(&m, &[0.0, 100.0, 10.0, -50.0, 0.0, 70.0, 0.0, 0.0, 1.0]);

    // rotation by 90 degrees around the box centre: T(10,20) T(50,25) R T(-50,-25) S(100,50)
    project_box(&mut m, &mut box_, Transform::Normal, FRAC_PI_2, &identity);
    assert_mat_eq(&m, &[0.0, -50.0, 85.0, 100.0, 0.0, -5.0, 0.0, 0.0, 1.0]);

    // the projection multiplies from the left
    let projection = [2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0];
    project_box(&mut m, &mut box_, Transform::Normal, 0.0, &projection);
    assert_mat_eq(&m, &[200.0, 0.0, 20.0, 0.0, 100.0, 40.0, 0.0, 0.0, 1.0]);
}

// ------------------------------------------------------------------ cursor mailbox (the async commit code)

#[test]
fn cursor_mailbox_truncates_and_never_tears() {
    let mailbox = std::sync::Arc::new(DrmCursorPositionMailbox::default());
    assert_eq!(mailbox.load(), Vector2D::new(0.0, 0.0));
    mailbox.store(&Vector2D::new(10.7, -3.2));
    // sc<int64_t> truncates toward zero
    assert_eq!(mailbox.load(), Vector2D::new(10.0, -3.0));
    mailbox.store(&Vector2D::new(0.0, 0.0));

    let writer = {
        let mailbox = mailbox.clone();
        std::thread::spawn(move || {
            for i in 0..20000 {
                mailbox.store(&Vector2D::new(i as f64, -(i as f64)));
            }
        })
    };
    for _ in 0..20000 {
        let position = mailbox.load();
        assert_eq!(position.x, -position.y, "a load saw half of a store");
    }
    writer.join().unwrap();
    assert_eq!(mailbox.load(), Vector2D::new(19999.0, -19999.0));
}

// ------------------------------------------------------------------ calculateMode

fn commit_data_for(pixel_size: (f64, f64), refresh_mhz: u32) -> DrmConnectorCommitData {
    let mut data = DrmConnectorCommitData::default();
    data.output_state.custom_mode = make_shared(OutputMode {
        pixel_size: Vector2D::new(pixel_size.0, pixel_size.1),
        refresh_rate: refresh_mhz,
        preferred: false,
        mode_info: None,
    });
    data
}

#[test]
fn calculate_mode_follows_cvt() {
    let connector = make_shared(DrmConnector::default());

    // VESA CVT 1.2 (no reduced blanking): "1920x1080_60.00" 173.00 1920 2048 2248 2576 1080 1083 1088 1120 -hsync +vsync
    let mut data = commit_data_for((1920.0, 1080.0), 60000);
    data.calculate_mode(connector.clone());
    let m = data.mode_info;
    assert_eq!(
        (
            m.clock,
            m.hdisplay,
            m.hsync_start,
            m.hsync_end,
            m.htotal,
            m.vdisplay,
            m.vsync_start,
            m.vsync_end,
            m.vtotal
        ),
        (173000, 1920, 2048, 2248, 2576, 1080, 1083, 1088, 1120)
    );
    assert_eq!(m.vrefresh, 60);
    assert_eq!(m.flags, DRM_MODE_FLAG_NHSYNC | DRM_MODE_FLAG_PVSYNC);
    assert_eq!(m.name(), "1920x1080");

    // "1280x720_60.00" 74.50 1280 1344 1472 1664 720 723 728 748 -hsync +vsync
    let mut data = commit_data_for((1280.0, 720.0), 60000);
    data.calculate_mode(connector.clone());
    let m = data.mode_info;
    assert_eq!(
        (
            m.clock,
            m.hdisplay,
            m.hsync_start,
            m.hsync_end,
            m.htotal,
            m.vdisplay,
            m.vsync_start,
            m.vsync_end,
            m.vtotal
        ),
        (74500, 1280, 1344, 1472, 1664, 720, 723, 728, 748)
    );
    assert_eq!(m.name(), "1280x720");

    // a refresh rate of 0 asks for 60 Hz: "800x600_60.00" 38.25 800 832 912 1024 600 603 607 624 -hsync +vsync
    let mut data = commit_data_for((800.0, 600.0), 0);
    data.calculate_mode(connector.clone());
    let m = data.mode_info;
    assert_eq!(
        (
            m.clock,
            m.hdisplay,
            m.hsync_start,
            m.hsync_end,
            m.htotal,
            m.vdisplay,
            m.vsync_start,
            m.vsync_end,
            m.vtotal
        ),
        (38250, 800, 832, 912, 1024, 600, 603, 607, 624)
    );
    assert_eq!(m.vrefresh, 60);
}

#[test]
fn calculate_mode_needs_a_connector() {
    // a null connector returns before touching the mode
    let mut data = commit_data_for((1920.0, 1080.0), 60000);
    data.calculate_mode(Sp::null());
    assert_eq!(data.mode_info, DrmModeModeInfo::default());
}

// ------------------------------------------------------------------ page-flip slot (SDRMCRTC)

#[test]
fn arm_and_disarm_page_flip() {
    let crtc = make_shared(DrmCrtc::default());
    let connector = make_shared(DrmConnector::default());

    let id = crtc.arm_page_flip(connector.downgrade(), true, Some(41), 7, false);
    assert_eq!(id, 41);
    let pending = crtc.pending_flip.get();
    assert_eq!(pending.id, Some(41));
    assert!(pending.connector == connector.downgrade());
    assert!(pending.async_);
    assert_eq!(pending.commit_id, 7);
    assert!(!pending.result_ready);
    assert!(!pending.early.valid);

    crtc.pending_flip.borrow_mut().early.valid = true;
    crtc.disarm_page_flip();
    let pending = crtc.pending_flip.get();
    assert_eq!(pending.id, None);
    assert!(!pending.connector.valid());
    assert!(!pending.async_);
    assert_eq!(pending.commit_id, 0);
    assert!(pending.result_ready);
    assert!(!pending.early.valid);
}

// ------------------------------------------------------------------ atomic: modeset and page flips

#[test]
fn atomic_modeset_commits_mode_planes_and_connector() {
    let world = World::start("drm-commits-modeset", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let primary = crtc.primary.get();
    let events = Events::record(&output);

    world.gpu().clear_commits();
    stage_modeset(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());

    let commits = world.commits();
    let commit = last_commit(&commits, |c| {
        c.kind == MockCommitKind::Atomic && c.succeeded()
    });
    // a modeset is blocking: no NONBLOCK, ALLOW_MODESET, a flip event for the new buffer
    assert_eq!(
        commit.flags,
        DRM_MODE_ATOMIC_ALLOW_MODESET | DRM_MODE_PAGE_FLIP_EVENT
    );
    assert_ne!(commit.user_data, 0, "the flip id travels as user data");

    let crtc_id = crtc.id.get();
    let mode_blob = commit.value(crtc_id, "MODE_ID").expect("MODE_ID") as u32;
    assert_ne!(mode_blob, 0);
    assert_eq!(commit.value(crtc_id, "ACTIVE"), Some(1));
    assert_eq!(
        commit.value(connector.id.get(), "CRTC_ID"),
        Some(crtc_id as u64)
    );
    assert_eq!(
        commit.value(connector.id.get(), "link-status"),
        Some(0),
        "DRM_MODE_LINK_STATUS_GOOD"
    );
    // max bpc follows the connector's upper bound (6..10) when the state leaves it unset
    assert_eq!(commit.value(connector.id.get(), "max bpc"), Some(10));
    assert_eq!(
        commit.value(connector.id.get(), "Colorspace"),
        Some(connector.colorspace.get().values.default as u64),
        "no wide colour gamut: Default"
    );
    assert_eq!(
        commit.value(connector.id.get(), "content type"),
        Some(DRM_MODE_CONTENT_TYPE_GRAPHICS as u64)
    );
    // a modeset re-sends gamma and degamma (zero blobs clear them) and the first identity CTM
    assert_eq!(commit.value(crtc_id, "GAMMA_LUT"), Some(0));
    assert_eq!(commit.value(crtc_id, "DEGAMMA_LUT"), Some(0));
    assert!(commit.value(crtc_id, "CTM").is_some_and(|ctm| ctm != 0));
    assert_eq!(commit.value(crtc_id, "VRR_ENABLED"), Some(0));

    let fb_id = commit.value(primary.id.get(), "FB_ID").expect("FB_ID");
    assert_ne!(fb_id, 0);
    assert_eq!(
        commit.value(primary.id.get(), "CRTC_ID"),
        Some(crtc_id as u64)
    );
    assert_eq!(commit.value(primary.id.get(), "SRC_X"), Some(0));
    assert_eq!(commit.value(primary.id.get(), "SRC_Y"), Some(0));
    assert_eq!(
        commit.value(primary.id.get(), "SRC_W"),
        Some(1920 << 16),
        "16.16 fixed point"
    );
    assert_eq!(commit.value(primary.id.get(), "SRC_H"), Some(1080 << 16));
    assert_eq!(commit.value(primary.id.get(), "CRTC_W"), Some(1920));
    assert_eq!(commit.value(primary.id.get(), "CRTC_H"), Some(1080));
    assert_eq!(commit.value(primary.id.get(), "CRTC_X"), Some(0));
    assert_eq!(commit.value(primary.id.get(), "CRTC_Y"), Some(0));

    let state = world.gpu().snapshot();
    let crtc_state = state.crtc(crtc_id).unwrap();
    assert!(crtc_state.active);
    assert_eq!(crtc_state.mode_blob, mode_blob);
    assert_eq!(
        crtc_state.mode.map(|m| mode_bytes(&m)),
        Some(mode_bytes(&world.gpu().config().connectors[0].modes[0]))
    );
    // the identity CTM in S31.32 sign-magnitude
    let ctm = crtc_state.ctm.expect("CTM");
    assert_eq!(ctm.matrix, [1 << 32, 0, 0, 0, 1 << 32, 0, 0, 0, 1 << 32]);
    assert_eq!(state.plane(primary.id.get()).unwrap().fb_id as u64, fb_id);
    assert_eq!(
        state.connector(connector.id.get()).unwrap().crtc_id,
        crtc_id
    );
    assert!(crtc.atomic.get().ctm_state_known);
    assert_eq!(crtc.atomic.get().mode_id, mode_blob);

    // the commit event fires, the state is consumed, the flip is in flight
    assert_eq!(*events.commits.borrow(), 1);
    assert!(!output.output_base().state.needs_reconfig());
    assert!(connector.sched.frame_in_flight());
    assert!(crtc.pending_flip.get().id.is_some());
    assert!(events.presents.borrow().is_empty());

    world.complete_frames();
    let presents = events.presents.borrow().clone();
    assert_eq!(presents.len(), 1);
    let present = presents[0];
    assert!(present.presented);
    assert_eq!(
        present.flags,
        OUTPUT_PRESENT_VSYNC
            | OUTPUT_PRESENT_HW_CLOCK
            | OUTPUT_PRESENT_HW_COMPLETION
            | OUTPUT_PRESENT_ZEROCOPY
    );
    assert_eq!(present.commit_id, 0);
    let refresh_mhz = mode_refresh_mhz(&cvt_rb_mode(1920, 1080, 60)) as i64;
    assert_eq!(present.refresh as i64, 1_000_000_000_000 / refresh_mhz);
    assert!(present.when.is_some());
    assert_eq!(
        present.seq as u64,
        world.gpu().snapshot().crtc(crtc_id).unwrap().sequence
    );
    assert!(!connector.sched.frame_in_flight());
    assert!(crtc.pending_flip.get().id.is_none());
    // the flip completion asks for the next frame
    assert_eq!(*events.frames.borrow(), 1);
}

#[test]
fn test_only_commit_leaves_the_device_alone() {
    let world = World::start(
        "drm-commits-test-only",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);
    let connector = world.connector(0);
    let crtc_id = connector.crtc.pin().id.get();
    let events = Events::record(&output);

    world.gpu().clear_commits();
    stage_modeset(&output);
    assert!(output.test(), "{:?}", world.env.logs.borrow());

    let commits = world.commits();
    let commit = last_commit(&commits, |c| c.kind == MockCommitKind::Atomic);
    assert!(commit.succeeded());
    // a test never flips and never blocks
    assert_eq!(
        commit.flags,
        DRM_MODE_ATOMIC_TEST_ONLY | DRM_MODE_ATOMIC_ALLOW_MODESET
    );
    assert!(commit.value(crtc_id, "MODE_ID").is_some());

    let state = world.gpu().snapshot();
    assert!(!state.crtc(crtc_id).unwrap().active);
    assert!(crtc_id != 0);
    assert!(!connector.sched.frame_in_flight());
    assert!(connector.crtc.pin().pending_flip.get().id.is_none());
    // the pending state stays for the real commit, which then succeeds
    assert_eq!(*events.commits.borrow(), 0);
    assert!(output.output_base().state.needs_reconfig());
    assert!(
        !connector.atomic.get().props_cached,
        "a test does not cache connector state"
    );

    assert!(output.commit());
    assert!(world.gpu().snapshot().crtc(crtc_id).unwrap().active);

    // a failing test reports false and changes nothing
    world.complete_frames();
    stage_frame(&output);
    // the flip test, its modeset retry and that one's max_bpc-less retry all fail
    world.gpu().fail_next_test_commits(3, EINVAL);
    world.gpu().clear_commits();
    assert!(!output.test());
    let flags: Vec<u32> = world.commits().iter().map(|c| c.flags).collect();
    assert_eq!(
        flags,
        vec![
            DRM_MODE_ATOMIC_TEST_ONLY,
            DRM_MODE_ATOMIC_TEST_ONLY | DRM_MODE_ATOMIC_ALLOW_MODESET,
            DRM_MODE_ATOMIC_TEST_ONLY | DRM_MODE_ATOMIC_ALLOW_MODESET
        ]
    );
    assert!(connector.commit_tainted.get());
    assert!(!connector.max_bpc_failed.get());
}

#[test]
fn page_flip_is_nonblocking_and_skips_cached_connector_state() {
    let world = World::start("drm-commits-flip", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let primary = crtc.primary.get();
    let events = Events::record(&output);
    bring_up(&world, 0);
    assert!(connector.atomic.get().props_cached);
    assert_eq!(connector.atomic.get().max_bpc, 10);
    assert_eq!(connector.atomic.get().crtc_id, crtc.id.get());

    world.gpu().clear_commits();
    stage_frame(&output);
    assert!(output.commit());
    let commits = world.commits();
    assert_eq!(commits.len(), 1);
    let commit = &commits[0];
    assert!(commit.succeeded());
    assert_eq!(
        commit.flags,
        DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT
    );
    assert!(!commit.sets("MODE_ID"));
    assert!(!commit.sets("link-status"));
    // connector_state is left alone on a flip that changes none of it (some displays renegotiate on connector state changes)
    assert_eq!(commit.value(connector.id.get(), "CRTC_ID"), None);
    assert!(!commit.sets("max bpc"));
    assert!(!commit.sets("Colorspace"));
    assert!(!commit.sets("content type"));
    assert_eq!(commit.value(crtc.id.get(), "ACTIVE"), Some(1));
    assert!(commit.value(primary.id.get(), "FB_ID").is_some());
    // no gamma, degamma or CTM outside a modeset when nothing changed them
    assert!(!commit.sets("GAMMA_LUT"));
    assert!(!commit.sets("CTM"));

    // a second buffer while the flip is in flight is refused
    stage_frame(&output);
    assert!(!output.commit());
    assert!(world.logged("drm: Cannot commit when a page-flip is awaiting"));

    world.complete_frames();
    assert_eq!(events.presents.borrow().len(), 2);
    assert!(output.commit());
}

#[test]
fn content_type_changes_are_emitted_on_the_next_flip() {
    let world = World::start(
        "drm-commits-content-type",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);
    let connector = world.connector(0);
    bring_up(&world, 0);

    world.gpu().clear_commits();
    output
        .output_base()
        .state
        .set_content_type(DRM_MODE_CONTENT_TYPE_GAME as u16);
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert_eq!(
        commit.value(connector.id.get(), "content type"),
        Some(DRM_MODE_CONTENT_TYPE_GAME as u64)
    );
    assert!(!commit.sets("max bpc"));
    assert_eq!(
        connector.atomic.get().content_type,
        DRM_MODE_CONTENT_TYPE_GAME as u16
    );
    assert_eq!(
        world
            .gpu()
            .snapshot()
            .connector(connector.id.get())
            .unwrap()
            .content_type,
        Some(DRM_MODE_CONTENT_TYPE_GAME as u64)
    );
}

/// The DP output of `dual_output` (index 1) switched to its second mode
/// (2560x1440@60 after the preferred 2560x1440@144).
fn stage_second_mode(output: &Sp<dyn hyperwm_backend::output::output::IOutput>) -> Sp<OutputMode> {
    let modes = output.output_base().modes.get();
    let mode = modes
        .iter()
        .find(|m| !m.preferred && m.pixel_size == preferred_mode(output).pixel_size)
        .cloned()
        .expect("a second mode");
    output.output_base().state.set_mode(mode.clone());
    stage_frame(output);
    mode
}

#[test]
fn modeset_blobs_replace_and_free_the_previous_ones() {
    let world = World::start("drm-commits-blobs", vec![MockDrmConfig::dual_output()]);
    let output = world.output(1);
    let connector = world.connector(1);
    let crtc = connector.crtc.get();
    bring_up(&world, 1);
    let first = crtc.atomic.get().mode_id;
    assert_ne!(first, 0);
    assert!(world.gpu().snapshot().blob(first).is_some());

    // a different mode: a new blob, the old one is destroyed
    let mode = stage_second_mode(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let second = crtc.atomic.get().mode_id;
    assert_ne!(second, 0);
    assert_ne!(second, first);
    let state = world.gpu().snapshot();
    assert!(
        state.blob(first).is_none(),
        "the replaced mode blob is destroyed"
    );
    assert!(state.blob(second).is_some());
    let crtc_state = state.crtc(crtc.id.get()).unwrap();
    assert_eq!(crtc_state.mode_blob, second);
    assert_eq!(
        crtc_state.mode.map(|m| mode_bytes(&m)),
        mode.mode_info.map(|m| mode_bytes(&m))
    );

    // the current mode again: the request leaves MODE_ID out (the mode does not differ)
    world.complete_frames();
    world.gpu().clear_commits();
    output.output_base().state.set_mode(mode.clone());
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(commit.flags & DRM_MODE_ATOMIC_ALLOW_MODESET != 0);
    assert!(!commit.sets("MODE_ID"));
    assert_eq!(crtc.atomic.get().mode_id, second);

    // a damage blob lives only for its commit
    world.complete_frames();
    world.gpu().clear_commits();
    output
        .output_base()
        .state
        .add_damage(&Region::from_rect(0.0, 0.0, 10.0, 10.0));
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    let damage_blob = commit
        .value(crtc.primary.pin().id.get(), "FB_DAMAGE_CLIPS")
        .expect("damage") as u32;
    assert_ne!(damage_blob, 0);
    assert!(destroyed_by_client(&world.gpu().snapshot(), damage_blob));
}

#[test]
fn failed_modeset_rolls_back_its_blobs() {
    let world = World::start("drm-commits-rollback", vec![MockDrmConfig::dual_output()]);
    let output = world.output(1);
    let connector = world.connector(1);
    let crtc = connector.crtc.get();
    bring_up(&world, 1);
    let first = crtc.atomic.get().mode_id;

    world.gpu().clear_commits();
    // the modeset and its max_bpc-less retry both fail
    world.gpu().fail_next_commits(2, EINVAL);
    stage_second_mode(&output);
    assert!(!output.commit());
    let commits = world.commits();
    let failed: Vec<_> = commits
        .iter()
        .filter(|c| c.kind == MockCommitKind::Atomic && !c.succeeded())
        .collect();
    assert_eq!(failed.len(), 2);
    assert!(failed[0].sets("max bpc"));
    assert!(!failed[1].sets("max bpc"));
    let attempted = failed[0].value(crtc.id.get(), "MODE_ID").expect("MODE_ID") as u32;
    assert_eq!(
        failed[1].value(crtc.id.get(), "MODE_ID"),
        Some(attempted as u64),
        "the retry reuses the prepared blob"
    );

    let state = world.gpu().snapshot();
    assert!(
        state.blob(attempted).is_none(),
        "the rejected blob is destroyed"
    );
    assert!(state.blob(first).is_some(), "the committed blob stays");
    assert_eq!(state.crtc(crtc.id.get()).unwrap().mode_blob, first);
    assert_eq!(crtc.atomic.get().mode_id, first);
    // a transient failure does not latch maxBpcFailed
    assert!(!connector.max_bpc_failed.get());
    // and the pending state stays for the next try
    assert!(output.output_base().state.needs_reconfig());
    assert!(output.commit());
}

#[test]
fn max_bpc_retry_latches_when_it_helps() {
    let world = World::start("drm-commits-max-bpc", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let connector = world.connector(0);

    world.gpu().clear_commits();
    world.gpu().fail_next_commits(1, EINVAL);
    stage_modeset(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    assert!(world.logged("drm: atomic commit failed with max_bpc set, retrying without max_bpc"));
    let commits = world.commits();
    let atomic: Vec<_> = commits
        .iter()
        .filter(|c| c.kind == MockCommitKind::Atomic)
        .collect();
    assert_eq!(atomic.len(), 2);
    assert!(!atomic[0].succeeded());
    assert!(atomic[0].sets("max bpc"));
    assert!(atomic[1].succeeded());
    assert!(!atomic[1].sets("max bpc"));
    assert!(connector.max_bpc_failed.get());
    assert_eq!(connector.atomic.get().max_bpc, 0);

    // later modesets leave max bpc out
    world.complete_frames();
    world.gpu().clear_commits();
    output.output_base().state.set_mode(preferred_mode(&output));
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(commit.flags & DRM_MODE_ATOMIC_ALLOW_MODESET != 0);
    assert!(!commit.sets("max bpc"));
}

#[test]
fn rejected_modeset_is_retried_with_every_head_restated() {
    let mut config = MockDrmConfig::dual_output();
    // without max bpc the failure is not attributed to it
    config.connectors[0].max_bpc = None;
    config.connectors[1].max_bpc = None;
    let world = World::start("drm-commits-restate", vec![config]);
    bring_up(&world, 0);
    bring_up(&world, 1);
    let first = world.connector(0);
    let second = world.connector(1);
    let first_crtc = first.crtc.get();
    let second_crtc = second.crtc.get();
    let first_blob = first_crtc.atomic.get().mode_id;

    world.gpu().clear_commits();
    world.gpu().fail_next_commits(1, EINVAL);
    let output = world.output(1);
    stage_second_mode(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());

    let commits = world.commits();
    let atomic: Vec<_> = commits
        .iter()
        .filter(|c| c.kind == MockCommitKind::Atomic)
        .collect();
    assert_eq!(atomic.len(), 2);
    assert!(!atomic[0].succeeded());
    assert!(atomic[0].value(first_crtc.id.get(), "MODE_ID").is_none());
    let retry = atomic[1];
    assert!(retry.succeeded());
    // the other head at its current mode, with a fresh blob, active and routed, its plane restated
    let restated_blob = retry
        .value(first_crtc.id.get(), "MODE_ID")
        .expect("restated MODE_ID") as u32;
    assert_ne!(restated_blob, 0);
    assert_ne!(restated_blob, first_blob);
    assert_eq!(retry.value(first_crtc.id.get(), "ACTIVE"), Some(1));
    assert_eq!(
        retry.value(first.id.get(), "CRTC_ID"),
        Some(first_crtc.id.get() as u64)
    );
    assert!(
        retry
            .value(first_crtc.primary.pin().id.get(), "FB_ID")
            .is_some_and(|fb| fb != 0)
    );
    assert_eq!(
        retry.value(second_crtc.id.get(), "MODE_ID"),
        atomic[0].value(second_crtc.id.get(), "MODE_ID")
    );
    assert!(world.logged("modeset only passed with every head restated"));
    // the request owned the restated blob and destroyed it; the kernel keeps its own reference
    let state = world.gpu().snapshot();
    assert!(destroyed_by_client(&state, restated_blob));
    assert!(
        state.blob(restated_blob).is_some(),
        "still the first head's MODE_ID"
    );
    assert_eq!(
        state.crtc(first_crtc.id.get()).unwrap().mode_blob,
        restated_blob
    );
    // our own bookkeeping still names the blob we created for the first head
    assert_eq!(first_crtc.atomic.get().mode_id, first_blob);
}

#[test]
fn flip_failure_falls_back_to_a_modeset_then_taints() {
    let world = World::start("drm-commits-taint", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let connector = world.connector(0);
    bring_up(&world, 0);

    world.gpu().clear_commits();
    world.gpu().fail_next_commits(1, EINVAL);
    stage_frame(&output);
    assert!(output.commit());
    let commits = world.commits();
    let atomic: Vec<_> = commits
        .iter()
        .filter(|c| c.kind == MockCommitKind::Atomic)
        .collect();
    assert_eq!(atomic.len(), 2);
    assert_eq!(
        atomic[0].flags,
        DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT
    );
    // the retry is a blocking modeset with a flip event
    assert_eq!(
        atomic[1].flags,
        DRM_MODE_ATOMIC_ALLOW_MODESET | DRM_MODE_PAGE_FLIP_EVENT
    );
    assert!(!connector.commit_tainted.get());
    world.complete_frames();

    // when the modeset fails too, the connector is tainted and the next failure is not retried
    world.gpu().clear_commits();
    world.gpu().fail_next_commits(3, EINVAL);
    stage_frame(&output);
    assert!(!output.commit());
    assert!(connector.commit_tainted.get());
    world.gpu().clear_commits();
    world.gpu().fail_next_commits(1, EINVAL);
    assert!(!output.commit());
    assert_eq!(
        world
            .commits()
            .iter()
            .filter(|c| c.kind == MockCommitKind::Atomic)
            .count(),
        1
    );
    // a successful commit clears the taint
    assert!(output.commit());
    assert!(!connector.commit_tainted.get());
}

#[test]
fn presented_frames_release_the_previous_buffer() {
    let world = World::start("drm-commits-rotation", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    let primary = crtc.primary.get();

    let first = stage_modeset(&output);
    assert!(output.commit());
    // committed: pinned by the plane's back slot
    assert_eq!(first.backend_pin_count(), 1);
    assert!(primary.back_set.get());
    world.complete_frames();
    assert!(!primary.back_set.get());
    assert_eq!(first.backend_pin_count(), 1, "front now");

    let second = stage_frame(&output);
    assert!(output.commit());
    assert_eq!(second.backend_pin_count(), 1);
    assert_eq!(
        first.backend_pin_count(),
        1,
        "still scanned out until the flip"
    );
    world.complete_frames();
    assert_eq!(second.backend_pin_count(), 1);
    assert_eq!(
        first.backend_pin_count(),
        0,
        "the retired front is released"
    );
    assert!(primary.front.get().buffer.get().lock() == second);
}

#[test]
fn disabling_an_output_turns_the_crtc_off() {
    let world = World::start("drm-commits-disable", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let drm_output = world.drm_output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let buffer = bring_up(&world, 0);

    world.gpu().clear_commits();
    output.output_base().state.set_enabled(false);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert_eq!(commit.flags, DRM_MODE_ATOMIC_ALLOW_MODESET);
    assert_eq!(commit.value(crtc.id.get(), "MODE_ID"), Some(0));
    assert_eq!(commit.value(crtc.id.get(), "ACTIVE"), Some(0));
    assert_eq!(commit.value(connector.id.get(), "CRTC_ID"), Some(0));
    assert_eq!(commit.value(crtc.primary.pin().id.get(), "FB_ID"), Some(0));
    assert_eq!(
        commit.value(crtc.primary.pin().id.get(), "CRTC_ID"),
        Some(0)
    );
    assert_eq!(commit.value(crtc.cursor.pin().id.get(), "FB_ID"), Some(0));

    let state = world.gpu().snapshot();
    assert!(!state.crtc(crtc.id.get()).unwrap().active);
    assert!(!drm_output.enabled_state.get());
    assert!(world.logged(&format!(
        "drm: Connector {} enabledState changed true -> false",
        connector.sz_name.get()
    )));
    // the frame buffers are released
    assert_eq!(buffer.backend_pin_count(), 0);
    assert!(!crtc.primary.pin().front.valid());
}

#[test]
fn atomic_reset_turns_every_object_off() {
    let world = World::start("drm-commits-reset", vec![MockDrmConfig::dual_output()]);
    bring_up(&world, 0);
    let drm = world.drm();

    world.gpu().clear_commits();
    assert!(IDrmImplementation::reset(&*drm.implementation()));
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert_eq!(commit.flags, DRM_MODE_ATOMIC_ALLOW_MODESET);
    for crtc in drm.crtcs() {
        assert_eq!(commit.value(crtc.id.get(), "MODE_ID"), Some(0));
        assert_eq!(commit.value(crtc.id.get(), "ACTIVE"), Some(0));
        assert!(!crtc.atomic.get().ctm_state_known);
    }
    for connector in drm.connectors() {
        assert_eq!(commit.value(connector.id.get(), "CRTC_ID"), Some(0));
    }
    for plane in drm.planes() {
        assert_eq!(commit.value(plane.id.get(), "FB_ID"), Some(0));
        assert_eq!(commit.value(plane.id.get(), "CRTC_ID"), Some(0));
    }
    assert!(world.gpu().snapshot().crtcs.iter().all(|c| !c.active));
}

// ------------------------------------------------------------------ atomic: cursor, colour and fences

fn cursor_buffer(world: &World) -> Sp<dyn hyperwm_backend::buffer::buffer::IBuffer> {
    let allocator = world.backend.primary_allocator.get();
    let params = AllocatorBufferParams {
        size: Vector2D::new(64.0, 64.0),
        format: DRM_FORMAT_ARGB8888,
        scanout: true,
        cursor: true,
        multigpu: false,
    };
    let buffer = allocator.acquire(&params, Sp::null());
    assert!(buffer.valid());
    buffer
}

#[test]
fn cursor_plane_follows_shape_position_and_visibility() {
    let world = World::start("drm-commits-cursor", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    let cursor = crtc.cursor.get();
    bring_up(&world, 0);

    let shape = cursor_buffer(&world);
    output.move_cursor(&Vector2D::new(100.0, 50.0), true);
    assert!(output.set_cursor(shape.clone(), &Vector2D::new(4.0, 6.0)));
    world.gpu().clear_commits();
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    let cursor_fb = commit
        .value(cursor.id.get(), "FB_ID")
        .expect("cursor FB_ID");
    assert_ne!(cursor_fb, 0);
    assert_eq!(
        commit.value(cursor.id.get(), "CRTC_ID"),
        Some(crtc.id.get() as u64)
    );
    // position minus hotspot
    assert_eq!(commit.value(cursor.id.get(), "CRTC_X"), Some(96));
    assert_eq!(commit.value(cursor.id.get(), "CRTC_Y"), Some(44));
    assert_eq!(commit.value(cursor.id.get(), "SRC_W"), Some(64 << 16));
    assert_eq!(commit.value(cursor.id.get(), "CRTC_W"), Some(64));
    assert!(
        !crtc.pending_cursor.valid(),
        "the committed cursor leaves the pending slot"
    );
    assert_eq!(shape.backend_pin_count(), 1);
    world.complete_frames();
    assert!(cursor.front.get().buffer.get().lock() == shape);
    let plane = world
        .gpu()
        .snapshot()
        .plane(cursor.id.get())
        .cloned()
        .unwrap();
    assert_eq!(plane.fb_id as u64, cursor_fb);
    assert_eq!(plane.crtc_rect, (96, 44, 64, 64));

    // a move alone only updates the position; negative positions wrap as int64
    world.gpu().clear_commits();
    output.move_cursor(&Vector2D::new(2.0, 3.0), true);
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert_eq!(commit.value(cursor.id.get(), "FB_ID"), None);
    assert_eq!(
        commit.value(cursor.id.get(), "CRTC_X"),
        Some((-2i64) as u64)
    );
    assert_eq!(
        commit.value(cursor.id.get(), "CRTC_Y"),
        Some((-3i64) as u64)
    );
    world.complete_frames();

    // hiding disables the plane
    world.gpu().clear_commits();
    assert!(output.set_cursor(Sp::null(), &Vector2D::default()));
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert_eq!(commit.value(cursor.id.get(), "FB_ID"), Some(0));
    assert_eq!(commit.value(cursor.id.get(), "CRTC_ID"), Some(0));
    world.complete_frames();
    assert!(!cursor.front.valid());
    assert_eq!(shape.backend_pin_count(), 0);
}

#[test]
fn atomic_move_cursor_schedules_a_frame() {
    let world = World::start(
        "drm-commits-move-cursor",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);
    let frames = *events.frames.borrow();
    let shape = cursor_buffer(&world);
    assert!(output.set_cursor(shape.clone(), &Vector2D::default()));
    stage_frame(&output);
    assert!(output.commit());
    world.complete_frames();

    let frames_before = *events.frames.borrow();
    assert!(frames_before > frames);
    output.output_base().needs_frame.set(false);
    output.move_cursor(&Vector2D::new(5.0, 5.0), false);
    assert!(
        output.output_base().needs_frame.get(),
        "CursorMove scheduled a frame"
    );
    world.dispatch_idle();
    assert_eq!(*events.frames.borrow(), frames_before + 1);

    // skipSchedule moves without scheduling
    output.output_base().needs_frame.set(false);
    output.move_cursor(&Vector2D::new(6.0, 6.0), true);
    assert!(!output.output_base().needs_frame.get());
}

#[test]
fn gamma_ctm_and_damage_blobs() {
    let world = World::start("drm-commits-colour", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    let primary = crtc.primary.get();
    bring_up(&world, 0);

    // gamma: [r,g,b]+ becomes drm_color_lut entries
    // the mock, as drivers do, wants exactly GAMMA_LUT_SIZE (1024) entries
    let lut: Vec<u16> = (0..1024u16).flat_map(|i| [i, i * 2, i * 3]).collect();
    output.output_base().state.set_gamma_lut(&lut);
    // CTM in sign-magnitude S31.32
    let ctm = Mat3x3::from_array([0.5, -0.25, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0, 2.0]);
    output.output_base().state.set_ctm(&ctm);
    // damage is clipped to the mode
    output
        .output_base()
        .state
        .add_damage(&Region::from_rect(1800.0, 1000.0, 500.0, 500.0));
    world.gpu().clear_commits();
    stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(commit.flags & DRM_MODE_ATOMIC_ALLOW_MODESET == 0);
    assert!(
        commit
            .value(crtc.id.get(), "GAMMA_LUT")
            .is_some_and(|b| b != 0)
    );
    assert!(commit.value(crtc.id.get(), "CTM").is_some_and(|b| b != 0));
    assert!(
        commit
            .value(primary.id.get(), "FB_DAMAGE_CLIPS")
            .is_some_and(|b| b != 0)
    );

    let state = world.gpu().snapshot();
    let crtc_state = state.crtc(crtc.id.get()).unwrap();
    let expected_lut: Vec<DrmColorLut> = (0..1024u16)
        .map(|i| DrmColorLut {
            red: i,
            green: i * 2,
            blue: i * 3,
            reserved: 0,
        })
        .collect();
    assert_eq!(
        crtc_state.gamma_lut.as_deref(),
        Some(expected_lut.as_slice())
    );
    let half = 1u64 << 31;
    let quarter = 1u64 << 30;
    let one = 1u64 << 32;
    let sign = 1u64 << 63;
    assert_eq!(
        crtc_state.ctm.unwrap().matrix,
        [half, quarter | sign, 0, 0, one, 0, one | sign, 0, 2 * one]
    );
    let clips = state
        .plane(primary.id.get())
        .unwrap()
        .damage_clips
        .clone()
        .expect("damage clips");
    assert_eq!(clips.len(), 1);
    assert_eq!(
        (clips[0].x1, clips[0].y1, clips[0].x2, clips[0].y2),
        (1800, 1000, 1920, 1080)
    );

    // an empty lut clears gamma with a zero blob and frees the old one
    let old_gamma = crtc.atomic.get().gamma_lut;
    assert_ne!(old_gamma, 0);
    world.complete_frames();
    world.gpu().clear_commits();
    output.output_base().state.set_gamma_lut(&[]);
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert_eq!(commit.value(crtc.id.get(), "GAMMA_LUT"), Some(0));
    assert_eq!(crtc.atomic.get().gamma_lut, 0);
    assert!(world.gpu().snapshot().blob(old_gamma).is_none());
}

#[test]
fn hdr_metadata_blob_rides_the_modeset() {
    let world = World::start("drm-commits-hdr", vec![MockDrmConfig::dual_output()]);
    let output = world.output(1);
    let connector = world.connector(1);
    bring_up(&world, 1);

    let mut metadata = HdrOutputMetadata {
        metadata_type: 0,
        ..Default::default()
    };
    metadata.hdmi_metadata_type1.eotf = 2; // SMPTE ST 2084
    metadata.hdmi_metadata_type1.max_cll = 1000;
    metadata.hdmi_metadata_type1.max_fall = 400;
    output.output_base().state.set_hdr_metadata(&metadata);
    world.gpu().clear_commits();
    stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(
        commit.flags & DRM_MODE_ATOMIC_ALLOW_MODESET != 0,
        "HDR changes reconfigure the output"
    );
    assert!(
        commit
            .value(connector.id.get(), "HDR_OUTPUT_METADATA")
            .is_some_and(|b| b != 0)
    );
    let state = world.gpu().snapshot();
    assert_eq!(
        state
            .connector(connector.id.get())
            .unwrap()
            .hdr_output_metadata,
        Some(metadata)
    );
    assert_ne!(connector.crtc.pin().atomic.get().hdr, 0);
}

#[test]
fn explicit_fences_reach_the_kernel() {
    let world = World::start("drm-commits-fences", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    bring_up(&world, 0);
    assert!(
        output.output_base().supports_explicit.get(),
        "the mock supports syncobj timelines"
    );

    // an out fence pointer is filled by the commit
    world.gpu().clear_commits();
    output
        .output_base()
        .state
        .enable_explicit_out_fence_for_next_commit();
    stage_frame(&output);
    assert!(output.commit());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(
        commit
            .value(crtc.id.get(), "OUT_FENCE_PTR")
            .is_some_and(|p| p != 0)
    );
    let out_fence = output.output_base().state.state().explicit_out_fence;
    assert!(out_fence >= 0, "the kernel wrote a sync_file fd");
    // SAFETY: the fd the mock returned is ours to close.
    drop(unsafe { std::os::fd::OwnedFd::from_raw_fd_checked(out_fence) });
    world.complete_frames();

    // an in fence goes to the primary plane
    let fence = hyperwm_drm_mock::MockFence::new();
    let sync_file = fence.sync_file().unwrap();
    world.gpu().clear_commits();
    output
        .output_base()
        .state
        .set_explicit_in_fence(std::os::fd::AsRawFd::as_raw_fd(&sync_file));
    stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(
        commit
            .value(crtc.primary.pin().id.get(), "IN_FENCE_FD")
            .is_some_and(|fd| fd as i32 >= 0)
    );
    fence.signal();
}

/// `OwnedFd::from_raw_fd` for a fd that may be -1.
trait FromRawFdChecked {
    unsafe fn from_raw_fd_checked(fd: i32) -> Option<std::os::fd::OwnedFd>;
}

impl FromRawFdChecked for std::os::fd::OwnedFd {
    unsafe fn from_raw_fd_checked(fd: i32) -> Option<std::os::fd::OwnedFd> {
        use std::os::fd::FromRawFd;
        // SAFETY: the caller owns `fd` when it is not negative.
        (fd >= 0).then(|| unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
    }
}

#[test]
fn format_mismatch_modesets_to_the_buffer_format() {
    let world = World::start("drm-commits-format", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let mode = preferred_mode(&output);
    bring_up(&world, 0);

    world.gpu().clear_commits();
    let buffer = swapchain_buffer(&output, &mode, DRM_FORMAT_ARGB8888);
    output.output_base().state.set_buffer(buffer);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    assert!(world.logged("drm: Formats mismatch in commit, buffer is"));
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(commit.flags & DRM_MODE_ATOMIC_ALLOW_MODESET != 0);
    assert!(commit.flags & DRM_MODE_ATOMIC_NONBLOCK == 0, "blocking");
    assert_eq!(
        output.output_base().state.state().drm_format,
        DRM_FORMAT_ARGB8888
    );
    assert_eq!(
        world
            .gpu()
            .snapshot()
            .framebuffers
            .iter()
            .find(|f| f.in_use)
            .map(|f| f.format),
        Some(DRM_FORMAT_ARGB8888)
    );
}

/// One eDP connector with 1920x1080 (preferred) and 1280x720, whose primary
/// plane must cover the whole mode (virtio-gpu: no positioning, no scaling).
fn uncropped_primary_config() -> MockDrmConfig {
    let mut config = MockDrmConfig::single_output();
    config.connectors[0].modes = vec![cvt_rb_mode(1920, 1080, 60), cvt_rb_mode(1280, 720, 60)];
    config.connectors[0].modes[0].type_ |= hyperwm_drm::DRM_MODE_TYPE_PREFERRED;
    config.planes[0].can_position = false;
    config
}

#[test]
fn a_modeset_carries_a_buffer_of_the_new_size() {
    // DrmOutput::commit_state: a modeset whose buffer has the old size takes the next buffer of a
    // swapchain the consumer already resized for the new mode; a test (or a failed commit) rolls the
    // swapchain back so its acquire cursor stays in sync with the consumer.
    let world = World::start(
        "drm-commits-modeset-buffer",
        vec![uncropped_primary_config()],
    );
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    let primary = crtc.primary.get();
    let old = bring_up(&world, 0);
    let small = output
        .output_base()
        .modes
        .get()
        .into_iter()
        .find(|m| m.pixel_size == Vector2D::new(1280.0, 720.0))
        .expect("1280x720");

    // the mode changes before anything was rendered at the new size: the state still holds the 1920x1080 buffer
    output.output_base().state.set_mode(small.clone());
    assert!(output.output_base().state.state().buffer == old);
    let swapchain = output.output_base().swapchain.get();
    let mut options = swapchain.current_options();
    options.size = small.pixel_size;
    assert!(swapchain.reconfigure(&options));

    world.gpu().clear_commits();
    assert!(output.test(), "{:?}", world.env.logs.borrow());
    let tested = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(tested.is_test_only() && tested.succeeded());
    let tested_fb = tested
        .value(primary.id.get(), "FB_ID")
        .expect("the test carries a buffer") as u32;
    assert_eq!(tested.value(primary.id.get(), "CRTC_W"), Some(1280));
    assert_eq!(tested.value(primary.id.get(), "CRTC_H"), Some(720));
    // the swapchain hands the tested buffer out again: the test rolled it back
    let next = swapchain.next(None);
    let next_fb = hyperwm_backend::backend::drm::DrmFb::create(next, world.drm().self_.get(), None);
    assert_eq!(next_fb.id.get(), tested_fb);
    swapchain.rollback();

    world.gpu().clear_commits();
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let committed = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert!(committed.succeeded() && committed.flags & DRM_MODE_ATOMIC_ALLOW_MODESET != 0);
    let state = world.gpu().snapshot();
    let plane = state.plane(primary.id.get()).unwrap();
    assert_eq!(plane.fb_id, tested_fb);
    assert_eq!(plane.crtc_rect, (0, 0, 1280, 720));
    let fb = state.framebuffer(plane.fb_id).unwrap();
    assert_eq!((fb.width, fb.height), (1280, 720));
    assert_eq!(
        state
            .crtc(crtc.id.get())
            .unwrap()
            .mode
            .map(|m| (m.hdisplay, m.vdisplay)),
        Some((1280, 720))
    );
}

#[test]
fn a_modeset_with_a_stale_buffer_needs_the_resized_swapchain() {
    // Without a swapchain of the new size the stale buffer goes to KMS, and a plane that must cover
    // the mode refuses it (the reason a buffer of the new size is taken).
    let world = World::start(
        "drm-commits-modeset-stale-buffer",
        vec![uncropped_primary_config()],
    );
    let output = world.output(0);
    bring_up(&world, 0);
    let modes = output.output_base().modes.get();
    let small = modes
        .iter()
        .find(|m| m.pixel_size == Vector2D::new(1280.0, 720.0))
        .cloned()
        .expect("1280x720");
    let large = preferred_mode(&output);

    // down to 1280x720 with the 1920x1080 buffer: clipped to the mode, it still covers it
    output.output_base().state.set_mode(small.clone());
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();

    // back up with a 1280x720 buffer and the swapchain left at 1280x720 of the old mode's size
    let buffer = swapchain_buffer(&output, &small, DRM_FORMAT_XRGB8888);
    output.output_base().state.set_buffer(buffer);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();
    world.gpu().clear_commits();
    output.output_base().state.set_mode(large.clone());
    assert!(!output.commit(), "a 1280x720 buffer cannot cover 1920x1080");
    let commits = world.commits();
    assert!(
        !commits.is_empty() && commits.iter().all(|c| c.error == Some(EINVAL)),
        "{commits:?}"
    );
    // and the pending mode stays for the next try, which carries a buffer of the new size
    assert!(output.output_base().state.needs_reconfig());
    let buffer = swapchain_buffer(&output, &large, DRM_FORMAT_XRGB8888);
    output.output_base().state.set_buffer(buffer);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
}

#[test]
fn custom_modes_are_computed_with_cvt() {
    let world = World::start(
        "drm-commits-custom-mode",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    let custom = make_shared(OutputMode {
        pixel_size: Vector2D::new(1280.0, 720.0),
        refresh_rate: 60000,
        preferred: false,
        mode_info: None,
    });
    let state = output.output_base().state.clone();
    state.set_custom_mode(custom.clone());
    state.set_format(DRM_FORMAT_XRGB8888);
    state.set_enabled(true);
    let buffer = swapchain_buffer(&output, &custom, DRM_FORMAT_XRGB8888);
    state.set_buffer(buffer);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let mode = world
        .gpu()
        .snapshot()
        .crtc(crtc.id.get())
        .unwrap()
        .mode
        .expect("mode");
    // "1280x720_60.00" 74.50 1280 1344 1472 1664 720 723 728 748 -hsync +vsync
    assert_eq!(
        (mode.clock, mode.htotal, mode.vtotal, mode.vrefresh),
        (74500, 1664, 748, 60)
    );
    assert_eq!(mode.name(), "1280x720");
}

#[test]
fn tearing_commits_present_at_once() {
    let world = World::start("drm-commits-tearing", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);
    assert!(world.drm().drm_props().supports_async_commit);
    let presents = events.presents.borrow().len();

    output
        .output_base()
        .state
        .set_presentation_mode(OutputPresentationMode::Immediate);
    world.gpu().clear_commits();
    let second = stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Atomic);
    assert_eq!(
        commit.flags,
        DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_ASYNC
    );
    // feedback without completion or vsync, sequence unknown, before the flip event
    let all = events.presents.borrow().clone();
    assert_eq!(all.len(), presents + 1);
    let present = all.last().unwrap();
    assert_eq!(
        present.flags,
        OUTPUT_PRESENT_HW_CLOCK | OUTPUT_PRESENT_ZEROCOPY
    );
    assert_eq!(present.seq, 0);
    assert_eq!(present.commit_id, 0);
    // the buffers rotated at once
    assert!(
        world
            .connector(0)
            .crtc
            .pin()
            .primary
            .pin()
            .front
            .get()
            .buffer
            .get()
            .lock()
            == second
    );

    // the tearing flip's completion event presents nothing more
    world.complete_frames();
    assert_eq!(events.presents.borrow().len(), presents + 1);
}

// ------------------------------------------------------------------ page-flip handling

#[test]
fn stale_and_foreign_flip_events_are_ignored() {
    let world = World::start(
        "drm-commits-stale-flip",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);
    let drm = world.drm();
    let crtc = world.connector(0).crtc.get();
    let presents = events.presents.borrow().len();

    drm.handle_page_flip(12345, 1, 2, 3, crtc.id.get());
    assert!(world.logged(&format!(
        "drm: Ignoring a stale pf event, flip 12345 on crtc {}",
        crtc.id.get()
    )));
    drm.handle_page_flip(0, 1, 2, 3, crtc.id.get());
    drm.handle_page_flip(1, 1, 2, 3, 9999);
    assert_eq!(events.presents.borrow().len(), presents);

    // a flip whose connector has no frame in flight is ignored after disarming
    let connector = world.connector(0);
    let flip = crtc.arm_page_flip(connector.downgrade(), false, None, 0, true);
    drm.handle_page_flip(flip, 1, 2, 3, crtc.id.get());
    assert!(world.logged(&format!(
        "drm: Ignoring pf event on {}, no frame in flight?",
        connector.sz_name.get()
    )));
    assert!(crtc.pending_flip.get().id.is_none());
    assert_eq!(events.presents.borrow().len(), presents);
}

#[test]
fn a_vt_switch_restores_the_scanout_and_drops_the_flip_in_flight() {
    // DrmBackend's session listener and restoreAfterVT: leaving the VT invalidates the frame in
    // flight; coming back modesets every output from its current state (blocking, no event, the
    // identity CTM of an unknown kernel state) and the old flip's event is ignored as stale.
    let world = World::start(
        "drm-commits-vt-restore",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let events = Events::record(&output);
    bring_up(&world, 0);
    let session = world.backend.session.get();
    let shown = stage_frame(&output);
    assert!(output.commit());
    assert!(connector.sched.frame_in_flight());

    world.env.seat.queue_active(false);
    session.dispatch_libseat_events();
    assert!(
        !connector.sched.frame_in_flight(),
        "invalidateFrame on deactivation"
    );
    assert!(crtc.pending_flip.get().id.is_none());
    // a commit while the session is inactive is refused
    stage_frame(&output);
    assert!(!output.commit());
    assert!(world.logged("drm: Session inactive"));
    output.output_base().state.set_buffer(shown.clone());

    world.gpu().clear_commits();
    world.env.seat.queue_active(true);
    session.dispatch_libseat_events();
    let commits: Vec<_> = world
        .commits()
        .into_iter()
        .filter(|c| c.kind == MockCommitKind::Atomic)
        .collect();
    assert_eq!(commits.len(), 1, "{commits:?}");
    let restore = &commits[0];
    assert!(restore.succeeded());
    assert_eq!(restore.flags, DRM_MODE_ATOMIC_ALLOW_MODESET);
    assert!(
        restore
            .value(crtc.id.get(), "CTM")
            .is_some_and(|blob| blob != 0)
    );
    let state = world.gpu().snapshot();
    let crtc_state = state.crtc(crtc.id.get()).unwrap();
    assert!(crtc_state.active);
    let expected_fb =
        hyperwm_backend::backend::drm::DrmFb::create(shown.clone(), world.drm().self_.get(), None);
    assert_eq!(
        state.plane(crtc.primary.pin().id.get()).unwrap().fb_id,
        expected_fb.id.get()
    );
    assert!(crtc.atomic.get().ctm_state_known);

    // the flip from before the switch completes now: stale, nothing is presented
    let presents = events.presents.borrow().len();
    world.complete_frames();
    assert!(
        world.logged(&format!("on crtc {}", crtc.id.get()))
            && world.logged("drm: Ignoring a stale pf event")
    );
    assert_eq!(events.presents.borrow().len(), presents);
    // and the next frame flips
    stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();
    assert_eq!(events.presents.borrow().len(), presents + 1);
}

#[test]
fn taking_a_page_flip_slot_drops_the_other_connectors_frame() {
    let world = World::start("drm-commits-slot", vec![MockDrmConfig::dual_output()]);
    let output = world.output(0);
    let first = world.connector(0);
    let second = world.connector(1);
    let crtc = first.crtc.get();
    stage_modeset(&output);
    assert!(output.commit());
    assert!(first.sched.frame_in_flight());

    crtc.arm_page_flip(second.downgrade(), false, Some(777), 0, true);
    assert!(world.logged(&format!(
        "drm: crtc {} page-flip slot taken from {}, dropping its frame",
        crtc.id.get(),
        first.sz_name.get()
    )));
    assert!(!first.sched.frame_in_flight(), "invalidateFrame");
    let pending = crtc.pending_flip.get();
    assert_eq!(pending.id, Some(777));
    assert!(pending.connector == second.downgrade());
}

#[test]
fn page_flips_of_two_outputs_in_one_read() {
    let world = World::start("drm-commits-two-flips", vec![MockDrmConfig::dual_output()]);
    let first = Events::record(&world.output(0));
    let second = Events::record(&world.output(1));
    bring_up(&world, 0);
    bring_up(&world, 1);
    assert_eq!(first.presents.borrow().len(), 1);
    assert_eq!(second.presents.borrow().len(), 1);

    stage_frame(&world.output(0));
    stage_frame(&world.output(1));
    assert!(world.output(0).commit());
    assert!(world.output(1).commit());
    // one vblank completes both flips and one dispatch delivers both events
    world.complete_frames();
    assert_eq!(first.presents.borrow().len(), 2);
    assert_eq!(second.presents.borrow().len(), 2);
}

// ------------------------------------------------------------------ legacy

fn legacy_config() -> MockDrmConfig {
    let mut config = MockDrmConfig::single_output();
    config.caps.atomic = false;
    config
}

#[test]
fn legacy_modeset_and_page_flip() {
    let world = World::start("drm-commits-legacy", vec![legacy_config()]);
    let output = world.output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let events = Events::record(&output);
    assert!(!world.drm().is_atomic());
    assert!(!world.drm().has_commit_thread());

    world.gpu().clear_commits();
    stage_modeset(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let commits = world.commits();
    let kinds: Vec<_> = commits.iter().map(|c| c.kind).collect();
    // dpms on, SETCRTC with the mode, the hidden cursor, then the flip
    assert_eq!(
        kinds,
        vec![
            MockCommitKind::SetProperty,
            MockCommitKind::SetCrtc,
            MockCommitKind::Cursor,
            MockCommitKind::PageFlip
        ]
    );
    assert!(commits.iter().all(|c| c.succeeded()));
    assert_eq!(
        commits[0].value(connector.id.get(), "DPMS"),
        Some(0),
        "DRM_MODE_DPMS_ON"
    );
    let set_crtc = &commits[1];
    assert_eq!(set_crtc.crtc_id, crtc.id.get());
    assert_ne!(set_crtc.fb_id, 0);
    assert_eq!(set_crtc.connectors, vec![connector.id.get()]);
    assert_eq!(
        set_crtc.mode.map(|m| mode_bytes(&m)),
        Some(mode_bytes(&world.gpu().config().connectors[0].modes[0]))
    );
    assert_eq!(commits[2].handle, 0);
    let flip = &commits[3];
    assert_eq!(flip.flags, DRM_MODE_PAGE_FLIP_EVENT);
    assert_eq!(flip.fb_id, set_crtc.fb_id);
    assert_ne!(flip.user_data, 0);
    assert!(world.logged(&format!("legacy drm: Modesetting CRTC {}", crtc.id.get())));

    world.complete_frames();
    assert_eq!(events.presents.borrow().len(), 1);

    // a frame is a page flip only
    world.gpu().clear_commits();
    stage_frame(&output);
    assert!(output.commit());
    let kinds: Vec<_> = world.commits().iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        vec![MockCommitKind::Cursor, MockCommitKind::PageFlip]
    );
    world.complete_frames();
    assert_eq!(events.presents.borrow().len(), 2);

    // reset turns every CRTC off
    world.gpu().clear_commits();
    assert!(IDrmImplementation::reset(&*world.drm().implementation()));
    let commit = last_commit(&world.commits(), |c| c.kind == MockCommitKind::SetCrtc);
    assert_eq!(commit.crtc_id, crtc.id.get());
    assert_eq!(commit.fb_id, 0);
    assert!(commit.mode.is_none());
}

#[test]
fn legacy_cursor_uses_cursor2() {
    let world = World::start("drm-commits-legacy-cursor", vec![legacy_config()]);
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    bring_up(&world, 0);

    // the compositor keeps the cursor buffer; the framebuffer only holds it weakly
    let shape = cursor_buffer(&world);
    output.move_cursor(&Vector2D::new(30.0, 40.0), true);
    assert!(output.set_cursor(shape.clone(), &Vector2D::new(2.0, 3.0)));
    world.gpu().clear_commits();
    stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let cursor = last_commit(&world.commits(), |c| c.kind == MockCommitKind::Cursor);
    assert!(cursor.succeeded());
    assert_eq!(cursor.flags, DRM_MODE_CURSOR_BO | DRM_MODE_CURSOR_MOVE);
    assert_eq!(cursor.crtc_id, crtc.id.get());
    assert_eq!((cursor.x, cursor.y), (30, 40));
    assert_eq!((cursor.width, cursor.height), (64, 64));
    assert_eq!((cursor.hot_x, cursor.hot_y), (2, 3));
    assert_ne!(cursor.handle, 0);
    // the GEM handle is closed again
    let state = world.gpu().snapshot();
    assert!(state.crtc(crtc.id.get()).unwrap().cursor.is_some());
}

#[test]
fn legacy_adaptive_sync_sets_vrr_enabled() {
    let mut config = MockDrmConfig::dual_output();
    config.caps.atomic = false;
    let world = World::start("drm-commits-legacy-vrr", vec![config]);
    let output = world.output(1);
    let crtc = world.connector(1).crtc.get();
    bring_up(&world, 1);

    world.gpu().clear_commits();
    output.output_base().state.set_adaptive_sync(true);
    stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let set = last_commit(&world.commits(), |c| c.kind == MockCommitKind::SetProperty);
    assert_eq!(set.value(crtc.id.get(), "VRR_ENABLED"), Some(1));
    assert!(output.output_base().vrr_active.get());
    assert!(
        world
            .gpu()
            .snapshot()
            .crtc(crtc.id.get())
            .unwrap()
            .vrr_enabled
    );
}

#[test]
fn legacy_move_cursor_schedules_a_frame() {
    let world = World::start("drm-commits-legacy-move", vec![legacy_config()]);
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);
    let shape = cursor_buffer(&world);
    assert!(output.set_cursor(shape.clone(), &Vector2D::default()));
    stage_frame(&output);
    assert!(output.commit());
    world.complete_frames();

    let frames = *events.frames.borrow();
    output.move_cursor(&Vector2D::new(9.0, 9.0), false);
    world.dispatch_idle();
    assert_eq!(*events.frames.borrow(), frames + 1);
}

// ------------------------------------------------------------------ commit preconditions

#[test]
fn commit_preconditions_are_checked() {
    let world = World::start(
        "drm-commits-preconditions",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);

    // enabling without a mode
    let state = output.output_base().state.clone();
    state.set_enabled(true);
    state.set_format(DRM_FORMAT_XRGB8888);
    assert!(!output.commit());
    assert!(world.logged("drm: No mode on enable commit"));

    // a format the primary plane lacks
    state.set_mode(preferred_mode(&output));
    state.set_format(hyperwm_drm::DRM_FORMAT_NV12);
    assert!(!output.commit());
    assert!(world.logged("drm: Selected format is not supported by the primary KMS plane"));

    // adaptive sync on a connector that cannot do VRR
    state.set_format(DRM_FORMAT_XRGB8888);
    state.set_adaptive_sync(true);
    assert!(!output.commit());
    assert!(world.logged("drm: No Adaptive sync support for output"));
    state.set_adaptive_sync(false);

    // a committed null buffer
    state.set_buffer(Sp::null());
    assert!(!output.commit());
    assert!(world.logged("drm: No buffer committed"));
}

// ------------------------------------------------------------------ DrmAtomicRequest

#[test]
fn atomic_request_bookkeeping() {
    use hyperwm_backend::backend::drm::impl_::atomic::DrmAtomicRequest;

    let world = World::start("drm-commits-request", vec![MockDrmConfig::single_output()]);
    let drm = world.drm();
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let primary = crtc.primary.get();

    let mut request = DrmAtomicRequest::new(drm.downgrade());
    // a zero object or property is logged and skipped, without failing the request
    request.add(0, 5, 1);
    request.add(5, 0, 1);
    assert!(world.logged("atomic drm request: failed to add prop: id / prop == 0"));
    assert!(!request.failed);
    assert_eq!(request.req().unwrap().len(), 0);
    assert!(!request.add_raw(0, 1, 2));
    assert!(!request.add_raw(1, 0, 2));
    assert!(request.add_raw(1, 2, 3));
    assert_eq!(request.req().unwrap().len(), 1);

    // submitAsync refuses a zero commit id and a bad fd
    let drm_fd = drm.drm_fd();
    assert_eq!(
        request.submit_async(drm_fd, 0, 0).error,
        EINVAL.raw_os_error()
    );
    assert_eq!(request.submit_async(-1, 0, 1).error, EINVAL.raw_os_error());

    // disabling a plane keeps its position
    let mut request = DrmAtomicRequest::new(drm.downgrade());
    request.plane_props(
        &primary,
        &Sp::null(),
        0,
        Vector2D::new(-5.0, 7.0),
        hyperwm_backend::output::output::OutputColorRange::Auto,
    );
    let items: Vec<(u32, u32, u64)> = request.req().unwrap().items().collect();
    let pp = primary.props.get().values;
    let id = primary.id.get();
    assert_eq!(
        items,
        vec![
            (id, pp.fb_id, 0),
            (id, pp.crtc_id, 0),
            (id, pp.crtc_x, (-5i64) as u64),
            (id, pp.crtc_y, 7)
        ]
    );

    // an empty request commits without asking the kernel (libdrm)
    world.gpu().clear_commits();
    let mut empty = DrmAtomicRequest::new(drm.downgrade());
    assert!(empty.commit(DRM_MODE_ATOMIC_TEST_ONLY));
    assert!(world.commits().is_empty());

    // a failed request never reaches the kernel
    let mut failed = DrmAtomicRequest::new(drm.downgrade());
    failed.add(crtc.id.get(), crtc.props.get().values.active, 1);
    failed.failed = true;
    assert!(!failed.commit(0));
    assert!(world.logged("atomic drm request: failed to commit, failed flag set to true"));
    assert!(world.commits().is_empty());
    // adds after a failure are dropped
    failed.add(crtc.id.get(), crtc.props.get().values.active, 0);
    assert_eq!(failed.req().unwrap().len(), 1);

    // nothing to restate on a single head
    let mut restate = DrmAtomicRequest::new(drm.downgrade());
    assert!(!restate.restate_connectors(&connector));

    // calculateMode without any mode logs and keeps the mode info
    let mut data = DrmConnectorCommitData::default();
    data.calculate_mode(connector.clone());
    assert!(world.logged("drm: no mode in calculateMode??"));
    assert_eq!(data.mode_info, DrmModeModeInfo::default());
}

#[test]
fn plane_color_range_follows_the_state_and_the_driver() {
    for (driver, range, expected) in [
        (
            "i915",
            hyperwm_backend::output::output::OutputColorRange::Limited,
            Some("limited"),
        ),
        (
            "i915",
            hyperwm_backend::output::output::OutputColorRange::Full,
            Some("full"),
        ),
        (
            "i915",
            hyperwm_backend::output::output::OutputColorRange::Auto,
            None,
        ),
        // nvidia defaults YCbCr scanout to limited range; Auto asks for full there
        (
            "nvidia-drm",
            hyperwm_backend::output::output::OutputColorRange::Auto,
            Some("full"),
        ),
    ] {
        let mut config = MockDrmConfig::single_output();
        config.driver = driver.to_string();
        config.planes[0].has_color_range = true;
        let world = World::start(
            &format!("drm-commits-color-range-{driver}-{range:?}"),
            vec![config],
        );
        let output = world.output(0);
        let primary = world.connector(0).crtc.pin().primary.get();
        let values = primary.color_range.get().values;
        assert_ne!(primary.props.get().values.color_range, 0);

        world.gpu().clear_commits();
        output.output_base().state.set_color_range(range);
        stage_modeset(&output);
        assert!(
            output.commit(),
            "{driver} {range:?}: {:?}",
            world.env.logs.borrow()
        );
        let commit = last_commit(&world.commits(), |c| {
            c.kind == MockCommitKind::Atomic && c.succeeded()
        });
        let wanted = expected.map(|e| {
            if e == "full" {
                values.full_ycbcr as u64
            } else {
                values.limited_ycbcr as u64
            }
        });
        assert_eq!(
            commit.value(primary.id.get(), "COLOR_RANGE"),
            wanted,
            "{driver} {range:?}"
        );
        assert_eq!(world.connector(0).atomic.get().color_range, range);
    }
}

#[test]
fn nvidia_flips_without_a_sequence_have_no_hardware_clock() {
    for (driver, flags) in [
        (
            "nvidia-drm",
            OUTPUT_PRESENT_VSYNC | OUTPUT_PRESENT_HW_COMPLETION | OUTPUT_PRESENT_ZEROCOPY,
        ),
        (
            "i915",
            OUTPUT_PRESENT_VSYNC
                | OUTPUT_PRESENT_HW_CLOCK
                | OUTPUT_PRESENT_HW_COMPLETION
                | OUTPUT_PRESENT_ZEROCOPY,
        ),
    ] {
        let mut config = MockDrmConfig::single_output();
        config.driver = driver.to_string();
        let world = World::start(&format!("drm-commits-seq0-{driver}"), vec![config]);
        let output = world.output(0);
        let crtc = world.connector(0).crtc.get();
        let events = Events::record(&output);
        stage_modeset(&output);
        assert!(output.commit(), "{:?}", world.env.logs.borrow());

        // a flip event with sequence 0, before the mock's own
        let flip = crtc.pending_flip.get().id.expect("armed");
        world.drm().handle_page_flip(flip, 0, 5, 6, crtc.id.get());
        let present = *events.presents.borrow().last().expect("presented");
        assert_eq!(present.flags, flags, "{driver}");
        assert_eq!(present.seq, 0);
        let when = present.when.unwrap();
        assert_eq!((when.tv_sec, when.tv_nsec), (5, 6000));
        // the device's own event for the same flip is stale now
        world.complete_frames();
        assert_eq!(events.presents.borrow().len(), 1);
    }
}

#[test]
fn legacy_disable_turns_dpms_off_and_clears_the_crtc() {
    let world = World::start("drm-commits-legacy-disable", vec![legacy_config()]);
    let output = world.output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    bring_up(&world, 0);

    world.gpu().clear_commits();
    output.output_base().state.set_enabled(false);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let commits = world.commits();
    let kinds: Vec<_> = commits.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        vec![
            MockCommitKind::SetProperty,
            MockCommitKind::SetCrtc,
            MockCommitKind::Cursor
        ]
    );
    assert_eq!(
        commits[0].value(connector.id.get(), "DPMS"),
        Some(3),
        "DRM_MODE_DPMS_OFF"
    );
    assert_eq!(commits[1].crtc_id, crtc.id.get());
    assert!(commits[1].connectors.is_empty());
    assert!(commits[1].mode.is_none());
    assert!(world.logged("legacy drm: Modesetting CRTC, mode null"));
    assert!(!world.gpu().snapshot().crtc(crtc.id.get()).unwrap().active);
    assert!(!world.drm_output(0).enabled_state.get());
}
