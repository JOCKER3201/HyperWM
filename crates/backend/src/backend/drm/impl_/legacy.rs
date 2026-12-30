// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `drmModeSetCrtc` with no main framebuffer passes the fb id `u32::MAX` (the bits
// of -1) as the C call does.
// The page-flip user data is the flip id as `u64`; the error of a failed ioctl is
// its errno text.

//! Legacy (non-atomic) modesetting.

use hyperwm_drm::{
    DRM_IOCTL_MODE_CURSOR2, DRM_MODE_CURSOR_BO, DRM_MODE_CURSOR_MOVE, DRM_MODE_DPMS_OFF,
    DRM_MODE_DPMS_ON, DRM_MODE_OBJECT_CRTC, DRM_MODE_PAGE_FLIP_ASYNC, DRM_MODE_PAGE_FLIP_EVENT,
    DrmModeCursor2, drm_close_buffer_handle, drm_ioctl, drm_mode_connector_set_property,
    drm_mode_object_set_property, drm_mode_page_flip, drm_mode_set_crtc, drm_mode_set_cursor,
    drm_prime_fd_to_handle,
};
use hyperwm_utils::memory::{Object, Sp, Wp};

use crate::backend::backend::BackendLogLevel;
use crate::backend::drm::drm::{
    DrmBackend, DrmConnector, DrmConnectorCommitData, DrmFb, IDrmImplementation,
};
use crate::backend::drm::impl_::{fd_or_ebadf, strerror};
use crate::output::output::{
    OUTPUT_STATE_ADAPTIVE_SYNC, OUTPUT_STATE_CURSOR_POS, OUTPUT_STATE_CURSOR_SHAPE,
    ScheduleFrameReason,
};

/// The DRM legacy implementation.
pub struct DrmLegacyImpl {
    pub(crate) backend: Wp<DrmBackend>,
}

impl Object for DrmLegacyImpl {}
hyperwm_utils::impl_castable!(DrmLegacyImpl: dyn IDrmImplementation);

impl DrmLegacyImpl {
    pub fn new(backend: Sp<DrmBackend>) -> DrmLegacyImpl {
        DrmLegacyImpl {
            backend: backend.downgrade(),
        }
    }

    fn commit_internal(
        &self,
        connector: Sp<DrmConnector>,
        data: &mut DrmConnectorCommitData,
    ) -> bool {
        let state = &data.output_state;
        let mut main_fb: Sp<DrmFb> = Sp::null();
        let enable = data.enabled;
        let drm_backend = connector.backend.pin();
        let backend = drm_backend.backend.pin();
        let gpu_fd = drm_backend.gpu.pin().fd.get();
        let crtc = connector.crtc.get();

        if enable {
            if !data.main_fb.valid() {
                backend.log(
                    BackendLogLevel::Warning,
                    "legacy drm: No buffer, will fall back to only modeset (if present)",
                );
            } else {
                main_fb = data.main_fb.clone();
            }
        }

        if data.modeset {
            backend.log(
                BackendLogLevel::Debug,
                &format!("legacy drm: Modesetting CRTC {}", crtc.id.get()),
            );

            let dpms = if enable {
                DRM_MODE_DPMS_ON
            } else {
                DRM_MODE_DPMS_OFF
            };
            if fd_or_ebadf(gpu_fd)
                .and_then(|fd| {
                    drm_mode_connector_set_property(
                        fd,
                        connector.id.get(),
                        connector.props.get().values.dpms,
                        dpms as u64,
                    )
                })
                .is_err()
            {
                backend.log(BackendLogLevel::Error, "legacy drm: Failed to set dpms");
                return false;
            }

            let mut connectors: Vec<u32> = Vec::new();
            let mut mode = None;
            if enable {
                connectors.push(connector.id.get());
                mode = Some(&data.mode_info);
            }

            if let Some(mode) = mode {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "legacy drm: Modesetting CRTC, mode: clock {} hdisplay {} vdisplay {} vrefresh {}",
                        mode.clock, mode.hdisplay, mode.vdisplay, mode.vrefresh
                    ),
                );
            } else {
                backend.log(
                    BackendLogLevel::Debug,
                    "legacy drm: Modesetting CRTC, mode null",
                );
            }

