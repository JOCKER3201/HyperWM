// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// The asynchronous commit data of a result is looked up by commit id in
// `DrmBackend::async_commits` (see async_commit.rs).
// The dispatching backend is a thread-local `Wp`; the page-flip handler is a
// closure that passes the fd to `handle_pf`.
// `cancel_async_output` takes `&DrmOutput` (every caller passes a live output).

//! The commit thread's management, page-flip events and their dispatch.

use hyperwm_drm::{DRM_MODE_CONNECTED, DrmEventContext, drm_handle_event};
use hyperwm_utils::memory::{Mut, Sp, Wp, dynamic_pointer_cast};
use hyperwm_utils::utils::scope_guard::ScopeGuard;
use rustix::time::Timespec;

use crate::backend::backend::{BackendGpuDriver, BackendLogLevel};
use crate::backend::drm::async_commit::make_drm_commit_submitter;
use crate::backend::drm::commit_thread::{DrmCommitThread, DrmCommitThreadResultStatus};
use crate::backend::drm::drm::{DrmBackend, DrmConnector, DrmCrtc, DrmCrtcPendingFlip, DrmOutput};
use crate::backend::drm::impl_::atomic::DrmAtomicImpl;
use crate::backend::drm::impl_::fd_or_ebadf;
use crate::backend::frame_scheduler::FrameRunningGuard;
use crate::backend_trace;
use crate::output::output::{
    CommitResult, OUTPUT_PRESENT_HW_CLOCK, OUTPUT_PRESENT_HW_COMPLETION, OUTPUT_PRESENT_VSYNC,
    OUTPUT_PRESENT_ZEROCOPY, OUTPUT_STATE_EXPLICIT_OUT_FENCE, OutputCommitStatus, PresentEvent,
    ScheduleFrameReason,
};

/// The output commit status of a commit thread result.
fn commit_status(status: DrmCommitThreadResultStatus) -> OutputCommitStatus {
    match status {
        DrmCommitThreadResultStatus::Submitted => OutputCommitStatus::Submitted,
        DrmCommitThreadResultStatus::Cancelled => OutputCommitStatus::Cancelled,
        DrmCommitThreadResultStatus::Failed => OutputCommitStatus::Failed,
    }
}

impl DrmBackend {
    pub(crate) fn init_commit_thread(&self) -> bool {
        if self.commit_thread.valid() {
            return true;
        }

        self.commit_thread
            .set(DrmCommitThread::create(make_drm_commit_submitter(
                self.gpu.pin().fd.get(),
            )));
        self.commit_thread.valid()
    }

    pub(crate) fn stop_commit_thread(&self) {
        if !self.commit_thread.valid() {
            return;
        }

        self.flush_async_commit_events();
        let results = self.commit_thread.pin().stop_and_drain();
        for result in results {
            let data = self.async_commits.borrow_mut().remove(&result.request.id);
            let atomic_impl = dynamic_pointer_cast::<DrmAtomicImpl, _>(&self.impl_.get());
            let Some(mut data) = data else {
                continue;
            };
            if data.request.is_none() || atomic_impl.is_null() {
                continue;
            }

            let submitted = result.status == DrmCommitThreadResultStatus::Submitted;
            if submitted {
                data.mgpu_acquired = false;
            }
            {
                let d = &mut data;
                let request = d.request.as_mut().expect("checked above");
                atomic_impl.finalize_async(request, &d.connector, &mut d.commit_data, submitted);
            }

            if submitted
                && data.connector.valid()
                && data.output.valid()
                && data.connector.output.get() == data.output
            {
                data.output
                    .output
                    .state
                    .internal_state
                    .borrow_mut()
                    .drm_format = data.commit_data.output_state.drm_format;
                data.connector.apply_commit(&mut data.commit_data);
                for fb in data.commit_data.retired_fbs.clone() {
                    data.connector.release_fb_buffer(fb);
                }
            }

            if !submitted {
                data.rollback_mgpu();
            }
            data.release_pins();
            if !submitted && data.output.valid() {
                data.output.output.state.rearm(&data.snapshot);
            }
            if data.output.valid() && data.output.pending_async_commit.get() == result.request.id {
                if !submitted {
                    data.output.pending_async_commit.set(0);
                }
                data.output.output.events.commit_result.emit(CommitResult {
                    id: result.request.id,
                    status: commit_status(result.status),
                    error: result.error,
                    missed_target: result.missed_target,
                });
            }
        }

        self.commit_thread.reset();
    }

