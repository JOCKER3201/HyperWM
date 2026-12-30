// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// the program's `main` is the test `main`; each `EXPECT` is an assertion.
// captured locals are `Rc<Cell<_>>`; `pipe(2)` and `fcntl(F_GETFD)` go through rustix.

use std::cell::Cell;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::backend::{DrmFormat, IBackendImplementation};
use hyperwm_backend::buffer::buffer::BUFFER_CAPABILITY_NONE;
use hyperwm_backend::buffer::{BufferBase, BufferType, IBuffer};
use hyperwm_backend::output::output_timing;
use hyperwm_backend::output::{
    CommitOptions, CommitResult, IOutput, OUTPUT_STATE_ADAPTIVE_SYNC, OUTPUT_STATE_DAMAGE,
    OUTPUT_STATE_ENABLED, OUTPUT_STATE_FORMAT, OutputBase, OutputCommitStatus, OutputState,
    PresentEvent,
};
use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::Sp;

struct TestOutput {
    base: OutputBase,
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

struct TestBuffer {
    base: BufferBase,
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
}

fn fd_is_open(fd: i32) -> bool {
    // SAFETY: only used for `fcntl(F_GETFD)`, which fails with EBADF on a closed descriptor.
    rustix::io::fcntl_getfd(unsafe { BorrowedFd::borrow_raw(fd) }).is_ok()
}

#[test]
fn main() {
    let output = TestOutput {
        base: OutputBase::default(),
    };

    let buffer = TestBuffer {
        base: BufferBase::default(),
    };
    let backend_releases = Rc::new(Cell::new(0));
    let _release_listener = {
        let backend_releases = backend_releases.clone();
        buffer
            .base
            .events
            .backend_release
            .listen(move |_| backend_releases.set(backend_releases.get() + 1))
    };

    buffer.backend_pin();
    buffer.backend_pin();
    assert_eq!(buffer.backend_pin_count(), 2);
    assert!(buffer.base.locked_by_backend.get());
    buffer.backend_unpin();
    assert_eq!(buffer.backend_pin_count(), 1);
    assert!(buffer.base.locked_by_backend.get());
    assert_eq!(backend_releases.get(), 0);
    buffer.backend_unpin();
    assert_eq!(buffer.backend_pin_count(), 0);
    assert!(!buffer.base.locked_by_backend.get());
    assert_eq!(backend_releases.get(), 1);
    buffer.backend_pin();
    buffer.backend_unpin();
    assert_eq!(backend_releases.get(), 2);

    let output_state = OutputState::default();
    output_state.set_enabled(true);
    output_state.add_damage(&Region::from_rect(0.0, 0.0, 10.0, 10.0));
    let first_snapshot = output_state.snapshot();

    output_state.set_enabled(false);
    output_state.add_damage(&Region::from_rect(20.0, 20.0, 10.0, 10.0));
    assert!(first_snapshot.state().enabled);
    assert!(!first_snapshot.state().damage.empty());

    output_state.consume(&first_snapshot);
    assert!(!output_state.state().enabled);
    assert!((output_state.state().committed & OUTPUT_STATE_ENABLED) != 0);
    assert!((output_state.state().committed & OUTPUT_STATE_DAMAGE) != 0);
    assert!(!output_state.state().damage.empty());

    let second_snapshot = output_state.snapshot();
    output_state.consume(&second_snapshot);
    assert_eq!(output_state.state().committed, 0);
    assert!(output_state.state().damage.empty());

    let retry_state = OutputState::default();
    retry_state.set_format(DRM_FORMAT_XRGB8888);
    retry_state.add_damage(&Region::from_rect(0.0, 0.0, 20.0, 20.0));
    let retry_snapshot = retry_state.snapshot();
    retry_state.consume(&retry_snapshot);
    assert_eq!(retry_state.state().committed, 0);
    retry_state.rearm(&retry_snapshot);
    assert!((retry_state.state().committed & OUTPUT_STATE_FORMAT) != 0);
    assert!((retry_state.state().committed & OUTPUT_STATE_DAMAGE) != 0);
    assert!(!retry_state.state().damage.empty());

    let stale_retry_snapshot = retry_state.snapshot();
    retry_state.consume(&stale_retry_snapshot);
    retry_state.set_format(DRM_FORMAT_ARGB8888);
    retry_state.rearm(&stale_retry_snapshot);
    assert_eq!(retry_state.state().drm_format, DRM_FORMAT_ARGB8888);

    output_state.set_format(DRM_FORMAT_XRGB8888);
    output_state.set_adaptive_sync(true);
    let partial_snapshot = output_state.snapshot();
    output_state.set_adaptive_sync(false);
    output_state.consume(&partial_snapshot);
    assert!((output_state.state().committed & OUTPUT_STATE_FORMAT) == 0);
    assert!((output_state.state().committed & OUTPUT_STATE_ADAPTIVE_SYNC) != 0);

    let pipe_fds = rustix::pipe::pipe();
    assert!(pipe_fds.is_ok());
    if let Ok((read_end, write_end)) = pipe_fds {
        let read_fd = read_end.as_raw_fd();
        let fence_state = OutputState::default();
        fence_state.set_explicit_in_fence(read_fd);
        let fence_snapshot = fence_state.snapshot();
        assert_eq!(fence_snapshot.error(), 0);
        assert!(fence_snapshot.state().explicit_in_fence != read_fd);
        drop(read_end);
        drop(write_end);
        assert!(fd_is_open(fence_snapshot.state().explicit_in_fence));
    }

    output.base.state.set_enabled(true);
    assert!(output.test());
    assert!((output.base.state.state().committed & OUTPUT_STATE_ENABLED) != 0);

    assert!(!output.has_cursor_plane());
    assert!(output.next_vblank().is_none());
    assert_eq!(output.commit_capabilities(), 0);

    let default_options = CommitOptions::default();
    assert!(default_options.target_presentation.is_none());
    assert!(!default_options.late_cursor);

    let result_fired = Rc::new(Cell::new(false));
    let result_id = Rc::new(Cell::new(0u64));
    let result_status = Rc::new(Cell::new(OutputCommitStatus::Failed));
    let result_error = Rc::new(Cell::new(0));
    let result_missed_target = Rc::new(Cell::new(false));
    let _result_listener = {
        let (fired, id, status, error, missed) = (
            result_fired.clone(),
            result_id.clone(),
            result_status.clone(),
            result_error.clone(),
            result_missed_target.clone(),
        );
        output
            .base
            .events
            .commit_result
            .listen(move |event: &CommitResult| {
                fired.set(true);
                id.set(event.id);
                status.set(event.status);
                error.set(event.error);
                missed.set(event.missed_target);
            })
    };

    let submission = output.commit_async(&CommitOptions::default());
    assert_eq!(submission.id, 0);
    assert_eq!(submission.error, rustix::io::Errno::NOTSUP.raw_os_error());
    assert!(!result_fired.get());

    output.base.events.commit_result.emit(CommitResult {
        id: 42,
        status: OutputCommitStatus::Submitted,
        missed_target: true,
        ..Default::default()
    });

    assert!(result_fired.get());
    assert_eq!(result_id.get(), 42);
    assert_eq!(result_status.get(), OutputCommitStatus::Submitted);
    assert_eq!(result_error.get(), 0);
    assert!(result_missed_target.get());

    let present_event = PresentEvent {
        commit_id: 42,
        ..Default::default()
    };
    assert_eq!(present_event.commit_id, 42);

    let next = output_timing::predict_next_vblank(100, 150, 100);
    assert!(next.is_some());
    assert_eq!(next, Some(200));

    assert!(output_timing::predict_next_vblank(100, 200, 100).is_none());
    assert!(output_timing::predict_next_vblank(201, 200, 100).is_none());
    assert!(output_timing::predict_next_vblank(100, 150, 0).is_none());
    assert!(output_timing::predict_next_vblank(i64::MAX - 50, i64::MAX - 25, 100).is_none());

    let steady_epoch = Duration::ZERO;
    let converted = output_timing::to_steady_clock(
        200,
        150,
        steady_epoch + Duration::from_nanos(100),
        steady_epoch + Duration::from_nanos(110),
    );
    assert!(converted.is_some());
    assert_eq!(converted.map(|c| c.as_nanos()), Some(155));
    assert!(
        output_timing::to_steady_clock(
            160,
            150,
            steady_epoch + Duration::from_nanos(100),
            steady_epoch + Duration::from_nanos(120)
        )
        .is_none()
    );
}
