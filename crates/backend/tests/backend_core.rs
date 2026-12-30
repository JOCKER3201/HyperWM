// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the backend core (backend, logger, output, output timing,
// buffer and input base types). Expected values follow the documented behavior,
// the kernel uapi (DRM authentication and leases) and timerfd semantics; nothing
// is taken from running the code under test.
//
// DRM paths of `reopen_drm_node` run on an in-process device served through
// hyperwm-drm's device hook (a local fake, so that the lease-less fallback
// and the authentication of a reopened primary node are reachable) and on
// the mock DRM device; no test opens a real DRM node.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyperwm_backend::backend::session_environment::SessionEnvironment;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, DrmFormat, IBackendImplementation, PollFd, make_idle_fn,
};
use hyperwm_backend::buffer::buffer::{BUFFER_CAPABILITY_NONE, buffer_base_destructor};
use hyperwm_backend::buffer::{BufferBase, BufferType, DmabufAttrs, IBuffer, ShmAttrs};
use hyperwm_backend::input::{
    IKeyboard, ITabletTool, KeyboardBase, TabletToolBase, keyboard_base_destructor,
    tablet_tool_base_destructor,
};
use hyperwm_backend::misc::attachment::IAttachment;
use hyperwm_backend::output::output_timing::{predict_next_vblank, to_steady_clock};
use hyperwm_backend::output::*;
use hyperwm_drm::{
    DRM_FORMAT_XRGB8888, DRM_IOCTL_AUTH_MAGIC, DRM_IOCTL_GET_MAGIC, DRM_IOCTL_MODE_CREATE_LEASE,
    DrmAuth, DrmDeviceHook, DrmHookRegistration, DrmModeCreateLease, DrmRoots, HdrOutputMetadata,
    drm_hook_register,
};
use hyperwm_utils::cli::{LogLevel, Logger, LoggerConnection};
use hyperwm_utils::math::{Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use hyperwm_utils::upcast;
use rustix::io::Errno;
use rustix::ioctl::Opcode;

type LogRecord = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;

fn recording_options() -> (BackendOptions, LogRecord) {
    let logs: LogRecord = Rc::default();
    let l = logs.clone();
    let options = BackendOptions {
        log_function: Some(Rc::new(move |level, msg| l.borrow_mut().push((level, msg)))),
        ..Default::default()
    };
    (options, logs)
}

fn has_log(logs: &LogRecord, level: BackendLogLevel, msg: &str) -> bool {
    logs.borrow().iter().any(|(l, m)| *l == level && m == msg)
}

fn opts(
    backend_type: BackendType,
    backend_request_mode: BackendRequestMode,
) -> BackendImplementationOptions {
    BackendImplementationOptions {
        backend_type,
        backend_request_mode,
    }
}

fn tmp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("backend-core")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ------------------------------------------------------------ output state

/// Every setter and the property bit it marks (OutputState setters in the output code).
#[test]
fn every_setter_marks_its_committed_bit() {
    type Setter = Box<dyn Fn(&OutputState)>;
    let cases: Vec<(&str, Setter, u32)> = vec![
        (
            "add_damage",
            Box::new(|s| s.add_damage(&Region::from_rect(0.0, 0.0, 1.0, 1.0))),
            OUTPUT_STATE_DAMAGE,
        ),
        (
            "clear_damage",
            Box::new(|s| s.clear_damage()),
            OUTPUT_STATE_DAMAGE,
        ),
        (
            "set_enabled",
            Box::new(|s| s.set_enabled(true)),
            OUTPUT_STATE_ENABLED,
        ),
        (
            "set_adaptive_sync",
            Box::new(|s| s.set_adaptive_sync(true)),
            OUTPUT_STATE_ADAPTIVE_SYNC,
        ),
        (
            "set_presentation_mode",
            Box::new(|s| s.set_presentation_mode(OutputPresentationMode::Immediate)),
            OUTPUT_STATE_PRESENTATION_MODE,
        ),
        (
            "set_gamma_lut",
            Box::new(|s| s.set_gamma_lut(&[1, 2, 3])),
            OUTPUT_STATE_GAMMA_LUT,
        ),
        (
            "set_de_gamma_lut",
            Box::new(|s| s.set_de_gamma_lut(&[1, 2, 3])),
            OUTPUT_STATE_DEGAMMA_LUT,
        ),
        (
            "set_mode",
            Box::new(|s| s.set_mode(make_shared(OutputMode::default()))),
            OUTPUT_STATE_MODE,
        ),
        (
            "set_custom_mode",
            Box::new(|s| s.set_custom_mode(make_shared(OutputMode::default()))),
            OUTPUT_STATE_MODE,
        ),
        (
            "set_format",
            Box::new(|s| s.set_format(DRM_FORMAT_XRGB8888)),
            OUTPUT_STATE_FORMAT,
        ),
        (
            "set_buffer",
            Box::new(|s| s.set_buffer(Sp::null())),
            OUTPUT_STATE_BUFFER,
        ),
        (
            "set_explicit_in_fence",
            Box::new(|s| s.set_explicit_in_fence(-1)),
            OUTPUT_STATE_EXPLICIT_IN_FENCE,
        ),
        (
            "enable_explicit_out_fence_for_next_commit",
            Box::new(|s| s.enable_explicit_out_fence_for_next_commit()),
            OUTPUT_STATE_EXPLICIT_OUT_FENCE,
        ),
        (
            "set_ctm",
            Box::new(|s| s.set_ctm(&Mat3x3::identity())),
            OUTPUT_STATE_CTM,
        ),
        (
            "set_wide_color_gamut",
            Box::new(|s| s.set_wide_color_gamut(true)),
            OUTPUT_STATE_WCG,
        ),
        (
            "set_hdr_metadata",
            Box::new(|s| s.set_hdr_metadata(&HdrOutputMetadata::default())),
            OUTPUT_STATE_HDR,
        ),
        (
            "set_max_bpc",
            Box::new(|s| s.set_max_bpc(10)),
            OUTPUT_STATE_MAX_BPC,
        ),
        // nothing is marked for these two
        ("set_content_type", Box::new(|s| s.set_content_type(1)), 0),
        (
            "set_color_range",
            Box::new(|s| s.set_color_range(OutputColorRange::Limited)),
            0,
        ),
        (
            "reset_explicit_fences",
            Box::new(|s| s.reset_explicit_fences()),
            0,
        ),
    ];
    for (name, setter, bit) in cases {
        let s = OutputState::default();
        setter(&s);
        assert_eq!(s.state().committed, bit, "{name}");
    }
}

#[test]
fn setters_store_their_values() {
    let s = OutputState::default();
    let initial = s.state();
    assert_eq!(initial.drm_format, hyperwm_drm::DRM_FORMAT_INVALID);
    assert_eq!(initial.explicit_in_fence, -1);
    assert_eq!(initial.explicit_out_fence, -1);
    assert_eq!(
        initial.content_type,
        hyperwm_drm::DRM_MODE_CONTENT_TYPE_GRAPHICS as u16
    );
    assert_eq!(initial.max_bpc, 0);

    s.set_enabled(true);
    s.set_adaptive_sync(true);
    s.set_presentation_mode(OutputPresentationMode::Immediate);
    s.set_gamma_lut(&[1, 2, 3]);
    s.set_de_gamma_lut(&[4, 5, 6]);
    s.set_format(DRM_FORMAT_XRGB8888);
    s.set_wide_color_gamut(true);
    s.set_content_type(3);
    s.set_color_range(OutputColorRange::Full);
    s.set_max_bpc(12);
    let st = s.state();
    assert!(st.enabled && st.adaptive_sync && st.wide_color_gamut);
    assert_eq!(st.presentation_mode, OutputPresentationMode::Immediate);
    assert_eq!(st.gamma_lut, vec![1, 2, 3]);
    assert_eq!(st.degamma_lut, vec![4, 5, 6]);
    assert_eq!(st.drm_format, DRM_FORMAT_XRGB8888);
    assert_eq!(st.content_type, 3);
    assert_eq!(st.color_range, OutputColorRange::Full);
    assert_eq!(st.max_bpc, 12);
}

#[test]
fn mode_and_custom_mode_exclude_each_other() {
    let s = OutputState::default();
    let mode = make_shared(OutputMode {
        refresh_rate: 60000,
        ..Default::default()
    });
    let custom = make_shared(OutputMode {
        refresh_rate: 75000,
        ..Default::default()
    });

    s.set_custom_mode(custom.clone());
    assert!(s.state().custom_mode == custom);
    assert!(!s.state().mode.valid());

    s.set_mode(mode.clone());
    assert!(s.state().mode == mode);
    assert!(s.state().custom_mode.is_null());
    // the state holds the mode weakly, the custom mode strongly
    assert_eq!(custom.strong_ref(), 1);

    s.set_custom_mode(custom.clone());
    assert!(!s.state().mode.valid());
    assert!(s.state().custom_mode == custom);
}

#[test]
fn reset_explicit_fences_clears_both_fences() {
    let s = OutputState::default();
    s.set_explicit_in_fence(5);
    assert_eq!(s.state().explicit_in_fence, 5);
    s.reset_explicit_fences();
    assert_eq!(s.state().explicit_in_fence, -1);
    assert_eq!(s.state().explicit_out_fence, -1);
    // the committed bit stays
    assert_eq!(s.state().committed, OUTPUT_STATE_EXPLICIT_IN_FENCE);
}

#[test]
fn needs_reconfig_properties() {
    let reconfig = [
        OUTPUT_STATE_ENABLED,
        OUTPUT_STATE_FORMAT,
        OUTPUT_STATE_MODE,
        OUTPUT_STATE_HDR,
        OUTPUT_STATE_WCG,
        OUTPUT_STATE_MAX_BPC,
    ];
    type Setter = Box<dyn Fn(&OutputState)>;
    let setters: Vec<(u32, Setter)> = vec![
        (OUTPUT_STATE_DAMAGE, Box::new(|s| s.clear_damage())),
        (OUTPUT_STATE_ENABLED, Box::new(|s| s.set_enabled(true))),
        (
            OUTPUT_STATE_ADAPTIVE_SYNC,
            Box::new(|s| s.set_adaptive_sync(true)),
        ),
        (
            OUTPUT_STATE_PRESENTATION_MODE,
            Box::new(|s| s.set_presentation_mode(OutputPresentationMode::Vsync)),
        ),
        (OUTPUT_STATE_GAMMA_LUT, Box::new(|s| s.set_gamma_lut(&[]))),
        (
            OUTPUT_STATE_DEGAMMA_LUT,
            Box::new(|s| s.set_de_gamma_lut(&[])),
        ),
        (
            OUTPUT_STATE_MODE,
            Box::new(|s| s.set_custom_mode(Sp::null())),
        ),
        (OUTPUT_STATE_FORMAT, Box::new(|s| s.set_format(0))),
        (OUTPUT_STATE_BUFFER, Box::new(|s| s.set_buffer(Sp::null()))),
        (
            OUTPUT_STATE_EXPLICIT_IN_FENCE,
            Box::new(|s| s.set_explicit_in_fence(-1)),
        ),
        (
            OUTPUT_STATE_EXPLICIT_OUT_FENCE,
            Box::new(|s| s.enable_explicit_out_fence_for_next_commit()),
        ),
        (
            OUTPUT_STATE_CTM,
            Box::new(|s| s.set_ctm(&Mat3x3::identity())),
        ),
        (
            OUTPUT_STATE_HDR,
            Box::new(|s| s.set_hdr_metadata(&HdrOutputMetadata::default())),
        ),
        (
            OUTPUT_STATE_WCG,
            Box::new(|s| s.set_wide_color_gamut(false)),
        ),
        (OUTPUT_STATE_MAX_BPC, Box::new(|s| s.set_max_bpc(8))),
    ];
    for (bit, setter) in setters {
        let s = OutputState::default();
        assert!(!s.needs_reconfig());
        setter(&s);
        let expected = reconfig.contains(&bit);
        assert_eq!(s.needs_reconfig(), expected, "bit {bit:#x}");
        assert_eq!(
            s.snapshot().needs_reconfig(),
            expected,
            "snapshot bit {bit:#x}"
        );
    }
}

#[test]
fn consume_keeps_properties_set_after_the_snapshot() {
    let s = OutputState::default();
    s.set_enabled(true);
    s.set_format(DRM_FORMAT_XRGB8888);
    let snap = s.snapshot();
    s.set_format(DRM_FORMAT_XRGB8888); // same value, newer generation
    s.consume(&snap);
    assert_eq!(s.state().committed, OUTPUT_STATE_FORMAT);
}

#[test]
fn consume_ignores_properties_not_in_the_snapshot() {
    let s = OutputState::default();
    let snap = s.snapshot();
    s.set_enabled(true);
    s.consume(&snap);
    assert_eq!(s.state().committed, OUTPUT_STATE_ENABLED);
}

#[test]
fn consume_clears_damage_only_with_the_damage_property() {
    let s = OutputState::default();
    s.add_damage(&Region::from_rect(0.0, 0.0, 5.0, 5.0));
    let snap = s.snapshot();
    s.add_damage(&Region::from_rect(10.0, 10.0, 5.0, 5.0));
    s.consume(&snap);
    // the damage generation moved on: neither the bit nor the region is cleared
    assert_eq!(s.state().committed, OUTPUT_STATE_DAMAGE);
    assert!(!s.state().damage.empty());
}

#[test]
fn rearm_restores_consumed_properties_and_merges_damage() {
    let s = OutputState::default();
    s.add_damage(&Region::from_rect(0.0, 0.0, 5.0, 5.0));
    s.set_enabled(true);
    let snap = s.snapshot();
    s.consume(&snap);
    assert_eq!(s.state().committed, 0);
    assert!(s.state().damage.empty());
    s.rearm(&snap);
    assert_eq!(
        s.state().committed,
        OUTPUT_STATE_DAMAGE | OUTPUT_STATE_ENABLED
    );
    assert!(s.state().damage.contains_point(&Vector2D::new(2.0, 2.0)));
}

#[test]
fn rearm_never_restores_explicit_fences() {
    let s = OutputState::default();
    s.set_explicit_in_fence(-1);
    s.enable_explicit_out_fence_for_next_commit();
    s.set_enabled(true);
    let snap = s.snapshot();
    s.consume(&snap);
    s.rearm(&snap);
    assert_eq!(s.state().committed, OUTPUT_STATE_ENABLED);
}

#[test]
fn rearm_skips_stale_properties() {
    let s = OutputState::default();
    s.set_enabled(true);
    s.set_max_bpc(8);
    let snap = s.snapshot();
    s.consume(&snap);
    s.set_max_bpc(10);
    s.consume(&s.snapshot());
    s.rearm(&snap);
    assert_eq!(s.state().committed, OUTPUT_STATE_ENABLED);
    assert_eq!(s.state().max_bpc, 10);
}

#[test]
fn snapshot_is_a_copy() {
    let s = OutputState::default();
    s.set_gamma_lut(&[7, 8, 9]);
    let snap = s.snapshot();
    s.set_gamma_lut(&[1]);
    assert_eq!(snap.state().gamma_lut, vec![7, 8, 9]);
    assert_eq!(snap.error(), 0);
}

#[test]
fn snapshot_duplicates_a_committed_in_fence() {
    // CLOEXEC so that a child spawned by another test thread cannot inherit
    // the read end and keep it open.
    let (read_end, write_end) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
    let s = OutputState::default();
    s.set_explicit_in_fence(read_end.as_raw_fd());
    let read_fd = read_end.as_raw_fd();
    let snap = s.snapshot();
    let dup = snap.state().explicit_in_fence;
    assert!(dup >= 0 && dup != read_fd);
    // SAFETY: the snapshot owns `dup` and is alive.
    let flags = rustix::io::fcntl_getfd(unsafe { BorrowedFd::borrow_raw(dup) }).unwrap();
    assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
    // the pending state keeps the caller's fd
    assert_eq!(s.state().explicit_in_fence, read_fd);
    // Close the caller's read end; the state only holds its number. From here
    // on the snapshot's duplicate is the only open read end of the pipe, so
    // the checks below observe it through the pipe and never through fd
    // numbers that another test thread may reuse.
    drop(read_end);
    assert_eq!(rustix::io::write(&write_end, &[0]), Ok(1));
    // dropping the snapshot closes the duplicate: the pipe has no reader left
    // (the Rust runtime ignores SIGPIPE, so the write reports EPIPE)
    drop(snap);
    assert_eq!(rustix::io::write(&write_end, &[0]), Err(Errno::PIPE));
}

#[test]
fn snapshot_does_not_duplicate_an_uncommitted_fence() {
    let (read_end, _write_end) = rustix::pipe::pipe().unwrap();
    let s = OutputState::default();
    s.set_explicit_in_fence(read_end.as_raw_fd());
    s.consume(&s.snapshot());
    let snap = s.snapshot();
    assert_eq!(snap.state().explicit_in_fence, read_end.as_raw_fd());
    assert_eq!(snap.error(), 0);
}

#[test]
fn snapshot_does_not_duplicate_a_removed_fence() {
    let s = OutputState::default();
    s.set_explicit_in_fence(-1);
    let snap = s.snapshot();
    assert_eq!(snap.state().explicit_in_fence, -1);
    assert_eq!(snap.error(), 0);
}

// ------------------------------------------------------------ output timing

#[test]
fn predict_next_vblank_edges() {
    assert_eq!(predict_next_vblank(0, 0, 16_666_667), Some(16_666_667));
    assert_eq!(predict_next_vblank(1000, 1000, 1), Some(1001));
    assert_eq!(predict_next_vblank(100, 199, 100), Some(200));
    assert_eq!(predict_next_vblank(-1, 10, 100), None);
    assert_eq!(predict_next_vblank(0, -1, 100), None);
    assert_eq!(predict_next_vblank(0, 10, -5), None);
    // exactly at the limit: lastVblank + refreshPeriod == max
    assert_eq!(
        predict_next_vblank(i64::MAX - 100, i64::MAX - 50, 100),
        Some(i64::MAX)
    );
    assert_eq!(predict_next_vblank(i64::MAX - 99, i64::MAX - 50, 100), None);
}

#[test]
fn to_steady_clock_edges() {
    let ns = Duration::from_nanos;
    // the midpoint of the sampling window plus the distance to the target
    assert_eq!(to_steady_clock(1000, 400, ns(10), ns(20)), Some(ns(615)));
    // an empty window
    assert_eq!(to_steady_clock(200, 150, ns(100), ns(100)), Some(ns(150)));
    // a reversed window
    assert_eq!(to_steady_clock(200, 150, ns(110), ns(100)), None);
    // a target in the past or now
    assert_eq!(to_steady_clock(150, 150, ns(100), ns(110)), None);
    assert_eq!(to_steady_clock(100, 150, ns(100), ns(110)), None);
    // a result inside the window is refused (target too close)
    assert_eq!(to_steady_clock(155, 150, ns(100), ns(110)), None);
    assert_eq!(to_steady_clock(156, 150, ns(100), ns(110)), Some(ns(111)));
}

// ------------------------------------------------------------ IOutput bases

struct TestOutput {
    base: OutputBase,
}

impl Object for TestOutput {
    fn destructor(&self) {
        output_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(TestOutput: dyn IOutput);

impl IOutput for TestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        false
    }
    fn test(&self) -> bool {
        true
    }
    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        Sp::null()
    }
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn pending_page_flip(&self) -> bool {
        false
    }
    fn pending_idle_frame(&self) -> bool {
        false
    }
}