    pub(crate) fn next_async_owner_id(&self) -> u64 {
        let mut id = self.last_async_owner_id.get().wrapping_add(1);
        if id == 0 {
            id += 1;
        }
        self.last_async_owner_id.set(id);
        id
    }

    pub(crate) fn pause_commit_queue(&self, queue_key: u64) -> bool {
        if !self.commit_thread.valid() {
            return true;
        }

        if !self.commit_thread.pin().pause_queue(queue_key) {
            return false;
        }

        self.dispatch_commit_results();
        true
    }

    pub(crate) fn resume_commit_queue(&self, queue_key: u64) {
        if self.commit_thread.valid() {
            self.commit_thread.pin().resume_queue(queue_key);
        }
    }

    pub(crate) fn cancel_async_output(&self, output: &DrmOutput, renew_owner: bool) {
        if output.async_owner_id.get() == 0 {
            return;
        }

        self.flush_async_commit_events();
        if self.commit_thread.valid() {
            self.commit_thread
                .pin()
                .cancel_owner(output.async_owner_id.get());
        }
        self.dispatch_commit_results();

        if renew_owner {
            output.async_owner_id.set(self.next_async_owner_id());
        }
    }

    pub(crate) fn emit_async_commit_event(&self, output: Sp<DrmOutput>) {
        if !output.valid() || !output.async_commit_event_pending.get() {
            return;
        }

        output.async_commit_event_pending.set(false);
        if self.pending_async_commit_events.get() > 0 {
            self.pending_async_commit_events
                .set(self.pending_async_commit_events.get() - 1);
        }
        output.output.events.commit.emit(());

        if self.pending_async_commit_events.get() == 0 {
            self.dispatch_commit_results();
        }
    }

    pub(crate) fn flush_async_commit_events(&self) {
        for connector in self.connectors.snapshot() {
            if connector.valid()
                && connector.output.valid()
                && connector.output.pin().async_commit_event_pending.get()
            {
                self.emit_async_commit_event(connector.output.get());
            }
        }
    }

    pub fn dispatch_commit_results(&self) {
        if !self.commit_thread.valid() || self.pending_async_commit_events.get() > 0 {
            return;
        }

        let atomic_impl = dynamic_pointer_cast::<DrmAtomicImpl, _>(&self.impl_.get());
        let results = self.commit_thread.pin().drain_results();
        for result in results {
            let data = self.async_commits.borrow_mut().remove(&result.request.id);
            let Some(mut data) = data else {
                continue;
            };
            if data.request.is_none() || atomic_impl.is_null() {
                continue;
            }

            let submitted = result.status == DrmCommitThreadResultStatus::Submitted;
            if submitted {
                data.mgpu_acquired = false;
            }
            {
                let d = &mut data;
                let request = d.request.as_mut().expect("checked above");
                atomic_impl.finalize_async(request, &d.connector, &mut d.commit_data, submitted);
            }

            let output = data.output.clone();
            let connector = data.connector.clone();
            let crtc = if connector.valid() {
                connector.crtc.get()
            } else {
                Sp::null()
            };

            // HyperWM: a refused queued commit used to go unreported, so an
            // output whose frames never reach the screen looked healthy in the log. Each streak
            // of refusals is logged once, with its errno.
            if output.valid() {
                if result.status == DrmCommitThreadResultStatus::Failed {
                    if output.last_async_error.get() != result.error {
                        output.last_async_error.set(result.error);
                        self.log(
                            BackendLogLevel::Error,
                            &format!(
                                "drm: queued commit on {} failed: {}",
                                output.output.name.get(),
                                std::io::Error::from_raw_os_error(result.error)
                            ),
                        );
                    }
                } else if submitted {
                    output.last_async_error.set(0);
                }
            }

            if submitted && connector.valid() && output.valid() && connector.output.get() == output
            {
                output.output.state.internal_state.borrow_mut().drm_format =
                    data.commit_data.output_state.drm_format;
                if (data.commit_data.committed & OUTPUT_STATE_EXPLICIT_OUT_FENCE) != 0 {
                    output
                        .output
                        .state
                        .internal_state
                        .borrow_mut()
                        .explicit_out_fence = data.commit_data.output_state.explicit_out_fence;
                }
                connector.apply_commit(&mut data.commit_data);
                for fb in data.commit_data.retired_fbs.clone() {
                    connector.release_fb_buffer(fb);
                }
            }

            if !submitted {
                data.rollback_mgpu();
            }
            data.release_pins();

            let id = result.request.id;
            let current = output.valid()
                && result.request.owner_id == output.async_owner_id.get()
                && output.pending_async_commit.get() == id;
            if !current {
                if !submitted && crtc.valid() {
                    self.commit_thread
                        .pin()
                        .release_queue(crtc.id.get() as u64, id);
                    if crtc.pending_flip.borrow().commit_id == id {
                        crtc.disarm_page_flip();
                    }
                }
                continue;
            }

            let commit_result = CommitResult {
                id,
                status: commit_status(result.status),
                error: result.error,
                missed_target: result.missed_target,
            };

            if !submitted {
                output.pending_async_commit.set(0);
                output.output.state.rearm(&data.snapshot);
                if crtc.valid() {
                    self.commit_thread
                        .pin()
                        .release_queue(crtc.id.get() as u64, id);
                    if crtc.pending_flip.borrow().commit_id == id {
                        crtc.disarm_page_flip();
                    }
                }
                if connector.valid() {
                    connector.sched.on_frame_complete();
                }
                output.output.events.commit_result.emit(commit_result);
                output.schedule_frame(ScheduleFrameReason::NeedsFrame);
                continue;
            }

            if !crtc.valid() || crtc.pending_flip.borrow().commit_id != id {
                output.pending_async_commit.set(0);
                output.output.events.commit_result.emit(commit_result);
                continue;
            }

            crtc.pending_flip.borrow_mut().result_ready = true;
            let early = crtc.pending_flip.borrow().early;
            let flip_id = crtc
                .pending_flip
                .borrow()
                .id
                .expect("a queued commit armed the flip");
            output.output.events.commit_result.emit(commit_result);

            if early.valid {
                self.handle_page_flip(flip_id, early.seq, early.sec, early.usec, crtc.id.get());
            }
        }
    }

