// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// The constructor's listeners capture `this`, so an output is built with
// `new(this, ...)` through `make_shared_cyclic`; the frame idle callback captures
// the output's `Wp` (`self_`).
// `next_vblank` reads CLOCK_MONOTONIC through rustix; `steady_now` is the same
// clock.

//! Outputs of the DRM backend: construction, cursor and frame scheduling.

use hyperwm_drm::DRM_MODE_CONNECTED;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Asp, Mut, Object, Sp, Wp, make_atomic_shared};
use hyperwm_utils::upcast;

use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{
    BackendGpuDriver, BackendLogLevel, IBackendImplementation, make_idle_fn,
};
use crate::backend::drm::async_commit::DrmCursorPositionMailbox;
use crate::backend::drm::drm::{DrmBackend, DrmConnector, DrmFb, DrmOutput, DrmOutputMgpu};
use crate::backend::drm::renderer::DrmRenderer;
use crate::backend::frame_scheduler::FrameRunningGuard;
use crate::backend::misc::DrmFormat;
use crate::backend_trace;
use crate::buffer::buffer::{BufferType, IBuffer};
use crate::output::output::{
    OUTPUT_STATE_ADAPTIVE_SYNC, OUTPUT_STATE_CURSOR_POS, OUTPUT_STATE_CURSOR_SHAPE,
    OUTPUT_STATE_PRESENTATION_MODE, OutputBase, OutputPresentationMode, ScheduleFrameReason,
    output_base_destructor,
};
use crate::output::output_timing;
use crate::utils::shared::{SteadyTimePoint, borrow_fd, steady_now};

impl Object for DrmOutput {
    fn destructor(&self) {
        if let Some(backend) = self.backend.try_pin() {
            backend.cancel_async_output(self, false);
        }
        if let Some(backend) = self.backend.try_pin()
            && let Some(bk) = backend.backend.try_pin()
        {
            bk.remove_idle_event(self.frame_idle.get());
        }
        let connector = self.connector.get();
        connector.sched.on_frame_complete();
        connector.sched.set_frame_scheduled(false);

        // the IOutput destructor
        output_base_destructor(&self.output);
    }
}

impl DrmOutput {
    /// Creates the DRM output.
    pub(crate) fn new(
        this: &Wp<DrmOutput>,
        name: &str,
        backend: Wp<DrmBackend>,
        connector: Sp<DrmConnector>,
    ) -> DrmOutput {
        let s = DrmOutput {
            output: OutputBase::default(),
            self_: Mut::new(Wp::default()),
            lease: Mut::new(Wp::default()),
            cursor_visible: Mut::new(true),
            cursor_pos: Mut::new(Vector2D::default()),
            cursor_hotspot: Mut::new(Vector2D::default()),
            enabled_state: Mut::new(true),
            backend: Mut::new(backend),
            connector: Mut::new(connector),
            frame_idle: Mut::new(Sp::default()),
            frame_ready_listener: Mut::new(Sp::default()),
            reschedule_listener: Mut::new(Sp::default()),
            mgpu: Mut::new(DrmOutputMgpu::default()),
            last_commit_no_buffer: Mut::new(true),
            async_owner_id: Mut::new(0),
            pending_async_commit: Mut::new(0),
            async_commit_event_pending: Mut::new(false),
            cursor_mailbox: Mut::new(Asp::default()),
            last_async_error: Mut::new(0),
        };

        s.output.name.set(name.to_string());
        s.async_owner_id.set(s.backend.pin().next_async_owner_id());
        s.cursor_mailbox
            .set(make_atomic_shared(DrmCursorPositionMailbox::default()));
        s.cursor_mailbox.get().store(&s.cursor_pos.get());

        // The scheduler's frameReady signal drives the public events.frame on this output.
        let this_frame = this.clone();
        s.frame_ready_listener
            .set(s.connector.pin().sched.frame_ready.listen(move |_| {
                this_frame.pin().output.events.frame.emit(());
            }));

        // scheduled from inside a running frame, schedule it once the running frame is done.
        let this_reschedule = this.clone();
        s.reschedule_listener
            .set(s.connector.pin().sched.reschedule_needed.listen(move |_| {
                this_reschedule
                    .pin()
                    .schedule_frame(ScheduleFrameReason::NeedsFrame);
            }));

        s
    }

