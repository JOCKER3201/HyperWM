// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md section "The portal and its stream".
//
// The buffer's modifier is the one recorded with the buffer object; device equality is the allocator's `device_matches`.
// Only formats supported by both the PipeWire and wl_shm conversion helpers.
// Prefer common 8-bit formats before considering 10-bit formats.

use std::rc::Rc;
use std::time::{Duration, Instant};

use hypertk_protocols::ext_image_capture_source_v1 as ext_ics;
use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB2101010,
    DRM_FORMAT_BGRA8888, DRM_FORMAT_BGRA1010102, DRM_FORMAT_BGRX8888, DRM_FORMAT_BGRX1010102,
    DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_RGBA8888, DRM_FORMAT_RGBA1010102,
    DRM_FORMAT_RGBX8888, DRM_FORMAT_RGBX1010102, DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010,
    DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010,
};
use hyperwm_utils::memory::{Wp, make_shared_cyclic};

use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::log;
use crate::portals::screencopy::{
    FrameInfoDma, FrameInfoShm, FrameStatus, ScSession, pipewire, screencopy,
};
use crate::protocols::hyperwm_workspace_image_capture_source_v1 as ws_source;
use crate::shared::image_copy_capture::{Constraints, Failure, Frame, ImageCopyCapture};
use crate::shared::screencopy_shared::{
    PWR_ALIGN, SelectionType, pw_from_drm_fourcc, pw_strip_alpha, spa_video_format,
    wl_shm_from_drm_fourcc,
};

const MAX_RETRIES: u32 = 10;

// Only formats supported by both the PipeWire and wl_shm conversion helpers.
// Prefer common 8-bit formats before considering 10-bit formats.
const WORKSPACE_FORMATS: [u32; 16] = [
    DRM_FORMAT_ARGB8888,
    DRM_FORMAT_XRGB8888,
    DRM_FORMAT_ABGR8888,
    DRM_FORMAT_XBGR8888,
    DRM_FORMAT_RGBA8888,
    DRM_FORMAT_RGBX8888,
    DRM_FORMAT_BGRA8888,
    DRM_FORMAT_BGRX8888,
    DRM_FORMAT_ARGB2101010,
    DRM_FORMAT_XRGB2101010,
    DRM_FORMAT_ABGR2101010,
    DRM_FORMAT_XBGR2101010,
    DRM_FORMAT_RGBA1010102,
    DRM_FORMAT_RGBX1010102,
    DRM_FORMAT_BGRA1010102,
    DRM_FORMAT_BGRX1010102,
];

fn workspace_force_shm() -> bool {
    G_PORTAL_MANAGER.pin().config.borrow().force_shm
}

fn workspace_device_matches(device: u64) -> bool {
    let Some(gbm) = G_PORTAL_MANAGER.pin().wayland_connection.gbm_device.get() else {
        return false;
    };

    gbm.device_matches(device)
}

fn workspace_modifiers(constraints: &Constraints, format: u32) -> Vec<u64> {
    let pm = G_PORTAL_MANAGER.pin();
    let dmabuf_mods = pm.dmabuf_mods.snapshot();
    let gbm = pm.wayland_connection.gbm_device.get();
    let mut modifiers: Vec<u64> = Vec::new();
    for entry in &constraints.dmabuf_formats {
        if entry.format != format {
            continue;
        }

        for &modifier in &entry.modifiers {
            if modifiers.contains(&modifier)
                || !dmabuf_mods
                    .iter()
                    .any(|m| m.fourcc == format && m.modifier == modifier)
            {
                continue;
            }

            if modifier != DRM_FORMAT_MOD_INVALID {
                let planes = gbm
                    .as_ref()
                    .map_or(0, |gbm| gbm.plane_count(format, modifier));
                if planes <= 0 || planes > 4 {
                    continue;
                }
            }

            modifiers.push(modifier);
        }
    }
    modifiers
}