            let fb_id = if main_fb.valid() {
                main_fb.id.get()
            } else {
                -1i32 as u32
            };
            if let Err(err) = fd_or_ebadf(gpu_fd)
                .and_then(|fd| drm_mode_set_crtc(fd, crtc.id.get(), fb_id, 0, 0, &connectors, mode))
            {
                backend.log(
                    BackendLogLevel::Error,
                    &format!("legacy drm: drmModeSetCrtc failed: {}", strerror(&err)),
                );
                return false;
            }
        }

        if (data.committed & OUTPUT_STATE_ADAPTIVE_SYNC) != 0 {
            if state.adaptive_sync && !connector.can_do_vrr.get() {
                backend.log(
                    BackendLogLevel::Error,
                    &format!("legacy drm: connector {} can't do vrr", connector.id.get()),
                );
                return false;
            }

            let vrr_enabled = crtc.props.get().values.vrr_enabled;
            if vrr_enabled != 0 {
                let own_fd = self.backend.pin().gpu.pin().fd.get();
                if let Err(err) = fd_or_ebadf(own_fd).and_then(|fd| {
                    drm_mode_object_set_property(
                        fd,
                        crtc.id.get(),
                        DRM_MODE_OBJECT_CRTC,
                        vrr_enabled,
                        state.adaptive_sync as u64,
                    )
                }) {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!(
                            "legacy drm: drmModeObjectSetProperty: vrr -> {} failed: {}",
                            state.adaptive_sync,
                            strerror(&err)
                        ),
                    );
                    return false;
                }
            }

            connector
                .output
                .pin()
                .output
                .vrr_active
                .set(state.adaptive_sync);
            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "legacy drm: connector {} vrr -> {}",
                    connector.id.get(),
                    state.adaptive_sync
                ),
            );
        }

        // TODO: gamma

        let cursor = crtc.cursor.get();
        if data.cursor_fb.valid()
            && cursor.valid()
            && data.cursor_visible
            && enable
            && ((data.committed & OUTPUT_STATE_CURSOR_SHAPE) != 0
                || (data.committed & OUTPUT_STATE_CURSOR_POS) != 0)
        {
            let cursor_buffer = data.cursor_fb.buffer.pin();
            let attrs = cursor_buffer.dmabuf();

            let bo_handle = match fd_or_ebadf(gpu_fd).and_then(|fd| {
                fd_or_ebadf(attrs.fds[0]).and_then(|prime| drm_prime_fd_to_handle(fd, prime))
            }) {
                Ok(handle) => handle,
                Err(err) => {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!("legacy drm: drmPrimeFDToHandle failed: {}", strerror(&err)),
                    );
                    return false;
                }
            };

            let size = cursor_buffer.buffer_base().size.get();
            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "legacy drm: cursor fb: {} with bo handle {} from fd {}, size {}",
                    gpu_fd,
                    bo_handle,
                    cursor_buffer.dmabuf().fds[0],
                    size
                ),
            );

            let mut request = DrmModeCursor2 {
                flags: DRM_MODE_CURSOR_BO | DRM_MODE_CURSOR_MOVE,
                crtc_id: crtc.id.get(),
                x: data.cursor_pos.x as i32,
                y: data.cursor_pos.y as i32,
                width: size.x as u32,
                height: size.y as u32,
                handle: bo_handle,
                hot_x: data.cursor_hotspot.x as i32,
                hot_y: data.cursor_hotspot.y as i32,
            };

            // SAFETY: `DrmModeCursor2` is the argument of DRM_IOCTL_MODE_CURSOR2.
            let ret = fd_or_ebadf(gpu_fd)
                .and_then(|fd| unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_CURSOR2, &mut request) });

            if bo_handle != 0
                && fd_or_ebadf(gpu_fd)
                    .and_then(|fd| drm_close_buffer_handle(fd, bo_handle))
                    .is_err()
            {
                backend.log(
                    BackendLogLevel::Error,
                    "legacy drm: drmCloseBufferHandle in cursor failed",
                );
            }

            if let Err(err) = ret {
                backend.log(
                    BackendLogLevel::Error,
                    &format!("legacy drm: cursor drmIoctl failed: {}", strerror(&err)),
                );
                return false;
            }
        } else if fd_or_ebadf(gpu_fd)
            .and_then(|fd| drm_mode_set_cursor(fd, crtc.id.get(), 0, 0, 0))
            .is_err()
        {
            backend.log(BackendLogLevel::Error, "legacy drm: cursor null failed");
        }

        if !enable {
            return true;
        }

        if (data.flags & DRM_MODE_PAGE_FLIP_EVENT) == 0 {
            return true;
        }

        let flip_id = crtc.arm_page_flip(
            connector.downgrade(),
            (data.flags & DRM_MODE_PAGE_FLIP_ASYNC) != 0,
            None,
            0,
            true,
        );

        let fb_id = if main_fb.valid() {
            main_fb.id.get()
        } else {
            -1i32 as u32
        };
        if let Err(err) = fd_or_ebadf(gpu_fd)
            .and_then(|fd| drm_mode_page_flip(fd, crtc.id.get(), fb_id, data.flags, flip_id as u64))
        {
            backend.log(
                BackendLogLevel::Error,
                &format!("legacy drm: drmModePageFlip failed: {}", strerror(&err)),
            );
            crtc.disarm_page_flip();
            return false;
        }

        connector.sched.on_frame_submitted();

        true
    }

    fn test_internal(
        &self,
        _connector: Sp<DrmConnector>,
        _data: &mut DrmConnectorCommitData,
    ) -> bool {
        true // TODO: lol
    }
}

impl IDrmImplementation for DrmLegacyImpl {
    fn commit(&self, connector: Sp<DrmConnector>, data: &mut DrmConnectorCommitData) -> bool {
        if !self.test_internal(connector.clone(), data) {
            return false;
        }

        self.commit_internal(connector, data)
    }

    fn reset(&self) -> bool {
        let mut ok = true;
        let backend = self.backend.pin();
        for connector in backend.connectors.snapshot() {
            if !connector.crtc.valid() {
                continue;
            }

            let gpu_fd = backend.gpu.pin().fd.get();
            if let Err(err) = fd_or_ebadf(gpu_fd).and_then(|fd| {
                drm_mode_set_crtc(fd, connector.crtc.pin().id.get(), 0, 0, 0, &[], None)
            }) {
                connector.backend.pin().backend.pin().log(
                    BackendLogLevel::Error,
                    &format!("legacy drm: reset failed: {}", strerror(&err)),
                );
                ok = false;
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
            output.schedule_frame(ScheduleFrameReason::CursorMove);
        }

        true
    }
}