#[test]
fn output_base_defaults() {
    let output = TestOutput {
        base: OutputBase::default(),
    };
    assert!(!output.set_cursor(Sp::null(), &Vector2D::default()));
    output.move_cursor(&Vector2D::new(1.0, 1.0), false);
    output.set_cursor_visible(false);
    output.schedule_frame(ScheduleFrameReason::Damage);
    assert!(!output.has_cursor_plane());
    assert_eq!(output.cursor_plane_size(), Vector2D::default());
    assert_eq!(output.next_vblank(), None);
    assert_eq!(output.get_gamma_size(), 0);
    assert_eq!(output.get_de_gamma_size(), 0);
    assert!(!output.destroy());
    assert_eq!(output.commit_capabilities(), 0);
    let late = output.commit_async(&CommitOptions {
        target_presentation: Some(Duration::from_secs(1)),
        late_cursor: true,
    });
    assert_eq!(
        late,
        CommitSubmission {
            id: 0,
            error: Errno::NOTSUP.raw_os_error()
        }
    );
    assert_eq!(*output.base.subpixel.borrow(), SubpixelMode::None);
    assert!(!output.base.enabled.get());
}

#[test]
fn preferred_mode_is_the_first_preferred_mode() {
    let output = TestOutput {
        base: OutputBase::default(),
    };
    assert!(output.preferred_mode().is_null());
    let a = make_shared(OutputMode {
        refresh_rate: 1,
        ..Default::default()
    });
    let b = make_shared(OutputMode {
        refresh_rate: 2,
        preferred: true,
        ..Default::default()
    });
    let c = make_shared(OutputMode {
        refresh_rate: 3,
        preferred: true,
        ..Default::default()
    });
    output.base.modes.set(vec![a.clone()]);
    assert!(output.preferred_mode().is_null());
    output.base.modes.set(vec![a, b.clone(), c]);
    assert!(output.preferred_mode() == b);
}