    pub(crate) fn next_page_flip_id(&self) -> usize {
        let id = self.last_page_flip_id.get().wrapping_add(1);
        self.last_page_flip_id.set(id);
        id
    }

    pub fn handle_page_flip(&self, flip_id: usize, seq: u32, sec: u32, usec: u32, crtc_id: u32) {
        let crtc = self.crtc_by_id(crtc_id);
        if !crtc.valid() || flip_id == 0 || crtc.pending_flip.borrow().id != Some(flip_id) {
            self.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Ignoring a stale pf event, flip {} on crtc {}",
                    flip_id, crtc_id
                ),
            );
            return;
        }

        if !crtc.pending_flip.borrow().result_ready {
            crtc.pending_flip.borrow_mut().early = crate::backend::drm::drm::DrmCrtcEarlyFlip {
                valid: true,
                seq,
                sec,
                usec,
            };
            return;
        }

        let pending = crtc.pending_flip.get();
        let connector = pending.connector.lock();
        let async_ = pending.async_;
        let commit_id = pending.commit_id;
        crtc.disarm_page_flip();

        if self.commit_thread.valid() && commit_id != 0 {
            self.commit_thread
                .pin()
                .release_queue(crtc_id as u64, commit_id);
        }

        if !connector.valid() {
            self.log(
                BackendLogLevel::Debug,
                "drm: Ignoring a pf event whose connector is gone",
            );
            return;
        }

        if connector.output.valid()
            && connector.output.pin().pending_async_commit.get() == commit_id
        {
            connector.output.pin().pending_async_commit.set(0);
        }

        backend_trace!(self.log(
            BackendLogLevel::Trace,
            &format!(
                "drm: pf event seq {} sec {} usec {} crtc {}",
                seq, sec, usec, crtc_id
            )
        ));

        if !connector.sched.frame_in_flight() {
            self.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Ignoring pf event on {}, no frame in flight?",
                    connector.sz_name.get()
                ),
            );
            return;
        }

        connector.sched.on_frame_complete();

        if connector.status.get() != DRM_MODE_CONNECTED
            || !connector.crtc.valid()
            || !connector.output.valid()
        {
            self.log(
                BackendLogLevel::Debug,
                "drm: Ignoring a pf event from a disabled crtc / connector",
            );
            return;
        }

        let _frame_running = FrameRunningGuard::new(&connector.sched);

        if !async_ || commit_id != 0 {
            connector.on_present(true, true, None);

            let mut flags =
                OUTPUT_PRESENT_HW_CLOCK | OUTPUT_PRESENT_HW_COMPLETION | OUTPUT_PRESENT_ZEROCOPY;
            if !async_ {
                flags |= OUTPUT_PRESENT_VSYNC;
            }

            let presented = Timespec {
                tv_sec: sec as _,
                tv_nsec: usec.wrapping_mul(1000) as _,
            };

            if self.gpu_driver() == BackendGpuDriver::Nvidia && seq == 0 {
                flags &= !OUTPUT_PRESENT_HW_CLOCK;
            }

            let refresh = connector.refresh.get();
            connector
                .output
                .pin()
                .output
                .events
                .present
                .emit(PresentEvent {
                    presented: self.session_active(),
                    when: Some(presented),
                    seq,
                    refresh: if refresh != 0 {
                        (1_000_000_000_000i64 / refresh as i64) as i32
                    } else {
                        0
                    },
                    flags,
                    commit_id,
                });
        }

        if self.session_active()
            && connector.output.pin().enabled_state.get()
            && !connector.sched.frame_scheduled()
        {
            connector.sched.frame_ready.emit(());
        }
    }

    pub fn dispatch_events(&self) -> bool {
        let gpu_fd = self.gpu.pin().fd.get();
        let mut event = DrmEventContext {
            page_flip_handler2: Some(Box::new(move |seq, tv_sec, tv_usec, crtc_id, data| {
                handle_pf(gpu_fd, seq, tv_sec, tv_usec, crtc_id, data)
            })),
            ..Default::default()
        };

        // drmHandleEvent -> handlePF can dispatch another gpus fd so gDispatchingBackend is the wrong backend.
        let previous = G_DISPATCHING_BACKEND.with(|g| g.get());
        let _dispatch_guard =
            ScopeGuard::new(move || G_DISPATCHING_BACKEND.with(|g| g.set(previous)));
        G_DISPATCHING_BACKEND.with(|g| g.set(self.self_.get()));

        if fd_or_ebadf(gpu_fd)
            .and_then(|fd| drm_handle_event(fd, &mut event))
            .is_err()
        {
            self.backend.pin().log(
                BackendLogLevel::Error,
                &format!("drm: Failed to handle event on fd {}", gpu_fd),
            );
        }

        true
    }
}

