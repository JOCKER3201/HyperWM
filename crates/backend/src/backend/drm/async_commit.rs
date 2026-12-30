// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The commit thread needs `Send` data, so the asynchronous commit data is split
// (docs/FOUNDATION.md 4.7): `DrmAsyncCommitSubmission` crosses to the thread (the
// atomic property list, flags, flip id, the late-cursor plane, its properties,
// hotspot and mailbox) and implements `submit`; `DrmAsyncCommitData` keeps the
// rest on the main thread (snapshot, commit data, the atomic request's blob
// bookkeeping, output, connector, buffers, mGPU swapchain and fence, pins) in the
// DRM backend's table keyed by commit id until the result returns. Flags, flip
// id, late cursor and cursor fields live in the submission; `tearing` stays
// here.
// `submit` adds the late cursor position to a copy of the property list, as the
// data is shared immutably with the thread.
// Dropping the data rolls back the mGPU state and releases the pins; the owner
// removes the data from its table before dropping it.

//! Asynchronous commits: the data a queued commit carries and the cursor
//! position mailbox read by the commit thread.

use std::os::fd::RawFd;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use hyperwm_drm::DrmModeAtomicReq;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Asp, Sp};
use hyperwm_utils::os::FileDescriptor;

use crate::allocator::swapchain::Swapchain;
use crate::backend::drm::commit_thread::{
    DrmCommitSubmitterResult, IDrmCommitSubmitter, IDrmCommitThreadData,
};
use crate::backend::drm::drm::{DrmConnector, DrmConnectorCommitData, DrmOutput};
use crate::backend::drm::impl_::atomic::{DrmAtomicRequest, add_raw, submit_atomic_request};
use crate::buffer::buffer::IBuffer;
use crate::output::output::Snapshot;

/// `DrmCursorPositionMailbox`: a seqlock for the latest cursor position.
#[derive(Default)]
pub struct DrmCursorPositionMailbox {
    sequence: AtomicU64,
    x: AtomicI64,
    y: AtomicI64,
}

impl DrmCursorPositionMailbox {
    pub fn store(&self, position: &Vector2D) {
        self.sequence.fetch_add(1, Ordering::AcqRel);
        self.x.store(position.x as i64, Ordering::Relaxed);
        self.y.store(position.y as i64, Ordering::Relaxed);
        self.sequence.fetch_add(1, Ordering::Release);
    }

    pub fn load(&self) -> Vector2D {
        loop {
            let before = self.sequence.load(Ordering::Acquire);
            if (before & 1) != 0 {
                std::thread::yield_now();
                continue;
            }

            let x = self.x.load(Ordering::Relaxed);
            let y = self.y.load(Ordering::Relaxed);
            let after = self.sequence.load(Ordering::Acquire);
            if before == after {
                return Vector2D::new(x as f64, y as f64);
            }
        }
    }
}

/// The part of `DrmAsyncCommitData` the commit thread submits.
pub struct DrmAsyncCommitSubmission {
    /// `request->req` (`None` when the request was empty).
    pub request: Option<DrmModeAtomicReq>,
    /// `request->failed`.
    pub request_failed: bool,
    pub cursor_mailbox: Asp<DrmCursorPositionMailbox>,
    pub flags: u32,
    pub flip_id: usize,
    pub cursor_plane_id: u32,
    pub cursor_x_prop: u32,
    pub cursor_y_prop: u32,
    pub cursor_hotspot: Vector2D,
    pub late_cursor: bool,
}

impl Default for DrmAsyncCommitSubmission {
    fn default() -> Self {
        Self {
            request: None,
            request_failed: false,
            cursor_mailbox: Asp::null(),
            flags: 0,
            flip_id: 0,
            cursor_plane_id: 0,
            cursor_x_prop: 0,
            cursor_y_prop: 0,
            cursor_hotspot: Vector2D::default(),
            late_cursor: false,
        }
    }
}

impl IDrmCommitThreadData for DrmAsyncCommitSubmission {}