#[test]
fn output_destructor_emits_destroy() {
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
    });
    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let _l = output
        .base
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    let as_output: Sp<dyn IOutput> = upcast!(output, dyn IOutput);
    drop(output);
    assert_eq!(destroyed.get(), 0);
    drop(as_output);
    assert_eq!(destroyed.get(), 1);
}

#[test]
fn present_event_defaults() {
    let e = PresentEvent::default();
    assert!(e.presented);
    assert!(e.when.is_none());
    assert_eq!((e.seq, e.refresh, e.flags, e.commit_id), (0, 0, 0, 0));
    assert_eq!(CommitResult::default().status, OutputCommitStatus::Failed);
}

// ------------------------------------------------------------ IBuffer bases

struct TestBuffer {
    base: BufferBase,
    releases: Cell<u32>,
    override_release: bool,
}

impl Object for TestBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(TestBuffer: dyn IBuffer);

impl IBuffer for TestBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        BufferType::Misc
    }
    fn update(&self, _damage: &Region) {}
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
    fn send_release(&self) {
        if self.override_release {
            self.releases.set(self.releases.get() + 1);
        } else {
            hyperwm_backend::buffer::buffer::i_buffer_send_release_base(self);
        }
    }
}

fn test_buffer(override_release: bool) -> TestBuffer {
    TestBuffer {
        base: BufferBase::default(),
        releases: Cell::new(0),
        override_release,
    }
}

#[test]
fn buffer_lock_unlock_sends_release_at_zero() {
    let b = test_buffer(true);
    assert!(!b.locked());
    b.lock();
    b.lock();
    assert!(b.locked());
    b.unlock();
    assert!(b.locked());
    assert_eq!(b.releases.get(), 0);
    b.unlock();
    assert!(!b.locked());
    assert_eq!(b.releases.get(), 1);
}

#[test]
fn buffer_base_defaults() {
    let b = test_buffer(false);
    assert_eq!(b.dmabuf(), DmabufAttrs::default());
    assert!(!b.dmabuf().success);
    assert_eq!(b.dmabuf().planes, 1);
    assert_eq!(b.dmabuf().fds, [-1; 4]);
    assert_eq!(b.shm(), ShmAttrs::default());
    let (ptr, format, size) = b.begin_data_ptr(0);
    assert!(ptr.is_null());
    assert_eq!((format, size), (0, 0));
    b.end_data_ptr();
    b.lock();
    b.unlock(); // the base send_release does nothing
    assert!(!b.base.locked_by_backend.get());
    assert!(!b.base.opaque.get());
}

#[test]
fn backend_pins_are_independent_of_locks() {
    let b = test_buffer(true);
    b.backend_pin();
    assert!(!b.locked());
    assert!(b.base.locked_by_backend.get());
    b.lock();
    b.backend_unpin();
    assert!(b.locked());
    assert!(!b.base.locked_by_backend.get());
    assert_eq!(b.releases.get(), 0);
}

struct Tag;
impl Object for Tag {}
hyperwm_utils::impl_castable!(Tag: dyn IAttachment);
impl IAttachment for Tag {}

#[test]
fn buffer_destructor_clears_attachments() {
    let tag = make_shared(Tag);
    let b = make_shared(test_buffer(false));
    b.base
        .attachments
        .add(upcast!(tag.clone(), dyn IAttachment));
    assert_eq!(tag.strong_ref(), 2);
    drop(b);
    assert_eq!(tag.strong_ref(), 1);
}

// ------------------------------------------------------------ input bases

struct TestKeyboard {
    base: KeyboardBase,
}
impl Object for TestKeyboard {
    fn destructor(&self) {
        keyboard_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(TestKeyboard: dyn IKeyboard);
impl IKeyboard for TestKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "kbd".into()
    }
}

