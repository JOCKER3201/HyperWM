// HyperWM tests of the queued commit path of the DRM backend: commit
// capabilities and asynchronous commits, their ENOTSUP/EINVAL/EBUSY
// rejections, the commit thread's submission at a target time, the late
// cursor read from the mailbox, cancellation, failed submissions, dispatching
// commit results, early page flips held until the result is dispatched, and
// presentation of queued commits, on the mock DRM device through `TestEnv`.
// Expected values come from the backend's documented rules (which capability,
// errno and status each case yields, and in which order events fire), the kernel
// uapi and the mock's configuration.

mod common;
mod drm_commit_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use drm_commit_support::{
    Events, World, bring_up, last_commit, preferred_mode, stage_frame, stage_modeset,
    swapchain_buffer,
};
use hyperwm_backend::allocator::allocator::AllocatorBufferParams;
use hyperwm_backend::backend::backend::BackendLogLevel;
use hyperwm_backend::backend::drm::DrmBufferUnimportable;
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_backend::misc::attachment::IAttachment;
use hyperwm_backend::output::output::{
    CommitOptions, CommitResult, OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR,
    OUTPUT_COMMIT_CAPABILITY_QUEUED, OUTPUT_COMMIT_CAPABILITY_TEARING,
    OUTPUT_COMMIT_CAPABILITY_TIMED, OUTPUT_COMMIT_CAPABILITY_VRR, OUTPUT_PRESENT_HW_CLOCK,
    OUTPUT_PRESENT_HW_COMPLETION, OUTPUT_PRESENT_VSYNC, OUTPUT_PRESENT_ZEROCOPY,
    OUTPUT_STATE_BUFFER, OutputCommitStatus, OutputPresentationMode, PresentEvent,
};
use hyperwm_backend::utils::shared::steady_now;
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_MODE_ATOMIC_ALLOW_MODESET, DRM_MODE_ATOMIC_NONBLOCK,
    DRM_MODE_PAGE_FLIP_ASYNC, DRM_MODE_PAGE_FLIP_EVENT,
};
use hyperwm_drm_mock::{MockCommitKind, MockDrmConfig, MockFence};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_utils::upcast;
use rustix::io::Errno;

const ENOTSUP: i32 = Errno::NOTSUP.raw_os_error();
const EINVAL: i32 = Errno::INVAL.raw_os_error();
const EBUSY: i32 = Errno::BUSY.raw_os_error();
const ECANCELED: i32 = Errno::CANCELED.raw_os_error();

/// The queued (non-blocking, page-flip event) atomic commits the mock received.
fn queued_commits(world: &World) -> Vec<hyperwm_drm_mock::MockCommitRecord> {
    world
        .commits()
        .into_iter()
        .filter(|c| {
            c.kind == MockCommitKind::Atomic
                && c.flags & DRM_MODE_ATOMIC_NONBLOCK != 0
                && c.flags & DRM_MODE_ATOMIC_ALLOW_MODESET == 0
        })
        .collect()
}

fn wait_for_result(world: &World, events: &Events, count: usize) -> CommitResult {
    assert!(
        world.dispatch_until(|| events.results.borrow().len() >= count),
        "no commit result: {:?}",
        world.env.logs.borrow()
    );
    events.results.borrow()[count - 1]
}

fn cursor_buffer(world: &World) -> Sp<dyn IBuffer> {
    let params = AllocatorBufferParams {
        size: Vector2D::new(64.0, 64.0),
        format: DRM_FORMAT_ARGB8888,
        scanout: true,
        cursor: true,
        multigpu: false,
    };
    let buffer = world
        .backend
        .primary_allocator
        .get()
        .acquire(&params, Sp::null());
    assert!(buffer.valid());
    buffer
}

// ------------------------------------------------------------------ capabilities

