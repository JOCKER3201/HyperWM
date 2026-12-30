// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// Notes:
// - The constructors capture the object, so sessions, cursor sessions and frames are built with `make_shared_cyclic`; `destroy_manager`, `destroy_session`, `destroy_cursor_session` and `destroy_frame` compare by address.
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits); array arguments are byte slices in native byte order (`dev_t` is `u64` on Linux with musl and glibc).
// - Without the linux-dmabuf protocol (no renderer formats) the constraints carry no `dmabuf_format` and no `dmabuf_device`.
// - A window source whose window is gone has no monitor for the cursor session.
// - When a cursor copy fails, the cursor frame sends `failed` once (the share callback's `NOT_COPIED` and the returned `ERROR_UNKNOWN` do not both send it).
// - The cursor frame's share callback checks that the frame resource is still there (a client may have destroyed the frame).
// - The monitor commit listener of a cursor session does not hold the monitor, so the monitor is not kept alive by the cursor session.
// - `create_pointer_cursor_session` with the cursor position permission denied creates no object.
// - A session created without the `paint_cursors` option gets frames without the software cursor, as `overlay_cursor` 0 does for wlr-screencopy (see screencopy.rs).

use hyperwm_protocols::ext_image_copy_capture_v1 as icc;
use hyperwm_protocols::wayland::{WlOutputTransform, WlShmFormat};
use hyperwm_utils::global;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::desktop_types::MonitorSp;
use crate::helpers::format::drm_to_shm;
use crate::helpers::time::time::{sec_nsec_steady, steady_now};
use crate::log;
use crate::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};
use crate::managers::screenshare::cursorshare_session::{CursorshareSession, source_box_callback};
use crate::managers::screenshare::screenshare_frame::ScreenshareFrame;
use crate::managers::screenshare::screenshare_manager::{ScreenshareError, ScreenshareResult, mgr};
use crate::managers::screenshare::screenshare_session::ScreenshareSession;
use crate::pointer::pointer_manager;
use crate::protocols::core::seat::WlPointerResource;
use crate::protocols::image_capture_source::{ImageCaptureSource, PROTO_IMAGE_CAPTURE_SOURCE};
use crate::protocols::linux_dmabuf::PROTO_LINUX_DMA;
use crate::protocols::types::buffer::ICompositorBuffer;
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The current steady time split into seconds (high and low words) and nanoseconds, as `presentation_time` reports it.
fn presentation_time_now() -> (u32, u32, u32) {
    let (sec, nsec) = sec_nsec_steady(&steady_now());
    let tv_sec_hi = (sec >> 32) as u32;
    let tv_sec_lo = (sec & 0xFFFF_FFFF) as u32;
    (tv_sec_hi, tv_sec_lo, nsec as u32)
}

/// The DRM format modifiers of the renderer for `format`, as an array argument.
fn modifiers_array(format: u32) -> Vec<u8> {
    let modifiers = match G_RENDERER.try_pin() {
        Some(renderer) => renderer.get_drm_format_modifiers(format),
        None => Vec::new(),
    };
    modifiers.iter().flat_map(|m| m.to_ne_bytes()).collect()
}

/// The image copy capture frame.
pub struct ImageCopyCaptureFrame {
    resource: Sp<icc::ExtImageCopyCaptureFrameV1>,
    session: Wp<ImageCopyCaptureSession>,
    frame: Mut<Up<ScreenshareFrame>>,

    captured: Mut<bool>,
    finished: Mut<bool>,
    buffer: Mut<Sp<dyn ICompositorBuffer>>,
    client_damage: Mut<Region>,
}

impl Object for ImageCopyCaptureFrame {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.finished.set(true);
        self.frame.reset();
        if let Some(session) = self.session.try_pin() {
            session.frame.reset();
        }
    }
}
hyperwm_utils::impl_castable!(ImageCopyCaptureFrame);