fn workspace_frame_failed(session: Wp<ScSession>, failure: Failure) {
    let Some(s) = session.try_pin() else { return };
    if !s.sharing_data.borrow().active {
        return;
    }

    let pw = pipewire();
    let has_buffer = pw
        .stream_from_session(&s)
        .is_some_and(|stream| stream.current_pw_buffer.borrow().is_some());
    s.sharing_data.borrow_mut().status = FrameStatus::Failed;
    if has_buffer {
        pw.enqueue(&s);
    }

    if !s.sharing_data.borrow().active {
        return;
    }

    s.sharing_data.borrow_mut().status = FrameStatus::None;
    if failure == Failure::Stopped {
        s.stop_workspace_capture();
        return;
    }

    let retries = {
        let mut data = s.sharing_data.borrow_mut();
        data.copy_retries += 1;
        data.copy_retries
    };
    if retries > MAX_RETRIES {
        log!(
            Err,
            "[workspace] Capture failed after {} retries",
            MAX_RETRIES
        );
        s.stop_workspace_capture();
        return;
    }

    log!(
        Log,
        "[workspace] Retrying capture ({}/{})",
        retries,
        MAX_RETRIES
    );
    if failure == Failure::BufferConstraints || s.sharing_data.borrow().icc_constraints_changed {
        s.update_workspace_constraints();
    } else {
        screencopy().queue_next_share_frame(&s);
    }
}

fn wait_for_workspace_buffers(session: &ScSession) {
    let now = Instant::now();
    let started = {
        let mut data = session.sharing_data.borrow_mut();
        *data.icc_buffer_wait_started.get_or_insert(now)
    };

    if now - started >= Duration::from_secs(5) {
        log!(
            Err,
            "[workspace] Timed out waiting for compatible PipeWire buffers"
        );
        session.stop_workspace_capture();
        return;
    }

    let portal = screencopy();
    let pw = portal.pipewire.pin();
    let has_buffer = pw
        .stream_from_session(session)
        .is_some_and(|stream| stream.current_pw_buffer.borrow().is_some());
    session.sharing_data.borrow_mut().status = FrameStatus::Failed;
    if has_buffer {
        pw.enqueue(session);
    }
    session.sharing_data.borrow_mut().status = FrameStatus::None;
    portal.queue_next_share_frame(session);
}