    pub fn set_cursor_visible(&self, visible: bool) {
        self.cursor_visible.set(visible);
        self.schedule_frame(ScheduleFrameReason::CursorVisible);
    }

    pub fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        upcast!(self.backend.lock(), dyn IBackendImplementation)
    }

    pub fn set_cursor(&self, buffer: Sp<dyn IBuffer>, hotspot: &Vector2D) -> bool {
        let connector = self.connector.get();
        if !connector.crtc.valid() {
            return false;
        }

        // already hidden
        if !buffer.valid() && !self.cursor_visible.get() {
            return true;
        }

        let backend = self.backend.pin();

        self.output.state.mark_committed(OUTPUT_STATE_CURSOR_SHAPE);
        if !buffer.valid() {
            self.set_cursor_visible(false);
        } else {
            let buffer_type = buffer.type_();

            if !buffer.good() {
                backend.backend.pin().log(
                    BackendLogLevel::Error,
                    "drm: bad buffer passed to setCursor",
                );
                return false;
            }

            if (buffer_type == BufferType::Shm && !buffer.shm().success)
                || (buffer_type == BufferType::Dmabuf && !buffer.dmabuf().success)
            {
                backend.backend.pin().log(
                    BackendLogLevel::Error,
                    "drm: Invalid buffer passed to setCursor",
                );
                return false;
            }

            let fb: Sp<DrmFb> = if backend.primary.valid() {
                if !backend.renderer_required.get() {
                    backend_trace!(backend.backend.pin().log(
                        BackendLogLevel::Trace,
                        "drm: backend has no renderer, no cursor plane"
                    ));
                    self.set_cursor_visible(false);
                    return false;
                }

                backend_trace!(backend.backend.pin().log(
                    BackendLogLevel::Trace,
                    "drm: Backend requires cursor blit, blitting"
                ));

                if !backend.renderer_state.borrow().renderer.valid()
                    || !backend.renderer_state.borrow().allocator.valid()
                {
                    backend
                        .backend
                        .pin()
                        .log(BackendLogLevel::Debug, "drm: No renderer attached to backend when required for cursor blitting, initializing");
                    if !backend.init_mgpu()
                        || !backend.renderer_state.borrow().renderer.valid()
                        || !backend.renderer_state.borrow().allocator.valid()
                    {
                        backend.backend.pin().log(
                            BackendLogLevel::Error,
                            "drm: Failed to initialize renderer backend for cursor blitting",
                        );
                        return false;
                    }
                }

                // TODO: will this not implode on drm_dumb?!

                if !self.mgpu.borrow().cursor_swapchain.valid() {
                    backend_trace!(backend.backend.pin().log(
                        BackendLogLevel::Trace,
                        "drm: No cursorSwapchain for blit, creating"
                    ));
                    let allocator = backend.renderer_state.borrow().allocator.clone();
                    let swapchain = Swapchain::create(
                        allocator,
                        upcast!(self.backend.lock(), dyn IBackendImplementation),
                    );
                    self.mgpu.borrow_mut().cursor_swapchain = swapchain;
                }

                let format = if buffer_type == BufferType::Shm {
                    buffer.shm().format
                } else {
                    buffer.dmabuf().format
                };
                let size = if buffer_type == BufferType::Shm {
                    buffer.shm().size
                } else {
                    buffer.dmabuf().size
                };

                let cursor_swapchain = self.mgpu.borrow().cursor_swapchain.clone();
                let mut options = cursor_swapchain.current_options();
                options.multigpu = false;
                options.scanout = true;
                options.cursor = true;
                options.format = format;
                options.size = size;
                options.length = 2;

                if !cursor_swapchain.reconfigure(&options) {
                    backend
                        .backend
                        .pin()
                        .log(BackendLogLevel::Error, "drm: Backend requires blit, but the mgpu cursorSwapchain failed reconfiguring");
                    return false;
                }

                let newaqbuf = cursor_swapchain.next(None);
                if !newaqbuf.valid() {
                    backend.backend.pin().log(
                        BackendLogLevel::Error,
                        "drm: Backend requires blit, but the mgpu cursorSwapchain has no buffer",
                    );
                    return false;
                }

                let mut primary_renderer: Sp<DrmRenderer> = Sp::null();
                if backend.primary.valid() {
                    primary_renderer = backend
                        .primary
                        .pin()
                        .renderer_state
                        .borrow()
                        .renderer
                        .clone();
                }
                let renderer = backend.renderer_state.borrow().renderer.clone();
                if !renderer
                    .blit(buffer.clone(), newaqbuf.clone(), primary_renderer, -1)
                    .success
                {
                    backend.backend.pin().log(
                        BackendLogLevel::Error,
                        "drm: Backend requires blit, but cursor blit failed",
                    );
                    return false;
                }

                DrmFb::create(newaqbuf, self.backend.get(), None) // will return attachment if present
            } else {
                DrmFb::create(buffer.clone(), self.backend.get(), None)
            };

            if !fb.valid() {
                backend.backend.pin().log(
                    BackendLogLevel::Error,
                    "drm: Cursor buffer failed to import to KMS",
                );
                return false;
            }

            self.cursor_hotspot.set(*hotspot);
            let mailbox = self.cursor_mailbox.get();
            if mailbox.valid() {
                mailbox.store(&self.cursor_pos.get());
            }

            backend.backend.pin().log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Cursor buffer imported into KMS with id {}",
                    fb.id.get()
                ),
            );

            connector.crtc.pin().pending_cursor.set(fb);

            self.cursor_visible.set(true);
        }

        self.schedule_frame(ScheduleFrameReason::CursorShape);
        true
    }

    pub fn move_cursor(&self, coord: &Vector2D, skip_schedule: bool) {
        self.cursor_pos.set(*coord);
        let mailbox = self.cursor_mailbox.get();
        if mailbox.valid() {
            mailbox.store(coord);
        }
        // cursorVisible = true;
        // if (!skipSchedule)
        self.output.state.mark_committed(OUTPUT_STATE_CURSOR_POS);

        let backend = self.backend.pin();
        backend
            .impl_
            .pin()
            .move_cursor(self.connector.get(), skip_schedule);
    }

    pub fn schedule_frame(&self, reason: ScheduleFrameReason) {
        let connector = self.connector.get();
        backend_trace!(self.backend.pin().backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "DrmOutput::schedule_frame: reason {}, needsFrame {}, isPageFlipPending {}, frameEventScheduled {}",
                reason as u32,
                self.output.needs_frame.get(),
                connector.sched.frame_in_flight(),
                connector.sched.frame_scheduled()
            ),
        ));
        self.output.needs_frame.set(true);

        if !self.enabled_state.get() {
            return;
        }

        // a scheduleFrame mid frame, reschedule one more.
        if connector.sched.frame_running() {
            connector.sched.request_reschedule();
            return;
        }

        if !connector.sched.can_schedule() {
            return;
        }

        connector.sched.set_frame_scheduled(true);

        if !self.frame_idle.valid() {
            let self_ = self.self_.get();
            let backend_ = self.backend.get();
            self.frame_idle.set(make_idle_fn(move || {
                let Some(this) = self_.try_pin() else {
                    return;
                };

                let connector = this.connector.get();
                connector.sched.set_frame_scheduled(false);
                if connector.sched.frame_in_flight() || connector.sched.frame_running() {
                    return;
                }

                let _frame_running = FrameRunningGuard::new(&connector.sched);
                connector.sched.frame_ready.emit(());

                // above frame scheduled, and then committed, remove the idle frame. the pageflip will emit the frame.
                if let Some(backend_) = backend_.try_pin()
                    && backend_.backend.valid()
                    && connector.sched.frame_scheduled()
                    && connector.sched.frame_in_flight()
                {
                    backend_
                        .backend
                        .pin()
                        .remove_idle_event(this.frame_idle.get());
                    connector.sched.set_frame_scheduled(false);
                }
            }));
        }

        self.backend
            .pin()
            .backend
            .pin()
            .add_idle_event(self.frame_idle.get());
    }

    pub fn cursor_plane_size(&self) -> Vector2D {
        self.backend.pin().drm_props.get().cursor_size
    }

    pub fn has_cursor_plane(&self) -> bool {
        let connector = self.connector.get();
        let crtc = connector.crtc.get();
        connector.status.get() == DRM_MODE_CONNECTED
            && crtc.valid()
            && crtc.cursor.valid()
            && !crtc.cursor.pin().formats.is_empty()
    }

    pub fn next_vblank(&self) -> Option<SteadyTimePoint> {
        let backend = self.backend.lock();
        let connector = self.connector.get();
        let lease = self.lease.get();
        if !backend.valid()
            || !backend.session_active()
            || connector.status.get() != DRM_MODE_CONNECTED
            || !connector.crtc.valid()
            || !self.enabled_state.get()
            || connector.refresh.get() <= 0
            || (lease.valid() && lease.pin().active.get())
        {
            return None;
        }

        let state = self.output.state.state();

        if self.output.state.needs_reconfig()
            || (state.committed & (OUTPUT_STATE_ADAPTIVE_SYNC | OUTPUT_STATE_PRESENTATION_MODE))
                != 0
            || !state.enabled
            || state.adaptive_sync
            || state.presentation_mode != OutputPresentationMode::Vsync
        {
            return None;
        }

        let refresh_period: i64 = 1_000_000_000_000 / connector.refresh.get() as i64;

        for _attempt in 0..2 {
            let fd = borrow_fd(backend.drm_fd())?;
            let Ok((sequence, last_vblank_ns)) =
                hyperwm_drm::drm_crtc_get_sequence(fd, connector.crtc.pin().id.get())
            else {
                return None;
            };

            if backend.gpu_driver() == BackendGpuDriver::Nvidia && sequence == 0 {
                return None;
            }

            let steady_before = steady_now();
            let monotonic_now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
            let steady_after = steady_now();

            if last_vblank_ns > i64::MAX as u64 {
                return None;
            }

            let monotonic_now =
                monotonic_now.tv_sec as i64 * 1_000_000_000 + monotonic_now.tv_nsec as i64;
            let Some(next) = output_timing::predict_next_vblank(
                last_vblank_ns as i64,
                monotonic_now,
                refresh_period,
            ) else {
                continue;
            };

            let result =
                output_timing::to_steady_clock(next, monotonic_now, steady_before, steady_after);
            if result.is_some() {
                return result;
            }
        }

        None
    }

    pub fn get_render_formats(&self) -> Vec<DrmFormat> {
        let connector = self.connector.get();
        let crtc = connector.crtc.get();
        if !crtc.valid() || !crtc.primary.valid() || crtc.primary.pin().formats.is_empty() {
            self.backend
                .pin()
                .log(BackendLogLevel::Error, "Can't get formats: no crtc");
            return Vec::new();
        }
        crtc.primary.pin().formats.get()
    }

    pub fn pending_page_flip(&self) -> bool {
        self.connector.pin().sched.frame_in_flight()
    }

    pub fn pending_idle_frame(&self) -> bool {
        self.connector.pin().sched.frame_scheduled()
    }

    pub fn get_connector_id(&self) -> i32 {
        self.connector.pin().id.get() as i32
    }

    /// HyperWM addition: the private `connector`
    /// for diagnostics and tests.
    pub fn connector(&self) -> Sp<DrmConnector> {
        self.connector.get()
    }
}
