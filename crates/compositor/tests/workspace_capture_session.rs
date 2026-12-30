// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section 7.
//
// Every fixture test runs on a fresh fixture (tests/capture_support). A session
// created without a client passes `None`; the frame fixture's client is a
// socketpair client of the private display. The snapshot tests' windows are
// mapped through their backend's map event, with the window's workspace and
// monitor set afterwards, and unmapped through the backend's unmap event. The
// scene tests' layer surfaces are real layer-shell surfaces of a test client;
// their positions are warped.

mod capture_support;
mod window_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use capture_support::{FrameEnv, SessionEnv, expect_clear};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::{WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window::WindowState;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};
use hyperwm_compositor::managers::screenshare::screenshare_frame::ScreenshareFrame;
use hyperwm_compositor::managers::screenshare::screenshare_manager::{
    ScreenshareError, ScreenshareResult, ScreenshareType, mgr,
};
use hyperwm_compositor::managers::screenshare::screenshare_session::ScreenshareSession;
use hyperwm_compositor::managers::screenshare::workspace_capture_source::WorkspaceCaptureSource;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888};
use hyperwm_protocols::hyperwm_workspace_image_capture_source_v1::HyperwmWorkspaceImageCaptureSourceManagerV1CaptureMode as CaptureMode;
use hyperwm_protocols::wayland::WlOutputTransform;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up};

const WINDOWS_ONLY: u32 = CaptureMode::WINDOWS_ONLY.0;
const EVERYTHING: u32 = CaptureMode::EVERYTHING.0;

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

/// A callback that records every result.
/// The results a recorder saw.
type Results = Rc<RefCell<Vec<ScreenshareResult>>>;

fn recorder() -> (Results, impl Fn() -> Rc<dyn Fn(ScreenshareResult)>) {
    let results = Rc::new(RefCell::new(Vec::new()));
    let r = results.clone();
    (results, move || {
        let r = r.clone();
        ScreenshareFrame::make_callback(move |result| r.borrow_mut().push(result))
    })
}

fn ignore() -> Rc<dyn Fn(ScreenshareResult)> {
    ScreenshareFrame::make_callback(|_| {})
}

fn new_session(
    client: Option<hyperwm_wayland_server::Client>,
    source: Sp<WorkspaceCaptureSource>,
) -> Up<ScreenshareSession> {
    mgr().pin().new_session_workspace(client, source)
}

// ---------------------------------------------------------------------------
// Session tests
// ---------------------------------------------------------------------------

#[test]
fn workspace_capture_session_test_both_modes_advertise_transformed_size_and_alpha_format() {
    let env = SessionEnv::new(&[]);
    for mode in [0u32, 1u32] {
        let session = new_session(None, env.source(mode));
        assert!(session.valid(), "mode {mode}");
        assert!(session.is_active());
        assert!(session.monitor() == env.monitor);
        assert_eq!(session.buffer_size(), v(1080.0, 1920.0));
        assert_eq!(session.allowed_formats(), vec![DRM_FORMAT_ARGB8888]);

        let frame = session.next_frame(false);
        assert!(!frame.done());
        assert_eq!(frame.buffer_size(), session.buffer_size());
        assert_eq!(frame.transform(), WlOutputTransform::NORMAL);
    }
}

#[test]
fn workspace_capture_session_test_only_size_changes_notify_constraints_and_frames_keep_their_original_size()
 {
    let env = SessionEnv::new(&[]);
    let session = new_session(None, env.source(0));
    assert!(session.valid());
    let frame = session.next_frame(false);
    let changes = Rc::new(RefCell::new(0));
    let c = changes.clone();
    let _listener = session
        .events
        .constraints_changed
        .listen(move |_| *c.borrow_mut() += 1);

    env.workspace.events.renamed.emit(());
    env.monitor.events.mode_changed.emit(());
    assert_eq!(*changes.borrow(), 0);
    env.monitor.transformed_size.set(v(1280.0, 720.0));
    env.monitor.events.mode_changed.emit(());
    assert_eq!(*changes.borrow(), 1);
    assert_eq!(session.buffer_size(), v(1280.0, 720.0));
    assert_eq!(frame.buffer_size(), v(1080.0, 1920.0));
    assert_eq!(session.next_frame(false).buffer_size(), v(1280.0, 720.0));
    env.monitor.events.mode_changed.emit(());
    env.monitor.transformed_size.set(v(0.0, 720.0));
    env.monitor.events.mode_changed.emit(());
    assert_eq!(*changes.borrow(), 1);
    assert_eq!(session.buffer_size(), v(1280.0, 720.0));
    assert!(session.is_active());
}

#[test]
fn workspace_capture_session_test_move_replaces_disconnect_listener_even_when_size_is_unchanged() {
    let env = SessionEnv::new(&[]);
    let session = new_session(None, env.source(0));
    assert!(session.valid());
    let changes = Rc::new(RefCell::new(0));
    let stops = Rc::new(RefCell::new(0));
    let c = changes.clone();
    let _changed = session
        .events
        .constraints_changed
        .listen(move |_| *c.borrow_mut() += 1);
    let s = stops.clone();
    let _stopped = session.events.stopped.listen(move |_| *s.borrow_mut() += 1);
    let next = capture_support::make_monitor("workspace-session-test", v(1080.0, 1920.0));
    env.workspace.monitor.set(next.downgrade());
    env.workspace.events.monitor_changed.emit(());
    assert!(session.monitor() == next);
    assert_eq!(*changes.borrow(), 0);
    env.monitor.events.disconnect.emit(());
    assert!(session.is_active());
    assert_eq!(*stops.borrow(), 0);
    next.transformed_size.set(v(2560.0, 1440.0));
    next.events.mode_changed.emit(());
    assert_eq!(session.buffer_size(), v(2560.0, 1440.0));
    assert_eq!(*changes.borrow(), 1);
    next.events.disconnect.emit(());
    next.events.disconnect.emit(());
    assert!(!session.is_active());
    assert_eq!(*stops.borrow(), 1);
}

#[test]
fn workspace_capture_session_test_removal_retains_constraints_and_allows_new_sessions_and_frames() {
    let mut env = SessionEnv::new(&[]);
    let state = env.source(0);
    let session = new_session(None, state.clone());
    assert!(session.valid());
    let changes = Rc::new(RefCell::new(0));
    let stops = Rc::new(RefCell::new(0));
    let c = changes.clone();
    let _changed = session
        .events
        .constraints_changed
        .listen(move |_| *c.borrow_mut() += 1);
    let s = stops.clone();
    let _stopped = session.events.stopped.listen(move |_| *s.borrow_mut() += 1);
    let frame = session.next_frame(false);
    env.workspace.reset();
    assert!(state.removed());
    env.monitor.transformed_size.set(v(800.0, 600.0));
    env.monitor.events.mode_changed.emit(());
    assert!(session.is_active());
    assert_eq!(*changes.borrow(), 0);
    assert_eq!(*stops.borrow(), 0);
    assert_eq!(session.buffer_size(), v(1080.0, 1920.0));
    assert_eq!(session.allowed_formats(), vec![DRM_FORMAT_ARGB8888]);
    assert!(!frame.done());
    assert!(!session.next_frame(false).done());
    let later = new_session(None, state.clone());
    assert!(later.valid());
    assert!(later.is_active());
    assert_eq!(later.buffer_size(), session.buffer_size());
    assert_eq!(later.allowed_formats(), session.allowed_formats());
    env.monitor.events.disconnect.emit(());
    assert!(!session.is_active());
    assert!(!later.is_active());
    assert!(frame.done());
    assert_eq!(*stops.borrow(), 1);
}

