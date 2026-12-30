// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// Scope guards that capture locals by reference are a local `Defer` guard
// (hyperwm-utils' `ScopeGuard` needs `'static`).
// The renderer's blit sync fd is owned (`BlitResult::sync_fd`): the synchronous
// commit keeps it open until the commit returned and then closes it; the
// asynchronous path duplicates it with F_DUPFD_CLOEXEC.
// A queued commit's main-thread data enters `DrmBackend::async_commits` right
// after `enqueue` succeeds (see async_commit.rs).
// Retiring the plane's back buffer leaves the plane's pointer null, as
// `Mut::take` does.
// `calculate_mode` uses hyperwm-displayinfo's CVT (libdisplay-info's
// `di_cvt_compute`).

//! Committing output state: synchronous and asynchronous commits, their
//! application to the connector, and presentation.

use std::cell::Cell;
use std::sync::OnceLock;

use hyperwm_displayinfo::cvt::{CvtOptions, CvtReducedBlankingVersion, compute as di_cvt_compute};
use hyperwm_drm::{
    DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID, DRM_MODE_CONNECTED, DRM_MODE_FLAG_NHSYNC,
    DRM_MODE_FLAG_PVSYNC, DRM_MODE_PAGE_FLIP_ASYNC, DRM_MODE_PAGE_FLIP_EVENT, DrmModeModeInfo,
};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::os::FileDescriptor;
use rustix::time::{ClockId, clock_gettime};

use crate::allocator::allocator::IAllocator;
use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{
    BackendGpuDriver, BackendLogLevel, IBackendImplementation, make_idle_fn,
};
use crate::backend::drm::async_commit::{DrmAsyncCommitData, DrmAsyncCommitSubmission};
use crate::backend::drm::commit_thread::DrmCommitThreadRequest;
use crate::backend::drm::drm::{
    DrmBackend, DrmBufferUnimportable, DrmConnector, DrmConnectorCommitData, DrmFb, DrmFbList,
    DrmOutput, DrmPlane,
};
use crate::backend::drm::drm_color::should_submit_ctm;
use crate::backend::drm::drm_connector::calculate_refresh;
use crate::backend::drm::impl_::atomic::DrmAtomicImpl;
use crate::backend::drm::impl_::state_mode;
use crate::backend::drm::renderer::DrmRenderer;
use crate::backend_trace;
use crate::buffer::buffer::{DmabufAttrs, IBuffer};
use crate::output::output::{
    CommitOptions, CommitSubmission, OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR,
    OUTPUT_COMMIT_CAPABILITY_QUEUED, OUTPUT_COMMIT_CAPABILITY_TEARING,
    OUTPUT_COMMIT_CAPABILITY_TIMED, OUTPUT_COMMIT_CAPABILITY_VRR, OUTPUT_PRESENT_HW_CLOCK,
    OUTPUT_PRESENT_ZEROCOPY, OUTPUT_STATE_BUFFER, OUTPUT_STATE_CURSOR_POS,
    OUTPUT_STATE_CURSOR_SHAPE, OUTPUT_STATE_DAMAGE, OUTPUT_STATE_ENABLED,
    OUTPUT_STATE_EXPLICIT_IN_FENCE, OUTPUT_STATE_EXPLICIT_OUT_FENCE, OUTPUT_STATE_FORMAT,
    OUTPUT_STATE_HDR, OUTPUT_STATE_MODE, OutputPresentationMode, PresentEvent, Snapshot,
};
use crate::utils::format_utils::fourcc_to_name;
use crate::utils::shared::env_enabled;

/// A `ScopeGuard` whose function borrows locals.
struct Defer<F: FnMut()>(F);

impl<F: FnMut()> Drop for Defer<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

/// Whether `HYPERWM_MGPU_NO_EXPLICIT` disables explicit sync for multi-GPU commits (read once).
fn no_explicit() -> bool {
    static NO_EXPLICIT: OnceLock<bool> = OnceLock::new();
    *NO_EXPLICIT.get_or_init(|| env_enabled("HYPERWM_MGPU_NO_EXPLICIT"))
}

/// The blit fence a synchronous multi-GPU commit hands to KMS
/// (`DrmOutput::commit_state`): the blit's sync fd when the commit carries an
/// explicit in fence and `HYPERWM_MGPU_NO_EXPLICIT` is off; otherwise none, and the
/// commit falls back to implicit sync.
fn mgpu_commit_in_fence(
    sync_fd: Option<FileDescriptor>,
    no_explicit: bool,
    committed: u32,
) -> Option<FileDescriptor> {
    sync_fd.filter(|_| !no_explicit && (committed & OUTPUT_STATE_EXPLICIT_IN_FENCE) != 0)
}

/// The blit fence a queued multi-GPU commit waits on
/// (`DrmOutput::prepare_async_commit_data`): `None` is `requires_sync` (the blit
/// gave no fence, `HYPERWM_MGPU_NO_EXPLICIT` is set, or the output has no explicit
/// sync).
fn async_mgpu_fence(
    sync_fd: Option<&FileDescriptor>,
    no_explicit: bool,
    supports_explicit: bool,
) -> Option<&FileDescriptor> {
    sync_fd.filter(|_| !no_explicit && supports_explicit)
}

/// `strerror(err)` of a raw errno.
fn strerror_errno(err: i32) -> String {
    crate::backend::drm::impl_::strerror(&std::io::Error::from_raw_os_error(err))
}

impl DrmConnector {
    pub fn commit_state(&self, data: &mut DrmConnectorCommitData) -> bool {
        if self.status.get() != DRM_MODE_CONNECTED || !self.output.valid() {
            return false;
        }

        let impl_ = self.backend.pin().impl_.get();
        let ok = impl_.commit(self.self_.lock(), data);

        if ok && !data.test {
            let output = self.output.get();
            output.output.state.internal_state.borrow_mut().drm_format =
                data.output_state.drm_format;
            if (data.committed & OUTPUT_STATE_EXPLICIT_OUT_FENCE) != 0 {
                output
                    .output
                    .state
                    .internal_state
                    .borrow_mut()
                    .explicit_out_fence = data.output_state.explicit_out_fence;
            }

            self.apply_commit(data);
            if (data.flags & DRM_MODE_PAGE_FLIP_EVENT) == 0 {
                let (primary, cursor) = (data.primary_fb_changed, data.cursor_fb_changed);
                self.on_present(primary, cursor, Some(&mut data.retired_fbs));
            }

            for fb in data.retired_fbs.clone() {
                self.release_fb_buffer(fb);
            }
        }

        ok
    }

