// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// The private constructor captures `this`, so the manager builds the session with `make_unique_cyclic`; the client is an `Option<Client>`.
// The shm path needs no read format choice: the Vulkan framebuffer's read-back converts to the buffer's DRM format itself.
// A renderer without a backend makes no framebuffer; the shm copy fails instead of dereferencing null.
// HyperWM: the cursor is drawn into a buffer described as sRGB (`default_srgb_image_description`), as the monitor and window copies are; without it the renderer falls back to the work buffer's description, which is linear on an HDR output (docs/PICTURE.md).

use std::rc::Rc;

use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::Client;

use crate::desktop::desktop_types::MonitorSp;
use crate::helpers::cm::color_management::default_srgb_image_description;
use crate::helpers::color::{ColorRgba, colors};
use crate::helpers::format::{DrmFormatCode, get_pixel_format_from_drm};
use crate::log;
use crate::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType,
};
use crate::managers::screenshare::screenshare_frame::{AbortRenderGuard, permission};
use crate::managers::screenshare::screenshare_manager::{
    ScreenshareCallback, ScreenshareError, ScreenshareResult, SourceBoxCallback,
};
use crate::pointer::pointer_manager;
use crate::protocols::core::seat::WlPointerResource;
use crate::protocols::types::buffer::{CompositorBufferReference, ICompositorBuffer};
use crate::render::context::RenderContext;
use crate::render::pass::clear_pass_element::ClearData;
use crate::render::pass::tex_pass_element::TexRenderData;
use crate::render::renderer::G_RENDERER;

/// The cursorshare session events.
#[derive(Default)]
pub struct CursorshareSessionEvents {
    pub stopped: SignalT<()>,
    pub constraints_changed: SignalT<()>,
}

/// The pending cursor frame.
#[derive(Clone)]
struct PendingCursorFrame {
    pending: bool,
    monitor: MonitorSp,
    buffer: Sp<dyn ICompositorBuffer>,
    source_box_callback: Option<SourceBoxCallback>,
    callback: Option<ScreenshareCallback>,
}

impl Default for PendingCursorFrame {
    fn default() -> Self {
        PendingCursorFrame {
            pending: false,
            monitor: Sp::null(),
            buffer: Sp::null(),
            source_box_callback: None,
            callback: None,
        }
    }
}

/// The listeners of the cursorshare session.
#[derive(Default)]
struct CursorshareSessionListeners {
    pointer_destroyed: ListenerHandle,
    cursor_changed: ListenerHandle,
}

/// The cursorshare session.
pub struct CursorshareSession {
    pub events: CursorshareSessionEvents,

    pub(crate) self_: Mut<Wp<CursorshareSession>>,
    stopped: Mut<bool>,
    constraints_changed: Mut<bool>,

    client: Option<Client>,
    pointer: Wp<WlPointerResource>,

    // constraints
    format: Mut<DrmFormatCode>,
    hotspot: Mut<Vector2D>,
    buffer_size: Mut<Vector2D>,

    pending_frame: Mut<PendingCursorFrame>,

    listeners: Mut<CursorshareSessionListeners>,
}

impl Object for CursorshareSession {
    /// Releases the resources of the object.
    fn destructor(&self) {
        self.stop();
    }
}
hyperwm_utils::impl_castable!(CursorshareSession);