impl ImageCopyCaptureFrame {
    /// Creates a frame for `session`.
    pub fn new(
        this: &Wp<ImageCopyCaptureFrame>,
        resource: Sp<icc::ExtImageCopyCaptureFrameV1>,
        session: Wp<ImageCopyCaptureSession>,
    ) -> ImageCopyCaptureFrame {
        let s = ImageCopyCaptureFrame {
            resource,
            session,
            frame: Mut::new(Up::null()),
            captured: Mut::new(false),
            finished: Mut::new(false),
            buffer: Mut::new(Sp::null()),
            client_damage: Mut::new(Region::new()),
        };
        if !s.good() {
            return s;
        }

        {
            let session = s.session.pin();
            if session.session.valid() && session.session.is_active() {
                s.frame
                    .set(session.session.next_frame(session.paint_cursor));
            }
        }

        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_COPY_CAPTURE.pin().destroy_frame(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_COPY_CAPTURE.pin().destroy_frame(&this);
            }
        });

        let t = this.clone();
        s.resource.set_attach_buffer(move |_, buf| {
            let this = t.pin();
            if this.captured.get() {
                log!(
                    Err,
                    "Frame already captured in attach_buffer, {:x}",
                    this.addr()
                );
                this.resource.error(
                    icc::ExtImageCopyCaptureFrameV1Error::ALREADY_CAPTURED,
                    "already captured",
                );
                return;
            }

            let pbufferres = WlBufferResource::from_resource(buf);
            if !pbufferres.valid() || !pbufferres.buffer.get().valid() {
                log!(Err, "Invalid buffer in attach_buffer {:x}", this.addr());
                this.resource.error(u32::MAX, "invalid buffer");
                return;
            }

            this.buffer.set(pbufferres.buffer.get().lock());
        });

        let t = this.clone();
        s.resource.set_damage_buffer(move |_, x, y, w, h| {
            let this = t.pin();
            if this.captured.get() {
                log!(
                    Err,
                    "Frame already captured in damage_buffer, {:x}",
                    this.addr()
                );
                this.resource.error(
                    icc::ExtImageCopyCaptureFrameV1Error::ALREADY_CAPTURED,
                    "already captured",
                );
                return;
            }

            if x < 0 || y < 0 || w <= 0 || h <= 0 {
                this.resource.error(
                    icc::ExtImageCopyCaptureFrameV1Error::INVALID_BUFFER_DAMAGE,
                    "invalid buffer damage",
                );
                return;
            }

            this.client_damage
                .borrow_mut()
                .add_rect(x as f64, y as f64, w as f64, h as f64);
        });

        let t = this.clone();
        s.resource.set_capture(move |_| {
            let this = t.pin();
            if this.captured.get() {
                log!(Err, "Frame already captured in capture, {:x}", this.addr());
                this.resource.error(
                    icc::ExtImageCopyCaptureFrameV1Error::ALREADY_CAPTURED,
                    "already captured",
                );
                return;
            }

            this.captured.set(true);
            let session_active = this
                .session
                .try_pin()
                .is_some_and(|session| session.session.valid() && session.session.is_active());
            if !this.frame.valid() || !session_active {
                this.fail(icc::ExtImageCopyCaptureFrameV1FailureReason::STOPPED);
                return;
            }

            let tt = t.clone();
            let callback = ScreenshareFrame::make_callback(move |result| {
                let Some(this) = tt.try_pin() else { return };
                if this.finished.get() {
                    return;
                }
                match result {
                    ScreenshareResult::Copied => {
                        this.finished.set(true);
                        this.resource.send_ready();
                    }
                    ScreenshareResult::NotCopied => {
                        this.finished.set(true);
                        this.resource
                            .send_failed(icc::ExtImageCopyCaptureFrameV1FailureReason::UNKNOWN);
                    }
                    ScreenshareResult::Timestamp => {
                        let (hi, lo, nsec) = presentation_time_now();
                        this.resource.send_presentation_time(hi, lo, nsec);
                    }
                }
            });
            let damage = this.client_damage.borrow().copy();
            let error = this.frame.pin().share(this.buffer.get(), &damage, callback);

            match error {
                ScreenshareError::None => {}
                ScreenshareError::NoBuffer => this.resource.error(
                    icc::ExtImageCopyCaptureFrameV1Error::NO_BUFFER,
                    "no buffer attached",
                ),
                ScreenshareError::BufferSize | ScreenshareError::BufferFormat => {
                    this.fail(icc::ExtImageCopyCaptureFrameV1FailureReason::BUFFER_CONSTRAINTS)
                }
                ScreenshareError::Stopped => {
                    this.fail(icc::ExtImageCopyCaptureFrameV1FailureReason::STOPPED)
                }
                ScreenshareError::Unknown => {
                    this.fail(icc::ExtImageCopyCaptureFrameV1FailureReason::UNKNOWN)
                }
            }
        });

        s.client_damage.borrow_mut().clear();

        if !s.frame.valid() {
            return s;
        }

        // TODO: see ScreenshareFrame::share() for "add a damage ring for output damage since last shared frame"
        let buffer_size = s.session.pin().buffer_size.get();
        s.resource
            .send_damage(0, 0, buffer_size.x as i32, buffer_size.y as i32);

        s.resource.send_transform(s.frame.pin().transform());
        s
    }

    /// Handles fail.
    fn fail(&self, reason: icc::ExtImageCopyCaptureFrameV1FailureReason) {
        if self.finished.get() {
            return;
        }

        self.finished.set(true);
        self.resource.send_failed(reason);
        self.frame.reset();
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }
}

