// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The atomic request is a plain struct with `&mut self` methods (it lives on the
// stack or in one owner, never shared); its destructor is `Drop`. The
// `drmModeAtomicReq` is an `Option<DrmModeAtomicReq>` that `take_req` moves out
// for the commit thread (docs/FOUNDATION.md 4.7); `submit_async` on the moved
// request is `submit_atomic_request`.
// `prepare_async` returns `Option<DrmAtomicRequest>`.
// `commit_blob`/`rollback_blob` take the current value and return the new one, so
// no `Mut` borrow is held across the ioctl.
// `OUT_FENCE_PTR` is the address of `data.output_state.explicit_out_fence`, which
// outlives the synchronous commit that writes it (queued commits never carry it:
// `commit_async` rejects EXPLICIT_OUT_FENCE).

//! Atomic modesetting.

use std::os::fd::RawFd;

use hyperwm_drm::{
    DRM_MODE_ATOMIC_ALLOW_MODESET, DRM_MODE_ATOMIC_FLAGS, DRM_MODE_ATOMIC_NONBLOCK,
    DRM_MODE_ATOMIC_TEST_ONLY, DRM_MODE_LINK_STATUS_GOOD, DRM_MODE_PAGE_FLIP_ASYNC,
    DRM_MODE_PAGE_FLIP_EVENT, DrmColorCtm, DrmColorLut, DrmModeAtomicReq, DrmModeRect,
    drm_mode_atomic_add_property, drm_mode_atomic_alloc, drm_mode_atomic_commit,
    drm_mode_create_property_blob, drm_mode_destroy_property_blob, slice_bytes, struct_bytes,
};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Wp};

use crate::backend::backend::{BackendGpuDriver, BackendLogLevel};
use crate::backend::drm::drm::{
    DrmBackend, DrmConnector, DrmConnectorCommitData, DrmFb, DrmPlane, IDrmImplementation,
};
use crate::backend::drm::impl_::{errno_of, fd_or_ebadf, state_mode, strerror};
use crate::backend_trace;
use crate::output::output::{
    OUTPUT_STATE_CURSOR_POS, OUTPUT_STATE_CURSOR_SHAPE, OUTPUT_STATE_DAMAGE,
    OUTPUT_STATE_DEGAMMA_LUT, OUTPUT_STATE_EXPLICIT_IN_FENCE, OUTPUT_STATE_EXPLICIT_OUT_FENCE,
    OUTPUT_STATE_GAMMA_LUT, OUTPUT_STATE_HDR, OutputColorRange, ScheduleFrameReason,
};

/// The DRM atomic implementation.
pub struct DrmAtomicImpl {
    pub(crate) backend: Wp<DrmBackend>,
}

impl Object for DrmAtomicImpl {}
hyperwm_utils::impl_castable!(DrmAtomicImpl: dyn IDrmImplementation);

/// The async result of the DRM atomic request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmAtomicAsyncResult {
    pub submitted: bool,
    pub error: i32,
}

/// The DRM atomic request.
pub struct DrmAtomicRequest {
    pub failed: bool,
    backend: Wp<DrmBackend>,
    req: Option<DrmModeAtomicReq>,
    conn: Sp<DrmConnector>,
    /// mode blobs minted by restateConnectors, owned by this request
    borrowed_mode_blobs: Vec<u32>,
}

impl DrmAtomicRequest {
    pub fn new(backend: Wp<DrmBackend>) -> DrmAtomicRequest {
        DrmAtomicRequest {
            failed: false,
            backend,
            req: Some(drm_mode_atomic_alloc()),
            conn: Sp::null(),
            borrowed_mode_blobs: Vec::new(),
        }
    }

    /// HyperWM: moves the property list out for the commit thread (the
    /// request keeps its blob bookkeeping for `apply`/`rollback`).
    pub(crate) fn take_req(&mut self) -> Option<DrmModeAtomicReq> {
        self.req.take()
    }

    /// The property list (tests and the commit thread's copy).
    pub fn req(&self) -> Option<&DrmModeAtomicReq> {
        self.req.as_ref()
    }

    /// Restates every other enabled head at its current mode, so the kernel re-runs
    /// its global modeset check across all of them instead of only ours.
    ///
    /// Drivers that allocate display bandwidth or head resources globally (nvidia,
    /// and i915 via intel_bw_atomic_check) can reject a modeset that touches a single
    /// connector while the other heads stay pinned in their existing configuration,
    /// even when the very same end state commits fine if every head is modeset at
    /// once. That is how a 4K@240 DSC mode ends up EINVAL next to two 1080p heads
    /// while weston, which configures all outputs in one go, gets it. (see #7912)
    ///
    /// A fresh blob is required: handing the kernel the same blob id it already holds
    /// leaves mode_changed clear, so the driver never redoes the allocation.
    /// Returns false if there was nothing to restate.
    pub fn restate_connectors(&mut self, self_: &Sp<DrmConnector>) -> bool {
        if self.failed {
            return false;
        }

        let mut any = false;

        let backend = self.backend.pin();
        for c in backend.connectors.snapshot() {
            if c == *self_ || !c.crtc.valid() || !c.output.valid() {
                continue;
            }

            if !c.output.pin().enabled_state.get() {
                continue;
            }

            // getCurrentMode returns an owned copy, so there is nothing to free.
            let Some(mode) = c.get_current_mode() else {
                continue;
            };

            let blob = match fd_or_ebadf(backend.gpu.pin().fd.get())
                .and_then(|fd| drm_mode_create_property_blob(fd, struct_bytes(&mode)))
            {
                Ok(blob) => blob,
                Err(_) => {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!(
                            "atomic drm request: failed to blob mode for {} while restating heads",
                            c.sz_name.get()
                        ),
                    );
                    continue;
                }
            };

            self.borrowed_mode_blobs.push(blob);

            backend_trace!(backend.log(
                BackendLogLevel::Trace,
                &format!(
                    "atomic drm request: restating head {} with blob {}",
                    c.sz_name.get(),
                    blob
                )
            ));

            let crtc = c.crtc.get();
            let crtc_props = crtc.props.get();
            self.add(crtc.id.get(), crtc_props.values.mode_id, blob as u64);
            self.add(crtc.id.get(), crtc_props.values.active, 1);
            self.add(
                c.id.get(),
                c.props.get().values.crtc_id,
                crtc.id.get() as u64,
            );

            // A head that has not scanned out yet has no buffer to restate; its
            // existing plane state carries over untouched, which is what we want.
            let primary = crtc.primary.get();
            if primary.valid() && primary.front.valid() {
                // planeProps reads per-connector state off `conn`, so point it at the
                // head we are restating rather than ours.
                let saved = std::mem::replace(&mut self.conn, c.clone());
                let color_range = c.atomic.borrow().color_range;
                self.plane_props(
                    &primary,
                    &primary.front.get(),
                    crtc.id.get(),
                    Vector2D::default(),
                    color_range,
                );
                self.conn = saved;
            }

            any = true;
        }