    pub fn apply_commit(&self, data: &mut DrmConnectorCommitData) {
        let enable = data.enabled && data.main_fb.valid();
        let updates_primary = data.modeset || (data.committed & OUTPUT_STATE_BUFFER) != 0;

        let retire_back = |data: &mut DrmConnectorCommitData, plane: &Sp<DrmPlane>| {
            let back = plane.back.get();
            if back.valid() && back != plane.front.get() {
                data.retired_fbs.push(plane.back.take());
            }
            plane.back.set(plane.front.get());
            plane.back_set.set(false);
        };

        let crtc = self.crtc.get();
        let primary = crtc.primary.get();

        if enable
            && data.modeset
            && data.main_fb == primary.front.get()
            && primary.back.get() != primary.front.get()
        {
            retire_back(data, &primary);
        }

        if enable && updates_primary && data.main_fb != primary.front.get() {
            if primary.back.get() != primary.front.get() && primary.back.get() != data.main_fb {
                data.retired_fbs.push(primary.back.take());
            }

            if primary.back.get() != data.main_fb {
                primary.back.set(data.main_fb.clone());
                data.main_fb.buffer.pin().backend_pin();
            }
            primary.back_set.set(true);
            data.primary_fb_changed = true;
        }

        let cursor = crtc.cursor.get();
        if enable && cursor.valid() {
            if (data.committed & OUTPUT_STATE_CURSOR_SHAPE) != 0 {
                let desired = if data.cursor_visible {
                    data.cursor_fb.clone()
                } else {
                    Sp::null()
                };

                if desired == cursor.front.get() {
                    if cursor.back.get() != cursor.front.get() {
                        retire_back(data, &cursor);
                    }
                } else {
                    if cursor.back.get() != cursor.front.get() && cursor.back.get() != desired {
                        data.retired_fbs.push(cursor.back.take());
                    }

                    if cursor.back.get() != desired {
                        cursor.back.set(desired.clone());
                        if desired.valid() {
                            desired.buffer.pin().backend_pin();
                        }
                    }

                    cursor.back_set.set(true);
                    data.cursor_fb_changed = true;
                }
            } else if data.modeset
                && data.cursor_fb == cursor.front.get()
                && cursor.back.get() != cursor.front.get()
            {
                retire_back(data, &cursor);
            }

            if crtc.pending_cursor.get() == data.cursor_fb {
                crtc.pending_cursor.reset();
            }
        }

        if (data.committed & OUTPUT_STATE_MODE) != 0 {
            self.refresh.set(calculate_refresh(&data.mode_info));
        }

        let output = self.output.get();
        let was_enabled = output.enabled_state.get();
        output.enabled_state.set(data.enabled);

        if !output.enabled_state.get() {
            self.invalidate_frame();
        }

        let backend = self.backend.pin();
        if !backend.update_secondary_renderer_state(Some(&mut data.retired_fbs)) {
            backend.backend.pin().log(
                BackendLogLevel::Error,
                &format!(
                    "drm: Failed to update renderer state for {} on applyCommit",
                    self.sz_name.get()
                ),
            );
        }

        if was_enabled != output.enabled_state.get() {
            let bk = self.backend.lock();
            if bk.valid() {
                bk.backend.pin().log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: Connector {} enabledState changed {} -> {}",
                        self.sz_name.get(),
                        was_enabled,
                        output.enabled_state.get()
                    ),
                );
                let weak = bk.self_.get();
                bk.backend.pin().add_idle_event(make_idle_fn(move || {
                    let b = weak.lock();
                    if b.valid() {
                        b.recheck_outputs();
                    }
                }));
            }
        }

        if !output.enabled_state.get() {
            self.release_fb_references(Some(&mut data.retired_fbs));
        }
    }

    pub fn invalidate_frame(&self) {
        self.sched.invalidate();

        let crtc = self.crtc.get();
        if crtc.valid() && crtc.pending_flip.borrow().connector == self.self_.get() {
            let commit_id = crtc.pending_flip.borrow().commit_id;
            let backend = self.backend.pin();
            if backend.commit_thread.valid() && commit_id != 0 {
                backend
                    .commit_thread
                    .pin()
                    .release_queue(crtc.id.get() as u64, commit_id);
            }
            crtc.disarm_page_flip();

            let output = self.output.get();
            if output.valid() && commit_id != 0 && output.pending_async_commit.get() == commit_id {
                output.pending_async_commit.set(0);

                let when = clock_gettime(ClockId::Monotonic);
                output.output.events.present.emit(PresentEvent {
                    presented: false,
                    when: Some(when),
                    seq: 0,
                    refresh: 0,
                    flags: 0,
                    commit_id,
                });
            }
        }
    }

    pub fn on_present(&self, primary: bool, cursor: bool, retired: Option<&mut DrmFbList>) {
        let mut retired_now: DrmFbList = Vec::new();
        let mut present_plane = |plane: &Sp<DrmPlane>| {
            if !plane.valid() || !plane.back_set.get() {
                return;
            }

            let front = plane.front.get();
            if front.valid() && front != plane.back.get() {
                retired_now.push(plane.front.take());
            }
            plane.front.set(plane.back.get());
            plane.back_set.set(false);
            plane.last.reset();
        };

        let crtc = self.crtc.get();
        if primary {
            present_plane(&crtc.primary.get());
        }
        if cursor {
            present_plane(&crtc.cursor.get());
        }

        if let Some(deferred) = retired {
            deferred.append(&mut retired_now);
            return;
        }

        for fb in retired_now {
            self.release_fb_buffer(fb);
        }
    }
}

impl DrmOutput {
    pub fn commit(&self) -> bool {
        let connector = self.connector.get();
        if !connector.crtc.valid() {
            return self.commit_state(false);
        }

        let queue_key = connector.crtc.pin().id.get() as u64;
        if self.pending_async_commit.get() != 0 {
            self.backend.pin().cancel_async_output(self, true);
        }
        if self.pending_async_commit.get() != 0 {
            return false;
        }
        if !self.backend.pin().pause_commit_queue(queue_key) {
            return false;
        }
        let _resume = Defer(|| self.backend.pin().resume_commit_queue(queue_key));
        self.commit_state(false)
    }

    pub fn test(&self) -> bool {
        let connector = self.connector.get();
        if !connector.crtc.valid() {
            return self.commit_state(true);
        }

        let queue_key = connector.crtc.pin().id.get() as u64;
        if self.pending_async_commit.get() != 0 {
            self.backend.pin().cancel_async_output(self, true);
        }
        if self.pending_async_commit.get() != 0 {
            return false;
        }
        if !self.backend.pin().pause_commit_queue(queue_key) {
            return false;
        }
        let _resume = Defer(|| self.backend.pin().resume_commit_queue(queue_key));
        self.commit_state(true)
    }