struct TestTool {
    base: TabletToolBase,
}
impl Object for TestTool {
    fn destructor(&self) {
        tablet_tool_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(TestTool: dyn ITabletTool);
impl ITabletTool for TestTool {
    fn tablet_tool_base(&self) -> &TabletToolBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "tool".into()
    }
}

#[test]
fn input_bases_have_no_libinput_handles_and_emit_destroy() {
    let kbd = make_shared(TestKeyboard {
        base: KeyboardBase::default(),
    });
    assert!(kbd.get_libinput_handle().is_null());
    kbd.update_leds(0x7);
    let tool = make_shared(TestTool {
        base: TabletToolBase::default(),
    });
    assert!(tool.get_libinput_handle().is_null());
    assert!(tool.get_libinput_tool().is_null());

    let destroyed = Rc::new(Cell::new(0));
    let (d1, d2) = (destroyed.clone(), destroyed.clone());
    let _l1 = kbd
        .base
        .events
        .destroy
        .listen(move |_| d1.set(d1.get() + 1));
    let _l2 = tool
        .base
        .events
        .destroy
        .listen(move |_| d2.set(d2.get() + 10));
    drop(kbd);
    drop(tool);
    assert_eq!(destroyed.get(), 11);
}

// ------------------------------------------------------------ backend create / start

#[test]
fn create_without_backends_returns_null() {
    let (options, logs) = recording_options();
    let backend = Backend::create(&[], &options);
    assert!(backend.is_null());
    assert!(logs.borrow().is_empty());
}

#[test]
fn create_headless_and_null() {
    let (options, logs) = recording_options();
    let backend = Backend::create(
        &[
            opts(BackendType::Headless, BackendRequestMode::IfAvailable),
            opts(BackendType::Null, BackendRequestMode::IfAvailable),
        ],
        &options,
    );
    assert!(backend.valid());
    assert!(has_log(
        &logs,
        BackendLogLevel::Debug,
        "Creating the backend!"
    ));
    let impls = backend.get_implementations();
    assert_eq!(
        impls.iter().map(|i| i.type_()).collect::<Vec<_>>(),
        vec![BackendType::Headless, BackendType::Null]
    );
    // `self` is set on each implementation: the headless poll fd dispatches through it
    assert_eq!(impls[0].poll_fds().len(), 1);
    assert!(!backend.ready.get());
    assert!(!backend.has_session());
    assert_eq!(backend.drm_fd(), -1);
    assert_eq!(backend.drm_render_node_fd(), -1);
}

#[test]
fn headless_alone_has_no_allocator() {
    // Headless has no DRM fd, so no allocator is created and the first implementation is not Null.
    let (options, logs) = recording_options();
    let backend = Backend::create(
        &[opts(BackendType::Headless, BackendRequestMode::Mandatory)],
        &options,
    );
    assert!(!backend.start());
    assert!(has_log(
        &logs,
        BackendLogLevel::Debug,
        "Starting the backend!"
    ));
    assert!(has_log(
        &logs,
        BackendLogLevel::Critical,
        "Cannot open backend: no allocator available"
    ));
    assert!(!backend.ready.get());
}

#[test]
fn null_first_starts_without_allocator() {
    let (options, logs) = recording_options();
    let backend = Backend::create(
        &[
            opts(BackendType::Null, BackendRequestMode::IfAvailable),
            opts(BackendType::Headless, BackendRequestMode::IfAvailable),
        ],
        &options,
    );
    assert!(backend.start());
    assert!(backend.ready.get());
    assert!(backend.primary_allocator.get().is_null());
    // nothing was erased: Null is kept although it has no poll fds
    assert_eq!(backend.get_implementations().len(), 2);
    assert!(
        !logs
            .borrow()
            .iter()
            .any(|(l, _)| *l >= BackendLogLevel::Error)
    );
}

/// Options whose nested Wayland backend finds no host compositor (as
/// `wl_display_connect` failing with ENOENT), so that no test reaches the
/// session's compositor through `$WAYLAND_DISPLAY`.
fn without_wayland_host(mut options: BackendOptions) -> BackendOptions {
    options.wayland_connect = Some(Rc::new(|| {
        Err(std::io::Error::from_raw_os_error(
            Errno::NOENT.raw_os_error(),
        ))
    }));
    options
}

const WAYLAND_CONNECT_FAILED: &str =
    "Wayland backend cannot start: wl_display_connect failed (is a wayland compositor running?)";

#[test]
fn mandatory_wayland_without_a_host_fails_start() {
    let (options, logs) = recording_options();
    let options = without_wayland_host(options);
    let backend = Backend::create(
        &[
            opts(BackendType::Null, BackendRequestMode::IfAvailable),
            opts(BackendType::Wayland, BackendRequestMode::Mandatory),
        ],
        &options,
    );
    assert!(backend.valid());
    // Backend::create appends a WaylandBackend; it connects only in start()
    let types: Vec<BackendType> = backend
        .get_implementations()
        .iter()
        .map(|i| i.type_())
        .collect();
    assert_eq!(types, vec![BackendType::Null, BackendType::Wayland]);
    assert!(
        !logs
            .borrow()
            .iter()
            .any(|(l, _)| *l >= BackendLogLevel::Error)
    );
    assert!(!backend.start());
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        WAYLAND_CONNECT_FAILED
    ));
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        "Requested backend (wayland) could not start, enabling fallbacks"
    ));
    assert!(has_log(
        &logs,
        BackendLogLevel::Critical,
        "Requested backend (wayland) could not start and it's mandatory, cannot continue!"
    ));
    // a failed mandatory backend clears every implementation
    assert!(backend.get_implementations().is_empty());
    assert!(!backend.ready.get());
}

#[test]
fn optional_wayland_falls_back() {
    for mode in [
        BackendRequestMode::IfAvailable,
        BackendRequestMode::Fallback,
    ] {
        let (options, logs) = recording_options();
        let options = without_wayland_host(options);
        let backend = Backend::create(
            &[
                opts(BackendType::Wayland, mode),
                opts(BackendType::Null, BackendRequestMode::Fallback),
            ],
            &options,
        );
        assert!(backend.start(), "{mode:?}");
        assert!(has_log(
            &logs,
            BackendLogLevel::Error,
            WAYLAND_CONNECT_FAILED
        ));
        assert!(has_log(
            &logs,
            BackendLogLevel::Error,
            "Requested backend (wayland) could not start, enabling fallbacks"
        ));
        assert!(
            !logs
                .borrow()
                .iter()
                .any(|(l, _)| *l == BackendLogLevel::Critical)
        );
        // the Wayland backend has no poll fds without a connection and is erased
        assert!(has_log(
            &logs,
            BackendLogLevel::Error,
            "Implementation wayland failed, erasing."
        ));
        let types: Vec<BackendType> = backend
            .get_implementations()
            .iter()
            .map(|i| i.type_())
            .collect();
        assert_eq!(types, vec![BackendType::Null]);
    }
}

#[test]
fn only_wayland_opens_nothing() {
    let (options, logs) = recording_options();
    let options = without_wayland_host(options);
    let backend = Backend::create(
        &[opts(BackendType::Wayland, BackendRequestMode::IfAvailable)],
        &options,
    );
    assert!(backend.valid());
    assert!(!backend.start());
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        WAYLAND_CONNECT_FAILED
    ));
    assert!(has_log(
        &logs,
        BackendLogLevel::Critical,
        "No backend could be opened. Make sure there was a correct backend passed to Backend, and that your environment supports at least one of them."
    ));
}

#[test]
fn primary_render_formats_fall_back_to_the_first_implementation() {
    let (options, _logs) = recording_options();
    let backend = Backend::create(
        &[opts(BackendType::Null, BackendRequestMode::IfAvailable)],
        &options,
    );
    let null = backend.get_implementations()[0].clone();
    let formats = vec![DrmFormat {
        drm_format: DRM_FORMAT_XRGB8888,
        modifiers: vec![0],
    }];
    hyperwm_utils::memory::dynamic_pointer_cast::<hyperwm_backend::backend::null::NullBackend, _>(
        &null,
    )
    .set_formats(&formats);
    assert_eq!(backend.get_primary_render_formats(), formats);
    // the IBackendImplementation bases
    assert!(null.get_renderable_formats().is_empty());
    assert_eq!(
        null.gpu_driver(),
        hyperwm_backend::backend::BackendGpuDriver::Unknown
    );

    // a Wayland backend that never started has no formats yet
    let none = Backend::create(
        &[opts(BackendType::Wayland, BackendRequestMode::IfAvailable)],
        &without_wayland_host(options),
    );
    assert!(none.get_primary_render_formats().is_empty());
}

// ------------------------------------------------------------ poll fds