#[test]
fn commit_capabilities_follow_the_device() {
    let world = World::start("drm-async-caps", vec![MockDrmConfig::dual_output()]);
    assert!(world.drm().has_commit_thread());
    // eDP: no VRR; the mock has atomic async flips and cursor planes
    assert_eq!(
        world.output(0).commit_capabilities(),
        OUTPUT_COMMIT_CAPABILITY_QUEUED
            | OUTPUT_COMMIT_CAPABILITY_TIMED
            | OUTPUT_COMMIT_CAPABILITY_TEARING
            | OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR
    );
    // DP is VRR capable
    assert_eq!(
        world.output(1).commit_capabilities(),
        OUTPUT_COMMIT_CAPABILITY_QUEUED
            | OUTPUT_COMMIT_CAPABILITY_TIMED
            | OUTPUT_COMMIT_CAPABILITY_VRR
            | OUTPUT_COMMIT_CAPABILITY_TEARING
            | OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR
    );

    // without atomic async flips: no tearing; without a cursor plane: no late cursor
    let mut config = MockDrmConfig::single_output();
    config.caps.atomic_async_page_flip = false;
    config
        .planes
        .retain(|p| p.type_ != hyperwm_drm_mock::MockPlaneType::Cursor);
    let world = World::start("drm-async-caps-limited", vec![config]);
    assert_eq!(
        world.output(0).commit_capabilities(),
        OUTPUT_COMMIT_CAPABILITY_QUEUED | OUTPUT_COMMIT_CAPABILITY_TIMED
    );
    let output = world.output(0);
    bring_up(&world, 0);
    stage_frame(&output);
    let late = output.commit_async(&CommitOptions {
        target_presentation: None,
        late_cursor: true,
    });
    assert_eq!((late.id, late.error), (0, ENOTSUP));

    // legacy devices queue nothing
    let mut config = MockDrmConfig::single_output();
    config.caps.atomic = false;
    let world = World::start("drm-async-caps-legacy", vec![config]);
    assert_eq!(world.output(0).commit_capabilities(), 0);
    let output = world.output(0);
    bring_up(&world, 0);
    stage_frame(&output);
    assert_eq!(
        output.commit_async(&CommitOptions::default()).error,
        ENOTSUP
    );
}

// ------------------------------------------------------------------ rejections