        any && !self.failed
    }

    pub fn add(&mut self, id: u32, prop: u32, val: u64) {
        if self.failed {
            return;
        }

        backend_trace!(self.backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "atomic drm request: adding id {} prop {} with value {}",
                id, prop, val
            )
        ));

        if id == 0 || prop == 0 {
            self.backend.pin().log(
                BackendLogLevel::Error,
                "atomic drm request: failed to add prop: id / prop == 0",
            );
            return;
        }

        let added = match self.req.as_mut() {
            Some(req) => drm_mode_atomic_add_property(req, id, prop, val).is_ok(),
            None => false,
        };
        if !added {
            self.backend.pin().log(
                BackendLogLevel::Error,
                "atomic drm request: failed to add prop",
            );
            self.failed = true;
        }
    }

    pub fn add_raw(&mut self, id: u32, prop: u32, val: u64) -> bool {
        match self.req.as_mut() {
            Some(req) => add_raw(req, id, prop, val),
            None => false,
        }
    }

    pub fn submit_async(&self, drm_fd: RawFd, flags: u32, commit_id: u64) -> DrmAtomicAsyncResult {
        match self.req.as_ref() {
            Some(req) => submit_atomic_request(req, self.failed, drm_fd, flags, commit_id),
            None => DrmAtomicAsyncResult {
                submitted: false,
                error: rustix::io::Errno::INVAL.raw_os_error(),
            },
        }
    }

    pub fn plane_props(
        &mut self,
        plane: &Sp<DrmPlane>,
        fb: &Sp<DrmFb>,
        crtc: u32,
        pos: Vector2D,
        color_range: OutputColorRange,
    ) {
        if self.failed {
            return;
        }

        let pp = plane.props.get().values;
        let plane_id = plane.id.get();

        if !fb.valid() || crtc == 0 {
            // Disable the plane
            backend_trace!(self.backend.pin().log(
                BackendLogLevel::Trace,
                &format!("atomic planeProps: disabling plane {}", plane_id)
            ));
            self.add(plane_id, pp.fb_id, 0);
            self.add(plane_id, pp.crtc_id, 0);
            self.add(plane_id, pp.crtc_x, pos.x as i64 as u64);
            self.add(plane_id, pp.crtc_y, pos.y as i64 as u64);
            return;
        }

        backend_trace!(self.backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "atomic planeProps: prop blobs: src_x {}, src_y {}, src_w {}, src_h {}, crtc_w {}, crtc_h {}, fb_id {}, crtc_id {}",
                pp.src_x, pp.src_y, pp.src_w, pp.src_h, pp.crtc_w, pp.crtc_h, pp.fb_id, pp.crtc_id
            )
        ));

        let size = fb.buffer.pin().buffer_base().size.get();

        // src_ are 16.16 fixed point (lol)
        self.add(plane_id, pp.src_x, 0);
        self.add(plane_id, pp.src_y, 0);
        self.add(plane_id, pp.src_w, (size.x as u64) << 16);
        self.add(plane_id, pp.src_h, (size.y as u64) << 16);
        self.add(plane_id, pp.crtc_w, size.x as u32 as u64);
        self.add(plane_id, pp.crtc_h, size.y as u32 as u64);
        self.add(plane_id, pp.fb_id, fb.id.get() as u64);
        self.add(plane_id, pp.crtc_id, crtc as u64);

        if pp.color_range != 0 {
            let cr = plane.color_range.get().values;
            let range_val: Option<u32> = match color_range {
                OutputColorRange::Full => Some(cr.full_ycbcr),
                OutputColorRange::Limited => Some(cr.limited_ycbcr),
                OutputColorRange::Auto => {
                    // https://github.com/NVIDIA/open-gpu-kernel-modules/discussions/1105
                    if self.backend.pin().gpu_driver() == BackendGpuDriver::Nvidia {
                        Some(cr.full_ycbcr)
                    } else {
                        None
                    }
                }
            };
            if let Some(range_val) = range_val {
                self.add(plane_id, pp.color_range, range_val as u64);
            }
        }

        self.plane_props_pos(plane, pos);
    }

    pub fn plane_props_pos(&mut self, plane: &Sp<DrmPlane>, pos: Vector2D) {
        if self.failed {
            return;
        }

        let pp = plane.props.get().values;

        backend_trace!(self.backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "atomic planeProps: pos blobs: crtc_x {}, crtc_y {}",
                pp.crtc_x, pp.crtc_y
            )
        ));

        self.add(plane.id.get(), pp.crtc_x, pos.x as i64 as u64);
        self.add(plane.id.get(), pp.crtc_y, pos.y as i64 as u64);
    }

    pub fn set_connector(&mut self, connector: Sp<DrmConnector>) {
        self.conn = connector;
    }

    pub fn add_connector(
        &mut self,
        connector: &Sp<DrmConnector>,
        data: &mut DrmConnectorCommitData,
    ) {
        let enable = data.enabled && data.main_fb.valid();
        let crtc = connector.crtc.get();
        let crtc_props = crtc.props.get().values;
        let conn_props = connector.props.get().values;
        let crtc_id = crtc.id.get();
        let conn_id = connector.id.get();

        backend_trace!(self.backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "atomic addConnector blobs: mode_id {}, active {}, crtc_id {}, link_status {}, content_type {}",
                crtc_props.mode_id, crtc_props.active, conn_props.crtc_id, conn_props.link_status, conn_props.content_type
            )
        ));

        backend_trace!(self.backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "atomic addConnector values: CRTC {}, mode {}",
                if enable { crtc_id } else { 0 },
                data.atomic.mode_blob
            )
        ));

        self.conn = connector.clone();

        // page-flips that don't change connector state must avoid touching connector_state
        // entirely, otherwise the kernel runs drm_atomic_helper_check_modeset every frame and
        // some displays (samsung HDMI TVs in particular) renegotiate the avi infoframe,
        // causing per-frame blanking. cache the last-applied values and only emit on a
        // modeset, on the first commit, or when a value actually changes. (see #265)
        let cached = connector.atomic.get();
        let force_conn_props = data.modeset || !cached.props_cached;
        let new_crtc_id = if enable { crtc_id } else { 0 };
        let mut new_max_bpc = 0u64;
        let mut new_colorspace = 0u64;
        let mut new_content_type = 0u16;
        let mut max_bpc_emitted = false;

        if enable {
            let current_mode = connector.get_current_mode();
            let mut mode_differs = true;
            if let Some(current_mode) = current_mode {
                mode_differs = struct_bytes(&current_mode) != struct_bytes(&data.mode_info);
            }

            if mode_differs {
                self.add_connector_modeset(connector, data);
            }

            // Setup HDR
            let bounds = connector.max_bpc_bounds.get();
            if conn_props.max_bpc != 0
                && bounds[0] != 0
                && bounds[1] != 0
                && !connector.max_bpc_failed.get()
            {
                // max_bpc should not follow the scanout buffer format, and should instead always follow what we set in monitor specific configs.
                // even when in DS, we should not change the max_bpc to 8, as this will cause a modeset / flicker when going in / out of DS.
                let wanted: u64 = if data.output_state.max_bpc != 0 {
                    data.output_state.max_bpc as u64
                } else {
                    bounds[1]
                };
                // clamp
                new_max_bpc = if wanted < bounds[0] {
                    bounds[0]
                } else if bounds[1] < wanted {
                    bounds[1]
                } else {
                    wanted
                };
                if force_conn_props || cached.max_bpc != new_max_bpc {
                    self.add(conn_id, conn_props.max_bpc, new_max_bpc);
                    max_bpc_emitted = true;
                }
            }

            let colorspace = connector.colorspace.get().values;
            if conn_props.colorspace != 0 && colorspace.bt2020_rgb != 0 {
                new_colorspace = if data.output_state.wide_color_gamut {
                    colorspace.bt2020_rgb as u64
                } else {
                    colorspace.default as u64
                };
                if force_conn_props || cached.colorspace != new_colorspace {
                    self.add(conn_id, conn_props.colorspace, new_colorspace);
                }
            }

            if conn_props.hdr_output_metadata != 0 && data.atomic.hdrd {
                self.add(
                    conn_id,
                    conn_props.hdr_output_metadata,
                    data.atomic.hdr_blob as u64,
                );
            }
        } else {
            self.add_connector_modeset(connector, data);
        }

        self.add_connector_cursor(connector, data);

        if force_conn_props || cached.crtc_id != new_crtc_id {
            self.add(conn_id, conn_props.crtc_id, new_crtc_id as u64);
        }

        if enable && conn_props.content_type != 0 {
            new_content_type = data.output_state.content_type;
            if force_conn_props || cached.content_type != new_content_type {
                self.add(conn_id, conn_props.content_type, new_content_type as u64);
            }
        }

        data.atomic.max_bpc = new_max_bpc;
        data.atomic.max_bpc_emitted = max_bpc_emitted;
        data.atomic.colorspace = new_colorspace;
        data.atomic.content_type = new_content_type;
        data.atomic.crtc_id = new_crtc_id;

        self.add(crtc_id, crtc_props.active, enable as u64);

        let primary = crtc.primary.get();
        if enable {
            let output = connector.output.get();
            if output.output.supports_explicit.get()
                && (data.committed & OUTPUT_STATE_EXPLICIT_OUT_FENCE) != 0
            {
                let out_fence = std::ptr::addr_of_mut!(data.output_state.explicit_out_fence);
                self.add(crtc_id, crtc_props.out_fence_ptr, out_fence as usize as u64);
            }

            if crtc_props.gamma_lut != 0 && data.atomic.gammad {
                self.add(crtc_id, crtc_props.gamma_lut, data.atomic.gamma_lut as u64);
            }

            if crtc_props.degamma_lut != 0 && data.atomic.degammad {
                self.add(
                    crtc_id,
                    crtc_props.degamma_lut,
                    data.atomic.degamma_lut as u64,
                );
            }

            if crtc_props.ctm != 0 && data.atomic.ctmd {
                self.add(crtc_id, crtc_props.ctm, data.atomic.ctm_blob as u64);
            }

            if crtc_props.vrr_enabled != 0 {
                self.add(
                    crtc_id,
                    crtc_props.vrr_enabled,
                    data.output_state.adaptive_sync as u64,
                );
            }

            self.plane_props(
                &primary,
                &data.main_fb,
                crtc_id,
                Vector2D::default(),
                data.output_state.color_range,
            );

            let primary_props = primary.props.get().values;
            if output.output.supports_explicit.get()
                && (data.committed & OUTPUT_STATE_EXPLICIT_IN_FENCE) != 0
                && data.output_state.explicit_in_fence >= 0
            {
                self.add(
                    primary.id.get(),
                    primary_props.in_fence_fd,
                    data.output_state.explicit_in_fence as u64,
                );
            }

            if primary_props.fb_damage_clips != 0 {
                self.add(
                    primary.id.get(),
                    primary_props.fb_damage_clips,
                    data.atomic.fb_damage as u64,
                );
            }
        } else {
            self.plane_props(
                &primary,
                &Sp::null(),
                0,
                Vector2D::default(),
                OutputColorRange::Auto,
            );
        }
    }

    pub fn add_connector_modeset(
        &mut self,
        connector: &Sp<DrmConnector>,
        data: &mut DrmConnectorCommitData,
    ) {
        if !data.modeset {
            return;
        }

        let enable = data.enabled && data.main_fb.valid();

        data.atomic.blobbed = true;

        let crtc = connector.crtc.get();
        let crtc_props = crtc.props.get().values;
        if enable {
            self.add(
                crtc.id.get(),
                crtc_props.mode_id,
                data.atomic.mode_blob as u64,
            );
            let link_status = connector.props.get().values.link_status;
            if link_status != 0 {
                self.add(
                    connector.id.get(),
                    link_status,
                    DRM_MODE_LINK_STATUS_GOOD as u64,
                );
            }
        } else {
            self.add(
                crtc.id.get(),
                crtc_props.mode_id,
                data.atomic.mode_blob as u64,
            );
        }
    }

    pub fn add_connector_cursor(
        &mut self,
        connector: &Sp<DrmConnector>,
        data: &mut DrmConnectorCommitData,
    ) {
        let crtc = connector.crtc.get();
        let cursor = crtc.cursor.get();
        if !cursor.valid() {
            return;
        }

        let enable = data.enabled && data.main_fb.valid();

        if enable {
            if (data.committed & OUTPUT_STATE_CURSOR_SHAPE) != 0
                || (data.committed & OUTPUT_STATE_CURSOR_POS) != 0
            {
                backend_trace!(self.backend.pin().log(
                    BackendLogLevel::Trace,
                    if (data.committed & OUTPUT_STATE_CURSOR_SHAPE) != 0 {
                        "atomic addConnector cursor shape"
                    } else {
                        "atomic addConnector cursor pos"
                    }
                ));
                if (data.committed & OUTPUT_STATE_CURSOR_SHAPE) != 0 {
                    if !data.cursor_visible {
                        self.plane_props(
                            &cursor,
                            &Sp::null(),
                            0,
                            Vector2D::default(),
                            OutputColorRange::Auto,
                        );
                    } else {
                        self.plane_props(
                            &cursor,
                            &data.cursor_fb,
                            crtc.id.get(),
                            data.cursor_pos - data.cursor_hotspot,
                            OutputColorRange::Auto,
                        );
                    }
                } else if data.cursor_visible {
                    self.plane_props_pos(&cursor, data.cursor_pos - data.cursor_hotspot);
                }
            }
        } else {
            self.plane_props(
                &cursor,
                &Sp::null(),
                0,
                Vector2D::default(),
                OutputColorRange::Auto,
            );
        }
    }

    pub fn commit(&mut self, flagssss: u32) -> bool {
        let flags_to_str = |flags: u32| -> String {
            let mut result = String::new();
            if (flags & DRM_MODE_ATOMIC_ALLOW_MODESET) != 0 {
                result.push_str("ATOMIC_ALLOW_MODESET ");
            }
            if (flags & DRM_MODE_ATOMIC_NONBLOCK) != 0 {
                result.push_str("ATOMIC_NONBLOCK ");
            }
            if (flags & DRM_MODE_ATOMIC_TEST_ONLY) != 0 {
                result.push_str("ATOMIC_TEST_ONLY ");
            }
            if (flags & DRM_MODE_PAGE_FLIP_EVENT) != 0 {
                result.push_str("PAGE_FLIP_EVENT ");
            }
            if (flags & DRM_MODE_PAGE_FLIP_ASYNC) != 0 {
                result.push_str("PAGE_FLIP_ASYNC ");
            }
            if (flags & !DRM_MODE_ATOMIC_FLAGS) != 0 {
                result.push_str(" + invalid...");
            }
            result
        };

        let level = if (flagssss & DRM_MODE_ATOMIC_TEST_ONLY) != 0 {
            BackendLogLevel::Debug
        } else {
            BackendLogLevel::Error
        };

        if self.failed {
            self.backend.pin().log(
                level,
                "atomic drm request: failed to commit, failed flag set to true",
            );
            return false;
        }

        // a test never flips.
        let wants_flip = self.conn.valid()
            && self.conn.crtc.valid()
            && (flagssss & DRM_MODE_PAGE_FLIP_EVENT) != 0
            && (flagssss & DRM_MODE_ATOMIC_TEST_ONLY) == 0;
        let flip_id = if wants_flip {
            self.conn.crtc.pin().arm_page_flip(
                self.conn.downgrade(),
                (flagssss & DRM_MODE_PAGE_FLIP_ASYNC) != 0,
                None,
                0,
                true,
            )
        } else {
            0usize
        };

        let backend = self.backend.pin();
        let ret = match self.req.as_ref() {
            Some(req) => fd_or_ebadf(backend.gpu.pin().fd.get())
                .and_then(|fd| drm_mode_atomic_commit(fd, req, flagssss, flip_id as u64)),
            None => Err(std::io::Error::from_raw_os_error(
                rustix::io::Errno::INVAL.raw_os_error(),
            )),
        };
        if let Err(err) = ret {
            backend.log(
                level,
                &format!(
                    "atomic drm request: failed to commit: {}, flags: {}",
                    strerror(&err),
                    flags_to_str(flagssss)
                ),
            );

            if wants_flip {
                self.conn.crtc.pin().disarm_page_flip();
            }

            return false;
        }

        if wants_flip {
            self.conn.sched.on_frame_submitted();
        }

        true
    }

    fn destroy_blob(&self, id: u32) {
        if id == 0 {
            return;
        }

        let backend = self.backend.pin();
        if fd_or_ebadf(backend.gpu.pin().fd.get())
            .and_then(|fd| drm_mode_destroy_property_blob(fd, id))
            .is_err()
        {
            backend.log(
                BackendLogLevel::Error,
                "atomic drm request: failed to destroy a blob",
            );
        }
    }

    /// Commits `next` over `current`: returns the new value of `current`.
    fn commit_blob(&self, current: u32, next: u32) -> u32 {
        if current == next {
            return current;
        }
        self.destroy_blob(current);
        next
    }

    fn rollback_blob(&self, current: u32, next: u32) {
        if current == next {
            return;
        }
        self.destroy_blob(next);
    }

    pub fn rollback(&mut self, data: &mut DrmConnectorCommitData) {
        if !self.conn.valid() {
            return;
        }

        let crtc = self.conn.crtc.get();
        crtc.atomic.borrow_mut().own_mode_id = true;
        let current = crtc.atomic.get();
        if data.atomic.blobbed {
            self.rollback_blob(current.mode_id, data.atomic.mode_blob);
        }
        self.rollback_blob(current.gamma_lut, data.atomic.gamma_lut);
        self.rollback_blob(current.ctm, data.atomic.ctm_blob);
        self.rollback_blob(current.hdr, data.atomic.hdr_blob);
        self.destroy_blob(data.atomic.fb_damage);
    }

    pub fn apply(&mut self, data: &mut DrmConnectorCommitData) {
        if !self.conn.valid() {
            return;
        }

        let crtc = self.conn.crtc.get();
        if !crtc.atomic.borrow().own_mode_id {
            crtc.atomic.borrow_mut().mode_id = 0;
        }

        crtc.atomic.borrow_mut().own_mode_id = true;
        if data.atomic.blobbed {
            let current = crtc.atomic.borrow().mode_id;
            let next = self.commit_blob(current, data.atomic.mode_blob);
            crtc.atomic.borrow_mut().mode_id = next;
        }
        let current = crtc.atomic.borrow().gamma_lut;
        let next = self.commit_blob(current, data.atomic.gamma_lut);
        crtc.atomic.borrow_mut().gamma_lut = next;
        let current = crtc.atomic.borrow().ctm;
        let next = self.commit_blob(current, data.atomic.ctm_blob);
        crtc.atomic.borrow_mut().ctm = next;
        let current = crtc.atomic.borrow().hdr;
        let next = self.commit_blob(current, data.atomic.hdr_blob);
        crtc.atomic.borrow_mut().hdr = next;
        self.destroy_blob(data.atomic.fb_damage);
    }
}