    pub(crate) fn prepare_async_commit_data(
        &self,
        snapshot: &Snapshot,
        data: &mut DrmConnectorCommitData,
        mgpu_fence: &mut FileDescriptor,
        mgpu_acquired: &mut bool,
        requires_sync: &mut bool,
    ) -> bool {
        let state = snapshot.state();
        let backend = self.backend.pin();
        let connector = self.connector.get();

        data.output_state = state.clone();
        data.cursor_pos = self.cursor_pos.get();
        data.cursor_hotspot = self.cursor_hotspot.get();
        data.cursor_visible = self.cursor_visible.get();

        let drm_fb: Sp<DrmFb> = if backend.should_blit() {
            if !backend.renderer_state.borrow().renderer.valid() {
                backend.log(BackendLogLevel::Debug, "drm: No renderer attached to backend when required for asynchronous blitting, initializing");
                if !backend.init_mgpu()
                    || !backend.renderer_state.borrow().renderer.valid()
                    || !backend.renderer_state.borrow().allocator.valid()
                {
                    backend.log(
                        BackendLogLevel::Error,
                        "drm: Failed to initialize renderer backend for asynchronous blitting",
                    );
                    return false;
                }
            }

            if !self.mgpu.borrow().swapchain.valid() {
                let allocator = backend.renderer_state.borrow().allocator.clone();
                let swapchain = Swapchain::create(
                    allocator,
                    hyperwm_utils::upcast!(self.backend.lock(), dyn IBackendImplementation),
                );
                self.mgpu.borrow_mut().swapchain = swapchain;
            }

            let mgpu_swapchain = self.mgpu.borrow().swapchain.clone();
            let output_swapchain = self.output.swapchain.get();
            let mut options = if output_swapchain.valid() {
                output_swapchain.current_options()
            } else {
                mgpu_swapchain.current_options()
            };
            let attrs = snapshot.state().buffer.dmabuf();
            options.size = state.buffer.buffer_base().size.get();
            if options.format == DRM_FORMAT_INVALID {
                options.format = attrs.format;
            }
            options.multigpu = false;
            options.cursor = false;
            options.scanout = true;
            if options.length == 0 {
                options.length = 2;
            }

            let current = mgpu_swapchain.current_options();
            if current.length > 0
                && (current.length != options.length
                    || current.size != options.size
                    || current.format != options.format
                    || current.multigpu != options.multigpu
                    || current.cursor != options.cursor
                    || current.scanout != options.scanout)
            {
                *requires_sync = true;
                return false;
            }

            if !mgpu_swapchain.reconfigure(&options) {
                backend.log(BackendLogLevel::Error, "drm: Asynchronous commit requires blit, but the mGPU swapchain failed reconfiguring");
                return false;
            }

            let new_buffer = mgpu_swapchain.next(None);
            if !new_buffer.valid() {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: Asynchronous commit requires blit, but the mGPU swapchain has no buffer",
                );
                return false;
            }
            *mgpu_acquired = true;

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
            let blit = renderer.blit(
                state.buffer.clone(),
                new_buffer.clone(),
                primary_renderer,
                if (state.committed & OUTPUT_STATE_EXPLICIT_IN_FENCE) != 0 {
                    state.explicit_in_fence
                } else {
                    -1
                },
            );
            if !blit.success {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: Asynchronous commit requires blit, but blitting failed",
                );
                return false;
            }

            let Some(sync_fd) = async_mgpu_fence(
                blit.sync_fd.as_ref(),
                no_explicit(),
                self.output.supports_explicit.get(),
            ) else {
                *requires_sync = true;
                return false;
            };