#[test]
fn poll_fds_collect_implementations_then_idle() {
    let (options, logs) = recording_options();
    let backend = Backend::create(
        &[
            opts(BackendType::Null, BackendRequestMode::IfAvailable),
            opts(BackendType::Headless, BackendRequestMode::IfAvailable),
        ],
        &options,
    );
    assert!(backend.start());
    let headless_fd = backend.get_implementations()[1].poll_fds()[0].fd;
    logs.borrow_mut().clear();
    let fds = backend.get_poll_fds();
    assert_eq!(fds.len(), 2);
    assert_eq!(fds[0].fd, headless_fd);
    let idle_fd = fds[1].fd;
    assert!(idle_fd >= 0 && idle_fd != headless_fd);
    assert!(fds.iter().all(|p| p.on_signal.is_some()));
    assert_eq!(
        logs.borrow()
            .iter()
            .map(|(_, m)| m.clone())
            .collect::<Vec<_>>(),
        vec![
            format!("backend: poll fd {headless_fd} for implementation headless"),
            format!("backend: poll fd {idle_fd} for idle"),
        ]
    );
    // the idle fd is a CLOEXEC timerfd
    // SAFETY: the backend keeps the timerfd open.
    let fd = unsafe { BorrowedFd::borrow_raw(idle_fd) };
    assert!(
        rustix::io::fcntl_getfd(fd)
            .unwrap()
            .contains(rustix::io::FdFlags::CLOEXEC)
    );
    assert!(rustix::time::timerfd_gettime(fd).is_ok());
}

// ------------------------------------------------------------ idle events

fn idle_poll_fd(backend: &Backend) -> Sp<PollFd> {
    backend.get_poll_fds().into_iter().last().unwrap()
}

fn wait_readable(fd: RawFd) -> bool {
    // SAFETY: the backend keeps the fd open for the duration of the call.
    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
    let mut pfd = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];
    let timeout = rustix::event::Timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    matches!(rustix::event::poll(&mut pfd, Some(&timeout)), Ok(n) if n > 0)
}

fn timer_remaining(fd: RawFd) -> rustix::time::Timespec {
    // SAFETY: the backend keeps the fd open for the duration of the call.
    rustix::time::timerfd_gettime(unsafe { BorrowedFd::borrow_raw(fd) })
        .unwrap()
        .it_value
}

fn null_backend() -> (Sp<Backend>, LogRecord) {
    let (options, logs) = recording_options();
    let backend = Backend::create(
        &[opts(BackendType::Null, BackendRequestMode::IfAvailable)],
        &options,
    );
    assert!(backend.start());
    (backend, logs)
}

#[test]
fn idle_event_fires_through_the_timerfd() {
    let (backend, logs) = null_backend();
    let idle = idle_poll_fd(&backend);
    let ran = Rc::new(Cell::new(0));
    let r = ran.clone();
    backend.add_idle_event(make_idle_fn(move || r.set(r.get() + 1)));
    // the timer is armed for "now": readable right away
    assert!(wait_readable(idle.fd));
    (idle.on_signal.clone().unwrap())();
    assert_eq!(ran.get(), 1);
    assert!(
        !logs
            .borrow()
            .iter()
            .any(|(l, _)| *l >= BackendLogLevel::Error)
    );
    // with nothing pending the timer is re-armed 240 s ahead
    let remaining = timer_remaining(idle.fd);
    assert!(
        remaining.tv_sec >= 230 && remaining.tv_sec <= 240,
        "{remaining:?}"
    );
    // the event ran once
    (idle.on_signal.clone().unwrap())();
    assert_eq!(ran.get(), 1);
}

#[test]
fn dispatch_without_expiry_logs_and_runs_pending() {
    let (backend, logs) = null_backend();
    let idle = idle_poll_fd(&backend);
    // nothing armed the timer yet: the fd is not readable
    (idle.on_signal.clone().unwrap())();
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        &format!(
            "dispatch_idle: dispatched an non readable idle event on fd : {}",
            idle.fd
        )
    ));
}

#[test]
fn removed_idle_event_does_not_run() {
    let (backend, _logs) = null_backend();
    let idle = idle_poll_fd(&backend);
    let ran = Rc::new(RefCell::new(Vec::new()));
    let (a, b) = (ran.clone(), ran.clone());
    let fa = make_idle_fn(move || a.borrow_mut().push("a"));
    let fb = make_idle_fn(move || b.borrow_mut().push("b"));
    backend.add_idle_event(fa.clone());
    backend.add_idle_event(fb.clone());
    backend.add_idle_event(fa.clone());
    backend.remove_idle_event(fa.clone());
    assert!(wait_readable(idle.fd));
    (idle.on_signal.clone().unwrap())();
    assert_eq!(*ran.borrow(), vec!["b"]);
    // removing every copy dropped the backend's references
    assert_eq!(fa.strong_ref(), 1);
}

#[test]
fn cleared_idle_function_is_skipped() {
    let (backend, _logs) = null_backend();
    let idle = idle_poll_fd(&backend);
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    let f = make_idle_fn(move || r.set(true));
    backend.add_idle_event(f.clone());
    f.set(None);
    assert!(wait_readable(idle.fd));
    (idle.on_signal.clone().unwrap())();
    assert!(!ran.get());
}

#[test]
fn idle_event_added_during_dispatch_runs_next_time() {
    let (backend, _logs) = null_backend();
    let idle = idle_poll_fd(&backend);
    let order = Rc::new(RefCell::new(Vec::new()));
    let b = backend.downgrade();
    let o = order.clone();
    backend.add_idle_event(make_idle_fn(move || {
        o.borrow_mut().push(1);
        let o2 = o.clone();
        b.pin()
            .add_idle_event(make_idle_fn(move || o2.borrow_mut().push(2)));
    }));
    assert!(wait_readable(idle.fd));
    (idle.on_signal.clone().unwrap())();
    assert_eq!(*order.borrow(), vec![1]);
    // the new event re-armed the timer for "now"
    assert!(wait_readable(idle.fd));
    (idle.on_signal.clone().unwrap())();
    assert_eq!(*order.borrow(), vec![1, 2]);
}

// ------------------------------------------------------------ logger routing

#[test]
fn log_function_wins_over_the_connection() {
    let dir = tmp_dir("log-function-wins");
    let logger = Logger::new();
    logger
        .set_output_file(dir.join("log.txt").to_str().unwrap())
        .unwrap();
    logger.set_enable_stdout(false);
    logger.set_enable_rolling(true);
    let connection = make_shared(Mut::new(LoggerConnection::new(&logger)));

    let (mut options, logs) = recording_options();
    options.log_connection = connection;
    let backend = Backend::create(
        &[opts(BackendType::Null, BackendRequestMode::IfAvailable)],
        &options,
    );
    backend.log(BackendLogLevel::Warning, "to the function");
    assert!(has_log(&logs, BackendLogLevel::Warning, "to the function"));
    assert!(!logger.rolling_log().contains("to the function"));
}

#[test]
fn connection_receives_mapped_levels() {
    let dir = tmp_dir("connection-levels");
    let logger = Logger::new();
    logger
        .set_output_file(dir.join("log.txt").to_str().unwrap())
        .unwrap();
    logger.set_enable_stdout(false);
    logger.set_enable_rolling(true);
    logger.set_log_level(LogLevel::Trace);
    let connection = make_shared(Mut::new(LoggerConnection::new(&logger)));

    let options = BackendOptions {
        log_connection: connection,
        ..Default::default()
    };
    let backend = Backend::create(
        &[opts(BackendType::Null, BackendRequestMode::IfAvailable)],
        &options,
    );
    backend.log(BackendLogLevel::Trace, "t");
    backend.log(BackendLogLevel::Debug, "d");
    backend.log(BackendLogLevel::Warning, "w");
    backend.log(BackendLogLevel::Error, "e");
    backend.log(BackendLogLevel::Critical, "c");
    let rolling = logger.rolling_log();
    // the prefixes for LOG_TRACE, LOG_DEBUG, LOG_WARN, LOG_ERR, LOG_CRIT
    for line in [
        "TRACE ]: t",
        "DEBUG ]: d",
        "WARN ]: w",
        "ERR ]: e",
        "CRIT ]: c",
    ] {
        assert!(rolling.lines().any(|l| l == line), "{line} in {rolling:?}");
    }
}

#[test]
fn logger_log_fmt_and_silence() {
    use hyperwm_backend::backend::logger::Logger as BackendLogger;
    let logger = BackendLogger::default();
    // neither a function nor a connection: nothing happens
    logger.log_fmt(BackendLogLevel::Error, format_args!("{}", 1));
    logger.log(BackendLogLevel::Error, "x");
    logger.update_levels();

    let got = Rc::new(RefCell::new(Vec::new()));
    let g = got.clone();
    logger.log_fn.set(Some(Rc::new(move |level, msg| {
        g.borrow_mut().push((level, msg))
    })));
    logger.log_fmt(
        BackendLogLevel::Debug,
        format_args!("fd {} for {}", 3, "idle"),
    );
    assert_eq!(
        *got.borrow(),
        vec![(BackendLogLevel::Debug, "fd 3 for idle".to_string())]
    );
}