impl ScSession {
    /// Initialises the workspace capture.
    pub fn init_workspace_capture(&self) -> bool {
        let selection = self.selection.get();
        let workspace = selection.workspace_handle.lock();
        let portal = screencopy();
        let icc_mgr = portal.state.icc.get();
        let source_mgr = portal.state.workspace_source.get();
        if selection.type_ != SelectionType::Workspace
            || !workspace.valid()
            || workspace.removed.get()
            || !workspace.handle.get().valid()
            || workspace.handle.get().resource().is_none()
            || !icc_mgr.valid()
            || icc_mgr.resource().is_none()
            || !source_mgr.valid()
            || source_mgr.resource().is_none()
        {
            log!(
                Err,
                "[workspace] Selected workspace or capture manager is unavailable"
            );
            return false;
        }
        drop(portal);

        let icc = self.sharing_data.borrow().icc.clone();
        if icc.valid() {
            return !icc.stopped();
        }

        self.selection.borrow_mut().workspace = workspace.name.get();

        let Some(source_proxy) = source_mgr.send_create_source(
            &workspace.handle.get(),
            ws_source::HyperwmWorkspaceImageCaptureSourceManagerV1CaptureMode::EVERYTHING,
        ) else {
            return false;
        };
        let source = ext_ics::CcExtImageCaptureSourceV1::new(source_proxy);
        let paint_cursors =
            self.cursor_mode.get() == crate::portals::screencopy::cursor_modes::EMBEDDED;
        let icc =
            make_shared_cyclic(|this| ImageCopyCapture::new(this, icc_mgr, source, paint_cursors));
        self.sharing_data.borrow_mut().icc = icc.clone();
        if icc.stopped() {
            self.sharing_data.borrow_mut().icc.reset();
            return false;
        }

        let weak = self.self_.get();
        let w = weak.clone();
        icc.on_constraints.set(Some(Rc::new(move || {
            let Some(s) = w.try_pin() else { return };
            if !s.sharing_data.borrow().active {
                return;
            }
            s.update_workspace_constraints();
        })));
        let w = weak.clone();
        icc.on_stopped.set(Some(Rc::new(move || {
            let Some(s) = w.try_pin() else { return };
            if !s.sharing_data.borrow().active {
                return;
            }
            s.stop_workspace_capture();
        })));
        let w = weak.clone();
        icc.on_failed.set(Some(Rc::new(move |failure: Failure| {
            workspace_frame_failed(w.clone(), failure)
        })));
        let w = weak;
        icc.on_ready.set(Some(Rc::new(move |frame: &Frame| {
            let Some(s) = w.try_pin() else { return };
            if !s.sharing_data.borrow().active {
                return;
            }

            {
                let mut data = s.sharing_data.borrow_mut();
                data.status = FrameStatus::Ready;
                data.tv_timestamp_ns = frame.timestamp_ns;
                data.tv_sec = frame.timestamp_ns / 1_000_000_000;
                data.tv_nsec = (frame.timestamp_ns % 1_000_000_000) as u32;
                data.transform = frame.transform;
                data.damage_count = 0;
                let (shm_w, shm_h) = (data.frame_info_shm.w as i64, data.frame_info_shm.h as i64);
                for damage in frame
                    .damage
                    .iter()
                    .take(frame.damage_count.min(frame.damage.len()))
                {
                    let x = (damage.x as i64).clamp(0, shm_w);
                    let y = (damage.y as i64).clamp(0, shm_h);
                    let right = (damage.x as i64 + damage.width as i64).clamp(x, shm_w.max(x));
                    let bottom = (damage.y as i64 + damage.height as i64).clamp(y, shm_h.max(y));
                    let index = data.damage_count as usize;
                    data.damage[index] = crate::portals::screencopy::DamageBox {
                        x: x as u32,
                        y: y as u32,
                        w: (right - x) as u32,
                        h: (bottom - y) as u32,
                    };
                    data.damage_count += 1;
                }
            }

            let pw = pipewire();
            let has_buffer = pw
                .stream_from_session(&s)
                .is_some_and(|stream| stream.current_pw_buffer.borrow().is_some());
            if has_buffer {
                pw.enqueue(&s);
            }

            if !s.sharing_data.borrow().active {
                return;
            }

            s.sharing_data.borrow_mut().copy_retries = 0;
            if s.sharing_data.borrow().icc_constraints_changed {
                s.update_workspace_constraints();
            } else {
                screencopy().queue_next_share_frame(&s);
            }
        })));

        true
    }