/// The signal listeners of the image copy capture session.
#[derive(Default)]
struct ImageCopyCaptureSessionListeners {
    constraints_changed: ListenerHandle,
    stopped: ListenerHandle,
}

/// The image copy capture session.
pub struct ImageCopyCaptureSession {
    resource: Sp<icc::ExtImageCopyCaptureSessionV1>,

    source: Sp<ImageCaptureSource>,
    session: Up<ScreenshareSession>,
    frame: Mut<Wp<ImageCopyCaptureFrame>>,

    buffer_size: Mut<Vector2D>,
    paint_cursor: bool,

    listeners: Mut<ImageCopyCaptureSessionListeners>,

    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub(crate) self_: Mut<Wp<ImageCopyCaptureSession>>,
}

impl Object for ImageCopyCaptureSession {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if self.session.valid() {
            self.session.stop();
        }
        if self.resource.resource().is_some() {
            self.resource.send_stopped();
        }
    }
}
hyperwm_utils::impl_castable!(ImageCopyCaptureSession);

impl ImageCopyCaptureSession {
    /// Creates a capture session for `source` with the manager options.
    pub fn new(
        this: &Wp<ImageCopyCaptureSession>,
        resource: Sp<icc::ExtImageCopyCaptureSessionV1>,
        source: Sp<ImageCaptureSource>,
        options: icc::ExtImageCopyCaptureManagerV1Options,
    ) -> ImageCopyCaptureSession {
        let mut s = ImageCopyCaptureSession {
            resource,
            source,
            session: Up::null(),
            frame: Mut::new(Wp::null()),
            buffer_size: Mut::new(Vector2D::new(0.0, 0.0)),
            paint_cursor: options.contains(icc::ExtImageCopyCaptureManagerV1Options::PAINT_CURSORS),
            listeners: Mut::new(ImageCopyCaptureSessionListeners::default()),
            self_: Mut::new(Wp::null()),
        };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_COPY_CAPTURE.pin().destroy_session(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_COPY_CAPTURE.pin().destroy_session(&this);
            }
        });

        let t = this.clone();
        s.resource.set_create_frame(move |mgr, id| {
            let this = t.pin();
            if !this.frame.get().expired() {
                log!(
                    Err,
                    "Duplicate frame in session for source: \"{}\"",
                    this.source.get_name()
                );
                this.resource.error(
                    icc::ExtImageCopyCaptureSessionV1Error::DUPLICATE_FRAME,
                    "duplicate frame",
                );
                return;
            }

            let resource = icc::ExtImageCopyCaptureFrameV1::new(&mgr.client(), mgr.version(), id);
            let self_ = this.self_.get();
            let pframe =
                make_shared_cyclic(|f| ImageCopyCaptureFrame::new(f, resource, self_.clone()));
            PROTO_IMAGE_COPY_CAPTURE.pin().frames.push(pframe.clone());

            this.frame.set(pframe.downgrade());
        });

        let client = Some(s.resource.client());
        let screenshare = mgr().pin();
        if s.source.monitor.valid() {
            s.session = screenshare.new_session_monitor(client, s.source.monitor.lock());
        } else if s.source.window.valid() {
            s.session = screenshare.new_session_window(client, s.source.window.lock());
        } else if s.source.workspace.valid() {
            s.session = screenshare.new_session_workspace(client, s.source.workspace.clone());
        }
        drop(screenshare);

        if !s.session.valid() || !s.session.is_active() {
            s.resource.send_stopped();
            return s;
        }

        s.send_constraints();

        let t = this.clone();
        let constraints_changed = s.session.events.constraints_changed.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            let frame = this.frame.get();
            if let Some(frame) = frame.try_pin()
                && frame.captured.get()
                && this.buffer_size.get() != this.session.buffer_size()
            {
                frame.fail(icc::ExtImageCopyCaptureFrameV1FailureReason::BUFFER_CONSTRAINTS);
            }
            this.send_constraints();
        });
        let t = this.clone();
        let stopped = s.session.events.stopped.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            let frame = this.frame.get();
            if let Some(frame) = frame.try_pin()
                && frame.captured.get()
            {
                frame.fail(icc::ExtImageCopyCaptureFrameV1FailureReason::STOPPED);
            }
            this.resource.send_stopped();
        });
        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.constraints_changed = constraints_changed;
            l.stopped = stopped;
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }

    /// Sends the constraints event.
    fn send_constraints(&self) {
        let formats = self.session.allowed_formats();

        if formats.is_empty() {
            self.session.stop();
            return;
        }

        // Without linux-dmabuf there are no dmabuf constraints (see the file header).
        let dmabuf = PROTO_LINUX_DMA.try_pin().map(|p| p.get_main_device());

        for format in formats {
            self.resource
                .send_shm_format(WlShmFormat(drm_to_shm(format)));

            if dmabuf.is_some() {
                self.resource
                    .send_dmabuf_format(format, &modifiers_array(format));
            }
        }

        if let Some(device) = dmabuf {
            self.resource.send_dmabuf_device(&device.to_ne_bytes());
        }

        self.buffer_size.set(self.session.buffer_size());
        let size = self.buffer_size.get();
        self.resource.send_buffer_size(size.x as u32, size.y as u32);

        self.resource.send_done();
    }

    /// The screen sharing session behind the resource (for tests).
    pub fn screenshare_session(&self) -> Wp<ScreenshareSession> {
        self.session.downgrade()
    }
}