// ------------------------------------------------------------ reopen_drm_node on a local in-process device

const FAKE_MAGIC: u32 = 0x5eed;

/// What the fake device does with the requests `reopen_drm_node` issues.
#[derive(Clone, Copy)]
struct FakeBehaviour {
    lease: Result<(), Errno>,
    get_magic: Result<(), Errno>,
    auth: Result<(), Errno>,
}

impl Default for FakeBehaviour {
    fn default() -> Self {
        Self {
            lease: Ok(()),
            get_magic: Ok(()),
            auth: Ok(()),
        }
    }
}

#[derive(Default)]
struct FakeState {
    /// Socket inodes of the fds that are DRM master.
    masters: Vec<u64>,
    /// Socket inodes of the fds the device serves, with the magic issued to each.
    magics: HashMap<u64, u32>,
    calls: Vec<String>,
    keep: Vec<(OwnedFd, DrmHookRegistration)>,
}

/// A device with one primary node (card0, minor 0), described by a sysfs
/// fixture so that hyperwm-drm's name lookups resolve to the fixture's `card0`.
struct FakeDrm {
    behaviour: Mutex<FakeBehaviour>,
    state: Mutex<FakeState>,
    roots: DrmRoots,
    self_: Mutex<std::sync::Weak<FakeDrm>>,
}

fn inode(fd: BorrowedFd<'_>) -> u64 {
    rustix::fs::fstat(fd).unwrap().st_ino as u64
}

impl FakeDrm {
    fn new(name: &str, behaviour: FakeBehaviour) -> Arc<FakeDrm> {
        let root = tmp_dir(name);
        let char_dir = root.join("sys/dev/char/226:0");
        std::fs::create_dir_all(char_dir.join("device/drm")).unwrap();
        std::fs::write(
            char_dir.join("uevent"),
            "MAJOR=226\nMINOR=0\nDEVNAME=dri/card0\nDEVTYPE=drm_minor\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("dev/dri")).unwrap();
        let drm = Arc::new(FakeDrm {
            behaviour: Mutex::new(behaviour),
            state: Mutex::default(),
            roots: DrmRoots {
                sysfs: root.join("sys"),
                dev_dri: root.join("dev/dri"),
            },
            self_: Mutex::new(std::sync::Weak::new()),
        });
        *drm.self_.lock().unwrap() = Arc::downgrade(&drm);
        drm
    }

    /// A new open file of card0; the first one is master, as the kernel's first opener.
    fn open(&self) -> OwnedFd {
        let (client, server) = rustix::net::socketpair(
            rustix::net::AddressFamily::UNIX,
            rustix::net::SocketType::STREAM,
            rustix::net::SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        let hook: Arc<dyn DrmDeviceHook> = self.self_.lock().unwrap().upgrade().unwrap();
        let registration = drm_hook_register(&client, &hook).unwrap();
        let mut state = self.state.lock().unwrap();
        let ino = inode(client.as_fd());
        if state.magics.is_empty() {
            state.masters.push(ino);
        }
        let magic = FAKE_MAGIC + state.magics.len() as u32;
        state.magics.insert(ino, magic);
        state.keep.push((server, registration));
        client
    }

    fn calls(&self) -> Vec<String> {
        self.state.lock().unwrap().calls.clone()
    }
}

impl DrmDeviceHook for FakeDrm {
    unsafe fn ioctl(
        &self,
        fd: BorrowedFd<'_>,
        request: Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        let behaviour = *self.behaviour.lock().unwrap();
        let ino = inode(fd);
        if request == DRM_IOCTL_AUTH_MAGIC {
            // SAFETY: the argument of DRM_IOCTL_AUTH_MAGIC is a `DrmAuth`.
            let auth = unsafe { &mut *(arg as *mut DrmAuth) };
            let mut state = self.state.lock().unwrap();
            state.calls.push(format!("auth {:#x}", auth.magic));
            // drm_authmagic needs DRM_MASTER (EACCES otherwise) and a magic some client got (EINVAL otherwise)
            if !state.masters.contains(&ino) {
                return Err(Errno::ACCESS);
            }
            if auth.magic == 0 {
                return Err(Errno::INVAL);
            }
            behaviour.auth?;
            return if state.magics.values().any(|m| *m == auth.magic) {
                Ok(())
            } else {
                Err(Errno::INVAL)
            };
        }
        if request == DRM_IOCTL_GET_MAGIC {
            // SAFETY: the argument of DRM_IOCTL_GET_MAGIC is a `DrmAuth`.
            let auth = unsafe { &mut *(arg as *mut DrmAuth) };
            let mut state = self.state.lock().unwrap();
            state.calls.push("get_magic".into());
            behaviour.get_magic?;
            auth.magic = state.magics[&ino];
            return Ok(());
        }
        if request == DRM_IOCTL_MODE_CREATE_LEASE {
            // SAFETY: the argument of DRM_IOCTL_MODE_CREATE_LEASE is a `DrmModeCreateLease`.
            let create = unsafe { &mut *(arg as *mut DrmModeCreateLease) };
            self.state
                .lock()
                .unwrap()
                .calls
                .push(format!("lease {} {:#x}", create.object_count, create.flags));
            behaviour.lease?;
            let lessee = self.open();
            create.lessee_id = 7;
            create.fd = lessee.into_raw_fd() as u32;
            return Ok(());
        }
        Err(Errno::NOTTY)
    }

    fn rdev(&self, _fd: BorrowedFd<'_>) -> u64 {
        rustix::fs::makedev(226, 0) as u64
    }

    fn roots(&self) -> DrmRoots {
        self.roots.clone()
    }

    fn mmap_target(
        &self,
        _fd: BorrowedFd<'_>,
        _offset: u64,
        _len: usize,
    ) -> Result<(OwnedFd, u64), Errno> {
        Err(Errno::NODEV)
    }

    fn is_open(&self, _fd: BorrowedFd<'_>) -> bool {
        true
    }
}

/// A backend whose session environment opens nodes of `drm` and records the opened paths and flags.
type OpenRecord = Rc<RefCell<Vec<(PathBuf, i32)>>>;

fn reopen_backend(drm: &Arc<FakeDrm>, fail_open: bool) -> (Sp<Backend>, LogRecord, OpenRecord) {
    let opened: OpenRecord = Rc::default();
    let mut environment = SessionEnvironment::system();
    environment.drm_roots = drm.roots.clone();
    let (o, d) = (opened.clone(), drm.clone());
    environment.open_node = Rc::new(move |path: &Path, flags: i32| {
        o.borrow_mut().push((path.to_path_buf(), flags));
        if fail_open {
            return Err(std::io::Error::from_raw_os_error(
                Errno::NOENT.raw_os_error(),
            ));
        }
        Ok(d.open())
    });
    let (mut options, logs) = recording_options();
    options.session_environment = Some(environment);
    let backend = Backend::create(
        &[opts(BackendType::Null, BackendRequestMode::IfAvailable)],
        &options,
    );
    (backend, logs, opened)
}

fn expected_open_flags() -> i32 {
    (rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC).bits() as i32
}

fn take_fd(fd: RawFd) -> OwnedFd {
    assert!(fd >= 0);
    // SAFETY: `reopen_drm_node` hands the caller a new descriptor it owns.
    unsafe { OwnedFd::from_raw_fd(fd) }
}

#[test]
fn reopen_as_master_returns_an_empty_lease() {
    let drm = FakeDrm::new("reopen-lease", FakeBehaviour::default());
    let master = drm.open();
    let (backend, _logs, opened) = reopen_backend(&drm, false);
    let fd = take_fd(backend.reopen_drm_node(master.as_raw_fd(), true));
    assert_ne!(fd.as_raw_fd(), master.as_raw_fd());
    // an empty lease with O_CLOEXEC, nothing opened
    assert_eq!(
        drm.calls(),
        vec![
            "auth 0x0".to_string(),
            format!("lease 0 {:#x}", rustix::fs::OFlags::CLOEXEC.bits())
        ]
    );
    assert!(opened.borrow().is_empty());
}

#[test]
fn reopen_falls_back_to_open_and_authenticates_when_leases_are_unsupported() {
    for errno in [Errno::INVAL, Errno::OPNOTSUPP] {
        let drm = FakeDrm::new(
            "reopen-auth",
            FakeBehaviour {
                lease: Err(errno),
                ..Default::default()
            },
        );
        let master = drm.open();
        let (backend, logs, opened) = reopen_backend(&drm, false);
        // the fixture has no render node, so a render node request also opens the primary node
        let fd = take_fd(backend.reopen_drm_node(master.as_raw_fd(), true));
        assert!(has_log(
            &logs,
            BackendLogLevel::Debug,
            "reopen_drm_node: drmModeCreateLease failed, falling back to open"
        ));
        let card0 = drm.roots.dev_dri.join("card0");
        assert!(has_log(
            &logs,
            BackendLogLevel::Debug,
            &format!("reopen_drm_node: opening node {}", card0.display())
        ));
        assert_eq!(*opened.borrow(), vec![(card0, expected_open_flags())]);
        // the new primary fd's magic is authenticated on the master fd
        let calls = drm.calls();
        assert_eq!(
            calls.last().unwrap(),
            &format!("auth {:#x}", FAKE_MAGIC + 1)
        );
        assert!(calls.contains(&"get_magic".to_string()));
        drop(fd);
    }
}

#[test]
fn reopen_fails_on_other_lease_errors() {
    let drm = FakeDrm::new(
        "reopen-lease-error",
        FakeBehaviour {
            lease: Err(Errno::NOMEM),
            ..Default::default()
        },
    );
    let master = drm.open();
    let (backend, logs, opened) = reopen_backend(&drm, false);
    assert_eq!(backend.reopen_drm_node(master.as_raw_fd(), true), -1);
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        "reopen_drm_node: drmModeCreateLease failed"
    ));
    assert!(opened.borrow().is_empty());
}