    /// Updates the workspace constraints.
    pub fn update_workspace_constraints(&self) {
        let icc = self.sharing_data.borrow().icc.clone();
        if !self.sharing_data.borrow().active || !icc.valid() || !icc.ready() {
            return;
        }

        // Keep the old buffer layout until the outstanding frame has been returned.
        if icc.pending() || self.sharing_data.borrow().icc_renegotiating {
            self.sharing_data.borrow_mut().icc_constraints_changed = true;
            return;
        }

        let constraints = icc.constraints();
        const MAX_SIZE: u64 = i32::MAX as u64;
        if constraints.width == 0
            || constraints.height == 0
            || constraints.width as u64 > MAX_SIZE
            || constraints.height as u64 > MAX_SIZE
        {
            self.stop_workspace_capture();
            return;
        }

        let mut shm = FrameInfoShm {
            w: constraints.width,
            h: constraints.height,
            fmt: DRM_FORMAT_INVALID,
            ..Default::default()
        };
        let mut dma = FrameInfoDma {
            w: constraints.width,
            h: constraints.height,
            fmt: DRM_FORMAT_INVALID,
        };

        let pm = G_PORTAL_MANAGER.pin();
        let align = PWR_ALIGN as u64;
        let stride = (constraints.width as u64 * 4).div_ceil(align) * align;
        if pm.wayland_connection.shm.get().valid()
            && stride <= MAX_SIZE
            && constraints.height as u64 <= MAX_SIZE / stride
        {
            for format in WORKSPACE_FORMATS {
                // ARGB8888/XRGB8888 have special wl_shm values. Never convert an unknown raw enum.
                let raw = wl_shm_from_drm_fourcc(format);
                if !constraints.shm_formats.contains(&raw) {
                    continue;
                }

                shm.fmt = format;
                shm.stride = stride as u32;
                shm.size = (stride * constraints.height as u64) as u32;
                break;
            }
        }

        let mut modifiers: Vec<u64> = Vec::new();
        if pm.wayland_connection.linux_dmabuf.get().valid()
            && constraints.device.is_some_and(workspace_device_matches)
        {
            for format in WORKSPACE_FORMATS {
                modifiers = workspace_modifiers(&constraints, format);
                if modifiers.is_empty() {
                    continue;
                }

                dma.fmt = format;
                break;
            }
        }
        drop(pm);

        let dma_changed = {
            let data = self.sharing_data.borrow();
            dma.w != data.frame_info_dma.w
                || dma.h != data.frame_info_dma.h
                || dma.fmt != data.frame_info_dma.fmt
                || modifiers != data.icc_modifiers
        };
        {
            let mut data = self.sharing_data.borrow_mut();
            data.frame_info_shm = shm;
            data.frame_info_dma = dma;
            data.icc_modifiers = modifiers;
            data.icc_constraints_changed = false;
            data.icc_buffer_wait_started = None;
        }

        let pw = pipewire();
        let stream = pw.stream_from_session(self);
        if let Some(stream) = stream.as_ref()
            && dma_changed
        {
            stream.dma_buf_failed.set(false);
            stream.dma_buf_retries.set(0);
        }

        if shm.fmt == DRM_FORMAT_INVALID
            && (dma.fmt == DRM_FORMAT_INVALID
                || workspace_force_shm()
                || stream.as_ref().is_some_and(|s| s.dma_buf_failed.get()))
        {
            log!(Err, "[workspace] No usable capture buffer format");
            drop(stream);
            self.stop_workspace_capture();
            return;
        }

        // Initial constraints are consumed by startSharing when it creates the stream.
        let Some(stream) = stream else { return };
        if stream.stream.borrow().is_none() {
            return;
        }

        let weak = self.self_.get();
        self.sharing_data.borrow_mut().icc_renegotiating = true;
        pw.remove_session_frame_callbacks(self);
        self.sharing_data.borrow_mut().status = FrameStatus::Reneg;
        if stream.current_pw_buffer.borrow().is_some() {
            pw.enqueue(self);
        }
        drop(stream);

        let Some(s) = weak.try_pin() else { return };

        let stream = pw.stream_from_session(&s);
        if s.sharing_data.borrow().active
            && let Some(stream) = stream.as_ref()
            && stream.stream.borrow().is_some()
        {
            pw.update_stream_param(stream);
        }
        drop(stream);

        let Some(s) = weak.try_pin() else { return };

        {
            let mut data = s.sharing_data.borrow_mut();
            data.icc_renegotiating = false;
            data.status = FrameStatus::None;
        }
        let ok = pw
            .stream_from_session(&s)
            .is_some_and(|stream| stream.stream.borrow().is_some());
        if s.sharing_data.borrow().active && ok {
            screencopy().queue_next_share_frame(&s);
        }
    }