#[test]
fn workspace_capture_session_test_missing_monitor_stops_once_and_does_not_resume_on_reattachment() {
    let env = SessionEnv::new(&[]);
    let session = new_session(None, env.source(0));
    assert!(session.valid());
    let frame = session.next_frame(false);
    let stops = Rc::new(RefCell::new(0));
    let changes = Rc::new(RefCell::new(0));
    let s = stops.clone();
    let _stopped = session.events.stopped.listen(move |_| *s.borrow_mut() += 1);
    let c = changes.clone();
    let _changed = session
        .events
        .constraints_changed
        .listen(move |_| *c.borrow_mut() += 1);
    env.workspace.monitor.set(hyperwm_utils::memory::Wp::null());
    env.workspace.events.monitor_changed.emit(());
    assert!(!session.is_active());
    assert!(frame.done());
    assert_eq!(*stops.borrow(), 1);
    env.monitor.transformed_size.set(v(800.0, 600.0));
    env.workspace.monitor.set(env.monitor.downgrade());
    env.workspace.events.monitor_changed.emit(());
    session.stop();
    assert!(!session.is_active());
    assert_eq!(*stops.borrow(), 1);
    assert_eq!(*changes.borrow(), 0);
    assert_eq!(session.buffer_size(), v(1080.0, 1920.0));
}

#[test]
fn workspace_capture_session_test_factory_rejects_null_state_but_returns_stopped_session_for_unavailable_source()
 {
    let env = SessionEnv::new(&[]);
    assert!(!new_session(None, Sp::null()).valid());
    env.workspace.monitor.set(hyperwm_utils::memory::Wp::null());
    let session = new_session(None, env.source(0));
    assert!(session.valid());
    assert!(!session.is_active());
    assert_eq!(session.buffer_size(), v(0.0, 0.0));
    assert!(session.next_frame(false).done());
}

#[test]
fn workspace_capture_session_test_workspace_sessions_and_unsubmitted_frames_do_not_request_output_copy_fb()
 {
    let env = SessionEnv::new(&[]);
    let session = new_session(None, env.source(0));
    assert!(session.valid());
    let frame = session.next_frame(false);
    let m = mgr().pin();
    assert!(!m.is_output_being_ssd(&env.monitor));
    assert!(m.is_output_ds_blocked(&env.monitor));
    let state = m.output_copy_fb_state(&env.monitor);
    assert_eq!(state.active_sessions, 0);
    assert_eq!(state.sharing_sessions, 0);
    assert_eq!(state.pending_frames, 0);
    assert!(!state.needs_copy_fb());
    assert!(!m.output_needs_copy_fb(&env.monitor));
    m.on_output_commit(&env.monitor, false);
    assert!(!frame.done());
    session.stop();
    assert!(!m.is_output_ds_blocked(&env.monitor));
    assert!(frame.done());
}

// ---------------------------------------------------------------------------
// Frame tests
// ---------------------------------------------------------------------------

/// `capture(session, dma = false, overlay_cursor = false)`.
fn capture(env: &FrameEnv, session: &ScreenshareSession, dma: bool, overlay_cursor: bool) {
    let elements = env.elements();
    elements.pin().clears.borrow_mut().clear();
    elements.pin().textures.borrow_mut().clear();
    let (results, cb) = recorder();
    let target = env.buffer(session.buffer_size(), DRM_FORMAT_ARGB8888, dma);
    let frame = session.next_frame(overlay_cursor);
    assert_eq!(
        frame.share(FrameEnv::compositor_buffer(&target), &Region::new(), cb()),
        ScreenshareError::None
    );
    mgr().pin().on_output_commit(&session.monitor(), false);
    assert!(frame.done());
    assert_eq!(
        *results.borrow(),
        vec![ScreenshareResult::Timestamp, ScreenshareResult::Copied]
    );
    assert_eq!(target.readbacks.borrow().len(), if dma { 0 } else { 1 });
    let renderer = hyperwm_compositor::render::renderer::G_RENDERER.pin();
    assert!(!renderer.context().active());
    assert!(!renderer.context().rendering_capture.get());
    assert!(!renderer.context().block_surface_feedback.get());
    assert!(!renderer.context().scene_resources().valid());
    assert!(!mgr().pin().output_needs_copy_fb(&session.monitor()));
}

fn transparent() -> ColorRgba {
    ColorRgba::new(0.0, 0.0, 0.0, 0.0)
}

#[test]
fn workspace_capture_frame_test_empty_and_removed_frames_clear_transparent_without_copy_fb() {
    let env = FrameEnv::new();
    let elements = env.elements();
    for mode in [0u32, 1u32] {
        let state = env.source(mode);
        let session = new_session(Some(env.client.client.clone()), state.clone());
        assert!(session.valid());
        let target = env.buffer(session.buffer_size(), DRM_FORMAT_ARGB8888, false);
        for removed in [false, true] {
            elements.pin().clears.borrow_mut().clear();
            target.readbacks.borrow_mut().clear();
            let (results, cb) = recorder();
            let frame = session.next_frame(false);
            assert_eq!(
                frame.share(
                    FrameEnv::compositor_buffer(&target),
                    &Region::from_rect(-10.0, -10.0, 20.0, 20.0),
                    cb()
                ),
                ScreenshareError::None
            );
            if removed {
                env.workspace.events.destroy.emit(());
            }
            assert_eq!(state.removed(), removed);
            assert!(!frame.done());
            assert!(!mgr().pin().output_needs_copy_fb(&env.monitor));
            assert_eq!(
                mgr()
                    .pin()
                    .output_copy_fb_state(&env.monitor)
                    .pending_frames,
                0
            );

            mgr().pin().on_output_commit(&env.monitor, false);
            assert_eq!(
                *results.borrow(),
                vec![ScreenshareResult::Timestamp, ScreenshareResult::Copied],
                "mode {mode} removed {removed}"
            );
            assert!(frame.done());
            assert!(session.is_active());
            assert!(
                !hyperwm_compositor::render::renderer::G_RENDERER
                    .pin()
                    .context()
                    .active()
            );
            // Everything additionally draws the fixture's transparent background.
            let expected_clears = if !removed && mode == EVERYTHING { 2 } else { 1 };
            assert_eq!(
                elements.pin().clears.borrow().len(),
                expected_clears,
                "mode {mode} removed {removed}"
            );
            for i in 0..expected_clears {
                expect_clear(&elements.pin(), i, transparent(), session.buffer_size());
            }
            assert_eq!(
                *target.readbacks.borrow(),
                vec![CBox::from_pos_size(
                    Vector2D::default(),
                    session.buffer_size()
                )]
            );
            assert!(!env.monitor.resources().pin().has_mirror_fb());
            mgr().pin().on_output_commit(&env.monitor, false);
            assert_eq!(results.borrow().len(), 2);
            assert_eq!(target.readbacks.borrow().len(), 1);
        }
    }
    assert_eq!(env.stats().begins.get(), 4);
    assert_eq!(env.stats().ends.get(), 4);
}