#[test]
fn reopen_without_master_opens_without_lease_or_auth() {
    let drm = FakeDrm::new("reopen-no-master", FakeBehaviour::default());
    let _master = drm.open();
    let other = drm.open();
    let (backend, _logs, opened) = reopen_backend(&drm, false);
    let fd = take_fd(backend.reopen_drm_node(other.as_raw_fd(), false));
    assert_eq!(
        *opened.borrow(),
        vec![(drm.roots.dev_dri.join("card0"), expected_open_flags())]
    );
    // only the master probes (AUTH_MAGIC 0, refused with EACCES), twice, as drmIsMaster is called twice
    assert_eq!(
        drm.calls(),
        vec!["auth 0x0".to_string(), "auth 0x0".to_string()]
    );
    drop(fd);
}

#[test]
fn reopen_reports_open_failures() {
    let drm = FakeDrm::new(
        "reopen-open-fails",
        FakeBehaviour {
            lease: Err(Errno::INVAL),
            ..Default::default()
        },
    );
    let master = drm.open();
    let (backend, logs, _opened) = reopen_backend(&drm, true);
    assert_eq!(backend.reopen_drm_node(master.as_raw_fd(), false), -1);
    let card0 = drm.roots.dev_dri.join("card0");
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        &format!("reopen_drm_node: failed to open node {}", card0.display())
    ));
}

/// The C library's `strerror` text (it differs between libcs), as `std::io::Error` prints it without its suffix.
fn libc_message(errno: Errno) -> String {
    let msg = std::io::Error::from_raw_os_error(errno.raw_os_error()).to_string();
    msg.split(" (os error ").next().unwrap().to_string()
}

#[test]
fn reopen_reports_magic_failures() {
    let drm = FakeDrm::new(
        "reopen-magic-fails",
        FakeBehaviour {
            lease: Err(Errno::INVAL),
            get_magic: Err(Errno::PERM),
            ..Default::default()
        },
    );
    let master = drm.open();
    let (backend, logs, _opened) = reopen_backend(&drm, false);
    assert_eq!(backend.reopen_drm_node(master.as_raw_fd(), false), -1);
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        &format!(
            "reopen_drm_node: drmGetMagic failed: {}",
            libc_message(Errno::PERM)
        )
    ));

    let drm = FakeDrm::new(
        "reopen-auth-fails",
        FakeBehaviour {
            lease: Err(Errno::INVAL),
            auth: Err(Errno::BUSY),
            ..Default::default()
        },
    );
    let master = drm.open();
    let (backend, logs, _opened) = reopen_backend(&drm, false);
    assert_eq!(backend.reopen_drm_node(master.as_raw_fd(), false), -1);
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        &format!(
            "reopen_drm_node: drmAuthMagic failed: {}",
            libc_message(Errno::BUSY)
        )
    ));
}

#[test]
fn reopen_of_a_non_drm_fd_fails() {
    let (backend, logs) = null_backend();
    let (read_end, _write_end) = rustix::pipe::pipe().unwrap();
    // drmIsMaster is "AUTH_MAGIC does not fail with EACCES": a pipe fails with ENOTTY, so it counts as master
    // and the lease request fails with an error other than EINVAL/EOPNOTSUPP
    assert_eq!(backend.reopen_drm_node(read_end.as_raw_fd(), true), -1);
    assert!(has_log(
        &logs,
        BackendLogLevel::Error,
        "reopen_drm_node: drmModeCreateLease failed"
    ));
    assert_eq!(backend.reopen_drm_node(-1, true), -1);
}

#[test]
fn session_environment_defaults_to_the_system() {
    let (backend, _logs) = null_backend();
    let environment = backend.session_environment();
    assert_eq!(environment.drm_roots.sysfs, PathBuf::from("/sys"));
}

// ------------------------------------------------------------ reopen_drm_node on the mock DRM device

struct MockWorld {
    gpu: Arc<hyperwm_drm_mock::MockDrm>,
    fixture: hyperwm_drm_mock::MockFixture,
}

fn mock_world(name: &str) -> MockWorld {
    let gpu = hyperwm_drm_mock::MockDrm::new(hyperwm_drm_mock::MockDrmConfig::single_output());
    let fixture = hyperwm_drm_mock::MockFixture::new(
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        &format!("backend-core-{name}"),
    );
    fixture.add_drm_device(
        &gpu,
        hyperwm_drm_mock::fixture::MockBus::Pci {
            vendor: 0x8086,
            device: 0x46a6,
            slot: "0000:00:02.0".into(),
        },
    );
    MockWorld { gpu, fixture }
}

/// A backend whose `open_node` serves the mock's card0 and renderD128 and records the paths.
fn mock_reopen_backend(world: &MockWorld) -> (Sp<Backend>, LogRecord, Rc<RefCell<Vec<PathBuf>>>) {
    let opened: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let mut environment = SessionEnvironment::system();
    environment.drm_roots = world.fixture.drm_roots();
    let roots = world.fixture.drm_roots();
    let (o, gpu) = (opened.clone(), world.gpu.clone());
    environment.open_node = Rc::new(move |path: &Path, _flags: i32| {
        o.borrow_mut().push(path.to_path_buf());
        if path == roots.dev_dri.join("card0") {
            gpu.open_primary()
        } else if path == roots.dev_dri.join("renderD128") {
            gpu.open_render()
        } else {
            Err(std::io::Error::from_raw_os_error(
                Errno::NOENT.raw_os_error(),
            ))
        }
    });
    let (mut options, logs) = recording_options();
    options.session_environment = Some(environment);
    let backend = Backend::create(
        &[opts(BackendType::Null, BackendRequestMode::IfAvailable)],
        &options,
    );
    (backend, logs, opened)
}

#[test]
fn mock_reopen_as_master_creates_an_empty_lease() {
    let world = mock_world("reopen-master");
    let master = world.gpu.open_primary().unwrap();
    assert!(hyperwm_drm::drm_is_master(&master));
    let (backend, _logs, opened) = mock_reopen_backend(&world);
    let lease = take_fd(backend.reopen_drm_node(master.as_raw_fd(), true));
    assert!(opened.borrow().is_empty());
    // the lessee is listed by its lessor (DRM_IOCTL_MODE_LIST_LESSEES) and sees no objects (DRM_IOCTL_MODE_GET_LEASE)
    assert_eq!(
        hyperwm_drm::drm_mode_list_lessees(&master).unwrap().len(),
        1
    );
    assert!(hyperwm_drm::drm_mode_get_lease(&lease).unwrap().is_empty());
}