            let duplicated_fence = match rustix::io::fcntl_dupfd_cloexec(sync_fd_borrow(sync_fd), 0)
            {
                Ok(fd) => fd,
                Err(e) => {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!(
                            "drm: Failed to duplicate asynchronous mGPU fence: {}",
                            strerror_errno(e.raw_os_error())
                        ),
                    );
                    return false;
                }
            };

            *mgpu_fence = FileDescriptor::from(duplicated_fence);
            data.output_state.explicit_in_fence = mgpu_fence.get();

            DrmFb::create(new_buffer, self.backend.get(), None)
        } else {
            DrmFb::create(state.buffer.clone(), self.backend.get(), None)
        };

        if !drm_fb.valid() && backend.driver.get() == BackendGpuDriver::Evdi {
            *requires_sync = true;
            return false;
        }

        if !drm_fb.valid() || drm_fb.dead.get() {
            backend.log(
                BackendLogLevel::Error,
                "drm: Asynchronous commit buffer failed to import to KMS",
            );
            return false;
        }

        data.main_fb = drm_fb;
        let crtc = connector.crtc.get();
        if crtc.pending_cursor.valid() {
            data.cursor_fb = crtc.pending_cursor.get();
        } else if crtc.cursor.valid() {
            data.cursor_fb = crtc.cursor.pin().front.get();
        }

        if data.cursor_fb.valid()
            && (data.cursor_fb.dead.get()
                || data.cursor_fb.buffer.pin().dmabuf().modifier == DRM_FORMAT_MOD_INVALID)
        {
            data.cursor_fb = Sp::null();
        }

        let mode = state_mode(state);
        let Some(mode) = mode.try_pin() else {
            return false;
        };

        data.blocking = false;
        data.modeset = false;
        data.test = false;
        data.enabled = true;
        data.committed = state.committed;
        if mgpu_fence.is_valid() {
            data.committed |= OUTPUT_STATE_EXPLICIT_IN_FENCE;
        }
        data.flags = DRM_MODE_PAGE_FLIP_EVENT;
        if state.presentation_mode == OutputPresentationMode::Immediate {
            data.flags |= DRM_MODE_PAGE_FLIP_ASYNC;
        }
        if (state.committed & OUTPUT_STATE_DAMAGE) != 0 {
            data.damage = state.damage.copy();
        }
        if let Some(mode_info) = mode.mode_info {
            data.mode_info = mode_info;
        } else {
            data.calculate_mode(connector.clone());
        }

        true
    }

    pub(crate) fn commit_state(&self, only_test: bool) -> bool {
        let drm_backend = self.backend.pin();
        let backend = drm_backend.backend.pin();
        let connector = self.connector.get();

        if !backend.session.pin().active.get() {
            backend.log(BackendLogLevel::Error, "drm: Session inactive");
            return false;
        }

        if !connector.crtc.valid() {
            backend.log(BackendLogLevel::Error, "drm: No CRTC attached to output");
            return false;
        }

        if connector.status.get() != DRM_MODE_CONNECTED
            || connector.output.get() != self.self_.lock()
        {
            backend.log(
                BackendLogLevel::Error,
                "drm: Cannot commit a disconnected output",
            );
            return false;
        }

        let snapshot = self.output.state.snapshot();
        let state = snapshot.state();
        let committed = state.committed;

        if snapshot.error() != 0 {
            backend.log(
                BackendLogLevel::Error,
                &format!(
                    "drm: Failed to duplicate explicit input fence: {}",
                    strerror_errno(snapshot.error())
                ),
            );
            return false;
        }

        if (committed & OUTPUT_STATE_ENABLED) != 0 && state.enabled {
            if !state.mode.valid() && !state.custom_mode.valid() {
                backend.log(BackendLogLevel::Error, "drm: No mode on enable commit");
                return false;
            }
        }

        if (committed & OUTPUT_STATE_FORMAT) != 0 {
            // verify the format is valid for the primary plane
            let mut ok = false;
            for f in self.get_render_formats() {
                if f.drm_format == state.drm_format {
                    ok = true;
                    break;
                }
            }

            if !ok {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: Selected format is not supported by the primary KMS plane",
                );
                return false;
            }
        }

        if state.enabled && state.drm_format == DRM_FORMAT_INVALID {
            backend.log(BackendLogLevel::Error, "drm: No format for output");
            return false;
        }

        if state.adaptive_sync && !connector.can_do_vrr.get() {
            backend.log(
                BackendLogLevel::Error,
                "drm: No Adaptive sync support for output",
            );
            return false;
        }

        if state.presentation_mode == OutputPresentationMode::Immediate
            && !drm_backend.drm_props.get().supports_async_commit
        {
            backend.log(
                BackendLogLevel::Error,
                "drm: No Immediate presentation support in the backend",
            );
            return false;
        }

        if (committed & OUTPUT_STATE_BUFFER) != 0 && !state.buffer.valid() {
            backend.log(BackendLogLevel::Error, "drm: No buffer committed");
            return false;
        }

        if (committed & OUTPUT_STATE_BUFFER) != 0
            && state
                .buffer
                .buffer_base()
                .attachments
                .has::<DrmBufferUnimportable>()
            && drm_backend.driver.get() != BackendGpuDriver::Evdi
        {
            backend_trace!(backend.log(
                BackendLogLevel::Trace,
                "drm: Cannot commit a KMS-unimportable buffer."
            ));
            return false;
        }

        // If we are changing the rendering format, we may need to reconfigure the output (aka modeset)
        // which may result in some glitches
        let needs_reconfig = snapshot.needs_reconfig();

        let blocking = needs_reconfig || (committed & OUTPUT_STATE_BUFFER) == 0;

        let mode = state_mode(state);

        // modeless commits are invalid
        let Some(mode) = mode.try_pin() else {
            return false;
        };

        let mut flags: u32 = 0;

        if !only_test {
            if needs_reconfig {
                if state.enabled {
                    backend.log(
                        BackendLogLevel::Debug,
                        &format!(
                            "drm: Modesetting {} with {}x{}@{:.2}Hz",
                            self.output.name.get(),
                            mode.pixel_size.x as i32,
                            mode.pixel_size.y as i32,
                            mode.refresh_rate as f32 / 1000.0
                        ),
                    );
                } else {
                    backend.log(
                        BackendLogLevel::Debug,
                        &format!("drm: Disabling output {}", self.output.name.get()),
                    );
                }
            }

            if state.enabled && needs_reconfig && connector.sched.frame_in_flight() {
                // ALLOW_MODESET resets the CRTC, so the in-flight flip is either cancelled or
                // superseded by this commit. drop it either way; whatever event still arrives no
                // longer matches the crtcs id and is discarded.
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: page-flip on {} cancelled by modeset, clearing flip state",
                        self.output.name.get()
                    ),
                );
                connector.invalidate_frame();
            }

            if state.enabled
                && (committed & OUTPUT_STATE_BUFFER) != 0
                && connector.sched.frame_in_flight()
            {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: Cannot commit when a page-flip is awaiting",
                );
                return false;
            }

            if state.enabled && (committed & OUTPUT_STATE_BUFFER) != 0 {
                flags |= DRM_MODE_PAGE_FLIP_EVENT;
            }
            if state.presentation_mode == OutputPresentationMode::Immediate
                && (committed & OUTPUT_STATE_BUFFER) != 0
            {
                flags |= DRM_MODE_PAGE_FLIP_ASYNC;
            }
        }

        // we can't go further without a blit
        if drm_backend.primary.valid() && only_test {
            return true;
        }

        let mut data = DrmConnectorCommitData {
            output_state: state.clone(),
            cursor_pos: self.cursor_pos.get(),
            cursor_hotspot: self.cursor_hotspot.get(),
            cursor_visible: self.cursor_visible.get(),
            ..Default::default()
        };

        // the blit's sync fd, kept open until the commit that waits on it returned
        let mut blit_fence: Option<FileDescriptor> = None;

        // A commit that carries no new buffer has nothing to blit: STATE.buffer is the one we already copied
        let mut blitted_fb: Sp<DrmFb> = Sp::null();
        let crtc = connector.crtc.get();
        if drm_backend.should_blit() && (committed & OUTPUT_STATE_BUFFER) == 0 {
            let primary = crtc.primary.get();
            let last = if primary.back.valid() {
                primary.back.get()
            } else {
                primary.front.get()
            };
            if last.valid() && !last.dead.get() {
                blitted_fb = last;
            }
        }

        let next_mgpu_buffer = |allocator: Sp<dyn IAllocator>| -> Sp<dyn IBuffer> {
            if !self.mgpu.borrow().swapchain.valid() {
                backend_trace!(backend.log(
                    BackendLogLevel::Trace,
                    "drm: No swapchain for blit, creating"
                ));
                let swapchain = Swapchain::create(
                    allocator,
                    hyperwm_utils::upcast!(self.backend.lock(), dyn IBackendImplementation),
                );
                self.mgpu.borrow_mut().swapchain = swapchain;
            }

            let mut options = self.output.swapchain.pin().current_options();
            let buf_dma = state.buffer.dmabuf();
            options.size = state.buffer.buffer_base().size.get();
            if options.format == DRM_FORMAT_INVALID {
                options.format = buf_dma.format;
            }
            options.multigpu = false; // this is not a shared swapchain, and additionally, don't make it linear, nvidia would be mad
            options.cursor = false;
            options.scanout = true;
            if options.length == 0 {
                // releaseMgpuResources() cleared the swapchain and we committed without updating it.
                options.length = 2;
            }
            let mgpu_swapchain = self.mgpu.borrow().swapchain.clone();
            if !mgpu_swapchain.reconfigure(&options) {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: Backend requires blit, but the mgpu swapchain failed reconfiguring",
                );
                return Sp::null();
            }

            let buf = mgpu_swapchain.next(None);
            if !buf.valid() {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: Backend requires blit, but the mgpu swapchain has no buffer",
                );
            }
            buf
        };

        if state.buffer.valid() && state.enabled {
            backend_trace!(backend.log(
                BackendLogLevel::Trace,
                "drm: Committed a buffer, updating state"
            ));

            let mut drm_fb: Sp<DrmFb> = Sp::null();

            if blitted_fb.valid() {
                drm_fb = blitted_fb.clone();
            } else if drm_backend.should_blit() {
                if !drm_backend.renderer_state.borrow().renderer.valid() {
                    backend.log(BackendLogLevel::Debug, "drm: No renderer attached to backend when required for blitting, initializing");
                    if !drm_backend.init_mgpu()
                        || !drm_backend.renderer_state.borrow().renderer.valid()
                        || !drm_backend.renderer_state.borrow().allocator.valid()
                    {
                        backend.log(
                            BackendLogLevel::Error,
                            "drm: Failed to initialize renderer backend for blitting",
                        );
                        return false;
                    }
                }

                backend_trace!(backend.log(
                    BackendLogLevel::Trace,
                    "drm: Backend requires blit, blitting"
                ));

                let allocator = drm_backend.renderer_state.borrow().allocator.clone();
                let new_mgpu_buffer = next_mgpu_buffer(allocator);
                if !new_mgpu_buffer.valid() {
                    return false;
                }

                let mut primary_renderer: Sp<DrmRenderer> = Sp::null();
                if drm_backend.primary.valid() {
                    primary_renderer = drm_backend
                        .primary
                        .pin()
                        .renderer_state
                        .borrow()
                        .renderer
                        .clone();
                }
                let renderer = drm_backend.renderer_state.borrow().renderer.clone();
                let blit_result = renderer.blit(
                    state.buffer.clone(),
                    new_mgpu_buffer.clone(),
                    primary_renderer,
                    if (committed & OUTPUT_STATE_EXPLICIT_IN_FENCE) != 0 {
                        state.explicit_in_fence
                    } else {
                        -1
                    },
                );
                if !blit_result.success {
                    backend.log(
                        BackendLogLevel::Error,
                        "drm: Backend requires blit, but blit failed",
                    );
                    return false;
                }

                // replace the explicit in fence if the blitting backend returned one, otherwise discard old. Passed fence from the client is wrong.
                // if the commit doesn't have an explicit fence, don't use the one we created, just fallback to implicit
                match mgpu_commit_in_fence(blit_result.sync_fd, no_explicit(), committed) {
                    Some(fence) => {
                        data.output_state.explicit_in_fence = fence.get();
                        blit_fence = Some(fence);
                    }
                    None => data.output_state.explicit_in_fence = -1,
                }

                drm_fb = DrmFb::create(new_mgpu_buffer, self.backend.get(), None); // will return attachment if present
            } else {
                let evdi = drm_backend.driver.get() == BackendGpuDriver::Evdi;

                if !(evdi && drm_backend.cpu_copy_fallback.get()) {
                    drm_fb = DrmFb::create(state.buffer.clone(), self.backend.get(), None); // will return attachment if present
                }

                if !drm_fb.valid() && evdi && drm_backend.dumb_allocator.valid() {
                    if !drm_backend.cpu_copy_fallback.get() {
                        backend.log(
                            BackendLogLevel::Debug,
                            &format!(
                                "drm: direct KMS import of primary buffer failed on {}, switching to dumb-buffer CPU copy",
                                drm_backend.gpu_name.get()
                            ),
                        );
                        drm_backend.cpu_copy_fallback.set(true);
                    }

                    let primary_renderer: Sp<DrmRenderer> = if drm_backend.primary.valid() {
                        drm_backend
                            .primary
                            .pin()
                            .renderer_state
                            .borrow()
                            .renderer
                            .clone()
                    } else {
                        Sp::null()
                    };
                    if !primary_renderer.valid() {
                        backend.log(
                            BackendLogLevel::Error,
                            "drm: evdi CPU copy requires a primary renderer",
                        );
                        return false;
                    }

                    let dumb =
                        hyperwm_utils::upcast!(drm_backend.dumb_allocator.get(), dyn IAllocator);
                    let new_mgpu_buffer = next_mgpu_buffer(dumb);
                    if !new_mgpu_buffer.valid() {
                        return false;
                    }

                    let blit_result = primary_renderer.blit(
                        state.buffer.clone(),
                        new_mgpu_buffer.clone(),
                        Sp::null(),
                        if (committed & OUTPUT_STATE_EXPLICIT_IN_FENCE) != 0 {
                            state.explicit_in_fence
                        } else {
                            -1
                        },
                    );
                    if !blit_result.success {
                        backend.log(
                            BackendLogLevel::Error,
                            "drm: evdi: primary blit into dumb buffer failed",
                        );
                        return false;
                    }

                    match blit_result.sync_fd {
                        Some(fence) if (committed & OUTPUT_STATE_EXPLICIT_IN_FENCE) != 0 => {
                            data.output_state.explicit_in_fence = fence.get();
                            blit_fence = Some(fence);
                        }
                        _ => data.output_state.explicit_in_fence = -1,
                    }

                    drm_fb = DrmFb::create(new_mgpu_buffer, self.backend.get(), None);
                }
            }

            if !drm_fb.valid() {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: Buffer failed to import to KMS",
                );
                return false;
            }

            if drm_fb.dead.get() {
                backend.log(BackendLogLevel::Error, "drm: KMS buffer is dead?!");
                return false;
            }

            data.main_fb = drm_fb;
        }

        // sometimes, our consumer could f up the swapchain format and change it without the state changing
        let mut format_mismatch = false;
        if data.main_fb.valid() {
            let params = data.main_fb.buffer.pin().dmabuf();
            if params.success && params.format != state.drm_format {
                // formats mismatch. Update the state format and roll with it
                backend.log(
                    BackendLogLevel::Warning,
                    &format!(
                        "drm: Formats mismatch in commit, buffer is {} but output is set to {}. Modesetting to {}",
                        fourcc_to_name(params.format),
                        fourcc_to_name(state.drm_format),
                        fourcc_to_name(params.format)
                    ),
                );
                data.output_state.drm_format = params.format;
                format_mismatch = true;
                // TODO: reject if tearing? We will miss a frame event!
                flags &= !DRM_MODE_PAGE_FLIP_ASYNC; // we cannot modeset with async pf
            }
        }

        if crtc.pending_cursor.valid() {
            data.cursor_fb = crtc.pending_cursor.get();
        } else if crtc.cursor.valid() {
            data.cursor_fb = crtc.cursor.pin().front.get();
        }

        if data.cursor_fb.valid() {
            // verify cursor format. This might be wrong on NVIDIA where linear buffers
            // fail to be created from gbm
            // TODO: add an API to detect this and request drm_dumb linear buffers. Or do something,
            // idk
            if data.cursor_fb.dead.get()
                || data.cursor_fb.buffer.pin().dmabuf().modifier == DRM_FORMAT_MOD_INVALID
            {
                backend_trace!(backend.log(
                    BackendLogLevel::Trace,
                    "drm: Dropping invalid buffer for cursor plane"
                ));
                data.cursor_fb = Sp::null();
            }
        }

        if (committed & OUTPUT_STATE_HDR) != 0 {
            data.hdr_metadata = Some(state.hdr_metadata);
        }

        data.blocking = blocking || format_mismatch;
        data.modeset = needs_reconfig || self.last_commit_no_buffer.get() || format_mismatch;
        data.flags = flags;
        data.test = only_test;
        data.enabled = state.enabled;
        data.committed = committed;
        if (committed & OUTPUT_STATE_DAMAGE) != 0 {
            data.damage = state.damage.copy();
        }
        if let Some(mode_info) = mode.mode_info {
            data.mode_info = mode_info;
        } else {
            data.calculate_mode(connector.clone());
        }

        // A modeset commit must carry a buffer sized for the new mode: the atomic path
        // derives the plane geometry from it (and legacy SetCrtc has the same requirement),
        // so drivers without plane scaling (e.g. virtio-gpu) reject stale-size buffers,
        // making larger modes unreachable.
        // If the consumer already reconfigured the swapchain to the new size, attach a fresh buffer from it.
        let mut acquired_modeset_buffer = false;
        let swapchain = self.output.swapchain.get();
        if data.modeset
            && data.main_fb.valid()
            && swapchain.valid()
            && data.main_fb.buffer.pin().buffer_base().size.get() != mode.pixel_size
            && swapchain.current_options().size == mode.pixel_size
        {
            let new_buf = swapchain.next(None);
            if new_buf.valid() {
                let new_fb = DrmFb::create(new_buf, self.backend.get(), None);
                if new_fb.valid() && !new_fb.dead.get() {
                    data.main_fb = new_fb;
                    acquired_modeset_buffer = true;
                } else {
                    swapchain.rollback();
                }
            }
        }

        // Re-send CTM when it changes, when preserving a non-identity CTM over a modeset,
        // or when we need one identity blob to clear unknown kernel state from before us.
        // Once a real CTM commit succeeds, ordinary identity modesets can skip the blob.
        if should_submit_ctm(&connector, state, data.modeset) {
            data.ctm = Some(state.ctm);
        }

        let mut ok = connector.commit_state(&mut data);

        // a buffer acquired only to validate/attempt the modeset isn't consumed by the
        // consumer: rewind the swapchain so the acquire cursor stays in sync with it.
        if acquired_modeset_buffer && (only_test || !ok) {
            swapchain.rollback();
        }

        if !ok && !data.modeset && !connector.commit_tainted.get() {
            // attempt to re-modeset, however, flip a tainted flag if the modesetting fails
            // to avoid doing this over and over.
            data.modeset = true;
            data.blocking = true;
            data.flags = if only_test {
                0
            } else {
                DRM_MODE_PAGE_FLIP_EVENT
            };
            ok = connector.commit_state(&mut data);

            if !ok {
                connector.commit_tainted.set(true);
            }
        }

        drop(blit_fence);

        if only_test || !ok {
            return ok;
        }

        self.output.events.commit.emit(());
        self.output.state.consume(&snapshot);

        self.last_commit_no_buffer.set(!data.main_fb.valid());
        self.output.needs_frame.set(false);

        if ok {
            connector.commit_tainted.set(false);
        }

        if (data.flags & DRM_MODE_PAGE_FLIP_ASYNC) != 0 {
            // for tearing commits, we will send presentation feedback instantly, and rotate
            // drm framebuffers to properly send backendRelease events.
            // the last FB should already be gone from KMS because it's been immediately replaced

            // no completion and no vsync, because tearing
            let flags = OUTPUT_PRESENT_HW_CLOCK | OUTPUT_PRESENT_ZEROCOPY;

            let presented = clock_gettime(ClockId::Monotonic);

            let refresh = connector.refresh.get();
            connector
                .output
                .pin()
                .output
                .events
                .present
                .emit(PresentEvent {
                    presented: drm_backend.session_active(),
                    when: Some(presented),
                    seq: 0, /* unknown sequence for tearing */
                    refresh: if refresh != 0 {
                        (1_000_000_000_000i64 / refresh as i64) as i32
                    } else {
                        0
                    },
                    flags,
                    commit_id: 0,
                });

            connector.on_present(true, true, None);
        }

        ok
    }

    pub fn commit_capabilities(&self) -> u32 {
        let Some(backend) = self.backend.try_pin() else {
            return 0;
        };
        if !backend.commit_thread.valid() || !backend.atomic.get() {
            return 0;
        }

        // queued commits only do direct imports, the evdi CPU copy goes through commitState
        if backend.cpu_copy_fallback.get() {
            return 0;
        }

        let connector = self.connector.get();
        let mut capabilities = OUTPUT_COMMIT_CAPABILITY_QUEUED | OUTPUT_COMMIT_CAPABILITY_TIMED;
        if connector.can_do_vrr.get() {
            capabilities |= OUTPUT_COMMIT_CAPABILITY_VRR;
        }
        if backend.drm_props.get().supports_async_commit {
            capabilities |= OUTPUT_COMMIT_CAPABILITY_TEARING;
        }
        if connector.crtc.valid() && connector.crtc.pin().cursor.valid() {
            capabilities |= OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR;
        }
        capabilities
    }

    pub fn commit_async(&self, options: &CommitOptions) -> CommitSubmission {
        let errno = |e: rustix::io::Errno| CommitSubmission {
            id: 0,
            error: e.raw_os_error(),
        };

        let capabilities = self.commit_capabilities();
        if (capabilities & OUTPUT_COMMIT_CAPABILITY_QUEUED) == 0 {
            return errno(rustix::io::Errno::NOTSUP);
        }
        if options.target_presentation.is_some()
            && (capabilities & OUTPUT_COMMIT_CAPABILITY_TIMED) == 0
        {
            return errno(rustix::io::Errno::NOTSUP);
        }
        if options.late_cursor && (capabilities & OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR) == 0 {
            return errno(rustix::io::Errno::NOTSUP);
        }

        let backend = self.backend.pin();
        let connector = self.connector.get();
        if !backend.session_active()
            || connector.status.get() != DRM_MODE_CONNECTED
            || connector.output.get() != self.self_.lock()
            || !connector.crtc.valid()
        {
            return errno(rustix::io::Errno::NODEV);
        }

        let snapshot = self.output.state.snapshot();
        if snapshot.error() != 0 {
            return CommitSubmission {
                id: 0,
                error: snapshot.error(),
            };
        }

        let state = snapshot.state();
        let committed = state.committed;
        const ASYNC_PROPERTIES: u32 = OUTPUT_STATE_BUFFER
            | OUTPUT_STATE_DAMAGE
            | OUTPUT_STATE_EXPLICIT_IN_FENCE
            | OUTPUT_STATE_CURSOR_POS;

        if (committed & OUTPUT_STATE_BUFFER) == 0
            || (committed & !ASYNC_PROPERTIES) != 0
            || snapshot.needs_reconfig()
            || self.last_commit_no_buffer.get()
        {
            return errno(rustix::io::Errno::NOTSUP);
        }
        if !state.buffer.valid() || !state.enabled || state.drm_format == DRM_FORMAT_INVALID {
            return errno(rustix::io::Errno::INVAL);
        }
        if state
            .buffer
            .buffer_base()
            .attachments
            .has::<DrmBufferUnimportable>()
        {
            return errno(if backend.driver.get() == BackendGpuDriver::Evdi {
                rustix::io::Errno::NOTSUP
            } else {
                rustix::io::Errno::INVAL
            });
        }
        if state.adaptive_sync && (capabilities & OUTPUT_COMMIT_CAPABILITY_VRR) == 0 {
            return errno(rustix::io::Errno::NOTSUP);
        }
        if state.presentation_mode == OutputPresentationMode::Immediate
            && (capabilities & OUTPUT_COMMIT_CAPABILITY_TEARING) == 0
        {
            return errno(rustix::io::Errno::NOTSUP);
        }
        if self.pending_async_commit.get() != 0 || connector.sched.frame_in_flight() {
            return errno(rustix::io::Errno::BUSY);
        }

        let mut data = DrmConnectorCommitData::default();
        let mut mgpu_fence = FileDescriptor::new();
        let mgpu_acquired = Cell::new(false);
        let mut requires_sync = false;
        let _rollback_mgpu = Defer(|| {
            if mgpu_acquired.get() {
                let swapchain = self.mgpu.borrow().swapchain.clone();
                if swapchain.valid() {
                    swapchain.rollback();
                }
            }
        });
        let mut acquired = false;
        let prepared = self.prepare_async_commit_data(
            &snapshot,
            &mut data,
            &mut mgpu_fence,
            &mut acquired,
            &mut requires_sync,
        );
        mgpu_acquired.set(acquired);
        if !prepared {
            return errno(if requires_sync {
                rustix::io::Errno::NOTSUP
            } else {
                rustix::io::Errno::INVAL
            });
        }

        let main_buffer: Sp<dyn IBuffer> = if data.main_fb.valid() {
            data.main_fb.buffer.lock()
        } else {
            Sp::null()
        };
        let attrs = if main_buffer.valid() {
            main_buffer.dmabuf()
        } else {
            DmabufAttrs::default()
        };
        if attrs.success && attrs.format != state.drm_format {
            return errno(rustix::io::Errno::NOTSUP);
        }

        let crtc = connector.crtc.get();
        if options.late_cursor && self.cursor_visible.get() && crtc.cursor.valid() {
            data.committed |= OUTPUT_STATE_CURSOR_POS;
        }

        let atomic_impl = dynamic_pointer_cast::<DrmAtomicImpl, _>(&backend.impl_.get());
        if atomic_impl.is_null() {
            return errno(rustix::io::Errno::NOTSUP);
        }

        let mut atomic_flags = 0u32;
        let Some(mut atomic_request) =
            atomic_impl.prepare_async(&connector, &mut data, &mut atomic_flags)
        else {
            return errno(rustix::io::Errno::INVAL);
        };

        let mut submission = DrmAsyncCommitSubmission {
            request: atomic_request.take_req(),
            request_failed: atomic_request.failed,
            ..Default::default()
        };

        let mut async_data = DrmAsyncCommitData::new(snapshot);
        async_data.output = self.self_.lock();
        async_data.connector = connector.clone();
        async_data.commit_data = data;
        async_data.request = Some(atomic_request);
        async_data.main_buffer = if async_data.commit_data.main_fb.valid() {
            async_data.commit_data.main_fb.buffer.lock()
        } else {
            Sp::null()
        };
        async_data.cursor_buffer = if async_data.commit_data.cursor_fb.valid() {
            async_data.commit_data.cursor_fb.buffer.lock()
        } else {
            Sp::null()
        };
        submission.flags = atomic_flags;
        submission.flip_id = backend.next_page_flip_id();
        async_data.tearing = (async_data.commit_data.flags & DRM_MODE_PAGE_FLIP_ASYNC) != 0;
        submission.late_cursor = options.late_cursor;
        async_data.mgpu_fence = mgpu_fence;
        async_data.mgpu_swapchain = if mgpu_acquired.get() {
            self.mgpu.borrow().swapchain.clone()
        } else {
            Sp::null()
        };
        async_data.mgpu_acquired = mgpu_acquired.replace(false);
        async_data.pin_buffers();

        if options.late_cursor && self.cursor_visible.get() && crtc.cursor.valid() {
            let cursor = crtc.cursor.get();
            submission.cursor_mailbox = self.cursor_mailbox.get();
            submission.cursor_plane_id = cursor.id.get();
            submission.cursor_x_prop = cursor.props.get().values.crtc_x;
            submission.cursor_y_prop = cursor.props.get().values.crtc_y;
            submission.cursor_hotspot = self.cursor_hotspot.get();
        }

        let flip_id = submission.flip_id;
        let mut request = Box::new(DrmCommitThreadRequest {
            owner_id: self.async_owner_id.get(),
            queue_key: crtc.id.get() as u64,
            target_presentation: options.target_presentation,
            ..Default::default()
        });
        if let Some(target) = options.target_presentation {
            request.submit_at = Some(target.saturating_sub(backend.commit_lead_time.get()));
        }
        request.data = Some(Box::new(submission));

        let commit_id = match backend.commit_thread.pin().enqueue(request) {
            Ok(id) => id,
            Err(_request) => {
                if let Some(failed_request) = async_data.request.as_mut() {
                    atomic_impl.finalize_async(
                        failed_request,
                        &connector,
                        &mut async_data.commit_data,
                        false,
                    );
                    async_data.rollback_mgpu();
                    async_data.release_pins();
                }
                return errno(rustix::io::Errno::CANCELED);
            }
        };
        let tearing = (async_data.commit_data.flags & DRM_MODE_PAGE_FLIP_ASYNC) != 0;
        backend
            .async_commits
            .borrow_mut()
            .insert(commit_id, async_data);
        crtc.arm_page_flip(
            connector.downgrade(),
            tearing,
            Some(flip_id),
            commit_id,
            false,
        );
        self.pending_async_commit.set(commit_id);
        connector.sched.on_frame_submitted();
        {
            let table = backend.async_commits.borrow(); // leaf: consume only updates the output state
            if let Some(entry) = table.get(&commit_id) {
                self.output.state.consume(&entry.snapshot);
            }
        }
        self.last_commit_no_buffer.set(false);
        self.output.needs_frame.set(false);

        self.async_commit_event_pending.set(true);
        backend
            .pending_async_commit_events
            .set(backend.pending_async_commit_events.get() + 1);
        let output = self.self_.get();
        let drm_backend = self.backend.get();
        backend.backend.pin().add_idle_event(make_idle_fn(move || {
            let output = output.lock();
            if output.valid()
                && let Some(drm_backend) = drm_backend.try_pin()
            {
                drm_backend.emit_async_commit_event(output);
            }
        }));

        CommitSubmission {
            id: commit_id,
            error: 0,
        }
    }
}