/// The signal listeners of the image copy capture cursor session.
#[derive(Default)]
struct ImageCopyCaptureCursorSessionListeners {
    constraints_changed: ListenerHandle,
    stopped: ListenerHandle,
    commit: ListenerHandle,
}

/// The image copy capture cursor session.
pub struct ImageCopyCaptureCursorSession {
    resource: Sp<icc::ExtImageCopyCaptureCursorSessionV1>,
    source: Sp<ImageCaptureSource>,
    pointer: Sp<WlPointerResource>,

    // cursor session stuff
    entered: Mut<bool>,
    pos: Mut<Vector2D>,
    hotspot: Mut<Vector2D>,

    // capture session stuff
    session_resource: Mut<Sp<icc::ExtImageCopyCaptureSessionV1>>,
    session: Mut<Up<CursorshareSession>>,
    buffer_size: Mut<Vector2D>,

    // frame stuff
    frame_resource: Mut<Sp<icc::ExtImageCopyCaptureFrameV1>>,
    captured: Mut<bool>,
    buffer: Mut<Sp<dyn ICompositorBuffer>>,
    /// Whether the cursor frame sent `ready` or `failed` (see the file
    /// header).
    frame_finished: Mut<bool>,

    listeners: Mut<ImageCopyCaptureCursorSessionListeners>,
}

impl Object for ImageCopyCaptureCursorSession {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.destroy_capture_session();
    }
}
hyperwm_utils::impl_castable!(ImageCopyCaptureCursorSession);