    /// Starts the workspace copy.
    pub fn start_workspace_copy(&self) {
        let icc = self.sharing_data.borrow().icc.clone();
        {
            let data = self.sharing_data.borrow();
            if !data.active
                || !icc.valid()
                || !icc.ready()
                || icc.pending()
                || data.icc_renegotiating
            {
                return;
            }
        }

        if self.sharing_data.borrow().icc_constraints_changed {
            self.update_workspace_constraints();
            return;
        }

        let portal = screencopy();
        let pw = portal.pipewire.pin();
        let Some(stream) = pw.stream_from_session(self) else {
            return;
        };
        if stream.stream.borrow().is_none() || !stream.stream_state.get() {
            return;
        }

        let data = self.sharing_data.get();
        let is_dma = stream.is_dma.get();
        let format = if is_dma {
            data.frame_info_dma.fmt
        } else {
            data.frame_info_shm.fmt
        };
        let width = if is_dma {
            data.frame_info_dma.w
        } else {
            data.frame_info_shm.w
        };
        let height = if is_dma {
            data.frame_info_dma.h
        } else {
            data.frame_info_shm.h
        };
        let pw_format = if format == DRM_FORMAT_INVALID {
            spa_video_format::UNKNOWN
        } else {
            pw_from_drm_fourcc(format)
        };
        let info = stream.pw_video_info.get();
        let format_matches = info.format == pw_format
            || (!is_dma
                && pw_strip_alpha(pw_format) != spa_video_format::UNKNOWN
                && info.format == pw_strip_alpha(pw_format));
        let modifier_matches = !is_dma
            || (!workspace_force_shm()
                && !stream.dma_buf_failed.get()
                && data.icc_modifiers.contains(&info.modifier));
        if format == DRM_FORMAT_INVALID
            || !format_matches
            || !modifier_matches
            || info.width != width
            || info.height != height
        {
            // EnumFormat updates are asynchronous. Waiting for the consumer is not a failed capture.
            drop(stream);
            drop(pw);
            drop(portal);
            wait_for_workspace_buffers(self);
            return;
        }

        let weak = self.self_.get();
        if stream.current_pw_buffer.borrow().is_none() {
            drop(stream);
            pw.dequeue(self);
        } else {
            drop(stream);
        }

        let Some(s) = weak.try_pin() else { return };
        if !s.sharing_data.borrow().active {
            return;
        }

        let Some(stream) = pw.stream_from_session(self) else {
            return;
        };
        if stream.stream.borrow().is_none() || !stream.stream_state.get() {
            return;
        }

        let Some(buffer) = stream.current_pw_buffer.get() else {
            // Buffer starvation is not a failed capture, and must not consume retries.
            drop(stream);
            portal.queue_next_share_frame(self);
            return;
        };

        let data = self.sharing_data.get();
        let mut compatible = buffer.is_dmabuf == is_dma
            && buffer.w == width
            && buffer.h == height
            && buffer.fmt == format
            && buffer.wl_buffer.valid()
            && buffer.wl_buffer.resource().is_some();
        if compatible && buffer.is_dmabuf {
            compatible = buffer.bo.is_some() && buffer.plane_count > 0 && buffer.plane_count <= 4;
            if compatible {
                let modifier = buffer
                    .bo
                    .as_ref()
                    .map_or(DRM_FORMAT_MOD_INVALID, |bo| bo.modifier);
                compatible = data.icc_modifiers.contains(&modifier)
                    && (info.modifier == DRM_FORMAT_MOD_INVALID || info.modifier == modifier);
            }
        } else if compatible {
            compatible = buffer.plane_count == 1
                && buffer.stride[0] == data.frame_info_shm.stride
                && buffer.size[0] >= data.frame_info_shm.size;
        }
        drop(stream);
        drop(pw);
        drop(portal);

        if !compatible {
            wait_for_workspace_buffers(self);
            return;
        }

        {
            let mut d = self.sharing_data.borrow_mut();
            d.icc_buffer_wait_started = None;
            d.damage_count = 0;
            d.status = FrameStatus::Queued;
        }
        if !icc.capture(buffer.wl_buffer.clone()) {
            workspace_frame_failed(self.self_.get(), Failure::Unknown);
        }
    }

    /// Stops the workspace capture.
    pub fn stop_workspace_capture(&self) {
        log!(
            Log,
            "[workspace] Stopping capture of {}",
            self.selection.borrow().workspace
        );
        pipewire().destroy_stream(self);

        if !self.sharing_data.borrow().started {
            return;
        }

        self.sharing_data.borrow_mut().started = false;
        if let Some(session) = self.session.try_pin()
            && session.object.get()
        {
            crate::dbus_defines::emit_signal(
                session.handle.as_str(),
                "org.freedesktop.impl.portal.Session",
                "Closed",
                &(),
            );
        }
    }
}