impl DrmAsyncCommitSubmission {
    /// Submits the asynchronous commit on the commit thread.
    pub fn submit(&self, drm_fd: RawFd, commit_id: u64) -> DrmCommitSubmitterResult {
        let einval = DrmCommitSubmitterResult {
            submitted: false,
            error: rustix::io::Errno::INVAL.raw_os_error(),
        };

        let Some(request) = self.request.as_ref() else {
            return einval;
        };
        if commit_id == 0 || self.flip_id == 0 {
            return einval;
        }

        let mut late_request;
        let mut request = request;
        if self.late_cursor
            && self.cursor_mailbox.valid()
            && self.cursor_plane_id != 0
            && self.cursor_x_prop != 0
            && self.cursor_y_prop != 0
        {
            let position = self
                .cursor_mailbox
                .try_deref()
                .expect("valid mailbox")
                .load()
                - self.cursor_hotspot;
            late_request = request.clone();
            if !add_raw(
                &mut late_request,
                self.cursor_plane_id,
                self.cursor_x_prop,
                position.x as i64 as u64,
            ) || !add_raw(
                &mut late_request,
                self.cursor_plane_id,
                self.cursor_y_prop,
                position.y as i64 as u64,
            ) {
                return einval;
            }
            request = &late_request;
        }

        let result = submit_atomic_request(
            request,
            self.request_failed,
            drm_fd,
            self.flags,
            self.flip_id as u64,
        );
        DrmCommitSubmitterResult {
            submitted: result.submitted,
            error: result.error,
        }
    }
}

/// `DrmAsyncCommitData`: what stays on the main thread while a queued
/// commit is in flight.
pub struct DrmAsyncCommitData {
    pub snapshot: Box<Snapshot>,
    pub commit_data: DrmConnectorCommitData,
    pub request: Option<DrmAtomicRequest>,
    pub output: Sp<DrmOutput>,
    pub connector: Sp<DrmConnector>,
    pub main_buffer: Sp<dyn IBuffer>,
    pub cursor_buffer: Sp<dyn IBuffer>,
    pub mgpu_swapchain: Sp<Swapchain>,
    pub mgpu_fence: FileDescriptor,
    pub tearing: bool,
    pub main_pinned: bool,
    pub cursor_pinned: bool,
    pub mgpu_acquired: bool,
}

impl DrmAsyncCommitData {
    pub fn new(snapshot: Snapshot) -> DrmAsyncCommitData {
        DrmAsyncCommitData {
            snapshot: Box::new(snapshot),
            commit_data: DrmConnectorCommitData::default(),
            request: None,
            output: Sp::null(),
            connector: Sp::null(),
            main_buffer: Sp::null(),
            cursor_buffer: Sp::null(),
            mgpu_swapchain: Sp::null(),
            mgpu_fence: FileDescriptor::new(),
            tearing: false,
            main_pinned: false,
            cursor_pinned: false,
            mgpu_acquired: false,
        }
    }

    pub fn pin_buffers(&mut self) {
        if self.main_buffer.valid() && !self.main_pinned {
            self.main_buffer.backend_pin();
            self.main_pinned = true;
        }

        if self.cursor_buffer.valid()
            && self.cursor_buffer != self.main_buffer
            && !self.cursor_pinned
        {
            self.cursor_buffer.backend_pin();
            self.cursor_pinned = true;
        }
    }

    pub fn release_pins(&mut self) {
        if self.main_pinned && self.main_buffer.valid() {
            self.main_buffer.backend_unpin();
            self.main_pinned = false;
        }

        if self.cursor_pinned && self.cursor_buffer.valid() {
            self.cursor_buffer.backend_unpin();
            self.cursor_pinned = false;
        }
    }

    pub fn rollback_mgpu(&mut self) {
        if !self.mgpu_acquired || !self.mgpu_swapchain.valid() {
            return;
        }

        self.mgpu_swapchain.rollback();
        self.mgpu_acquired = false;
    }
}

impl Drop for DrmAsyncCommitData {
    fn drop(&mut self) {
        self.rollback_mgpu();
        self.release_pins();
    }
}

/// The DRM commit submitter.
struct DrmCommitSubmitter {
    drm_fd: RawFd,
}

impl IDrmCommitSubmitter for DrmCommitSubmitter {
    fn submit(
        &mut self,
        commit_id: u64,
        data: &dyn IDrmCommitThreadData,
    ) -> DrmCommitSubmitterResult {
        let Some(async_data) = data.downcast_ref::<DrmAsyncCommitSubmission>() else {
            return DrmCommitSubmitterResult {
                submitted: false,
                error: rustix::io::Errno::INVAL.raw_os_error(),
            };
        };

        async_data.submit(self.drm_fd, commit_id)
    }
}

pub fn make_drm_commit_submitter(drm_fd: RawFd) -> Option<Box<dyn IDrmCommitSubmitter>> {
    if drm_fd < 0 {
        return None;
    }

    Some(Box::new(DrmCommitSubmitter { drm_fd }))
}