#[test]
fn mock_reopen_without_master_opens_the_render_node() {
    let world = mock_world("reopen-render");
    let _master = world.gpu.open_primary().unwrap();
    let other = world.gpu.open_primary().unwrap();
    assert!(!hyperwm_drm::drm_is_master(&other));
    let (backend, logs, opened) = mock_reopen_backend(&world);
    let fd = take_fd(backend.reopen_drm_node(other.as_raw_fd(), true));
    let render = world.fixture.drm_roots().dev_dri.join("renderD128");
    assert_eq!(*opened.borrow(), vec![render.clone()]);
    assert!(has_log(
        &logs,
        BackendLogLevel::Debug,
        &format!("reopen_drm_node: opening node {}", render.display())
    ));
    assert_eq!(
        hyperwm_drm::drm_get_node_type_from_fd(&fd).unwrap(),
        hyperwm_drm::DRM_NODE_RENDER
    );
}

#[test]
fn mock_reopen_without_render_node_permission_opens_the_primary_node() {
    let world = mock_world("reopen-primary");
    let master = world.gpu.open_primary().unwrap();
    let other = world.gpu.open_primary().unwrap();
    let (backend, _logs, opened) = mock_reopen_backend(&world);
    let fd = take_fd(backend.reopen_drm_node(other.as_raw_fd(), false));
    assert_eq!(
        *opened.borrow(),
        vec![world.fixture.drm_roots().dev_dri.join("card0")]
    );
    assert_eq!(
        hyperwm_drm::drm_get_node_type_from_fd(&fd).unwrap(),
        hyperwm_drm::DRM_NODE_PRIMARY
    );
    // not master, so no lease was created
    assert!(
        hyperwm_drm::drm_mode_list_lessees(&master)
            .unwrap()
            .is_empty()
    );
}

// ------------------------------------------------------------ HYPERWM_BACKEND_TRACE

/// Set in the environment of a child test process; its value is the
/// expected result of `is_trace()` ("1" or "0").
const TRACE_CHILD_ENV: &str = "HYPERWM_BACKEND_TEST_TRACE_CHILD";

/// `is_trace` reads `HYPERWM_BACKEND_TRACE` once (a static initialised at load time in
/// the shared definitions), so every `HYPERWM_BACKEND_TRACE` value runs in its own child process:
/// this test binary again, restricted to `backend_trace_child`.
#[test]
fn backend_trace_runs_only_when_trace_env_is_1() {
    // `env_enabled`: only the exact value "1" enables tracing
    let cases: [(Option<&str>, bool); 5] = [
        (None, false),
        (Some("0"), false),
        (Some(""), false),
        (Some("true"), false),
        (Some("1"), true),
    ];
    let exe = std::env::current_exe().unwrap();
    for (value, traced) in cases {
        let mut cmd = std::process::Command::new(&exe);
        cmd.args([
            "--exact",
            "backend_trace_child",
            "--nocapture",
            "--test-threads=1",
        ]);
        cmd.env(TRACE_CHILD_ENV, if traced { "1" } else { "0" });
        match value {
            Some(v) => cmd.env("HYPERWM_BACKEND_TRACE", v),
            None => cmd.env_remove("HYPERWM_BACKEND_TRACE"),
        };
        let out = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "HYPERWM_BACKEND_TRACE={value:?}: child failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
        // the child really ran its checks (it was not filtered out)
        let marker = format!("backend_trace_child: checks done, traced={traced}");
        assert!(
            stdout.contains(&marker),
            "HYPERWM_BACKEND_TRACE={value:?}: no {marker:?} in\n{stdout}"
        );
    }
}

/// The body of `backend_trace_runs_only_when_trace_env_is_1`; does nothing unless
/// started by it.
#[test]
fn backend_trace_child() {
    let Some(expected) = std::env::var_os(TRACE_CHILD_ENV) else {
        return;
    };
    let traced = expected == "1";
    let case = if traced { "on" } else { "off" };
    use hyperwm_backend::utils::shared::is_trace;

    // isTrace, read once and cached
    assert_eq!(is_trace(), traced);
    assert_eq!(is_trace(), traced);

    // TRACE(expr): the statements run only when tracing
    let runs = Cell::new(0u32);
    hyperwm_backend::backend_trace! {
        runs.set(runs.get() + 1);
        runs.set(runs.get() + 1);
    }
    hyperwm_backend::backend_trace!(runs.set(runs.get() + 10));
    assert_eq!(runs.get(), if traced { 12 } else { 0 });

    // Logger::update_levels (called by Backend::create): the connection is
    // raised to LOG_TRACE only under HYPERWM_BACKEND_TRACE=1, so trace messages reach a
    // logger connection only then; other levels always do.
    let dir = tmp_dir(&format!("backend-trace-{case}"));
    let logger = Logger::new();
    logger
        .set_output_file(dir.join("log.txt").to_str().unwrap())
        .unwrap();
    logger.set_enable_stdout(false);
    logger.set_enable_rolling(true);
    // the logger's default level, LOG_DEBUG, which the connection copies
    let connection = make_shared(Mut::new(LoggerConnection::new(&logger)));
    let options = BackendOptions {
        log_connection: connection,
        ..Default::default()
    };
    let backend = Backend::create(
        &[opts(BackendType::Null, BackendRequestMode::IfAvailable)],
        &options,
    );
    backend.log(BackendLogLevel::Trace, "a trace message");
    backend.log(BackendLogLevel::Debug, "a debug message");
    let rolling = logger.rolling_log();
    assert_eq!(
        rolling.lines().any(|l| l == "TRACE ]: a trace message"),
        traced,
        "{rolling:?}"
    );
    assert!(
        rolling.lines().any(|l| l == "DEBUG ]: a debug message"),
        "{rolling:?}"
    );

    // Logger::update_levels on its own
    {
        use hyperwm_backend::backend::logger::Logger as BackendLogger;
        let logger = Logger::new();
        logger
            .set_output_file(dir.join("direct.txt").to_str().unwrap())
            .unwrap();
        logger.set_enable_stdout(false);
        logger.set_enable_rolling(true);
        let backend_logger = BackendLogger::default();
        backend_logger
            .logger_connection
            .set(make_shared(Mut::new(LoggerConnection::new(&logger))));
        backend_logger.log(BackendLogLevel::Trace, "before updateLevels");
        backend_logger.update_levels();
        backend_logger.log(BackendLogLevel::Trace, "after updateLevels");
        let rolling = logger.rolling_log();
        assert!(!rolling.contains("before updateLevels"), "{rolling:?}");
        assert_eq!(
            rolling.lines().any(|l| l == "TRACE ]: after updateLevels"),
            traced,
            "{rolling:?}"
        );
    }

    // A TRACE statement in the backend: HeadlessOutput::schedule_frame logs
    // its trace line only under HYPERWM_BACKEND_TRACE=1 (a log function gets every level,
    // so only TRACE decides).
    let (options, logs) = recording_options();
    let backend = Backend::create(
        &[opts(BackendType::Headless, BackendRequestMode::Mandatory)],
        &options,
    );
    assert!(backend.valid());
    let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
    let sink = outputs.clone();
    let _listener = backend
        .events
        .new_output
        .listen(move |o| sink.borrow_mut().push(o.clone()));
    assert!(backend.get_implementations()[0].create_output("TRACE-1"));
    let output = outputs.borrow()[0].clone();
    output.schedule_frame(ScheduleFrameReason::Damage);
    // the Damage schedule reason is 6
    let expected_line =
        "HeadlessOutput::schedule_frame: reason 6, needsFrame false, frameScheduled false";
    assert_eq!(
        has_log(&logs, BackendLogLevel::Trace, expected_line),
        traced,
        "{:?}",
        logs.borrow()
    );
    assert_eq!(
        logs.borrow()
            .iter()
            .any(|(l, _)| *l == BackendLogLevel::Trace),
        traced,
        "{:?}",
        logs.borrow()
    );

    println!("backend_trace_child: checks done, traced={traced}");
}

#[test]
fn allocator_preference_reads_hyperwm_allocator() {
    use hyperwm_backend::backend::backend::{
        ALLOCATOR_ENV, AllocatorPreference, allocator_preference,
    };
    use std::ffi::OsStr;

    assert_eq!(ALLOCATOR_ENV, "HYPERWM_ALLOCATOR");
    // unset, empty or unknown: the driver's libgbm first
    assert_eq!(allocator_preference(None), AllocatorPreference::Gbm);
    for value in ["", "gbm", "GBM", "vulkanx", "dumb"] {
        assert_eq!(
            allocator_preference(Some(OsStr::new(value))),
            AllocatorPreference::Gbm,
            "{value:?}"
        );
    }
    // vulkan in any case, surrounding blanks allowed: the Vulkan-native allocator first
    for value in ["vulkan", "Vulkan", " VULKAN\n"] {
        assert_eq!(
            allocator_preference(Some(OsStr::new(value))),
            AllocatorPreference::Vulkan,
            "{value:?}"
        );
    }
}