impl CursorshareSession {
    /// Creates a cursor session for a client's pointer.
    pub(crate) fn new(
        this: &Wp<CursorshareSession>,
        client: Option<Client>,
        pointer: Wp<WlPointerResource>,
    ) -> CursorshareSession {
        let s = CursorshareSession {
            events: CursorshareSessionEvents::default(),
            self_: Mut::new(Wp::null()),
            stopped: Mut::new(false),
            constraints_changed: Mut::new(true),
            client,
            pointer,
            format: Mut::new(0),
            hotspot: Mut::new(Vector2D::new(0.0, 0.0)),
            buffer_size: Mut::new(Vector2D::new(0.0, 0.0)),
            pending_frame: Mut::new(PendingCursorFrame::default()),
            listeners: Mut::new(CursorshareSessionListeners::default()),
        };

        let t = this.clone();
        let pointer_destroyed = s.pointer.pin().events.destroyed.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.stop();
            }
        });
        let t = this.clone();
        let cursor_changed = pointer_manager::mgr()
            .pin()
            .events
            .cursor_changed
            .listen(move |_| {
                let Some(this) = t.try_pin() else { return };
                this.calculate_constraints();
                this.events.constraints_changed.emit(());

                if this.pending_frame.borrow().pending {
                    if this.copy() {
                        return;
                    }

                    log!(Err, "Failed to copy cursor image for cursor share");
                    let callback = this.pending_frame.borrow().callback.clone();
                    if let Some(callback) = callback {
                        callback(ScreenshareResult::NotCopied);
                    }
                    this.pending_frame.borrow_mut().pending = false;
                }
            });
        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.pointer_destroyed = pointer_destroyed;
            l.cursor_changed = cursor_changed;
        }

        s.calculate_constraints();
        s
    }

    pub fn stop(&self) {
        if self.stopped.get() {
            return;
        }
        self.stopped.set(true);
        self.events.stopped.emit(());
    }

    fn calculate_constraints(&self) {
        let cursor_image = pointer_manager::mgr().pin().current_cursor_image();
        self.constraints_changed.set(true);

        // cursor is hidden, keep the previous constraints and render 0 alpha
        if !cursor_image.p_buffer.valid() {
            return;
        }

        // TODO: should cursor share have a format bit flip for RGBA?
        let attrs = cursor_image.p_buffer.shm();
        if attrs.success {
            self.format.set(attrs.format);
        } else {
            // we only have shm cursors
            return;
        }

        self.hotspot.set(cursor_image.hotspot);
        self.buffer_size.set(cursor_image.size);
    }

    /// Shares the cursor of a monitor into a buffer, with a source box callback
    /// and a result callback.
    // TODO: allow render to buffer without monitor and remove monitor param
    pub fn share(
        &self,
        monitor: MonitorSp,
        buffer: Sp<dyn ICompositorBuffer>,
        source_box_callback: SourceBoxCallback,
        callback: ScreenshareCallback,
    ) -> ScreenshareError {
        if self.stopped.get()
            || self.pointer.expired()
            || self.buffer_size.get() == Vector2D::new(0.0, 0.0)
        {
            return ScreenshareError::Stopped;
        }

        if !buffer.valid() || {
            let resource = buffer.compositor_buffer_base().resource.get();
            !resource.valid() || !resource.good()
        } {
            log!(Err, "Client requested sharing to an invalid buffer");
            return ScreenshareError::NoBuffer;
        }

        if buffer.buffer_base().size.get() != self.buffer_size.get() {
            log!(Err, "Client requested sharing to an invalid buffer size");
            return ScreenshareError::BufferSize;
        }

        let buf_format = if buffer.dmabuf().success {
            buffer.dmabuf().format
        } else if buffer.shm().success {
            buffer.shm().format
        } else {
            log!(Err, "Client requested sharing to an invalid buffer");
            return ScreenshareError::NoBuffer;
        };

        if buf_format != self.format.get() {
            log!(
                Err,
                "Invalid format {} in {:x}",
                buf_format,
                self as *const Self as usize
            );
            return ScreenshareError::BufferFormat;
        }

        let old = self.pending_frame.replace(PendingCursorFrame {
            pending: true,
            monitor,
            buffer,
            source_box_callback: Some(source_box_callback),
            callback: Some(callback.clone()),
        });
        drop(old);

        // nothing changed, then delay copy until contraints changed
        if !self.constraints_changed.get() {
            return ScreenshareError::None;
        }

        if !self.copy() {
            log!(Err, "Failed to copy cursor image for cursor share");
            callback(ScreenshareResult::NotCopied);
            self.pending_frame.borrow_mut().pending = false;
            return ScreenshareError::Unknown;
        }

        ScreenshareError::None
    }

    fn render(&self, ctx: &RenderContext) {
        let renderer = G_RENDERER.pin();
        let perm = permission(self.client.as_ref(), DynamicPermissionType::CursorPos);

        let pointer = pointer_manager::mgr().pin();
        let cursor_image = pointer.current_cursor_image();
        let cursor_surface = pointer.current_cursor_surface();

        // TODO: implement a monitor independent render mode to buffer that does this in the renderer's begin() or something like that
        ctx.data.borrow_mut().transform_damage = false;
        let size = self.buffer_size.get();
        renderer.set_viewport(0, 0, size.x as i32, size.y as i32);

        let source_box_callback = self.pending_frame.borrow().source_box_callback.clone();
        let source_box = source_box_callback.map(|cb| cb()).unwrap_or_default();
        let overlaps = pointer.get_cursor_box_global().overlaps(&source_box);
        drop(pointer);
        renderer.start_render_pass(ctx);
        if perm != DynamicPermissionAllowMode::Allow || !overlaps {
            // render black when not allowed
            renderer.draw_clear(
                ctx,
                &ClearData {
                    color: *colors::BLACK,
                },
                &Region::new(),
            );
        } else if !cursor_image.p_buffer.valid()
            || !cursor_surface.valid()
            || !cursor_image.buffer_tex.valid()
        {
            // render clear when cursor is probably hidden
            renderer.draw_clear(
                ctx,
                &ClearData {
                    color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
                },
                &Region::new(),
            );
        } else {
            // render cursor
            let tex_size = cursor_image.buffer_tex.texture_base().size.get();
            renderer.draw_tex(
                ctx,
                &TexRenderData {
                    tex: cursor_image.buffer_tex.clone(),
                    box_: CBox::from_pos_size(Vector2D::default(), tex_size),
                    ..TexRenderData::default()
                },
                &Region::new(),
            );
        }

        ctx.data.borrow_mut().block_screen_shader = true;
    }

    fn copy(&self) -> bool {
        let renderer = G_RENDERER.pin();
        if renderer.context().active() {
            return false;
        }

        let pending = self.pending_frame.get();
        let Some(callback) = pending.callback.clone() else {
            return false;
        };
        if !pending.monitor.valid()
            || !pending.monitor.enabled.get()
            || pending.source_box_callback.is_none()
        {
            return false;
        }

        // FIXME: this doesn't really make sense but just to be safe
        callback(ScreenshareResult::Timestamp);

        if renderer.context().active() {
            return false;
        }

        let size = self.buffer_size.get();
        let format = self.format.get();
        let mut fake_damage = Region::from_rect(0.0, 0.0, i16::MAX as f64, i16::MAX as f64);
        let dmabuf = pending.buffer.dmabuf();
        let shm = pending.buffer.shm();
        if dmabuf.success {
            if dmabuf.format != format {
                log!(Err, "Can't copy: invalid format");
                return false;
            }

            if !renderer.begin_render_to_buffer(
                &pending.monitor,
                &mut fake_damage,
                pending.buffer.clone(),
                true,
            ) {
                log!(Err, "Can't copy: failed to begin rendering to dmabuf");
                return false;
            }
            let mut cleanup = AbortRenderGuard::new();
            // see the file header (sRGB target)
            let out_fb = renderer.context().data.borrow().out_fb.clone();
            if out_fb.valid() {
                out_fb.set_image_description(default_srgb_image_description());
            }

            self.render(renderer.context());

            cleanup.finishing = true;
            let callback = callback.clone();
            renderer.end_render(Some(Box::new(move || {
                callback(ScreenshareResult::Copied);
            })));
        } else if shm.success {
            let pformat = get_pixel_format_from_drm(format);

            if shm.format != format || pformat.is_none() {
                log!(Err, "Can't copy: invalid format");
                return false;
            }

            let out_fb = renderer.create_fb("");
            // see the file header (no framebuffer without a backend).
            if !out_fb.valid() {
                return false;
            }
            out_fb.alloc(size.x as i32, size.y as i32, format);
            // see the file header (sRGB target)
            out_fb.set_image_description(default_srgb_image_description());

            if !renderer.begin_full_fake_render(&pending.monitor, &mut fake_damage, out_fb.clone())
            {
                log!(Err, "Can't copy: failed to begin rendering to shm");
                return false;
            }
            let mut cleanup = AbortRenderGuard::new();

            self.render(renderer.context());

            cleanup.finishing = true;
            renderer.end_render(None);
            drop(cleanup);

            if !out_fb.read_pixels(
                CompositorBufferReference::new(pending.buffer.clone()),
                0,
                0,
                size.x as u32,
                size.y as u32,
            ) {
                log!(Err, "Can't copy: failed to read cursor pixels to shm");
                return false;
            }

            callback(ScreenshareResult::Copied);
        } else {
            log!(Err, "Can't copy: invalid buffer type");
            return false;
        }

        self.pending_frame.borrow_mut().pending = false;
        self.constraints_changed.set(false);
        true
    }

    pub fn format(&self) -> DrmFormatCode {
        self.format.get()
    }

    pub fn buffer_size(&self) -> Vector2D {
        self.buffer_size.get()
    }

    pub fn hotspot(&self) -> Vector2D {
        self.hotspot.get()
    }
}

/// A source box callback from a closure.
pub fn source_box_callback(f: impl Fn() -> CBox + 'static) -> SourceBoxCallback {
    Rc::new(f)
}