impl Drop for DrmAtomicRequest {
    fn drop(&mut self) {
        // drmModeAtomicFree: dropping the request frees it.
        self.req = None;
        for blob in std::mem::take(&mut self.borrowed_mode_blobs) {
            self.destroy_blob(blob);
        }
    }
}

/// `DrmAtomicRequest::add_raw` on a property list.
pub(crate) fn add_raw(req: &mut DrmModeAtomicReq, id: u32, prop: u32, val: u64) -> bool {
    if id == 0 || prop == 0 {
        return false;
    }

    drm_mode_atomic_add_property(req, id, prop, val).is_ok()
}

/// `DrmAtomicRequest::submit_async` on a property list (the commit thread's
/// side of a queued commit).
pub(crate) fn submit_atomic_request(
    req: &DrmModeAtomicReq,
    failed: bool,
    drm_fd: RawFd,
    flags: u32,
    commit_id: u64,
) -> DrmAtomicAsyncResult {
    if failed || drm_fd < 0 || commit_id == 0 {
        return DrmAtomicAsyncResult {
            submitted: false,
            error: rustix::io::Errno::INVAL.raw_os_error(),
        };
    }

    let ret = fd_or_ebadf(drm_fd).and_then(|fd| drm_mode_atomic_commit(fd, req, flags, commit_id));
    if let Err(err) = ret {
        return DrmAtomicAsyncResult {
            submitted: false,
            error: errno_of(&err),
        };
    }

    DrmAtomicAsyncResult {
        submitted: true,
        error: 0,
    }
}