impl DrmCrtc {
    /// `arm_page_flip`: records the in-flight flip and returns its id.
    pub fn arm_page_flip(
        &self,
        connector: Wp<DrmConnector>,
        async_: bool,
        id: Option<usize>,
        commit_id: u64,
        result_ready: bool,
    ) -> usize {
        let pending = self.pending_flip.get();
        if pending.id.is_some() && pending.connector != connector {
            let prev = pending.connector.lock();
            if prev.valid() {
                self.backend.pin().log(
                    BackendLogLevel::Error,
                    &format!(
                        "drm: crtc {} page-flip slot taken from {}, dropping its frame",
                        self.id.get(),
                        prev.sz_name.get()
                    ),
                );
                prev.invalidate_frame();
            }
        }

        let flip_id = match id {
            Some(id) => id,
            None => self.backend.pin().next_page_flip_id(),
        };

        let mut pending = self.pending_flip.get();
        pending.id = Some(flip_id);
        pending.connector = connector;
        pending.async_ = async_;
        pending.commit_id = commit_id;
        pending.result_ready = result_ready;
        pending.early.valid = false;
        self.pending_flip.set(pending);

        flip_id
    }

    pub fn disarm_page_flip(&self) {
        let mut pending: DrmCrtcPendingFlip = self.pending_flip.get();
        pending.id = None;
        pending.connector.reset();
        pending.async_ = false;
        pending.commit_id = 0;
        pending.result_ready = true;
        pending.early.valid = false;
        self.pending_flip.set(pending);
    }
}

thread_local! {
    static G_DISPATCHING_BACKEND: Mut<Wp<DrmBackend>> = const { Mut::new(Wp::null()) };
}

fn handle_pf(fd: i32, seq: u32, tv_sec: u32, tv_usec: u32, crtc_id: u32, data: u64) {
    let backend = G_DISPATCHING_BACKEND.with(|g| g.lock());

    if !backend.valid() || backend.drm_fd() != fd {
        return;
    }

    backend.handle_page_flip(data as usize, seq, tv_sec, tv_usec, crtc_id);
}

/// HyperWM addition: read access to the private
/// commit-thread state of the backend, for tests.
impl DrmBackend {
    /// Whether the asynchronous commit worker runs (`commit_thread`).
    pub fn has_commit_thread(&self) -> bool {
        self.commit_thread.valid()
    }

    /// The queued commits whose result has not been dispatched yet.
    pub fn in_flight_async_commits(&self) -> usize {
        self.async_commits.borrow().len()
    }

    /// The number of asynchronous commits whose page-flip event is still pending.
    pub fn pending_async_commit_event_count(&self) -> usize {
        self.pending_async_commit_events.get()
    }
}