#[test]
fn workspace_capture_frame_test_submission_rejects_missing_buffer_wrong_size_format_and_stale_constraints()
 {
    let env = FrameEnv::new();
    let session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    let (results, cb) = recorder();
    let frame = session.next_frame(false);
    assert_eq!(
        frame.share(Sp::null(), &Region::new(), cb()),
        ScreenshareError::NoBuffer
    );
    assert_eq!(
        frame.share(
            FrameEnv::compositor_buffer(&env.buffer(v(800.0, 600.0), DRM_FORMAT_ARGB8888, false)),
            &Region::new(),
            cb()
        ),
        ScreenshareError::BufferSize
    );
    assert_eq!(
        frame.share(
            FrameEnv::compositor_buffer(&env.buffer(
                session.buffer_size(),
                DRM_FORMAT_XRGB8888,
                false
            )),
            &Region::new(),
            cb()
        ),
        ScreenshareError::BufferFormat
    );
    let original = env.buffer(session.buffer_size(), DRM_FORMAT_ARGB8888, false);
    env.monitor.transformed_size.set(v(800.0, 600.0));
    env.monitor.events.mode_changed.emit(());
    assert_eq!(
        frame.share(FrameEnv::compositor_buffer(&original), &Region::new(), cb()),
        ScreenshareError::BufferSize
    );
    assert_eq!(
        frame.share(
            FrameEnv::compositor_buffer(&env.buffer(
                session.buffer_size(),
                DRM_FORMAT_ARGB8888,
                false
            )),
            &Region::new(),
            cb()
        ),
        ScreenshareError::BufferSize
    );
    mgr().pin().on_output_commit(&env.monitor, false);
    assert!(results.borrow().is_empty());
    assert_eq!(env.stats().begins.get(), 0);
    assert!(!frame.done());

    let fresh = session.next_frame(false);
    assert_eq!(
        fresh.share(
            FrameEnv::compositor_buffer(&env.buffer(
                session.buffer_size(),
                DRM_FORMAT_ARGB8888,
                false
            )),
            &Region::new(),
            cb()
        ),
        ScreenshareError::None
    );
    mgr().pin().on_output_commit(&env.monitor, false);
    assert!(fresh.done());
    assert_eq!(
        *results.borrow(),
        vec![ScreenshareResult::Timestamp, ScreenshareResult::Copied]
    );
}

#[test]
fn workspace_capture_frame_test_resize_after_submission_fails_once_before_rendering() {
    let env = FrameEnv::new();
    let session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    let target = env.buffer(session.buffer_size(), DRM_FORMAT_ARGB8888, false);
    let (results, cb) = recorder();
    let mut frame = session.next_frame(false);
    assert_eq!(
        frame.share(FrameEnv::compositor_buffer(&target), &Region::new(), cb()),
        ScreenshareError::None
    );
    env.monitor.transformed_size.set(v(800.0, 600.0));
    env.monitor.events.mode_changed.emit(());
    mgr().pin().on_output_commit(&env.monitor, false);
    assert_eq!(
        *results.borrow(),
        vec![ScreenshareResult::Timestamp, ScreenshareResult::NotCopied]
    );
    assert!(frame.done());
    assert!(target.readbacks.borrow().is_empty());
    assert_eq!(env.stats().begins.get(), 0);
    assert!(env.elements().pin().clears.borrow().is_empty());
    mgr().pin().on_output_commit(&env.monitor, false);
    frame.reset();
    assert_eq!(results.borrow().len(), 2);
}

#[test]
fn workspace_capture_frame_test_stale_session_blocks_direct_scanout_only_while_submitted_frame_is_pending()
 {
    let env = FrameEnv::new();
    let session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    let target = env.buffer(session.buffer_size(), DRM_FORMAT_ARGB8888, false);
    let (results, cb) = recorder();
    let mut frame = session.next_frame(false);
    // Exercise the real inactivity timer without dispatching unrelated events.
    std::thread::sleep(Duration::from_millis(550));
    G_EVENT_LOOP_MANAGER.pin().on_timer_fire();
    assert!(session.is_stale());
    assert!(session.is_active());
    assert!(!mgr().pin().is_output_ds_blocked(&env.monitor));
    assert_eq!(
        frame.share(FrameEnv::compositor_buffer(&target), &Region::new(), cb()),
        ScreenshareError::None
    );
    assert!(mgr().pin().is_output_ds_blocked(&env.monitor));
    assert!(!mgr().pin().output_needs_copy_fb(&env.monitor));
    assert_eq!(
        mgr()
            .pin()
            .output_copy_fb_state(&env.monitor)
            .pending_frames,
        0
    );
    let other = capture_support::make_monitor("workspace-session-test", v(640.0, 480.0));
    assert!(!mgr().pin().is_output_ds_blocked(&other));
    mgr().pin().on_output_commit(&other, false);
    assert!(results.borrow().is_empty());
    assert_eq!(env.stats().begins.get(), 0);
    frame.reset();
    assert_eq!(*results.borrow(), vec![ScreenshareResult::NotCopied]);
    assert!(!mgr().pin().is_output_ds_blocked(&env.monitor));

    results.borrow_mut().clear();
    frame = session.next_frame(false);
    assert_eq!(
        frame.share(FrameEnv::compositor_buffer(&target), &Region::new(), cb()),
        ScreenshareError::None
    );
    assert!(mgr().pin().is_output_ds_blocked(&env.monitor));
    mgr().pin().on_output_commit(&env.monitor, false);
    assert_eq!(
        *results.borrow(),
        vec![ScreenshareResult::Timestamp, ScreenshareResult::Copied]
    );
    assert!(frame.done());
    assert!(!session.is_stale());
    assert!(!mgr().pin().output_needs_copy_fb(&env.monitor));
    session.stop();
    assert!(!mgr().pin().is_output_ds_blocked(&env.monitor));
}

#[test]
fn workspace_capture_frame_test_dma_and_shm_retain_session_owned_srgb_resources_through_deferred_end()
 {
    use hyperwm_compositor::helpers::cm::color_management::linear_image_description;

    let env = FrameEnv::new();
    let mut first = new_session(Some(env.client.client.clone()), env.source(0));
    let second = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(first.valid());
    assert!(second.valid());
    env.monitor
        .image_description
        .set(linear_image_description());
    let monitor_resources = env.monitor.resources();
    env.monitor.blur_fb_dirty.set(false);
    env.monitor.blur_fb_should_render.set(true);

    capture(&env, &first, false, false);
    let stats = env.stats();
    assert_eq!(stats.resources.borrow().len(), 1);
    let first_resources = stats.resources.borrow().last().cloned().expect("resources");
    assert!(first_resources.valid());
    capture(&env, &first, true, false);
    assert_eq!(stats.resources.borrow().len(), 2);
    assert!(*stats.resources.borrow().last().expect("resources") == first_resources);
    capture(&env, &second, true, false);
    assert_eq!(stats.resources.borrow().len(), 3);
    assert!(*stats.resources.borrow().last().expect("resources") != first_resources);
    assert!(!env.monitor.blur_fb_dirty.get());
    assert!(env.monitor.blur_fb_should_render.get());
    let blur_fb = monitor_resources.pin().blur_fb.clone();
    if blur_fb.valid() {
        assert!(blur_fb.image_description() == linear_image_description());
    }
    assert!(!monitor_resources.pin().has_mirror_fb());
    assert_eq!(stats.dma_begins.get(), 2);
    assert_eq!(stats.unbinds.get(), 2);
    assert_eq!(stats.begins.get(), 3);
    assert_eq!(stats.ends.get(), 3);
    assert!(stats.pass_starts.get() >= 3);

    first.reset();
    assert!(first_resources.expired());
}

// ---------------------------------------------------------------------------
// The snapshot demand tests (frame tests)
// ---------------------------------------------------------------------------