/// `double_to_s3132_fixed`: a CTM coefficient in sign-magnitude S31.32.
pub(crate) fn double_to_s3132_fixed(val: f64) -> u64 {
    let result = (val.abs() * (1u64 << 32) as f64) as u64;
    if val < 0.0 {
        return result | (1u64 << 63);
    }
    result
}

impl DrmAtomicImpl {
    pub fn new(backend: Sp<DrmBackend>) -> DrmAtomicImpl {
        DrmAtomicImpl {
            backend: backend.downgrade(),
        }
    }

    pub fn prepare_async(
        &self,
        connector: &Sp<DrmConnector>,
        data: &mut DrmConnectorCommitData,
        flags: &mut u32,
    ) -> Option<DrmAtomicRequest> {
        if !self.prepare_connector(connector, data) {
            return None;
        }

        let mut request = DrmAtomicRequest::new(self.backend.clone());
        request.add_connector(connector, data);

        *flags = data.flags | DRM_MODE_ATOMIC_NONBLOCK;
        if request.failed {
            request.rollback(data);
            return None;
        }

        Some(request)
    }

    pub fn finalize_async(
        &self,
        request: &mut DrmAtomicRequest,
        connector: &Sp<DrmConnector>,
        data: &mut DrmConnectorCommitData,
        success: bool,
    ) {
        if !success {
            request.rollback(data);
            return;
        }

        request.apply(data);
        {
            let mut atomic = connector.atomic.borrow_mut();
            atomic.max_bpc = data.atomic.max_bpc;
            atomic.colorspace = data.atomic.colorspace;
            atomic.content_type = data.atomic.content_type;
            atomic.crtc_id = data.atomic.crtc_id;
            atomic.props_cached = true;
            atomic.color_range = data.output_state.color_range;
            atomic.vrr_enabled = data.output_state.adaptive_sync;
        }
        connector
            .output
            .pin()
            .output
            .vrr_active
            .set(data.output_state.adaptive_sync);
        if data.atomic.ctmd {
            connector.crtc.pin().atomic.borrow_mut().ctm_state_known = true;
        }
    }