/// Borrows the blit's sync fd for `fcntl`.
fn sync_fd_borrow(fd: &FileDescriptor) -> std::os::fd::BorrowedFd<'_> {
    // SAFETY: `fd` is a valid descriptor owned by the blit result, which outlives the borrow.
    unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) }
}

impl DrmConnectorCommitData {
    pub fn calculate_mode(&mut self, connector: Sp<DrmConnector>) {
        if !connector.valid() {
            return;
        }

        let mode = state_mode(&self.output_state);
        let Some(mode) = mode.try_pin() else {
            connector
                .backend
                .pin()
                .log(BackendLogLevel::Error, "drm: no mode in calculateMode??");
            return;
        };

        let options = CvtOptions {
            red_blank_ver: CvtReducedBlankingVersion::None,
            h_pixels: mode.pixel_size.x as i32,
            v_lines: mode.pixel_size.y as i32,
            ip_freq_rqd: if mode.refresh_rate != 0 {
                mode.refresh_rate as f64 / 1000.0
            } else {
                60.0
            },
            ..Default::default()
        };

        let timing = di_cvt_compute(&options);

        let hsync_start = (mode.pixel_size.x as i32 as f64 + timing.h_front_porch) as u16;
        let vsync_start = (timing.v_lines_rnd + timing.v_front_porch) as u16;
        let hsync_end = (hsync_start as f64 + timing.h_sync) as u16;
        let vsync_end = (vsync_start as f64 + timing.v_sync) as u16;

        let mut mode_info = DrmModeModeInfo {
            clock: (timing.act_pixel_freq * 1000.0).round() as u32,
            hdisplay: mode.pixel_size.x as u16,
            hsync_start,
            hsync_end,
            htotal: (hsync_end as f64 + timing.h_back_porch) as u16,
            vdisplay: timing.v_lines_rnd as u16,
            vsync_start,
            vsync_end,
            vtotal: (vsync_end as f64 + timing.v_back_porch) as u16,
            vrefresh: timing.act_frame_rate.round() as u32,
            flags: DRM_MODE_FLAG_NHSYNC | DRM_MODE_FLAG_PVSYNC,
            ..Default::default()
        };
        let name = format!("{}x{}", mode.pixel_size.x as i32, mode.pixel_size.y as i32);
        // snprintf into the 32-byte name: at most 31 bytes and a NUL
        let len = name.len().min(mode_info.name.len() - 1);
        mode_info.name[..len].copy_from_slice(&name.as_bytes()[..len]);
        self.mode_info = mode_info;

        backend_trace!(connector.backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "drm: calculateMode: modeline dump: {} {} {} {} {} {} {} {} {} {} {}",
                self.mode_info.clock,
                self.mode_info.hdisplay,
                self.mode_info.hsync_start,
                self.mode_info.hsync_end,
                self.mode_info.htotal,
                self.mode_info.vdisplay,
                self.mode_info.vsync_start,
                self.mode_info.vsync_end,
                self.mode_info.vtotal,
                self.mode_info.vrefresh,
                self.mode_info.flags
            )
        ));
    }
}