impl ImageCopyCaptureCursorSession {
    /// Creates a cursor session for `source` and `pointer`.
    pub fn new(
        this: &Wp<ImageCopyCaptureCursorSession>,
        resource: Sp<icc::ExtImageCopyCaptureCursorSessionV1>,
        source: Sp<ImageCaptureSource>,
        pointer: Sp<WlPointerResource>,
    ) -> ImageCopyCaptureCursorSession {
        let s = ImageCopyCaptureCursorSession {
            resource,
            source,
            pointer,
            entered: Mut::new(false),
            pos: Mut::new(Vector2D::new(0.0, 0.0)),
            hotspot: Mut::new(Vector2D::new(0.0, 0.0)),
            session_resource: Mut::new(Sp::null()),
            session: Mut::new(Up::null()),
            buffer_size: Mut::new(Vector2D::new(0.0, 0.0)),
            frame_resource: Mut::new(Sp::null()),
            captured: Mut::new(false),
            buffer: Mut::new(Sp::null()),
            frame_finished: Mut::new(false),
            listeners: Mut::new(ImageCopyCaptureCursorSessionListeners::default()),
        };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_COPY_CAPTURE.pin().destroy_cursor_session(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_IMAGE_COPY_CAPTURE.pin().destroy_cursor_session(&this);
            }
        });

        let t = this.clone();
        s.resource.set_get_capture_session(move |mgr, id| {
            let this = t.pin();
            if this.session.valid() || this.session_resource.get().valid() {
                log!(
                    Err,
                    "Duplicate cursor copy capture session for source: \"{}\"",
                    this.source.get_name()
                );
                this.resource.error(
                    icc::ExtImageCopyCaptureCursorSessionV1Error::DUPLICATE_SESSION,
                    "duplicate session",
                );
                return;
            }

            let session_resource =
                icc::ExtImageCopyCaptureSessionV1::new(&mgr.client(), mgr.version(), id);
            this.session_resource.set(session_resource.clone());

            let tt = t.clone();
            session_resource.set_destroy(move |_| {
                if let Some(this) = tt.try_pin() {
                    this.destroy_capture_session();
                }
            });
            let tt = t.clone();
            session_resource.set_on_destroy(move |_| {
                if let Some(this) = tt.try_pin() {
                    this.destroy_capture_session();
                }
            });

            let tt = t.clone();
            session_resource.set_create_frame(move |mgr, id| {
                let Some(this) = tt.try_pin() else { return };
                if !this.session_resource.get().valid() {
                    return;
                }

                if this.frame_resource.get().valid() {
                    log!(
                        Err,
                        "Duplicate frame in session for source: \"{}\"",
                        this.source.get_name()
                    );
                    this.resource.error(
                        icc::ExtImageCopyCaptureSessionV1Error::DUPLICATE_FRAME,
                        "duplicate frame",
                    );
                    return;
                }

                this.create_frame(
                    &tt,
                    icc::ExtImageCopyCaptureFrameV1::new(&mgr.client(), mgr.version(), id),
                );
            });

            // Workspace captures are a cursor-free placeholder for now.
            if !this.source.valid()
                || this.source.workspace.valid()
                || (!this.source.monitor.valid() && !this.source.window.valid())
            {
                session_resource.send_stopped();
                return;
            }

            let session =
                mgr_pin().new_cursor_session(Some(mgr.client()), this.pointer.downgrade());
            this.session.set(session);
            if !this.session.valid() {
                session_resource.send_stopped();
                return;
            }

            this.send_constraints();

            let tt = t.clone();
            let constraints_changed =
                this.session
                    .pin()
                    .events
                    .constraints_changed
                    .listen(move |_| {
                        if let Some(this) = tt.try_pin() {
                            this.send_constraints();
                        }
                    });
            let tt = t.clone();
            let stopped = this.session.pin().events.stopped.listen(move |_| {
                if let Some(this) = tt.try_pin() {
                    this.destroy_capture_session();
                }
            });
            {
                let mut l = this.listeners.borrow_mut(); // leaf
                l.constraints_changed = constraints_changed;
                l.stopped = stopped;
            }
        });

        if !s.source.valid()
            || s.source.workspace.valid()
            || (!s.source.monitor.valid() && !s.source.window.valid())
        {
            return s;
        }

        let pmonitor = s.source_monitor();
        if !pmonitor.valid() {
            return s;
        }

        // TODO: add listeners for source being destroyed
        s.send_cursor_events();
        let t = this.clone();
        // The listener does not hold the monitor (see the file header).
        let commit = pmonitor.events.commit.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.send_cursor_events();
            }
        });
        s.listeners.borrow_mut().commit = commit;
        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }

    /// The monitor of the source: its own monitor, or that of its window when the source has none (see the file header).
    fn source_monitor(&self) -> MonitorSp {
        if self.source.monitor.expired() {
            match self.source.window.try_pin() {
                Some(window) => window.monitor.get().lock(),
                None => MonitorSp::null(),
            }
        } else {
            self.source.monitor.lock()
        }
    }

    /// Destroys the capture session.
    fn destroy_capture_session(&self) {
        let old = {
            let mut l = self.listeners.borrow_mut(); // leaf
            (
                std::mem::take(&mut l.constraints_changed),
                std::mem::take(&mut l.stopped),
            )
        };
        drop(old);

        let frame_resource = self.frame_resource.get();
        if self.session.valid() && frame_resource.valid() && frame_resource.resource().is_some() {
            frame_resource.send_failed(icc::ExtImageCopyCaptureFrameV1FailureReason::STOPPED);
        }
        drop(frame_resource);
        self.frame_resource.reset();

        self.session_resource.reset();
        let old = self.session.replace(Up::null());
        drop(old);
    }

    /// Creates the frame.
    fn create_frame(
        &self,
        this: &Wp<ImageCopyCaptureCursorSession>,
        resource: Sp<icc::ExtImageCopyCaptureFrameV1>,
    ) {
        self.frame_resource.set(resource.clone());
        self.captured.set(false);
        self.frame_finished.set(false);
        self.buffer.reset();

        let t = this.clone();
        resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                this.frame_resource.reset();
            }
        });
        let t = this.clone();
        resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                this.frame_resource.reset();
            }
        });

        let t = this.clone();
        resource.set_attach_buffer(move |_, buf| {
            let this = t.pin();
            let frame = this.frame_resource.get();
            if !frame.valid() || frame.resource().is_none() {
                return;
            }

            if this.captured.get() {
                log!(
                    Err,
                    "Frame already captured in attach_buffer, {:x}",
                    &*this as *const ImageCopyCaptureCursorSession as usize
                );
                frame.error(
                    icc::ExtImageCopyCaptureFrameV1Error::ALREADY_CAPTURED,
                    "already captured",
                );
                this.frame_resource.reset();
                return;
            }

            let pbufferres = WlBufferResource::from_resource(buf);
            if !pbufferres.valid() || !pbufferres.buffer.get().valid() {
                log!(
                    Err,
                    "Invalid buffer in attach_buffer {:x}",
                    &*this as *const ImageCopyCaptureCursorSession as usize
                );
                frame.error(u32::MAX, "invalid buffer");
                this.frame_resource.reset();
                return;
            }

            this.buffer.set(pbufferres.buffer.get().lock());
        });

        let t = this.clone();
        resource.set_damage_buffer(move |_, x, y, w, h| {
            let this = t.pin();
            let frame = this.frame_resource.get();
            if !frame.valid() || frame.resource().is_none() {
                return;
            }

            if this.captured.get() {
                log!(
                    Err,
                    "Frame already captured in damage_buffer, {:x}",
                    &*this as *const ImageCopyCaptureCursorSession as usize
                );
                frame.error(
                    icc::ExtImageCopyCaptureFrameV1Error::ALREADY_CAPTURED,
                    "already captured",
                );
                this.frame_resource.reset();
                return;
            }

            if x < 0 || y < 0 || w <= 0 || h <= 0 {
                frame.error(
                    icc::ExtImageCopyCaptureFrameV1Error::INVALID_BUFFER_DAMAGE,
                    "invalid buffer damage",
                );
                this.frame_resource.reset();
            }

            // we don't really need to keep track of damage for cursor frames because we will just copy the whole thing
        });

        let t = this.clone();
        resource.set_capture(move |_| {
            let this = t.pin();
            let frame = this.frame_resource.get();
            if !frame.valid() || frame.resource().is_none() {
                return;
            }

            if this.captured.get() {
                log!(
                    Err,
                    "Frame already captured in capture, {:x}",
                    &*this as *const ImageCopyCaptureCursorSession as usize
                );
                frame.error(
                    icc::ExtImageCopyCaptureFrameV1Error::ALREADY_CAPTURED,
                    "already captured",
                );
                this.frame_resource.reset();
                return;
            }

            if !this.session.valid() {
                this.captured.set(true);
                this.frame_finished.set(true);
                frame.send_failed(icc::ExtImageCopyCaptureFrameV1FailureReason::STOPPED);
                return;
            }

            let pmonitor = this.source_monitor();

            let source = this.source.clone();
            let source_box = source_box_callback(move || {
                if source.valid() {
                    source.logical_box()
                } else {
                    Default::default()
                }
            });
            let tt = t.clone();
            let callback = ScreenshareFrame::make_callback(move |result| {
                let Some(this) = tt.try_pin() else { return };
                // The frame resource may be gone (see the file header).
                let frame = this.frame_resource.get();
                if !frame.valid() {
                    return;
                }
                match result {
                    ScreenshareResult::Copied => {
                        this.frame_finished.set(true);
                        frame.send_ready();
                    }
                    ScreenshareResult::NotCopied => {
                        this.frame_finished.set(true);
                        frame.send_failed(icc::ExtImageCopyCaptureFrameV1FailureReason::UNKNOWN);
                    }
                    ScreenshareResult::Timestamp => {
                        let (hi, lo, nsec) = presentation_time_now();
                        frame.send_presentation_time(hi, lo, nsec);
                    }
                }
            });
            let error = this
                .session
                .pin()
                .share(pmonitor, this.buffer.get(), source_box, callback);

            let frame = this.frame_resource.get();
            if !frame.valid() {
                return;
            }

            match error {
                ScreenshareError::None => this.captured.set(true),
                ScreenshareError::NoBuffer => {
                    frame.error(
                        icc::ExtImageCopyCaptureFrameV1Error::NO_BUFFER,
                        "no buffer attached",
                    );
                    this.frame_resource.reset();
                }
                ScreenshareError::BufferSize | ScreenshareError::BufferFormat => {
                    frame.send_failed(
                        icc::ExtImageCopyCaptureFrameV1FailureReason::BUFFER_CONSTRAINTS,
                    );
                }
                ScreenshareError::Stopped => {
                    frame.send_failed(icc::ExtImageCopyCaptureFrameV1FailureReason::STOPPED);
                }
                ScreenshareError::Unknown => {
                    // `failed` is sent once (see the file header).
                    if !this.frame_finished.get() {
                        frame.send_failed(icc::ExtImageCopyCaptureFrameV1FailureReason::UNKNOWN);
                    }
                }
            }
        });

        if !self.session.valid() {
            return;
        }

        // we should always copy over the entire cursor image, it doesn't cost much
        let size = self.buffer_size.get();
        resource.send_damage(0, 0, size.x as i32, size.y as i32);

        // Images are always sent in NORMAL transforms
        resource.send_transform(WlOutputTransform::NORMAL);
    }

    /// Sends the constraints event.
    fn send_constraints(&self) {
        let session_resource = self.session_resource.get();
        if !self.session.valid() || !session_resource.valid() {
            return;
        }

        let format = self.session.pin().format();
        if format == hyperwm_drm::DRM_FORMAT_INVALID {
            self.session.pin().stop();
            return;
        }

        session_resource.send_shm_format(WlShmFormat(drm_to_shm(format)));

        // Without linux-dmabuf there are no dmabuf constraints (see the file header).
        if let Some(device) = PROTO_LINUX_DMA.try_pin().map(|p| p.get_main_device()) {
            session_resource.send_dmabuf_format(format, &modifiers_array(format));
            session_resource.send_dmabuf_device(&device.to_ne_bytes());
        }

        self.buffer_size.set(self.session.pin().buffer_size());
        let size = self.buffer_size.get();
        session_resource.send_buffer_size(size.x as u32, size.y as u32);

        session_resource.send_done();
    }

    /// Sends the cursor events event.
    fn send_cursor_events(&self) {
        let perm = G_DYNAMIC_PERMISSION_MANAGER.pin().client_permission_mode(
            Some(&self.resource.client()),
            DynamicPermissionType::CursorPos,
        );
        if perm != DynamicPermissionAllowMode::Allow {
            return;
        }

        let source_box = self.source.logical_box();
        let pointer = pointer_manager::mgr().pin();
        let overlaps = pointer.get_cursor_box_global().overlaps(&source_box);

        if self.entered.get() && !overlaps {
            self.entered.set(false);
            self.resource.send_leave();
            return;
        } else if !self.entered.get() && overlaps {
            self.entered.set(true);
            self.resource.send_enter();
        }

        if !overlaps {
            return;
        }

        let pos = pointer.untransformed_position() - source_box.pos();
        if pos != self.pos.get() {
            self.pos.set(pos);
            self.resource.send_position(pos.x as i32, pos.y as i32);
        }

        let hotspot = pointer.hotspot();
        if hotspot != self.hotspot.get() {
            self.hotspot.set(hotspot);
            self.resource
                .send_hotspot(hotspot.x as i32, hotspot.y as i32);
        }
    }
}