    fn prepare_connector(
        &self,
        connector: &Sp<DrmConnector>,
        data: &mut DrmConnectorCommitData,
    ) -> bool {
        let enable = data.enabled;
        let mode = state_mode(&data.output_state);
        let backend = connector.backend.pin();
        let gpu_fd = backend.gpu.pin().fd.get();
        let crtc = connector.crtc.get();
        let crtc_props = crtc.props.get().values;

        if data.modeset {
            if !enable {
                data.atomic.mode_blob = 0;
            } else {
                match fd_or_ebadf(gpu_fd)
                    .and_then(|fd| drm_mode_create_property_blob(fd, struct_bytes(&data.mode_info)))
                {
                    Ok(blob) => data.atomic.mode_blob = blob,
                    Err(_) => {
                        backend.backend.pin().log(
                            BackendLogLevel::Error,
                            "atomic drm: failed to create a modeset blob",
                        );
                        return false;
                    }
                }

                backend_trace!(backend.log(
                    BackendLogLevel::Trace,
                    &format!(
                        "Connector blob id {}: clock {}, {}x{}, vrefresh {}, name: {}",
                        data.atomic.mode_blob,
                        data.mode_info.clock,
                        data.mode_info.hdisplay,
                        data.mode_info.vdisplay,
                        data.mode_info.vrefresh,
                        data.mode_info.name()
                    )
                ));
            }
        }

        let prepare_gamma_blob = |prop: u32, gamma_lut: &[u16], blob_id: &mut u32| -> bool {
            if prop == 0 {
                // TODO: allow this with legacy gamma, perhaps.
                backend.backend.pin().log(
                    BackendLogLevel::Error,
                    "atomic drm: failed to commit gamma: no gamma_lut prop",
                );
            } else if gamma_lut.is_empty() {
                *blob_id = 0;
                return true;
            } else {
                let mut lut = vec![DrmColorLut::default(); gamma_lut.len() / 3]; // [r,g,b]+

                for (i, entry) in lut.iter_mut().enumerate() {
                    entry.red = gamma_lut[i * 3];
                    entry.green = gamma_lut[i * 3 + 1];
                    entry.blue = gamma_lut[i * 3 + 2];
                    entry.reserved = 0;
                }

                match fd_or_ebadf(gpu_fd)
                    .and_then(|fd| drm_mode_create_property_blob(fd, slice_bytes(&lut)))
                {
                    Err(_) => {
                        backend.backend.pin().log(
                            BackendLogLevel::Error,
                            "atomic drm: failed to create a gamma blob",
                        );
                        *blob_id = 0;
                    }
                    Ok(blob) => {
                        *blob_id = blob;
                        return true;
                    }
                }
            }

            false
        };

        // re-send gamma/degamma on modeset so a previous compositor's lut does not
        // bleed into our session. an empty STATE.gammaLut produces a zero blob, which
        // clears the kernel state. only ride the modeset path when the prop actually
        // exists, otherwise we'd log a spurious "no gamma_lut prop" error per modeset.
        // (see #127)
        if (data.modeset && crtc_props.gamma_lut != 0)
            || (data.committed & OUTPUT_STATE_GAMMA_LUT) != 0
        {
            let mut blob = data.atomic.gamma_lut;
            data.atomic.gammad = prepare_gamma_blob(
                crtc_props.gamma_lut,
                &data.output_state.gamma_lut,
                &mut blob,
            );
            data.atomic.gamma_lut = blob;
        }

        if (data.modeset && crtc_props.degamma_lut != 0)
            || (data.committed & OUTPUT_STATE_DEGAMMA_LUT) != 0
        {
            let mut blob = data.atomic.degamma_lut;
            data.atomic.degammad = prepare_gamma_blob(
                crtc_props.degamma_lut,
                &data.output_state.degamma_lut,
                &mut blob,
            );
            data.atomic.degamma_lut = blob;
        }

        if let Some(ctm_value) = data.ctm {
            if crtc_props.ctm == 0 {
                backend.backend.pin().log(
                    BackendLogLevel::Error,
                    "atomic drm: failed to commit ctm: no ctm prop support",
                );
            } else {
                let mut ctm = DrmColorCtm::default();
                let matrix = ctm_value.get_matrix();
                for (i, value) in ctm.matrix.iter_mut().enumerate() {
                    *value = double_to_s3132_fixed(matrix[i] as f64);
                }

                match fd_or_ebadf(gpu_fd)
                    .and_then(|fd| drm_mode_create_property_blob(fd, struct_bytes(&ctm)))
                {
                    Err(_) => {
                        backend.backend.pin().log(
                            BackendLogLevel::Error,
                            "atomic drm: failed to create a ctm blob",
                        );
                        data.atomic.ctm_blob = 0;
                    }
                    Ok(blob) => {
                        data.atomic.ctm_blob = blob;
                        data.atomic.ctmd = true;
                    }
                }
            }
        }

        if (data.modeset || (data.committed & OUTPUT_STATE_HDR) != 0)
            && let Some(hdr) = data.hdr_metadata
        {
            if connector.props.get().values.hdr_output_metadata == 0 {
                backend
                    .backend
                    .pin()
                    .log(BackendLogLevel::Error, "atomic drm: failed to commit hdr metadata: no HDR_OUTPUT_METADATA prop support");
            } else {
                match fd_or_ebadf(gpu_fd)
                    .and_then(|fd| drm_mode_create_property_blob(fd, struct_bytes(&hdr)))
                {
                    Err(_) => {
                        backend.backend.pin().log(
                            BackendLogLevel::Error,
                            "atomic drm: failed to create a hdr metadata blob",
                        );
                        data.atomic.hdr_blob = 0;
                        data.atomic.hdrd = false;
                    }
                    Ok(blob) => {
                        data.atomic.hdr_blob = blob;
                        data.atomic.hdrd = true;
                        let t1 = hdr.hdmi_metadata_type1;
                        backend_trace!(backend.backend.pin().log(
                            BackendLogLevel::Trace,
                            &format!(
                                "atomic drm: setting hdr min {}, max {}, avg {}, content {}, primaries {},{} {},{} {},{} {},{}",
                                t1.min_display_mastering_luminance,
                                t1.max_display_mastering_luminance,
                                t1.max_fall,
                                t1.max_cll,
                                t1.display_primaries[0].x,
                                t1.display_primaries[0].y,
                                t1.display_primaries[1].x,
                                t1.display_primaries[1].y,
                                t1.display_primaries[2].x,
                                t1.display_primaries[2].y,
                                t1.display_primaries[0].x,
                                t1.white_point.x // the extra white_point.y argument is ignored when formatting
                            )
                        ));
                    }
                }
            }
        }

        let primary = crtc.primary.get();
        if (data.committed & OUTPUT_STATE_DAMAGE) != 0
            && primary.props.get().values.fb_damage_clips != 0
            && let Some(mode) = mode.try_pin()
        {
            if data.damage.empty() {
                data.atomic.fb_damage = 0;
            } else {
                backend_trace!(backend.backend.pin().log(
                    BackendLogLevel::Trace,
                    &format!(
                        "atomic drm: clipping damage to pixel size {}",
                        mode.pixel_size
                    )
                ));
                let mut clipped = data.damage.copy();
                clipped.intersect(&Region::from_box(&CBox {
                    x: 0.0,
                    y: 0.0,
                    w: mode.pixel_size.x,
                    h: mode.pixel_size.y,
                    rot: 0.0,
                }));
                let rects: Vec<DrmModeRect> = clipped
                    .get_rects()
                    .iter()
                    .map(|r| DrmModeRect {
                        x1: r.x1,
                        y1: r.y1,
                        x2: r.x2,
                        y2: r.y2,
                    })
                    .collect();
                match fd_or_ebadf(gpu_fd)
                    .and_then(|fd| drm_mode_create_property_blob(fd, slice_bytes(&rects)))
                {
                    Ok(blob) => data.atomic.fb_damage = blob,
                    Err(_) => {
                        backend.backend.pin().log(
                            BackendLogLevel::Error,
                            "atomic drm: failed to create a damage blob",
                        );
                        return false;
                    }
                }
            }
        }

        true
    }
}