#[test]
fn queued_commits_reject_what_they_cannot_do() {
    let world = World::start("drm-async-rejections", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let state = output.output_base().state.clone();

    // nothing scanned out yet: the first frame must be a modeset
    stage_modeset(&output);
    let submission = output.commit_async(&CommitOptions::default());
    assert_eq!((submission.id, submission.error), (0, ENOTSUP));
    assert!(output.commit());

    // a flip is in flight
    stage_frame(&output);
    assert_eq!(output.commit_async(&CommitOptions::default()).error, EBUSY);
    world.complete_frames();

    // no buffer committed
    let frame_state = state.state();
    assert_eq!(
        frame_state.committed & OUTPUT_STATE_BUFFER,
        OUTPUT_STATE_BUFFER,
        "the staged buffer is still pending"
    );
    let buffer = stage_frame(&output);
    assert!(output.commit());
    world.complete_frames();
    assert_eq!(
        output.commit_async(&CommitOptions::default()).error,
        ENOTSUP,
        "no buffer committed"
    );

    // a property that needs a modeset or a synchronous commit
    stage_frame(&output);
    state.set_mode(preferred_mode(&output));
    assert_eq!(
        output.commit_async(&CommitOptions::default()).error,
        ENOTSUP
    );
    assert!(output.commit());
    world.complete_frames();
    stage_frame(&output);
    state.set_gamma_lut(&[]);
    assert_eq!(
        output.commit_async(&CommitOptions::default()).error,
        ENOTSUP
    );
    assert!(output.commit());
    world.complete_frames();

    // a buffer KMS refused before
    let refused = stage_frame(&output);
    refused
        .buffer_base()
        .attachments
        .add(upcast!(make_shared(DrmBufferUnimportable), dyn IAttachment));
    assert_eq!(output.commit_async(&CommitOptions::default()).error, EINVAL);
    refused
        .buffer_base()
        .attachments
        .remove_by_type::<DrmBufferUnimportable>();

    // a buffer whose format differs from the output's
    let other = swapchain_buffer(&output, &preferred_mode(&output), DRM_FORMAT_ARGB8888);
    state.set_buffer(other);
    assert_eq!(
        output.commit_async(&CommitOptions::default()).error,
        ENOTSUP
    );
    drop(buffer);
}

#[test]
fn a_second_queued_commit_waits_for_the_first() {
    let world = World::start("drm-async-busy", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);

    stage_frame(&output);
    let first = output.commit_async(&CommitOptions::default());
    assert_ne!(first.id, 0);
    stage_frame(&output);
    let second = output.commit_async(&CommitOptions::default());
    assert_eq!((second.id, second.error), (0, EBUSY));
    let result = wait_for_result(&world, &events, 1);
    assert_eq!(result.id, first.id);
    world.complete_frames();
    assert!(
        events
            .presents
            .borrow()
            .iter()
            .any(|p| p.commit_id == first.id)
    );
    let third = output.commit_async(&CommitOptions::default());
    assert_ne!(third.id, 0);
    assert!(third.id > first.id);
    assert_eq!(wait_for_result(&world, &events, 2).id, third.id);
    world.complete_frames();
}

// ------------------------------------------------------------------ submission and presentation

#[test]
fn queued_commit_submits_then_presents() {
    let world = World::start("drm-async-submit", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let drm_output = world.drm_output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let events = Events::record(&output);
    let first = bring_up(&world, 0);
    let commits_before = *events.commits.borrow();

    world.gpu().clear_commits();
    let second = stage_frame(&output);
    let submission = output.commit_async(&CommitOptions::default());
    assert_ne!(submission.id, 0, "{:?}", world.env.logs.borrow());
    assert_eq!(submission.error, 0);

    // accepted: the flip slot is armed for the commit, the state consumed, the buffer pinned
    assert_eq!(drm_output.pending_async_commit_id(), submission.id);
    assert!(connector.sched.frame_in_flight());
    let pending = crtc.pending_flip.get();
    assert_eq!(pending.commit_id, submission.id);
    assert!(!pending.result_ready);
    assert_eq!(
        output.output_base().state.state().committed & OUTPUT_STATE_BUFFER,
        0
    );
    assert!(second.backend_pin_count() >= 1);
    // the commit event waits for the idle callback
    assert!(drm_output.async_commit_event_is_pending());
    assert_eq!(*events.commits.borrow(), commits_before);
    assert_eq!(world.drm().pending_async_commit_event_count(), 1);
    world.dispatch_idle();
    assert_eq!(*events.commits.borrow(), commits_before + 1);
    assert!(!drm_output.async_commit_event_is_pending());

    let result = wait_for_result(&world, &events, 1);
    assert_eq!(
        result,
        CommitResult {
            id: submission.id,
            status: OutputCommitStatus::Submitted,
            error: 0,
            missed_target: false,
        }
    );
    assert!(crtc.pending_flip.get().result_ready);
    assert_eq!(world.drm().in_flight_async_commits(), 0);

    let commit = last_commit(&queued_commits(&world), |c| c.succeeded());
    assert_eq!(
        commit.flags,
        DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT
    );
    assert_eq!(
        commit.user_data as usize,
        pending.id.unwrap(),
        "the flip id travels as user data"
    );
    assert!(
        commit
            .value(crtc.primary.pin().id.get(), "FB_ID")
            .is_some_and(|fb| fb != 0)
    );
    // connector state was cached by the synchronous modeset
    assert_eq!(commit.value(connector.id.get(), "CRTC_ID"), None);

    // presentation carries the commit id; the replaced buffer is released
    assert!(
        events
            .presents
            .borrow()
            .iter()
            .all(|p| p.commit_id != submission.id)
    );
    world.complete_frames();
    let present: PresentEvent = *events.presents.borrow().last().unwrap();
    assert_eq!(present.commit_id, submission.id);
    assert_eq!(
        present.flags,
        OUTPUT_PRESENT_VSYNC
            | OUTPUT_PRESENT_HW_CLOCK
            | OUTPUT_PRESENT_HW_COMPLETION
            | OUTPUT_PRESENT_ZEROCOPY
    );
    assert!(present.presented);
    assert_eq!(drm_output.pending_async_commit_id(), 0);
    assert!(!connector.sched.frame_in_flight());
    assert_eq!(first.backend_pin_count(), 0);
    assert_eq!(second.backend_pin_count(), 1);
    assert!(crtc.primary.pin().front.get().buffer.get().lock() == second);
}

#[test]
fn an_early_flip_waits_for_its_result() {
    let world = World::start("drm-async-early", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    let order: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    bring_up(&world, 0);
    let o = order.clone();
    let _present = output
        .output_base()
        .events
        .present
        .listen(move |e: &PresentEvent| o.borrow_mut().push(format!("present {}", e.commit_id)));
    let o = order.clone();
    let _result = output
        .output_base()
        .events
        .commit_result
        .listen(move |e: &CommitResult| o.borrow_mut().push(format!("result {}", e.id)));

    world.gpu().clear_commits();
    stage_frame(&output);
    let submission = output.commit_async(&CommitOptions::default());
    assert_ne!(submission.id, 0);

    // wait until the commit thread has submitted, without dispatching its result
    let deadline = steady_now() + Duration::from_secs(2);
    while queued_commits(&world).is_empty() && steady_now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(queued_commits(&world).len(), 1);

    // the vblank arrives first: the flip is held, nothing is presented
    world.gpu().complete_page_flips();
    world.drm().dispatch_events();
    assert!(order.borrow().is_empty());
    let early = crtc.pending_flip.get().early;
    assert!(early.valid);

    // the commit event lets the results through: the result first, then the held flip
    world.dispatch_idle();
    world.dispatch_until(|| order.borrow().len() >= 2);
    assert_eq!(
        *order.borrow(),
        vec![
            format!("result {}", submission.id),
            format!("present {}", submission.id)
        ]
    );
    assert!(crtc.pending_flip.get().id.is_none());
}

#[test]
fn timed_commits_wait_for_their_target() {
    let world = World::start("drm-async-timed", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);

    // the DRM backend's commit lead time is 2000 microseconds
    assert_eq!(world.drm().commit_lead_time(), Duration::from_micros(2000));
    // a submission (thread wake-up, mock ioctl, result) may take longer than 2 ms on a loaded machine and would
    // then be reported missed; a longer lead time keeps "submitted before the target" independent of the load
    let lead = Duration::from_millis(100);
    world.drm().set_commit_lead_time(lead);

    world.gpu().clear_commits();
    stage_frame(&output);
    let target = steady_now() + Duration::from_millis(200);
    let submission = output.commit_async(&CommitOptions {
        target_presentation: Some(target),
        late_cursor: false,
    });
    assert_ne!(submission.id, 0);
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        queued_commits(&world).is_empty(),
        "submitted before target minus the lead time"
    );

    let result = wait_for_result(&world, &events, 1);
    // the worker submits at target - commitLeadTime
    assert!(steady_now() + lead >= target);
    assert_eq!(result.status, OutputCommitStatus::Submitted);
    assert!(!result.missed_target);
    world.complete_frames();
    assert_eq!(
        events.presents.borrow().last().unwrap().commit_id,
        submission.id
    );

    // a target already in the past is submitted at once and reported missed
    stage_frame(&output);
    let late = output.commit_async(&CommitOptions {
        target_presentation: Some(steady_now() - Duration::from_millis(5)),
        late_cursor: false,
    });
    assert_ne!(late.id, 0);
    let result = wait_for_result(&world, &events, 2);
    assert_eq!(result.id, late.id);
    assert_eq!(result.status, OutputCommitStatus::Submitted);
    assert!(result.missed_target);
}

#[test]
fn late_cursor_position_is_read_at_submission() {
    let world = World::start(
        "drm-async-late-cursor",
        vec![MockDrmConfig::single_output()],
    );
    let output = world.output(0);
    let cursor_plane = world.connector(0).crtc.pin().cursor.get();
    let events = Events::record(&output);
    bring_up(&world, 0);
    let shape = cursor_buffer(&world);
    output.move_cursor(&Vector2D::new(10.0, 10.0), true);
    assert!(output.set_cursor(shape.clone(), &Vector2D::new(3.0, 4.0)));
    stage_frame(&output);
    assert!(output.commit());
    world.complete_frames();

    world.gpu().clear_commits();
    stage_frame(&output);
    let submission = output.commit_async(&CommitOptions {
        target_presentation: Some(steady_now() + Duration::from_millis(150)),
        late_cursor: true,
    });
    assert_ne!(submission.id, 0, "{:?}", world.env.logs.borrow());
    // after commitAsync returned, only the cursor position may still change
    output.move_cursor(&Vector2D::new(200.0, 100.0), true);

    let result = wait_for_result(&world, &events, 1);
    assert_eq!(result.status, OutputCommitStatus::Submitted);
    let commit = last_commit(&queued_commits(&world), |c| c.succeeded());
    assert_eq!(commit.value(cursor_plane.id.get(), "CRTC_X"), Some(197));
    assert_eq!(commit.value(cursor_plane.id.get(), "CRTC_Y"), Some(96));
    assert_eq!(
        world
            .gpu()
            .snapshot()
            .plane(cursor_plane.id.get())
            .unwrap()
            .crtc_rect
            .0,
        197
    );
}

#[test]
fn tearing_queued_commits_flip_asynchronously() {
    let world = World::start("drm-async-tearing", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);
    output
        .output_base()
        .state
        .set_presentation_mode(OutputPresentationMode::Immediate);
    stage_frame(&output);
    assert!(output.commit());
    world.complete_frames();

    world.gpu().clear_commits();
    stage_frame(&output);
    let submission = output.commit_async(&CommitOptions::default());
    assert_ne!(submission.id, 0, "{:?}", world.env.logs.borrow());
    wait_for_result(&world, &events, 1);
    let commit = last_commit(&queued_commits(&world), |c| c.succeeded());
    assert_eq!(
        commit.flags,
        DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_PAGE_FLIP_ASYNC
    );
    world.complete_frames();
    let present = *events.presents.borrow().last().unwrap();
    // queued tearing flips present on their event, without vsync
    assert_eq!(present.commit_id, submission.id);
    assert_eq!(
        present.flags,
        OUTPUT_PRESENT_HW_CLOCK | OUTPUT_PRESENT_HW_COMPLETION | OUTPUT_PRESENT_ZEROCOPY
    );
}

#[test]
fn queued_commits_carry_damage_and_fences() {
    let world = World::start("drm-async-damage", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let crtc = world.connector(0).crtc.get();
    let primary = crtc.primary.get();
    let events = Events::record(&output);
    bring_up(&world, 0);

    let fence = MockFence::new();
    let sync_file = fence.sync_file().unwrap();
    world.gpu().clear_commits();
    stage_frame(&output);
    output
        .output_base()
        .state
        .add_damage(&Region::from_rect(5.0, 6.0, 7.0, 8.0));
    output
        .output_base()
        .state
        .set_explicit_in_fence(std::os::fd::AsRawFd::as_raw_fd(&sync_file));
    let submission = output.commit_async(&CommitOptions::default());
    assert_ne!(submission.id, 0, "{:?}", world.env.logs.borrow());
    // the snapshot holds its own copy of the fence: the caller may close it now
    drop(sync_file);
    fence.signal();
    wait_for_result(&world, &events, 1);
    let commit = last_commit(&queued_commits(&world), |c| c.succeeded());
    let damage = commit
        .value(primary.id.get(), "FB_DAMAGE_CLIPS")
        .expect("damage blob") as u32;
    assert_ne!(damage, 0);
    assert!(
        commit
            .value(primary.id.get(), "IN_FENCE_FD")
            .is_some_and(|fd| fd as i32 >= 0)
    );
    let state = world.gpu().snapshot();
    let clips = state
        .plane(primary.id.get())
        .unwrap()
        .damage_clips
        .clone()
        .expect("clips");
    assert_eq!(
        (clips[0].x1, clips[0].y1, clips[0].x2, clips[0].y2),
        (5, 6, 12, 14)
    );
    // finalizeAsync destroyed the per-commit damage blob
    assert!(state.blob(damage).is_none_or(|b| b.owner.is_none()));
}

#[test]
fn vrr_outputs_queue_with_adaptive_sync() {
    let world = World::start("drm-async-vrr", vec![MockDrmConfig::dual_output()]);
    let output = world.output(1);
    let crtc = world.connector(1).crtc.get();
    let events = Events::record(&output);
    bring_up(&world, 1);
    output.output_base().state.set_adaptive_sync(true);
    stage_frame(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();

    world.gpu().clear_commits();
    stage_frame(&output);
    let submission = output.commit_async(&CommitOptions::default());
    assert_ne!(submission.id, 0);
    wait_for_result(&world, &events, 1);
    let commit = last_commit(&queued_commits(&world), |c| c.succeeded());
    assert_eq!(commit.value(crtc.id.get(), "VRR_ENABLED"), Some(1));
    assert!(output.output_base().vrr_active.get());
    assert!(world.connector(1).atomic.get().vrr_enabled);
}

// ------------------------------------------------------------------ cancellation and failure

#[test]
fn a_synchronous_commit_cancels_the_queued_one() {
    let world = World::start("drm-async-cancel", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let drm_output = world.drm_output(0);
    let connector = world.connector(0);
    let events = Events::record(&output);
    bring_up(&world, 0);
    let owner = drm_output.async_owner();

    world.gpu().clear_commits();
    let queued = stage_frame(&output);
    let submission = output.commit_async(&CommitOptions {
        target_presentation: Some(steady_now() + Duration::from_secs(30)),
        late_cursor: false,
    });
    assert_ne!(submission.id, 0);
    assert!(queued.backend_pin_count() >= 1);

    // the compositor commits synchronously instead: the queued commit is cancelled first
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    let results = events.results.borrow().clone();
    assert_eq!(
        results,
        vec![CommitResult {
            id: submission.id,
            status: OutputCommitStatus::Cancelled,
            error: ECANCELED,
            missed_target: false,
        }]
    );
    assert_ne!(
        drm_output.async_owner(),
        owner,
        "a new owner for later commits"
    );
    assert_eq!(drm_output.pending_async_commit_id(), 0);
    assert_eq!(world.drm().in_flight_async_commits(), 0);
    // the cancelled commit never reached the device: only the synchronous one did
    assert_eq!(
        world
            .commits()
            .iter()
            .filter(|c| c.kind == MockCommitKind::Atomic)
            .count(),
        1
    );
    // the rearmed buffer went out with the synchronous commit instead
    let commit = last_commit(&world.commits(), |c| {
        c.kind == MockCommitKind::Atomic && c.succeeded()
    });
    assert_eq!(
        commit.flags,
        DRM_MODE_ATOMIC_NONBLOCK | DRM_MODE_PAGE_FLIP_EVENT
    );
    assert!(connector.sched.frame_in_flight());
    world.complete_frames();
    assert!(
        connector
            .crtc
            .pin()
            .primary
            .pin()
            .front
            .get()
            .buffer
            .get()
            .lock()
            == queued
    );
}

#[test]
fn a_failed_submission_rearms_the_state() {
    let world = World::start("drm-async-failed", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let drm_output = world.drm_output(0);
    let connector = world.connector(0);
    let crtc = connector.crtc.get();
    let events = Events::record(&output);
    bring_up(&world, 0);

    world.gpu().fail_next_commits(1, Errno::INVAL);
    let buffer = stage_frame(&output);
    let submission = output.commit_async(&CommitOptions::default());
    assert_ne!(submission.id, 0);
    let pins = buffer.backend_pin_count();
    assert!(pins >= 1);
    output.output_base().needs_frame.set(false);

    let result = wait_for_result(&world, &events, 1);
    assert_eq!(
        result,
        CommitResult {
            id: submission.id,
            status: OutputCommitStatus::Failed,
            error: EINVAL,
            missed_target: false,
        }
    );
    // the flip slot, the frame and the pending commit are cleared, the buffer is pending again
    assert_eq!(drm_output.pending_async_commit_id(), 0);
    assert!(crtc.pending_flip.get().id.is_none());
    assert!(!connector.sched.frame_in_flight());
    assert_eq!(
        output.output_base().state.state().committed & OUTPUT_STATE_BUFFER,
        OUTPUT_STATE_BUFFER
    );
    assert!(
        output.output_base().needs_frame.get(),
        "a new frame is scheduled"
    );
    assert_eq!(buffer.backend_pin_count(), pins - 1);
    // HyperWM: the refusal is in the log, with its errno
    let refusals = world
        .env
        .logs
        .borrow()
        .iter()
        .filter(|(level, text)| {
            *level == BackendLogLevel::Error
                && text.starts_with("drm: queued commit on ")
                && text.contains(&std::io::Error::from_raw_os_error(EINVAL).to_string())
        })
        .count();
    assert_eq!(refusals, 1, "{:?}", world.env.logs.borrow());
    // the rearmed state commits fine
    assert!(output.commit());
    world.complete_frames();
}

#[test]
fn stopping_the_backend_cancels_queued_commits() {
    let world = World::start("drm-async-stop", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    bring_up(&world, 0);

    let buffer = stage_frame(&output);
    // the result is checked when it fires: the buffers must not outlive the backend that owns their framebuffers
    let results: Rc<RefCell<Vec<(CommitResult, u32)>>> = Rc::new(RefCell::new(Vec::new()));
    let r = results.clone();
    let weak_buffer = buffer.downgrade();
    let _listener = output
        .output_base()
        .events
        .commit_result
        .listen(move |e: &CommitResult| {
            r.borrow_mut().push((
                *e,
                weak_buffer
                    .try_pin()
                    .map_or(u32::MAX, |b| b.backend_pin_count()),
            ))
        });

    let submission = output.commit_async(&CommitOptions {
        target_presentation: Some(steady_now() + Duration::from_secs(30)),
        late_cursor: false,
    });
    assert_ne!(submission.id, 0);
    let pins = buffer.backend_pin_count();
    assert!(pins >= 1);

    // DrmBackend::destructor stops the commit thread first and finalizes what it held
    drop(buffer);
    drop(output);
    let World {
        outputs,
        new_output,
        backend,
        env,
    } = world;
    drop(outputs);
    drop(new_output);
    drop(backend);
    let results = results.borrow().clone();
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].0,
        CommitResult {
            id: submission.id,
            status: OutputCommitStatus::Cancelled,
            error: ECANCELED,
            missed_target: false,
        }
    );
    // the queued commit's pin was released before the result fired
    assert_eq!(results[0].1, pins - 1);
    drop(env);
}

#[test]
fn a_test_cancels_a_queued_commit_or_waits_for_its_flip() {
    let world = World::start("drm-async-test", vec![MockDrmConfig::single_output()]);
    let output = world.output(0);
    let events = Events::record(&output);
    bring_up(&world, 0);

    // still queued: test() cancels it, like commit(), and then tests
    stage_frame(&output);
    let queued = output.commit_async(&CommitOptions {
        target_presentation: Some(steady_now() + Duration::from_secs(30)),
        late_cursor: false,
    });
    assert_ne!(queued.id, 0);
    world.gpu().clear_commits();
    assert!(output.test(), "{:?}", world.env.logs.borrow());
    assert_eq!(
        events.results.borrow().last().map(|r| (r.id, r.status)),
        Some((queued.id, OutputCommitStatus::Cancelled))
    );
    assert_eq!(world.drm_output(0).pending_async_commit_id(), 0);
    assert!(world.commits().iter().all(|c| c.is_test_only()));

    // submitted and awaiting its flip: test() reports false until the flip completes
    let submitted = output.commit_async(&CommitOptions::default());
    assert_ne!(submitted.id, 0);
    assert_eq!(
        wait_for_result(&world, &events, 2).status,
        OutputCommitStatus::Submitted
    );
    stage_frame(&output);
    assert!(!output.test());
    assert_eq!(world.drm_output(0).pending_async_commit_id(), submitted.id);
    world.complete_frames();
    assert_eq!(world.drm_output(0).pending_async_commit_id(), 0);
    assert!(output.test());
}

// ------------------------------------------------------------------ the submitter (the async commit code)

#[test]
fn submissions_refuse_incomplete_data() {
    use hyperwm_backend::backend::drm::async_commit::{
        DrmAsyncCommitSubmission, make_drm_commit_submitter,
    };
    use hyperwm_backend::backend::drm::commit_thread::IDrmCommitThreadData;

    assert!(make_drm_commit_submitter(-1).is_none());

    // no request, no commit id or no flip id: EINVAL before the kernel is asked
    let empty = DrmAsyncCommitSubmission::default();
    assert_eq!(
        (empty.submit(3, 1).submitted, empty.submit(3, 1).error),
        (false, EINVAL)
    );
    let no_flip = DrmAsyncCommitSubmission {
        request: Some(hyperwm_drm::drm_mode_atomic_alloc()),
        ..Default::default()
    };
    assert_eq!(no_flip.submit(3, 1).error, EINVAL);
    let no_commit = DrmAsyncCommitSubmission {
        request: Some(hyperwm_drm::drm_mode_atomic_alloc()),
        flip_id: 9,
        ..Default::default()
    };
    assert_eq!(no_commit.submit(3, 0).error, EINVAL);
    let failed = DrmAsyncCommitSubmission {
        request: Some(hyperwm_drm::drm_mode_atomic_alloc()),
        request_failed: true,
        flip_id: 9,
        ..Default::default()
    };
    assert_eq!(failed.submit(3, 1).error, EINVAL);

    // the submitter only knows its own data
    struct Foreign;
    impl IDrmCommitThreadData for Foreign {}
    let mut submitter = make_drm_commit_submitter(3).unwrap();
    let result = submitter.submit(1, &Foreign);
    assert_eq!((result.submitted, result.error), (false, EINVAL));
}