/// A mapped window of the workspace that
/// is not in the rendered scene (see the file header).
fn snapshot_test_window(env: &FrameEnv, workspace: &WorkspaceSp) -> WindowSp {
    use hyperwm_compositor::desktop::state::focus_state::focus_state;

    // the map places the window on the focused monitor's active workspace
    let previous = env.monitor.active_workspace.replace(workspace.clone());
    focus_state().raw_monitor_focus(env.monitor.clone());
    let surface = env.surface(v(40.0, 30.0));
    let window = window_support::window_with(|b| *b.surface.borrow_mut() = surface);
    window_support::map(&window);
    env.monitor.active_workspace.set(previous);
    // Query tests need window metadata, not a window in the rendered scene.
    window_state().remove_safe(&window);
    window.workspace.set(workspace.clone());
    window.monitor.set(workspace.monitor.get());
    assert!(window.mapped());
    window
}

fn other_workspace(env: &FrameEnv, id: u32) -> WorkspaceSp {
    RegularWorkspace::create(
        WorkspaceNumberedId::new(id),
        env.monitor.clone(),
        String::new(),
        true,
    )
}

fn shared(env: &FrameEnv, session: &ScreenshareSession) -> Up<ScreenshareFrame> {
    let frame = session.next_frame(false);
    assert_eq!(
        frame.share(
            FrameEnv::compositor_buffer(&env.buffer(
                session.buffer_size(),
                DRM_FORMAT_ARGB8888,
                false
            )),
            &Region::new(),
            ignore()
        ),
        ScreenshareError::None
    );
    frame
}