impl IDrmImplementation for DrmAtomicImpl {
    fn commit(&self, connector: Sp<DrmConnector>, data: &mut DrmConnectorCommitData) -> bool {
        if !self.prepare_connector(&connector, data) {
            return false;
        }

        let mut request = DrmAtomicRequest::new(self.backend.clone());

        request.add_connector(&connector, data);

        let mut flags = data.flags;
        if data.test {
            flags |= DRM_MODE_ATOMIC_TEST_ONLY;
        }
        if data.modeset {
            flags |= DRM_MODE_ATOMIC_ALLOW_MODESET;
        }
        if !data.blocking && !data.test {
            flags |= DRM_MODE_ATOMIC_NONBLOCK;
        }

        let mut ok = request.commit(flags);

        let backend = connector.backend.pin();

        // If the commit failed and max_bpc was actually emitted in this request, retry
        // without it. Some drivers (notably amdgpu on eDP panels) reject atomic commits
        // that touch max_bpc. Gate on maxBpcEmitted rather than the staged maxBpc value:
        // on cached page-flips max_bpc is skipped when unchanged, so an unrelated atomic
        // failure must not be misattributed to max_bpc and permanently latch maxBpcFailed.
        if !ok && data.atomic.max_bpc_emitted && !connector.max_bpc_failed.get() {
            backend.backend.pin().log(
                BackendLogLevel::Warning,
                "drm: atomic commit failed with max_bpc set, retrying without max_bpc",
            );

            // Re-build the request without max_bpc (addConnector checks maxBpcFailed
            // and will skip the max_bpc property). The property blobs created in
            // prepareConnector() are reused as-is, so we must NOT roll back the
            // original request here or request2 would submit already-destroyed blob
            // IDs. Blob cleanup is handled by request2.apply()/rollback() below.
            // maxBpcFailed is latched here so addConnector omits the property, then
            // cleared on retry failure so a transient error does not permanently
            // disable max_bpc for this connector.
            connector.max_bpc_failed.set(true);
            data.atomic.max_bpc = 0;
            data.atomic.max_bpc_emitted = false;

            let mut request2 = DrmAtomicRequest::new(self.backend.clone());
            request2.add_connector(&connector, data);

            ok = request2.commit(flags);

            if ok {
                request2.apply(data);
                if !data.test {
                    {
                        let mut atomic = connector.atomic.borrow_mut();
                        atomic.max_bpc = data.atomic.max_bpc;
                        atomic.colorspace = data.atomic.colorspace;
                        atomic.content_type = data.atomic.content_type;
                        atomic.crtc_id = data.atomic.crtc_id;
                        atomic.props_cached = true;
                        atomic.color_range = data.output_state.color_range;
                    }
                    if data.atomic.ctmd {
                        connector.crtc.pin().atomic.borrow_mut().ctm_state_known = true;
                    }

                    if data.main_fb.valid()
                        && data.enabled
                        && (flags & DRM_MODE_PAGE_FLIP_EVENT) != 0
                    {
                        connector.sched.on_frame_submitted();
                    }
                }
            } else {
                connector.max_bpc_failed.set(false);
                request2.rollback(data);
            }

            return ok;
        }

        // A modeset the driver rejects may still be reachable if every head is
        // modeset together, since display resources are allocated globally. Retry
        // once that way before letting the caller fall back to a lesser mode.
        // See DrmAtomicRequest::restate_connectors.
        let mut retry: Option<DrmAtomicRequest> = None;
        if !ok && data.modeset {
            let mut r = DrmAtomicRequest::new(self.backend.clone());
            r.add_connector(&connector, data);
            if r.restate_connectors(&connector) {
                ok = r.commit(flags);
                if ok {
                    self.backend.pin().log(
                        BackendLogLevel::Debug,
                        &format!(
                            "atomic drm: {} modeset only passed with every head restated; the driver would not re-allocate for a single connector",
                            connector.sz_name.get()
                        ),
                    );
                }
            }

            if ok {
                retry = Some(r);
            }
        }

        // whichever request the kernel accepted owns the blob bookkeeping
        let applied: &mut DrmAtomicRequest = match retry.as_mut() {
            Some(r) => r,
            None => &mut request,
        };

        if ok {
            applied.apply(data);
            if !data.test {
                // remember which connector_state values the kernel last accepted so the
                // next page-flip can skip emitting unchanged ones (see #265).
                {
                    let mut atomic = connector.atomic.borrow_mut();
                    atomic.max_bpc = data.atomic.max_bpc;
                    atomic.colorspace = data.atomic.colorspace;
                    atomic.content_type = data.atomic.content_type;
                    atomic.crtc_id = data.atomic.crtc_id;
                    atomic.props_cached = true;
                    atomic.color_range = data.output_state.color_range;
                }
                if data.atomic.ctmd {
                    connector.crtc.pin().atomic.borrow_mut().ctm_state_known = true;
                }
            }
        } else {
            applied.rollback(data);
        }

        ok
    }