/// The pinned screenshare manager.
fn mgr_pin() -> hyperwm_utils::memory::Pinned<
    crate::managers::screenshare::screenshare_manager::ScreenshareManager,
> {
    mgr().pin()
}

/// The image copy capture protocol: its global and bound objects.
pub struct ImageCopyCaptureProtocol {
    pub(crate) base: WaylandProtocolBase,

    managers: Mut<Vec<Sp<icc::ExtImageCopyCaptureManagerV1>>>,
    sessions: Mut<Vec<Sp<ImageCopyCaptureSession>>>,
    cursor_sessions: Mut<Vec<Sp<ImageCopyCaptureCursorSession>>>,

    frames: Mut<Vec<Sp<ImageCopyCaptureFrame>>>,
}

impl Object for ImageCopyCaptureProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ImageCopyCaptureProtocol: dyn IWaylandProtocol);

impl ImageCopyCaptureProtocol {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ImageCopyCaptureProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ImageCopyCaptureProtocol {
        ImageCopyCaptureProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            sessions: Mut::new(Vec::new()),
            cursor_sessions: Mut::new(Vec::new()),
            frames: Mut::new(Vec::new()),
        }
    }

    /// Destroys the manager.
    pub fn destroy_manager(&self, resource: &icc::ExtImageCopyCaptureManagerV1) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the session.
    pub fn destroy_session(&self, resource: &ImageCopyCaptureSession) {
        self.sessions.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the cursor session.
    pub fn destroy_cursor_session(&self, resource: &ImageCopyCaptureCursorSession) {
        self.cursor_sessions
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the frame.
    pub fn destroy_frame(&self, resource: &ImageCopyCaptureFrame) {
        self.frames.erase_if(|other| other.points_to(resource));
    }

    /// The live capture sessions (for tests).
    pub fn sessions(&self) -> Vec<Sp<ImageCopyCaptureSession>> {
        self.sessions.snapshot()
    }

    /// The number of live cursor sessions (for tests).
    pub fn cursor_session_count(&self) -> usize {
        self.cursor_sessions.len()
    }

    /// The number of live frames (for tests).
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }
}