fn needs(window: &WindowSp) -> bool {
    mgr().pin().needs_workspace_capture_snapshot(window)
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_requires_submitted_frame_rather_than_fresh_session()
{
    let env = FrameEnv::new();
    let window = snapshot_test_window(&env, &env.workspace);
    assert!(!needs(&window));
    let mut session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    assert!(!session.is_stale());
    assert!(!needs(&window));

    let mut frame = session.next_frame(false);
    assert!(!needs(&window));
    assert_eq!(
        frame.share(Sp::null(), &Region::new(), ignore()),
        ScreenshareError::NoBuffer
    );
    assert!(!needs(&window));
    assert_eq!(
        frame.share(
            FrameEnv::compositor_buffer(&env.buffer(
                session.buffer_size(),
                DRM_FORMAT_ARGB8888,
                false
            )),
            &Region::new(),
            ignore()
        ),
        ScreenshareError::None
    );
    assert!(needs(&window));

    frame.reset();
    assert!(!needs(&window));
    frame = shared(&env, &session);
    assert!(needs(&window));
    session.stop();
    assert!(!needs(&window));
    session.reset();
    assert!(!needs(&window));
    drop(frame);
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_retains_recent_copies_and_accepts_pending_frames_after_inactivity()
 {
    let env = FrameEnv::new();
    let window = snapshot_test_window(&env, &env.workspace);
    let session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    let mut frame = shared(&env, &session);
    mgr().pin().on_output_commit(&env.monitor, false);
    assert!(frame.done());
    frame.reset();
    assert!(needs(&window));

    std::thread::sleep(Duration::from_millis(550));
    G_EVENT_LOOP_MANAGER.pin().on_timer_fire();
    assert!(session.is_active());
    assert!(session.is_stale());
    assert!(!needs(&window));
    frame = session.next_frame(false);
    assert!(!needs(&window));
    assert_eq!(
        frame.share(
            FrameEnv::compositor_buffer(&env.buffer(
                session.buffer_size(),
                DRM_FORMAT_ARGB8888,
                false
            )),
            &Region::new(),
            ignore()
        ),
        ScreenshareError::None
    );
    assert!(needs(&window));
    frame.reset();
    assert!(!needs(&window));
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_rejects_unmapped_hidden_and_no_screen_share_windows()
 {
    use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;

    let env = FrameEnv::new();
    let window = snapshot_test_window(&env, &env.workspace);
    let session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    let _frame = shared(&env, &session);
    assert!(!needs(&Sp::null()));
    assert!(needs(&window));

    // no snapshot of the last frame: the fixture's renderer expects capture renders only
    window
        .rule_applicator
        .no_anim()
        .borrow_mut()
        .set(true, OverridePriority::SetProp);
    window_support::unmap(&window);
    assert!(!needs(&window));
    let previous = env.monitor.active_workspace.replace(env.workspace.clone());
    window_support::map(&window);
    env.monitor.active_workspace.set(previous);
    window
        .rule_applicator
        .no_anim()
        .borrow_mut()
        .unset(OverridePriority::SetProp);
    window_state().remove_safe(&window);
    window.workspace.set(env.workspace.clone());
    window.monitor.set(env.monitor.downgrade());
    window.set_hidden(true);
    assert!(!needs(&window));
    window.set_hidden(false);
    assert!(needs(&window));
    window
        .rule_applicator
        .no_screen_share()
        .borrow_mut()
        .set(true, OverridePriority::SetProp);
    assert!(!needs(&window));
    window
        .rule_applicator
        .no_screen_share()
        .borrow_mut()
        .unset(OverridePriority::SetProp);
    assert!(needs(&window));
    window.monitor.set(hyperwm_utils::memory::Wp::null());
    assert!(!needs(&window));
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_requires_live_source_and_matching_workspace_and_monitor()
 {
    let env = FrameEnv::new();
    let window = snapshot_test_window(&env, &env.workspace);
    let state = env.source(0);
    let session = new_session(Some(env.client.client.clone()), state.clone());
    assert!(session.valid());
    let _frame = shared(&env, &session);
    let other = other_workspace(&env, 74);
    window.workspace.set(other.clone());
    assert!(!needs(&window));
    window.workspace.set(env.workspace.clone());
    assert!(needs(&window));

    let other_monitor = capture_support::make_monitor("workspace-session-test", v(1080.0, 1920.0));
    env.workspace.monitor.set(other_monitor.downgrade());
    env.workspace.events.monitor_changed.emit(());
    assert!(!needs(&window));
    window.monitor.set(other_monitor.downgrade());
    assert!(needs(&window));

    env.workspace.events.destroy.emit(());
    assert!(state.removed());
    assert!(session.is_active());
    assert!(!needs(&window));
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_includes_output_global_pinned_floaters_only_in_everything_mode()
 {
    let env = FrameEnv::new();
    let other = other_workspace(&env, 74);
    let window = snapshot_test_window(&env, &other);
    window.state.set(window.state.get() | WindowState::PINNED);
    window.window_target().set_floating_initial(true);

    for mode in [WINDOWS_ONLY, EVERYTHING] {
        let session = new_session(Some(env.client.client.clone()), env.source(mode));
        assert!(session.valid());
        let _frame = shared(&env, &session);
        assert_eq!(needs(&window), mode == EVERYTHING, "mode {mode}");
        window.state.set(window.state.get() & !WindowState::PINNED);
        assert!(!needs(&window));
        window.state.set(window.state.get() | WindowState::PINNED);
        window.window_target().set_floating_initial(false);
        assert!(!needs(&window));
        window.window_target().set_floating_initial(true);
        let other_monitor =
            capture_support::make_monitor("workspace-session-test", v(1080.0, 1920.0));
        window.monitor.set(other_monitor.downgrade());
        assert!(!needs(&window));
        window.monitor.set(env.monitor.downgrade());
    }
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_rejects_pending_and_denied_permission_including_recent_copies()
 {
    let env = FrameEnv::new();
    let window = snapshot_test_window(&env, &env.workspace);
    let session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    let mut frame = shared(&env, &session);
    env.set("ecosystem:enforce_permissions", ConfigData::Int(1));

    let permissions = G_DYNAMIC_PERMISSION_MANAGER.pin();
    for mode in [
        DynamicPermissionAllowMode::Pending,
        DynamicPermissionAllowMode::Deny,
        DynamicPermissionAllowMode::Allow,
    ] {
        permissions.clear_config_permissions();
        permissions.add_config_permission_rule(".*", DynamicPermissionType::Screencopy, mode);
        assert_eq!(
            needs(&window),
            mode == DynamicPermissionAllowMode::Allow,
            "{mode:?}"
        );
        assert!(!frame.done());
        assert_eq!(env.stats().begins.get(), 0);
    }

    mgr().pin().on_output_commit(&env.monitor, false);
    assert!(frame.done());
    frame.reset();
    assert!(needs(&window));
    permissions.clear_config_permissions();
    permissions.add_config_permission_rule(
        ".*",
        DynamicPermissionType::Screencopy,
        DynamicPermissionAllowMode::Deny,
    );
    assert!(!needs(&window));
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_combines_only_matching_sessions_and_their_own_pending_frames()
 {
    let env = FrameEnv::new();
    let window = snapshot_test_window(&env, &env.workspace);
    let other = other_workspace(&env, 74);
    let other_source = WorkspaceCaptureSource::create(other, 0);
    let other_session = new_session(Some(env.client.client.clone()), other_source);
    let first = new_session(Some(env.client.client.clone()), env.source(0));
    let mut second = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(other_session.valid());
    assert!(first.valid());
    assert!(second.valid());
    let _other_frame = shared(&env, &other_session);
    assert!(!needs(&window));

    let _first_frame = shared(&env, &first);
    let _second_frame = shared(&env, &second);
    first.stop();
    assert!(needs(&window));
    second.reset();
    assert!(!needs(&window));
}

#[test]
fn workspace_capture_frame_test_snapshot_demand_ignores_other_capture_types() {
    let env = FrameEnv::new();
    let window = snapshot_test_window(&env, &env.workspace);
    window
        .geometric
        .size_animation()
        .pin()
        .set_value_and_warp(v(100.0, 80.0));
    let output = env.monitor.output.get();
    output.output_base().state.set_format(DRM_FORMAT_XRGB8888);
    let _workspace_session = new_session(Some(env.client.client.clone()), env.source(0));

    for type_ in [
        ScreenshareType::Monitor,
        ScreenshareType::Region,
        ScreenshareType::Window,
    ] {
        let client = Some(env.client.client.clone());
        let session = match type_ {
            ScreenshareType::Monitor => {
                mgr().pin().new_session_monitor(client, env.monitor.clone())
            }
            ScreenshareType::Region => mgr().pin().new_session_region(
                client,
                env.monitor.clone(),
                CBox::new(0.0, 0.0, 50.0, 50.0),
            ),
            ScreenshareType::Window => mgr().pin().new_session_window(client, window.clone()),
            _ => unreachable!("Unexpected capture type"),
        };
        assert!(session.valid(), "{type_:?}");
        let frame = session.next_frame(false);
        let format = session.allowed_formats()[0];
        assert_eq!(
            frame.share(
                FrameEnv::compositor_buffer(&env.buffer(session.buffer_size(), format, false)),
                &Region::new(),
                ignore()
            ),
            ScreenshareError::None,
            "{type_:?}"
        );
        assert!(!needs(&window), "{type_:?}");
    }
}

// ---------------------------------------------------------------------------
// Scene tests
// ---------------------------------------------------------------------------

use capture_support::SceneEnv;
use hyperwm_compositor::desktop::desktop_types::LayerSurfaceSp;
use hyperwm_compositor::desktop::state::fadeout::{FadeoutSource, IFadeout};
use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
use hyperwm_compositor::desktop::state::popup_fadeout::PopupFadeout;
use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;
use hyperwm_compositor::desktop::view::popup::Popup;
use hyperwm_compositor::desktop::view::view::IView as _;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer as Layer;
use hyperwm_utils::memory::Wp;
use hyperwm_utils::upcast;

fn set_layer_private(layer: &LayerSurfaceSp, private: bool) {
    let rules = layer.rule_applicator.pin();
    if private {
        rules
            .no_screen_share()
            .borrow_mut()
            .set(true, OverridePriority::SetProp);
    } else {
        rules
            .no_screen_share()
            .borrow_mut()
            .unset(OverridePriority::SetProp);
    }
}

fn set_window_private(window: &WindowSp, private: bool) {
    if private {
        window
            .rule_applicator
            .no_screen_share()
            .borrow_mut()
            .set(true, OverridePriority::SetProp);
    } else {
        window
            .rule_applicator
            .no_screen_share()
            .borrow_mut()
            .unset(OverridePriority::SetProp);
    }
}

fn surfaces(list: &[&Sp<WlSurfaceResource>]) -> Vec<Wp<WlSurfaceResource>> {
    list.iter().map(|s| s.downgrade()).collect()
}

fn resource(layer: &LayerSurfaceSp) -> Sp<WlSurfaceResource> {
    layer.resource()
}

fn textures(env: &SceneEnv) -> Vec<capture_support::Texture> {
    env.elements().pin().textures.borrow().clone()
}

fn clear_textures(env: &SceneEnv) {
    env.elements().pin().textures.borrow_mut().clear();
}

fn scene_capture(env: &SceneEnv, session: &ScreenshareSession, dma: bool) {
    capture(&env.frame, session, dma, false);
}

#[test]
fn workspace_capture_scene_test_modes_select_shell_surfaces_and_filter_private_content_at_copy_time()
 {
    let env = SceneEnv::new();
    let bottom = env.layer(Layer::BOTTOM, v(10.0, 20.0));
    let top = env.layer(Layer::TOP, v(80.0, 20.0));
    let private_layer = env.layer(Layer::OVERLAY, v(140.0, 20.0));
    set_layer_private(&private_layer, true);

    for dma in [false, true] {
        for mode in [WINDOWS_ONLY, EVERYTHING] {
            let session = new_session(Some(env.client.client.clone()), env.source(mode));
            assert!(session.valid());
            scene_capture(&env, &session, dma);
            let expected = if mode == EVERYTHING {
                surfaces(&[&resource(&bottom), &resource(&top)])
            } else {
                Vec::new()
            };
            assert_eq!(env.drawn_surfaces(), expected, "dma {dma} mode {mode}");
            env.expect_unpaced(&resource(&bottom));
            env.expect_unpaced(&resource(&top));
            env.expect_unpaced(&resource(&private_layer));
        }
    }

    let session = new_session(Some(env.client.client.clone()), env.source(EVERYTHING));
    assert!(session.valid());
    set_layer_private(&private_layer, false);
    scene_capture(&env, &session, false);
    assert_eq!(
        env.drawn_surfaces(),
        surfaces(&[
            &resource(&bottom),
            &resource(&top),
            &resource(&private_layer)
        ])
    );
    let frame = session.next_frame(false);
    assert_eq!(
        frame.share(
            FrameEnv::compositor_buffer(&env.buffer(
                session.buffer_size(),
                DRM_FORMAT_ARGB8888,
                false
            )),
            &Region::new(),
            ignore()
        ),
        ScreenshareError::None
    );
    set_layer_private(&private_layer, true);
    clear_textures(&env);
    mgr().pin().on_output_commit(&env.monitor, false);
    assert!(frame.done());
    assert_eq!(
        env.drawn_surfaces(),
        surfaces(&[&resource(&bottom), &resource(&top)])
    );
}

#[test]
fn workspace_capture_scene_test_layer_popup_fadeout_tracks_live_privacy_without_retaining_owner() {
    let env = SceneEnv::new();
    let mut owner = env.layer(Layer::TOP, v(10.0, 20.0));
    let weak_owner = owner.downgrade();
    let popup = Popup::create_layer(owner.clone());
    let snapshot = env.popup_snapshot();
    let fadeout = PopupFadeout::create(&popup, snapshot.clone(), 1.0, Sp::null());
    assert!(fadeout.valid());
    assert!(snapshot.is_allocated());
    assert_eq!(fadeout.source().type_, FadeoutSource::Layer);
    assert!(!fadeout.source().no_screen_share);
    fading_out_state().add(upcast!(fadeout.clone(), dyn IFadeout));
    let session = new_session(Some(env.client.client.clone()), env.source(EVERYTHING));
    assert!(session.valid());

    for dma in [false, true] {
        scene_capture(&env, &session, dma);
        let drawn = textures(&env);
        assert_eq!(drawn.len(), 2, "dma {dma}");
        assert!(drawn.last().expect("texture").texture == snapshot.get_texture().downgrade());

        // The snapshot already exists and the frame is pending when privacy changes.
        let frame = session.next_frame(false);
        assert_eq!(
            frame.share(
                FrameEnv::compositor_buffer(&env.buffer(
                    session.buffer_size(),
                    DRM_FORMAT_ARGB8888,
                    dma
                )),
                &Region::new(),
                ignore()
            ),
            ScreenshareError::None
        );
        set_layer_private(&owner, true);
        assert!(fadeout.source().no_screen_share);
        clear_textures(&env);
        mgr().pin().on_output_commit(&env.monitor, false);
        assert!(frame.done());
        assert!(textures(&env).is_empty());
        env.expect_unpaced(&resource(&owner));

        set_layer_private(&owner, false);
        assert!(!fadeout.source().no_screen_share);
    }

    set_layer_private(&owner, true);
    env.release_layer(&mut owner);
    assert!(weak_owner.expired());
    assert!(!popup.layer_owner().valid());
    assert_eq!(fadeout.source().type_, FadeoutSource::Layer);
    assert!(!fadeout.source().no_screen_share); // The initial snapshot was permitted.
    scene_capture(&env, &session, false);
    let drawn = textures(&env);
    assert_eq!(drawn.len(), 1);
    assert!(drawn[0].texture == snapshot.get_texture().downgrade());
}

#[test]
fn workspace_capture_scene_test_layer_popup_fadeout_keeps_initial_denial_and_suppresses_effects_after_owner_expiry()
 {
    let env = SceneEnv::new();
    let mut owner = env.layer(Layer::TOP, v(10.0, 20.0));
    let weak_owner = owner.downgrade();
    set_layer_private(&owner, true);
    env.set("decoration:blur:enabled", ConfigData::Int(1));
    env.set("decoration:blur:popups", ConfigData::Int(1));
    let popup = Popup::create_layer(owner.clone());
    let snapshot = env.popup_snapshot();
    let fadeout = PopupFadeout::create(&popup, snapshot, 1.0, Sp::null());
    assert!(fadeout.valid());
    assert!(fadeout.effects().texture_blur.enabled);
    // Snapshot effects are frozen; disabling live blur must not remove this check.
    env.set("decoration:blur:enabled", ConfigData::Int(0));
    fading_out_state().add(upcast!(fadeout.clone(), dyn IFadeout));
    let session = new_session(Some(env.client.client.clone()), env.source(EVERYTHING));
    assert!(session.valid());

    scene_capture(&env, &session, false);
    assert!(textures(&env).is_empty());
    set_layer_private(&owner, false);
    assert!(
        !owner
            .rule_applicator
            .pin()
            .no_screen_share()
            .borrow()
            .value_or_default()
    );
    assert!(fadeout.source().no_screen_share);
    for dma in [false, true] {
        scene_capture(&env, &session, dma);
        let drawn = textures(&env);
        assert_eq!(drawn.len(), 1, "dma {dma}");
        assert!(drawn[0].surface == resource(&owner).downgrade());
        assert_eq!(env.stats().blurs.get(), 0);
    }

    env.release_layer(&mut owner);
    assert!(weak_owner.expired());
    assert!(!popup.layer_owner().valid());
    assert_eq!(fadeout.source().type_, FadeoutSource::Layer);
    assert!(fadeout.source().no_screen_share);
    assert!(fadeout.effects().texture_blur.enabled);
    for dma in [false, true] {
        scene_capture(&env, &session, dma);
        assert!(textures(&env).is_empty(), "dma {dma}");
        assert_eq!(env.stats().blurs.get(), 0);
    }
}

#[test]
fn workspace_capture_scene_test_deferred_surface_draw_and_discard_do_not_consume_frame_or_presentation_feedback()
 {
    use hyperwm_compositor::protocols::presentation_time::{
        PROTO_PRESENTATION, PresentationFeedback,
    };

    let env = SceneEnv::new();
    let shell = env.layer(Layer::TOP, v(10.0, 20.0));
    let surf = resource(&shell);
    let wire = hyperwm_protocols::presentation_time::WpPresentationFeedback::new(
        &env.client.client,
        2,
        env.client.next_id(),
    );
    let feedback = hyperwm_utils::memory::make_shared_cyclic(|this| {
        PresentationFeedback::new(this, wire, surf.clone())
    });
    assert!(feedback.good());
    surf.current
        .borrow_mut()
        .presentation_feedbacks
        .push(feedback.downgrade());
    let session = new_session(Some(env.client.client.clone()), env.source(EVERYTHING));
    assert!(session.valid());
    for dma in [false, true] {
        for visible in [true, false] {
            let offset = if visible {
                v(10.0, 20.0)
            } else {
                v(2000.0, 3000.0)
            };
            shell
                .geometric
                .position_animation()
                .pin()
                .set_value_and_warp(env.monitor.position.get() + offset);
            scene_capture(&env, &session, dma);
            let expected = if visible {
                surfaces(&[&surf])
            } else {
                Vec::new()
            };
            assert_eq!(
                env.drawn_surfaces(),
                expected,
                "dma {dma} visible {visible}"
            );
            env.expect_unpaced(&surf);
            let current = surf.current.borrow();
            assert_eq!(current.presentation_feedbacks.len(), 1);
            assert!(current.presentation_feedbacks[0] == feedback.downgrade());
            drop(current);
            assert!(!PROTO_PRESENTATION.pin().has_pending_feedbacks());
        }
    }
}

#[test]
fn workspace_capture_scene_test_removed_source_clears_resized_scratch_and_preserves_frozen_export_damage()
 {
    let env = SceneEnv::new();
    let shell = env.layer(Layer::TOP, v(10.0, 20.0));
    let state = env.source(EVERYTHING);
    let session = new_session(Some(env.client.client.clone()), state.clone());
    assert!(session.valid());
    let export_size = session.buffer_size();
    let export_damage = Region::from_box(&CBox::from_pos_size(Vector2D::default(), export_size));
    let changes = Rc::new(RefCell::new(0));
    let c = changes.clone();
    let _changed = session
        .events
        .constraints_changed
        .listen(move |_| *c.borrow_mut() += 1);

    scene_capture(&env, &session, false);
    assert_eq!(env.drawn_surfaces(), surfaces(&[&resource(&shell)]));
    env.workspace.events.destroy.emit(());
    assert!(state.removed());

    // The owner can grow or shrink after removal; exports keep their last size.
    for scratch_size in [v(1440.0, 2560.0), v(640.0, 480.0)] {
        for dma in [false, true] {
            let (results, cb) = recorder();
            let target = env.buffer(export_size, DRM_FORMAT_ARGB8888, dma);
            let frame = session.next_frame(false);
            assert_eq!(
                frame.share(
                    FrameEnv::compositor_buffer(&target),
                    &Region::from_rect(-10.0, -10.0, 20.0, 20.0),
                    cb()
                ),
                ScreenshareError::None
            );
            env.monitor.transformed_size.set(scratch_size);
            env.monitor
                .pixel_size
                .set(v(scratch_size.y, scratch_size.x));
            env.monitor
                .size
                .set(scratch_size / env.monitor.scale.get() as f64);
            env.monitor.events.mode_changed.emit(());
            assert_eq!(*changes.borrow(), 0);
            assert_eq!(session.buffer_size(), export_size);
            assert_eq!(frame.buffer_size(), export_size);

            let elements = env.elements();
            elements.pin().clears.borrow_mut().clear();
            clear_textures(&env);
            mgr().pin().on_output_commit(&env.monitor, false);
            assert!(frame.done(), "{scratch_size:?} dma {dma}");
            assert!(session.is_active());
            assert_eq!(
                *results.borrow(),
                vec![ScreenshareResult::Timestamp, ScreenshareResult::Copied]
            );
            assert_eq!(elements.pin().clears.borrow().len(), 1);
            expect_clear(&elements.pin(), 0, transparent(), scratch_size);
            assert_eq!(elements.pin().clears.borrow()[0].export_size, export_size);
            assert!(textures(&env).is_empty());
            assert!(frame.damage().copy().subtract(&export_damage).empty());
            assert!(export_damage.copy().subtract(&frame.damage()).empty());
            let expected = if dma {
                Vec::new()
            } else {
                vec![CBox::from_pos_size(Vector2D::default(), export_size)]
            };
            assert_eq!(*target.readbacks.borrow(), expected);
            assert!(
                !hyperwm_compositor::render::renderer::G_RENDERER
                    .pin()
                    .context()
                    .active()
            );
            env.expect_unpaced(&resource(&shell));
        }
    }
}

#[test]
fn workspace_capture_scene_test_pending_permission_defers_scene_and_denied_permission_never_renders()
 {
    let env = SceneEnv::new();
    let shell = env.layer(Layer::TOP, v(10.0, 20.0));
    env.set("ecosystem:enforce_permissions", ConfigData::Int(1));
    let permissions = G_DYNAMIC_PERMISSION_MANAGER.pin();
    for dma in [false, true] {
        permissions.clear_config_permissions();
        permissions.add_config_permission_rule(
            ".*",
            DynamicPermissionType::Screencopy,
            DynamicPermissionAllowMode::Pending,
        );
        let session = new_session(Some(env.client.client.clone()), env.source(EVERYTHING));
        assert!(session.valid());
        let (results, cb) = recorder();
        let target = env.buffer(session.buffer_size(), DRM_FORMAT_ARGB8888, dma);
        let mut frame = session.next_frame(false);
        assert_eq!(
            frame.share(FrameEnv::compositor_buffer(&target), &Region::new(), cb()),
            ScreenshareError::None
        );
        let begins = env.stats().begins.get();
        mgr().pin().on_output_commit(&env.monitor, false);
        assert!(!frame.done());
        assert_eq!(*results.borrow(), vec![ScreenshareResult::Timestamp]);
        assert_eq!(env.stats().begins.get(), begins);
        assert!(target.readbacks.borrow().is_empty());

        permissions.clear_config_permissions();
        permissions.add_config_permission_rule(
            ".*",
            DynamicPermissionType::Screencopy,
            DynamicPermissionAllowMode::Allow,
        );
        clear_textures(&env);
        mgr().pin().on_output_commit(&env.monitor, false);
        assert!(frame.done());
        assert_eq!(
            *results.borrow(),
            vec![
                ScreenshareResult::Timestamp,
                ScreenshareResult::Timestamp,
                ScreenshareResult::Copied
            ]
        );
        assert_eq!(env.drawn_surfaces(), surfaces(&[&resource(&shell)]));

        results.borrow_mut().clear();
        frame = session.next_frame(false);
        assert_eq!(
            frame.share(FrameEnv::compositor_buffer(&target), &Region::new(), cb()),
            ScreenshareError::None
        );
        permissions.clear_config_permissions();
        permissions.add_config_permission_rule(
            ".*",
            DynamicPermissionType::Screencopy,
            DynamicPermissionAllowMode::Deny,
        );
        clear_textures(&env);
        mgr().pin().on_output_commit(&env.monitor, false);
        assert!(frame.done());
        assert_eq!(
            *results.borrow(),
            vec![ScreenshareResult::Timestamp, ScreenshareResult::NotCopied]
        );
        assert_eq!(env.stats().begins.get(), begins + 1);
        assert!(textures(&env).is_empty());
        env.expect_unpaced(&resource(&shell));
    }
}

#[test]
fn workspace_capture_scene_test_inactive_capture_does_not_change_workspace_switch_or_monitor_state()
{
    use hyperwm_compositor::desktop::state::focus_state::focus_state;

    let env = SceneEnv::new();
    let active = RegularWorkspace::create(
        WorkspaceNumberedId::new(74),
        env.monitor.clone(),
        String::new(),
        true,
    );
    active.set_visible(true);
    env.monitor.active_workspace.set(active.clone());
    env.workspace.set_visible(false);
    env.workspace
        .render_offset
        .pin()
        .set_value_and_warp(v(700.0, -300.0));
    env.workspace.alpha.pin().set_value_and_warp(0.0);
    let focus_window = focus_state().window();
    let focus_monitor = focus_state().monitor();
    let position = env.monitor.position.get();
    let transform = env.monitor.transform.get();
    let shell = env.layer(Layer::TOP, v(10.0, 20.0));
    let session = new_session(Some(env.client.client.clone()), env.source(EVERYTHING));
    assert!(session.valid());
    scene_capture(&env, &session, false);
    assert_eq!(env.drawn_surfaces(), surfaces(&[&resource(&shell)]));
    assert!(env.monitor.active_workspace.get() == active);
    assert!(!env.workspace.visible());
    assert!(active.visible());
    assert_eq!(env.workspace.render_offset.pin().value(), v(700.0, -300.0));
    assert_eq!(env.workspace.alpha.pin().value(), 0.0);
    assert_eq!(env.monitor.position.get(), position);
    assert_eq!(env.monitor.transform.get(), transform);
    assert!(focus_state().window() == focus_window);
    assert!(focus_state().monitor() == focus_monitor);
}

#[test]
fn workspace_capture_scene_test_window_popup_fadeouts_keep_origin_and_initial_privacy_with_weak_owners()
 {
    let env = SceneEnv::new();
    let mut owner = snapshot_test_window(&env.frame, &env.workspace);
    let weak_owner = owner.downgrade();
    owner.state.set(owner.state.get() | WindowState::PINNED);
    owner.window_target().set_floating_initial(true);
    let popup = Popup::create_window(owner.clone());
    let permitted_snapshot = env.popup_snapshot();
    let permitted = PopupFadeout::create(&popup, Sp::null(), 1.0, permitted_snapshot.clone());
    assert!(permitted.valid());
    assert!(!permitted.source().no_screen_share);

    set_window_private(&owner, true);
    let denied = PopupFadeout::create(&popup, Sp::null(), 1.0, env.popup_snapshot());
    assert!(denied.valid());
    assert!(permitted.source().no_screen_share);
    assert!(denied.source().no_screen_share);
    fading_out_state().add(upcast!(permitted.clone(), dyn IFadeout));
    fading_out_state().add(upcast!(denied.clone(), dyn IFadeout));
    let session = new_session(Some(env.client.client.clone()), env.source(0));
    assert!(session.valid());
    scene_capture(&env, &session, false);
    assert!(textures(&env).is_empty());

    set_window_private(&owner, false);
    assert!(!permitted.source().no_screen_share);
    assert!(denied.source().no_screen_share);
    scene_capture(&env, &session, false);
    let drawn = textures(&env);
    assert_eq!(drawn.len(), 1);
    assert!(drawn[0].texture == permitted_snapshot.get_texture().downgrade());

    owner.state.set(owner.state.get() & !WindowState::PINNED);
    release_window(&mut owner);
    assert!(weak_owner.expired());
    assert!(!popup.window_owner().valid());
    for fadeout in [&permitted, &denied] {
        let origin = fadeout.source();
        assert_eq!(origin.type_, FadeoutSource::Window);
        assert!(origin.workspace.lock() == env.workspace);
        assert!(origin.pinned);
    }
    assert!(!permitted.source().no_screen_share);
    assert!(denied.source().no_screen_share);
    scene_capture(&env, &session, true);
    let drawn = textures(&env);
    assert_eq!(drawn.len(), 1);
    assert!(drawn[0].texture == permitted_snapshot.get_texture().downgrade());
}

/// `owner.reset()` of a window the fixture mapped: the layout and the
/// history keep their own references, which go with the window's destroy
/// (as a client destroying its toplevel).
fn release_window(window: &mut WindowSp) {
    window
        .rule_applicator
        .no_anim()
        .borrow_mut()
        .set(true, OverridePriority::SetProp);
    window_support::unmap(window);
    window_support::destroy(window);
    window.reset();
}

/// Seeds the session cursor: the cursor image is the
/// surface (hotspot (1, 2), scale 1) and the pointer is at `position`.
/// The cursor surface is set and the pointer warped; a large second output added once keeps every position inside the layout, so the warp places the pointer exactly at `position`.
fn seed_session_cursor(
    env: &SceneEnv,
    surface: &hyperwm_utils::memory::Sp<hyperwm_compositor::desktop::view::wl_surface::WlSurface>,
    position: Vector2D,
) {
    use hyperwm_compositor::pointer::pointer_manager;

    thread_local! {
        static LAYOUT: RefCell<Option<hyperwm_compositor::desktop::desktop_types::MonitorSp>> = const { RefCell::new(None) };
    }
    if LAYOUT.with(|l| l.borrow().is_none()) {
        let wide = capture_support::make_monitor("workspace-session-layout", v(40000.0, 40000.0));
        wide.position.set(v(-20000.0, -20000.0));
        wide.enabled.set(true);
        hyperwm_compositor::state::monitor_state::monitor_state().add(wide.clone());
        hyperwm_compositor::event::event_bus::bus()
            .events
            .monitor
            .added
            .emit(wide.clone());
        // the pointer manager reads the monitor state's list, which the same event fills
        hyperwm_compositor::event::event_bus::bus()
            .events
            .monitor
            .layout_changed
            .emit(());
        LAYOUT.with(|l| *l.borrow_mut() = Some(wide));
    }
    let pointer = pointer_manager::mgr().pin();
    pointer.set_cursor_surface(surface.clone(), v(1.0, 2.0));
    pointer.warp_to(position);
    assert_eq!(pointer.untransformed_position(), position);
    // setting the cursor surface answered its frame callbacks; the test's own comes after it
    let resource = surface.resource();
    resource.current.borrow_mut().callbacks.clear();
    env.add_frame_callback(&resource);
}

#[test]
fn workspace_capture_scene_test_lock_and_removal_suppress_queued_content_even_with_lock_xray_enabled()
 {
    use hyperwm_compositor::desktop::view::wl_surface::WlSurface;
    use hyperwm_compositor::protocols::session_lock::PROTO_SESSION_LOCK;

    let env = SceneEnv::new();
    let shell = env.layer(Layer::TOP, v(10.0, 20.0));
    let cursor_surface = env.scene_surface(v(12.0, 16.0));
    let cursor = WlSurface::create();
    cursor.assign(cursor_surface.clone());
    seed_session_cursor(&env, &cursor, env.monitor.position.get() + v(20.0, 30.0));
    env.monitor.active_workspace.set(env.workspace.clone());
    env.set("misc:session_lock_xray", ConfigData::Int(1));
    for dma in [false, true] {
        let state = env.source(EVERYTHING);
        let session = new_session(Some(env.client.client.clone()), state.clone());
        assert!(session.valid());
        scene_capture(&env, &session, dma);
        assert!(!env.drawn_surfaces().is_empty());
        for removed in [false, true] {
            let frame = session.next_frame(true);
            assert_eq!(
                frame.share(
                    FrameEnv::compositor_buffer(&env.buffer(
                        session.buffer_size(),
                        DRM_FORMAT_ARGB8888,
                        dma
                    )),
                    &Region::new(),
                    ignore()
                ),
                ScreenshareError::None
            );
            // State changes after submission must govern the copy, not its request.
            if removed {
                env.workspace.events.destroy.emit(());
            } else {
                PROTO_SESSION_LOCK.pin().force_lock();
            }
            let elements = env.elements();
            elements.pin().clears.borrow_mut().clear();
            clear_textures(&env);
            mgr().pin().on_output_commit(&env.monitor, false);
            assert!(frame.done(), "dma {dma} removed {removed}");
            assert!(session.is_active());
            assert!(textures(&env).is_empty(), "dma {dma} removed {removed}");
            assert_eq!(elements.pin().clears.borrow().len(), 1);
            expect_clear(&elements.pin(), 0, transparent(), session.buffer_size());
            env.expect_unpaced(&resource(&shell));
            env.expect_unpaced(&cursor_surface);
            if !removed {
                PROTO_SESSION_LOCK.pin().force_unlock();
            }
        }
    }
}

#[test]
fn workspace_capture_scene_test_cursor_requires_overlay_and_active_owner_and_output_intersection_without_pacing()
 {
    use hyperwm_compositor::desktop::view::wl_surface::WlSurface;

    let env = SceneEnv::new();
    let cursor_surface = env.scene_surface(v(12.0, 16.0));
    let cursor = WlSurface::create();
    cursor.assign(cursor_surface.clone());
    let other = RegularWorkspace::create(
        WorkspaceNumberedId::new(74),
        env.monitor.clone(),
        String::new(),
        true,
    );
    // Visibility alone is not enough: another output can also display a workspace.
    env.workspace.set_visible(true);
    for dma in [false, true] {
        for active in [false, true] {
            env.monitor.active_workspace.set(if active {
                env.workspace.clone()
            } else {
                other.clone()
            });
            for overlay in [false, true] {
                for (pos, intersects) in [
                    (v(20.0, 30.0), true),
                    (v(-2.0, 30.0), true),
                    (v(2000.0, 3000.0), false),
                ] {
                    seed_session_cursor(&env, &cursor, env.monitor.position.get() + pos);
                    let session = new_session(Some(env.client.client.clone()), env.source(0));
                    assert!(session.valid());
                    capture(&env.frame, &session, dma, overlay);
                    let expected = active && overlay && intersects;
                    let drawn = textures(&env);
                    assert_eq!(
                        drawn.len(),
                        usize::from(expected),
                        "dma {dma} active {active} overlay {overlay} intersects {intersects}"
                    );
                    if expected {
                        let texture = &drawn[0];
                        assert!(
                            texture.texture == cursor_surface.current.borrow().texture.downgrade()
                        );
                        let mut expected_box = CBox::from_pos_size(
                            pos - v(1.0, 2.0),
                            cursor_surface.current.borrow().size,
                        );
                        expected_box.scale(env.monitor.scale.get() as f64);
                        assert_eq!(texture.box_, expected_box);
                    }
                    env.expect_unpaced(&cursor_surface);
                }
            }
        }
    }
}