/// HyperWM addition: read access to the private
/// asynchronous commit state of an output, for tests.
impl DrmOutput {
    /// `pending_async_commit`: the queued commit awaiting its flip (0: none).
    pub fn pending_async_commit_id(&self) -> u64 {
        self.pending_async_commit.get()
    }

    /// `async_owner_id`: the owner id of this output's queued commits.
    pub fn async_owner(&self) -> u64 {
        self.async_owner_id.get()
    }

    pub fn async_commit_event_is_pending(&self) -> bool {
        self.async_commit_event_pending.get()
    }
}

/// HyperWM addition (the commit lead time is private to the backend): the lead
/// time of timed commits, for tests that cannot rely on submitting within the
/// default 2 ms.
impl DrmBackend {
    /// `commit_lead_time`: how long before its target presentation a timed commit is submitted.
    pub fn commit_lead_time(&self) -> std::time::Duration {
        self.commit_lead_time.get()
    }

    /// Sets `commit_lead_time` for the commits queued from now on.
    pub fn set_commit_lead_time(&self, lead: std::time::Duration) {
        self.commit_lead_time.set(lead);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::process::Command;

    /// Set in the child process of `no_explicit_reads_mgpu_no_explicit_env`: the value `no_explicit()` must return.
    const CHILD_EXPECT: &str = "HYPERWM_TEST_NO_EXPLICIT_EXPECT";

    fn fence() -> FileDescriptor {
        let (read, _write) = rustix::pipe::pipe().unwrap();
        FileDescriptor::from(read)
    }

    #[test]
    fn mgpu_commit_keeps_the_blit_fence_of_an_explicitly_synced_commit() {
        let blit = fence();
        let raw = blit.get();
        let kept = mgpu_commit_in_fence(
            Some(blit),
            false,
            OUTPUT_STATE_BUFFER | OUTPUT_STATE_EXPLICIT_IN_FENCE,
        );
        assert_eq!(kept.map(|fd| fd.get()), Some(raw));
    }

    #[test]
    fn mgpu_commit_with_no_explicit_has_no_in_fence() {
        // the blit has a sync fd, explicit sync is not disabled, and the commit sets the explicit in-fence
        assert!(
            mgpu_commit_in_fence(
                Some(fence()),
                true,
                OUTPUT_STATE_BUFFER | OUTPUT_STATE_EXPLICIT_IN_FENCE
            )
            .is_none()
        );
        assert!(mgpu_commit_in_fence(Some(fence()), true, OUTPUT_STATE_BUFFER).is_none());
        assert!(mgpu_commit_in_fence(None, true, OUTPUT_STATE_EXPLICIT_IN_FENCE).is_none());
    }

    #[test]
    fn mgpu_commit_without_an_explicit_in_fence_falls_back_to_implicit_sync() {
        assert!(mgpu_commit_in_fence(Some(fence()), false, OUTPUT_STATE_BUFFER).is_none());
        assert!(
            mgpu_commit_in_fence(
                None,
                false,
                OUTPUT_STATE_BUFFER | OUTPUT_STATE_EXPLICIT_IN_FENCE
            )
            .is_none()
        );
    }

    #[test]
    fn queued_mgpu_commit_uses_the_blit_fence() {
        let blit = fence();
        assert_eq!(
            async_mgpu_fence(Some(&blit), false, true).map(FileDescriptor::get),
            Some(blit.get())
        );
    }

    #[test]
    fn queued_mgpu_commit_with_no_explicit_requires_sync() {
        // without a blit sync fd, with explicit sync disabled or unsupported, a sync is required
        let blit = fence();
        assert!(async_mgpu_fence(Some(&blit), true, true).is_none());
        assert!(async_mgpu_fence(Some(&blit), true, false).is_none());
        assert!(async_mgpu_fence(None, true, true).is_none());
    }

    #[test]
    fn queued_mgpu_commit_without_a_fence_or_explicit_sync_requires_sync() {
        let blit = fence();
        assert!(async_mgpu_fence(Some(&blit), false, false).is_none());
        assert!(async_mgpu_fence(None, false, true).is_none());
    }

    /// The body of the child processes of `no_explicit_reads_mgpu_no_explicit_env`; a no-op in a normal run.
    #[test]
    fn no_explicit_child() {
        let Some(expect) = std::env::var_os(CHILD_EXPECT) else {
            return;
        };
        assert_eq!(
            no_explicit(),
            expect == "1",
            "HYPERWM_MGPU_NO_EXPLICIT={:?}",
            std::env::var_os("HYPERWM_MGPU_NO_EXPLICIT")
        );
    }

    /// `HYPERWM_MGPU_NO_EXPLICIT`: only the value `1` enables it. Each value runs in its
    /// own process because the flag is read once per process.
    #[test]
    fn no_explicit_reads_mgpu_no_explicit_env() {
        let test_name = concat!(module_path!(), "::no_explicit_child");
        let test_name = test_name
            .split_once("::")
            .map_or(test_name, |(_, rest)| rest);
        for (value, expect) in [
            (Some("1"), true),
            (Some("0"), false),
            (Some("true"), false),
            (Some(""), false),
            (None, false),
        ] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([test_name, "--exact", "--test-threads=1"])
                .env(CHILD_EXPECT, if expect { "1" } else { "0" });
            match value {
                Some(value) => child.env("HYPERWM_MGPU_NO_EXPLICIT", value),
                None => child.env_remove("HYPERWM_MGPU_NO_EXPLICIT"),
            };
            let output = child.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "HYPERWM_MGPU_NO_EXPLICIT={value:?}: {stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                stdout.contains("1 passed"),
                "the child ran {test_name}: {stdout}"
            );
        }
    }
}