impl IWaylandProtocol for ImageCopyCaptureProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = icc::ExtImageCopyCaptureManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());

        if resource.resource().is_none() {
            client.post_no_memory();
            self.managers.pop();
            return;
        }

        resource.set_destroy(|mgr| PROTO_IMAGE_COPY_CAPTURE.pin().destroy_manager(mgr));
        resource.set_on_destroy(|mgr| PROTO_IMAGE_COPY_CAPTURE.pin().destroy_manager(mgr));

        resource.set_create_session(|mgr, id, source, options| {
            let source = PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .source_from_resource(source);
            if !source.valid() {
                log!(
                    Err,
                    "Client tried to create image copy capture session from invalid source"
                );
                mgr.error(u32::MAX, "invalid image capture source");
                return;
            }

            if options.0 > 1 {
                log!(
                    Err,
                    "Client tried to create image copy capture session with invalid options"
                );
                mgr.error(
                    icc::ExtImageCopyCaptureManagerV1Error::INVALID_OPTION,
                    "Options can't be above 1",
                );
                return;
            }

            let resource = icc::ExtImageCopyCaptureSessionV1::new(&mgr.client(), mgr.version(), id);
            let psession = make_shared_cyclic(|this| {
                ImageCopyCaptureSession::new(this, resource, source.clone(), options)
            });
            PROTO_IMAGE_COPY_CAPTURE
                .pin()
                .sessions
                .push(psession.clone());
            psession.self_.set(psession.downgrade());
            log!(
                Info,
                "New image copy capture session for source ({}): \"{}\"",
                source.get_type_name(),
                source.get_name()
            );
        });

        resource.set_create_pointer_cursor_session(|mgr, id, source, pointer| {
            let source = PROTO_IMAGE_CAPTURE_SOURCE
                .pin()
                .source_from_resource(source);
            if !source.valid() {
                log!(
                    Err,
                    "Client tried to create image copy capture session from invalid source"
                );
                mgr.error(u32::MAX, "invalid image capture source");
                return;
            }

            let perm = G_DYNAMIC_PERMISSION_MANAGER
                .pin()
                .client_permission_mode(Some(&mgr.client()), DynamicPermissionType::CursorPos);
            if perm == DynamicPermissionAllowMode::Deny {
                return;
            }

            let resource =
                icc::ExtImageCopyCaptureCursorSessionV1::new(&mgr.client(), mgr.version(), id);
            let pointer = WlPointerResource::from_resource(pointer);
            let psession = make_shared_cyclic(|this| {
                ImageCopyCaptureCursorSession::new(this, resource, source.clone(), pointer)
            });
            PROTO_IMAGE_COPY_CAPTURE
                .pin()
                .cursor_sessions
                .push(psession);

            log!(
                Info,
                "New image copy capture cursor session for source ({}): \"{}\"",
                source.get_type_name(),
                source.get_name()
            );
        });
    }
}

global!(
    /// The process-wide `ImageCopyCaptureProtocol` instance.
    pub static PROTO_IMAGE_COPY_CAPTURE: ImageCopyCaptureProtocol
);