    fn reset(&self) -> bool {
        let mut request = DrmAtomicRequest::new(self.backend.clone());

        let backend = self.backend.pin();
        for crtc in backend.crtcs.snapshot() {
            let props = crtc.props.get().values;
            request.add(crtc.id.get(), props.mode_id, 0);
            request.add(crtc.id.get(), props.active, 0);
        }

        for conn in backend.connectors.snapshot() {
            request.add(conn.id.get(), conn.props.get().values.crtc_id, 0);
        }

        for plane in backend.planes.snapshot() {
            request.plane_props(
                &plane,
                &Sp::null(),
                0,
                Vector2D::default(),
                OutputColorRange::Auto,
            );
        }

        let ok = request.commit(DRM_MODE_ATOMIC_ALLOW_MODESET);
        if ok {
            for crtc in backend.crtcs.snapshot() {
                crtc.atomic.borrow_mut().ctm_state_known = false;
            }
        }

        ok
    }

    fn move_cursor(&self, connector: Sp<DrmConnector>, skip_schedule: bool) -> bool {
        let output = connector.output.get();
        if !output.cursor_visible.get()
            || !output.output.state.state().enabled
            || !connector.crtc.valid()
            || !connector.crtc.pin().cursor.valid()
        {
            return true;
        }

        if !skip_schedule {
            backend_trace!(
                connector
                    .backend
                    .pin()
                    .log(BackendLogLevel::Trace, "atomic moveCursor")
            );
            output.schedule_frame(ScheduleFrameReason::CursorMove);
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::double_to_s3132_fixed;

    #[test]
    fn s3132_fixed_is_sign_magnitude() {
        // include/uapi/drm/drm_mode.h, struct drm_color_ctm: S31.32 sign-magnitude
        assert_eq!(double_to_s3132_fixed(0.0), 0);
        assert_eq!(double_to_s3132_fixed(1.0), 1 << 32);
        assert_eq!(double_to_s3132_fixed(-1.0), (1 << 32) | (1 << 63));
        assert_eq!(double_to_s3132_fixed(0.5), 1 << 31);
        assert_eq!(double_to_s3132_fixed(-0.25), (1 << 30) | (1 << 63));
        assert_eq!(double_to_s3132_fixed(2.75), (2 << 32) | (3 << 30));
        // the fraction is truncated, as the C conversion to uint64_t does
        assert_eq!(double_to_s3132_fixed(1.0 / 3.0), 0x5555_5555);
        // -0.0 is not negative
        assert_eq!(double_to_s3132_fixed(-0.0), 0);
    }
}
