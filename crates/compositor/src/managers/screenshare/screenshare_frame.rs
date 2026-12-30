// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section
// "Screen sharing".
//
// `ScreenshareCallback` is a shared `Rc<dyn Fn>`, so the copies of it share one closure; the stored member is `Mut<Option<_>>` (docs/CONVENTIONS.md, section 4).
// `AbortRenderGuard` is a drop guard that aborts the render unless `finishing` was set.
// `render_software_cursors_for` draws with the renderer's own context.
// The render context is a `&RenderContext`, borrowed from the renderer pinned for the copy.
// A missing "Permission denied to share screen" texture (the renderer's assets could not render text) leaves the denied frame transparent instead of dereferencing null.
// HyperWM never captures a kiosk output (docs/KIOSK.md section 3): `share` answers a frame whose source sits on a kiosk output (a window or workspace moved there) as one whose monitor is gone, and `copy` fails a frame shared before its output became a kiosk output instead of copying it.
// The ready timestamp is the commit time (the timestamp result right after the output commit), not the page flip.

use std::rc::Rc;

use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_protocols::hyperwm_workspace_image_capture_source_v1::HyperwmWorkspaceImageCaptureSourceManagerV1CaptureMode as CaptureMode;
use hyperwm_protocols::wayland::WlOutputTransform;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};

use crate::desktop::desktop_types::WindowSp;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::focusable::focusable::IFocusable as _;
use crate::desktop::view::popup::Popup;
use crate::desktop::view::surface_tree::popup_owner::IPopupOwner;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric as _};
use crate::desktop::view::view::IView as _;
use crate::desktop::view::window::window::{WindowAlpha, WindowState, valid_mapped_ref};
use crate::desktop::view::wl_surface::WlSurface;
use crate::helpers::cm::color_management::default_srgb_image_description;
use crate::helpers::color::{ColorRgba, colors};
use crate::helpers::format::get_pixel_format_from_drm;
use crate::helpers::time::time::{SteadyDur, steady_now};
use crate::kiosk::kiosk_manager::output_capturable;
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};
use crate::managers::screenshare::screenshare_manager::{
    ScreenshareCallback, ScreenshareError, ScreenshareResult, ScreenshareType,
};
use crate::managers::screenshare::screenshare_session::ScreenshareSession;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::pointer::pointer_manager;
use crate::protocols::color_management::PROTO_COLOR_MANAGEMENT;
use crate::protocols::types::buffer::{CompositorBufferReference, ICompositorBuffer};
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::pass::clear_pass_element::ClearData;
use crate::render::pass::rect_pass_element::RectData;
use crate::render::pass::tex_pass_element::TexRenderData;
use crate::render::renderer::G_RENDERER;
use crate::render::scene::scene_selection::SceneMode;
use crate::render::scene_resources::{SceneBufferDescription, SceneResources};
use crate::render::types::{RenderMode, RenderOptions, RenderPassMode, RenderProjectionType};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The abort render guard.
pub(crate) struct AbortRenderGuard {
    pub(crate) finishing: bool,
}

impl AbortRenderGuard {
    pub(crate) fn new() -> AbortRenderGuard {
        AbortRenderGuard { finishing: false }
    }
}

impl Drop for AbortRenderGuard {
    fn drop(&mut self) {
        if !self.finishing
            && let Some(renderer) = G_RENDERER.try_pin()
        {
            renderer.abort_render();
        }
    }
}

pub(crate) fn permission(
    client: Option<&hyperwm_wayland_server::Client>,
    type_: DynamicPermissionType,
) -> DynamicPermissionAllowMode {
    G_DYNAMIC_PERMISSION_MANAGER
        .pin()
        .client_permission_mode(client, type_)
}

/// The screenshare frame.
pub struct ScreenshareFrame {
    pub(crate) self_: Mut<Wp<ScreenshareFrame>>,
    pub(crate) session: Wp<ScreenshareSession>,
    callback: Mut<Option<ScreenshareCallback>>,
    buffer: Mut<Sp<dyn ICompositorBuffer>>,
    buffer_size: Vector2D,
    /// The damage in buffer coords.
    damage: Mut<Region>,
    pub(crate) shared: Mut<bool>,
    copied: Mut<bool>,
    failed: Mut<bool>,
    /// Whether a dmabuf copy is issued and waiting on its fence.
    copy_in_flight: Mut<bool>,
    overlay_cursor: bool,
    is_first: bool,
}

impl Object for ScreenshareFrame {
    /// Releases the resources of the object.
    fn destructor(&self) {
        if self.failed.get() || !self.shared.get() {
            return;
        }

        if !self.copied.get() && self.callback.borrow().is_some() {
            let cb = self.callback.replace(None);
            if let Some(cb) = cb {
                cb(ScreenshareResult::NotCopied);
            }
        }
    }
}
hyperwm_utils::impl_castable!(ScreenshareFrame);

impl ScreenshareFrame {
    /// Creates a frame of a session.
    pub fn new(
        session: Wp<ScreenshareSession>,
        overlay_cursor: bool,
        is_first: bool,
    ) -> ScreenshareFrame {
        let buffer_size = session.pin().buffer_size();
        ScreenshareFrame {
            self_: Mut::new(Wp::null()),
            session,
            callback: Mut::new(None),
            buffer: Mut::new(Sp::null()),
            buffer_size,
            damage: Mut::new(Region::new()),
            shared: Mut::new(false),
            copied: Mut::new(false),
            failed: Mut::new(false),
            copy_in_flight: Mut::new(false),
            overlay_cursor,
            is_first,
        }
    }

    /// Calls the callback (a clone, so the callback may replace itself).
    fn call(&self, result: ScreenshareResult) {
        let cb = self.callback.get();
        if let Some(cb) = cb {
            cb(result);
        }
    }

    pub fn done(&self) -> bool {
        if self.session.expired() || self.session.pin().stopped.get() {
            return true;
        }
        let session = self.session.pin();

        if session.type_ == ScreenshareType::None || self.buffer_size == Vector2D::new(0.0, 0.0) {
            return true;
        }

        if self.failed.get() || self.copied.get() {
            return true;
        }

        if session.type_ == ScreenshareType::Monitor && !session.monitor().valid() {
            return true;
        }

        if session.type_ == ScreenshareType::Region && !session.monitor().valid() {
            return true;
        }

        if session.type_ == ScreenshareType::Workspace && !session.monitor().valid() {
            return true;
        }

        if session.type_ == ScreenshareType::Window
            && (!session.monitor().valid() || !valid_mapped_ref(&session.window))
        {
            return true;
        }

        if !self.shared.get() {
            return false;
        }

        let buffer = self.buffer.get();
        if !buffer.valid() {
            return true;
        }
        let resource = buffer.compositor_buffer_base().resource.get();
        if !resource.valid() || !resource.good() {
            return true;
        }

        if self.callback.borrow().is_none() {
            return true;
        }

        false
    }

    /// Shares a buffer with the client's damage and a result callback.
    pub fn share(
        &self,
        buffer: Sp<dyn ICompositorBuffer>,
        client_damage: &Region,
        callback: ScreenshareCallback,
    ) -> ScreenshareError {
        if self.done() {
            return ScreenshareError::Stopped;
        }
        let session = self.session.pin();

        let monitor = session.monitor();
        if !monitor.valid() || !monitor_state().contains(&monitor) {
            log!(Err, "Client requested sharing of a monitor that is gone");
            self.failed.set(true);
            return ScreenshareError::Stopped;
        }

        // see the file header (kiosk outputs are never captured).
        if !output_capturable(&monitor) {
            log!(Err, "Client requested sharing of a kiosk output");
            self.failed.set(true);
            return ScreenshareError::Stopped;
        }

        if session.type_ == ScreenshareType::Window && !valid_mapped_ref(&session.window) {
            log!(
                Err,
                "Client requested sharing of window that is gone or not shareable!"
            );
            self.failed.set(true);
            return ScreenshareError::Stopped;
        }

        if !buffer.valid() || {
            let resource = buffer.compositor_buffer_base().resource.get();
            !resource.valid() || !resource.good()
        } {
            log!(Err, "Client requested sharing to an invalid buffer");
            return ScreenshareError::NoBuffer;
        }

        if self.buffer_size != session.buffer_size() {
            log!(
                Err,
                "Client requested sharing with stale buffer constraints"
            );
            return ScreenshareError::BufferSize;
        }

        if buffer.buffer_base().size.get() != self.buffer_size {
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

        if !session.allowed_formats().contains(&buf_format) {
            log!(
                Err,
                "Invalid format {} in {:x}",
                buf_format,
                self as *const Self as usize
            );
            return ScreenshareError::BufferFormat;
        }

        self.buffer.set(buffer);
        self.callback.set(Some(callback));
        self.shared.set(true);

        if session.type_ == ScreenshareType::Monitor || session.type_ == ScreenshareType::Region {
            let pmonitor = session.monitor();
            if pmonitor.valid() {
                let damage = pmonitor.resources().pin().pending_mirror_fb_damage();
                pmonitor.add_damage_region(&damage);
            }
        }

        // schedule a frame so that when a screenshare starts it isn't black until the output is updated
        if self.is_first || session.type_ == ScreenshareType::Workspace {
            let pmonitor = session.monitor();
            if pmonitor.valid() {
                pmonitor.schedule_frame_reason(
                    hyperwm_backend::output::output::ScheduleFrameReason::NeedsFrame,
                );
            }
            // the monitor is checked above, so it is always set here.
            if let Some(renderer) = G_RENDERER.try_pin()
                && pmonitor.valid()
            {
                renderer.damage_monitor(&pmonitor);
            }
        }

        // TODO: add a damage ring for output damage since last shared frame
        let mut frame_damage = Region::from_rect(0.0, 0.0, self.buffer_size.x, self.buffer_size.y);

        // copy everything on the first frame
        let mut damage = if self.is_first {
            Region::from_rect(0.0, 0.0, self.buffer_size.x, self.buffer_size.y)
        } else {
            frame_damage.add(client_damage).copy()
        };

        damage.intersect_rect(0.0, 0.0, self.buffer_size.x, self.buffer_size.y);
        self.damage.set(damage);

        ScreenshareError::None
    }

    pub(crate) fn copy(&self) {
        let renderer = G_RENDERER.pin();
        if renderer.context().active() || self.done() || self.copy_in_flight.get() {
            return;
        }
        let session = self.session.pin();

        // see the file header (a kiosk output is never copied, also when it became one after `share`).
        let monitor = session.monitor();
        if monitor.valid() && !output_capturable(&monitor) {
            log!(Err, "Not copying a frame of a kiosk output");
            self.failed.set(true);
            self.call(ScreenshareResult::NotCopied);
            return;
        }
        drop(monitor);

        // tell client to send presented timestamp
        // TODO: is this right? this is right after we commit to the backend, not when page flip happens..
        self.call(ScreenshareResult::Timestamp);

        if renderer.context().active() {
            return;
        }

        // store a snapshot before the permission popup so we don't break screenshots
        let perm = permission(session.client.as_ref(), DynamicPermissionType::Screencopy);
        if perm == DynamicPermissionAllowMode::Pending {
            let temp_fb = session.temp_fb.get();
            if session.type_ != ScreenshareType::Workspace
                && (!temp_fb.valid() || !temp_fb.is_allocated())
            {
                self.store_temp_fb();
            }

            // don't copy a frame while allow is pending because screenshot tools will only take the first frame we give, which is empty
            return;
        }

        if session.type_ == ScreenshareType::Workspace
            && (perm == DynamicPermissionAllowMode::Deny
                || self.buffer_size != session.buffer_size())
        {
            self.failed.set(true);
            self.call(ScreenshareResult::NotCopied);
            return;
        }

        let buffer = self.buffer.get();
        if buffer.shm().success {
            self.failed.set(!self.copy_shm());
        } else if buffer.dmabuf().success {
            self.failed.set(!self.copy_dmabuf());
        }
        drop(buffer);

        if !self.failed.get() {
            // screensharing has started again
            session.screenshare_events(true);
            // check in half second
            session
                .share_stop_timer
                .pin()
                .update_timeout(Some(SteadyDur::from_millis(500)));
        } else {
            self.call(ScreenshareResult::NotCopied);
        }
    }

    fn render_monitor(&self, ctx: &RenderContext) {
        let session = self.session.pin();
        if (session.type_ != ScreenshareType::Monitor && session.type_ != ScreenshareType::Region)
            || self.done()
        {
            return;
        }
        let renderer = G_RENDERER.pin();

        let pmonitor = session.monitor();

        let ctx_monitor = ctx.data.borrow().monitor.clone();
        let texture = ctx_monitor.pin().resources().pin().get_mirror_texture();
        if !texture.valid() {
            log!(Err, "Invalid source texture");
            return;
        }

        let source_desc = texture.texture_base().image_description.get();
        let target_fb = ctx.data.borrow().current_fb.clone();
        let target_desc = if target_fb.valid() {
            target_fb.image_description()
        } else {
            Default::default()
        };
        if !source_desc.valid() {
            log!(Err, "CM: FIXME no source image description for screenshare");
        }

        if !target_desc.valid() {
            log!(Err, "CM: FIXME no target image description for screenshare");
        }

        let is_cm_aware = PROTO_COLOR_MANAGEMENT.try_pin().is_some_and(|p| {
            session
                .client
                .as_ref()
                .is_some_and(|c| p.is_client_cm_aware(c))
        });
        ctx.data.borrow_mut().fb_size = self.buffer_size;
        renderer.set_projection_type(ctx, RenderProjectionType::Export);
        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.transform_damage = false;
            data.no_simplify = true;
        }
        renderer.set_viewport(0, 0, self.buffer_size.x as i32, self.buffer_size.y as i32);

        let capture_box = session.capture_box.get();
        let buffer_region = Region::from_rect(0.0, 0.0, self.buffer_size.x, self.buffer_size.y);

        // render monitor texture
        let monbox = *CBox::from_pos_size(Vector2D::default(), pmonitor.transformed_size.get())
            .translate(&(Vector2D::default() - capture_box.pos()));

        let old = ctx.data.borrow().render_modif.enabled;
        ctx.data.borrow_mut().render_modif.enabled = false;
        renderer.start_render_pass(ctx);
        renderer.draw_tex(
            ctx,
            &TexRenderData {
                tex: texture,
                box_: monbox,
                cm_back_to_srgb: !is_cm_aware,
                ..TexRenderData::default()
            },
            &buffer_region,
        );
        ctx.data.borrow_mut().render_modif.enabled = old;

        // render black boxes for noscreenshare
        let monitor_pos = pmonitor.position.get();
        let monitor_scale = pmonitor.scale.get() as f64;
        let hide_popups = |popup_base_offset: Vector2D| {
            let renderer = &renderer;
            move |popup: Sp<Popup>| {
                let wl_surface = popup.wl_surface();
                if !wl_surface.valid()
                    || !wl_surface.resource().valid()
                    || !popup.mapped()
                    || !popup.accepts_input()
                    || !IAlphaModifiable::alpha_non_zero(&*popup)
                {
                    return;
                }

                let pop_rel = popup.coords_relative_to_parent();
                wl_surface.resource().breadthfirst(&mut |surf, local_off| {
                    let size = surf.current.borrow().size;
                    let surf_box =
                        *CBox::from_pos_size(popup_base_offset + pop_rel + *local_off, size)
                            .translate(&monitor_pos)
                            .scale(monitor_scale)
                            .translate(&(Vector2D::default() - capture_box.pos()));

                    if surf_box.w > 0.0 && surf_box.h > 0.0 {
                        renderer.draw_rect(
                            ctx,
                            &RectData {
                                box_: surf_box,
                                color: *colors::BLACK,
                                ..RectData::default()
                            },
                            &Region::from_box(&surf_box),
                        );
                    }
                });
            }
        };

        for l in layer_state().layers() {
            if !l
                .rule_applicator
                .pin()
                .no_screen_share()
                .borrow()
                .value_or_default()
            {
                continue;
            }

            if !l.mapped() || !l.accepts_input() || !IAlphaModifiable::alpha_non_zero(&*l) {
                continue;
            }

            let realpos = l.position(GeometricValueType::Current);
            let realsize = l.size(GeometricValueType::Current);

            let no_screen_share_box = *CBox::new(
                realpos.x,
                realpos.y,
                realsize.x.max(5.0),
                realsize.y.max(5.0),
            )
            .translate(&(Vector2D::default() - monitor_pos))
            .scale(monitor_scale)
            .translate(&(Vector2D::default() - capture_box.pos()));

            renderer.draw_rect(
                ctx,
                &RectData {
                    box_: no_screen_share_box,
                    color: *colors::BLACK,
                    ..RectData::default()
                },
                &Region::from_box(&no_screen_share_box),
            );

            let geom = l.geometry.get();
            let popup_base_offset = realpos - geom.pos();
            let head = IPopupOwner::popup_head(&*l);
            if head.valid() {
                head.breadthfirst(&mut hide_popups(popup_base_offset));
            }
        }

        for w in window_state().windows() {
            if !w
                .rule_applicator
                .no_screen_share()
                .borrow()
                .value_or_default()
            {
                continue;
            }

            if !renderer.should_render_window_on(&w, &pmonitor) {
                continue;
            }

            if w.is_hidden() {
                continue;
            }

            let pworkspace = w.workspace.get();

            if !pworkspace.valid()
                && w.presentation().alpha_value(WindowAlpha::Fade)
                    * w.presentation().alpha_value(WindowAlpha::Fullscreen)
                    != 0.0
            {
                continue;
            }

            let render_offset =
                if pworkspace.valid() && !(w.state.get() & WindowState::PINNED).any() {
                    pworkspace.render_offset.pin().value()
                } else {
                    Vector2D::default()
                };
            let realsize = w.size(GeometricValueType::Current);
            let realpos = w.position(GeometricValueType::Current) + render_offset;
            let no_screen_share_box = *CBox::new(
                realpos.x,
                realpos.y,
                realsize.x.max(5.0),
                realsize.y.max(5.0),
            )
            .translate(&(Vector2D::default() - monitor_pos))
            .scale(monitor_scale)
            .translate(&(Vector2D::default() - capture_box.pos()));

            // seems like rounding doesn't play well with how we manipulate the box position to render regions causing the window to leak through
            let dont_round = capture_box.pos() != Vector2D::default()
                || fullscreen_controller().is_fullscreen_mode(&w, Some(FullscreenMode::Fullscreen));
            let rounding = if dont_round {
                0
            } else {
                (w.presentation().rounding() as f64 * monitor_scale) as i32
            };
            let rounding_power = if dont_round {
                2.0
            } else {
                w.presentation().rounding_power()
            };

            renderer.draw_rect(
                ctx,
                &RectData {
                    box_: no_screen_share_box,
                    color: *colors::BLACK,
                    round: rounding,
                    rounding_power,
                    ..RectData::default()
                },
                &Region::from_box(&no_screen_share_box),
            );

            if w.backend().is_x11() {
                continue;
            }
            let head = IPopupOwner::popup_head(&*w);
            if !head.valid() {
                continue;
            }

            let geom = w.backend().geometry().box_;
            let popup_base_offset = realpos - geom.pos();

            head.breadthfirst(&mut hide_popups(popup_base_offset));
        }

        if self.overlay_cursor {
            let mut fake_damage =
                Region::from_rect(0.0, 0.0, self.buffer_size.x, self.buffer_size.y);
            let pointer = pointer_manager::mgr().pin();
            let cursor_pos =
                pointer.untransformed_position() - monitor_pos - capture_box.pos() / monitor_scale;
            pointer.render_software_cursors_for(
                pmonitor.clone(),
                &steady_now(),
                &mut fake_damage,
                Some(cursor_pos),
                true,
                false,
            );
        }
    }

    fn render_window(&self, ctx: &RenderContext) {
        let session = self.session.pin();
        if session.type_ != ScreenshareType::Window || self.done() {
            return;
        }
        let renderer = G_RENDERER.pin();

        let pwindow: WindowSp = session.window.lock();
        let pmonitor = session.monitor();

        let now = steady_now();

        // TODO: implement a monitor independent render mode to buffer that does this in the renderer's begin() or something like that
        ctx.data.borrow_mut().fb_size = self.buffer_size;
        renderer.set_projection_type(ctx, RenderProjectionType::Export);
        ctx.data.borrow_mut().transform_damage = false;
        renderer.set_viewport(0, 0, self.buffer_size.x as i32, self.buffer_size.y as i32);

        // block the feedback to avoid spamming the surface if it's visible
        ctx.block_surface_feedback
            .set(renderer.should_render_window(&pwindow));
        let presentation = pwindow.presentation().render_presentation_for(&Sp::null());
        renderer.render_window(
            ctx,
            &pwindow,
            &pmonitor,
            &presentation,
            &now,
            false,
            RenderPassMode::All,
            true,
            true,
        );
        ctx.block_surface_feedback.set(false);

        if !self.overlay_cursor {
            return;
        }

        let pointer_surface_resource = match G_SEAT_MANAGER.try_pin() {
            Some(seat) => seat.state.borrow().pointer_focus.lock(),
            None => Sp::null(),
        };

        if !pointer_surface_resource.valid() {
            return;
        }

        let pointer_surface = WlSurface::from_resource(pointer_surface_resource);
        if !pointer_surface.valid() {
            return;
        }

        let box_ = pointer_surface.get_surface_box_global();
        match box_ {
            Some(b)
                if !b
                    .intersection(&pwindow.get_full_window_bounding_box())
                    .empty() => {}
            _ => return,
        }

        if focus_state().window() != pwindow {
            return;
        }

        let mut fake_damage = Region::from_rect(0.0, 0.0, i16::MAX as f64, i16::MAX as f64);
        let pointer = pointer_manager::mgr().pin();
        pointer.render_software_cursors_for(
            pmonitor.self_.get().lock(),
            &now,
            &mut fake_damage,
            Some(pointer.untransformed_position() - pwindow.position(GeometricValueType::Current)),
            true,
            true,
        );
    }

    fn render_workspace(&self, ctx: &RenderContext) {
        let session = self.session.pin();
        let workspace = session.workspace.workspace();
        let monitor = ctx.data.borrow().monitor.lock();
        let locked = G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked());
        if !workspace.valid() || workspace.monitor.get() != monitor || locked {
            return;
        }
        let renderer = G_RENDERER.pin();

        let mode = if session.workspace.mode() == CaptureMode::WINDOWS_ONLY.0 {
            SceneMode::WorkspaceWindows
        } else {
            SceneMode::WorkspaceWithShell
        };
        let now = steady_now();
        renderer.start_render_pass(ctx);
        renderer.render_workspace_scene(ctx, &workspace, &now, mode);

        if !self.overlay_cursor
            || (monitor.active_workspace.get() != workspace
                && monitor.active_special_workspace.get() != workspace)
        {
            return;
        }

        let mut damage = Region::from_rect(0.0, 0.0, self.buffer_size.x, self.buffer_size.y);
        let pointer = pointer_manager::mgr().pin();
        pointer.render_software_cursors_for(
            monitor.clone(),
            &now,
            &mut damage,
            Some(pointer.untransformed_position() - monitor.position.get()),
            true,
            true,
        );
    }

    fn render(&self, ctx: &RenderContext) {
        let session = self.session.pin();
        let renderer = G_RENDERER.pin();
        let perm = permission(session.client.as_ref(), DynamicPermissionType::Screencopy);

        // Removed sources keep their last export size even if the output changes size.
        // Clear all scene scratch, not just the frozen export rectangle.
        let clear_size = if session.type_ == ScreenshareType::Workspace {
            ctx.data.borrow().current_fb.framebuffer_base().size.get()
        } else {
            self.buffer_size
        };
        let frame_region = Region::from_rect(0.0, 0.0, clear_size.x, clear_size.y);
        renderer.draw_clear(
            ctx,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &frame_region,
        );

        if session.type_ == ScreenshareType::Workspace {
            if perm == DynamicPermissionAllowMode::Allow {
                self.render_workspace(ctx);
            }
            return;
        }

        if perm == DynamicPermissionAllowMode::Pending {
            return;
        }

        let window_share_denied = session.type_ == ScreenshareType::Window
            && session
                .window
                .pin()
                .rule_applicator
                .no_screen_share()
                .borrow()
                .value_or_default();
        renderer.start_render_pass(ctx);
        if perm == DynamicPermissionAllowMode::Deny || window_share_denied {
            let denied = renderer.screencopy_denied_texture();
            // see the file header (no denied texture, nothing drawn).
            if !denied.valid() {
                return;
            }
            let size = denied.texture_base().size.get();
            let texbox = *CBox::from_pos_size(self.buffer_size / 2.0, size)
                .translate(&(Vector2D::default() - size / 2.0));
            renderer.draw_tex(
                ctx,
                &TexRenderData {
                    tex: denied,
                    box_: texbox,
                    ..TexRenderData::default()
                },
                &Region::from_box(&texbox),
            );
            return;
        }

        let temp_fb = session.temp_fb.get();
        if temp_fb.valid() && temp_fb.is_allocated() {
            let texbox = CBox::from_pos_size(Vector2D::default(), self.buffer_size);
            renderer.draw_tex(
                ctx,
                &TexRenderData {
                    tex: temp_fb.get_texture(),
                    box_: texbox,
                    ..TexRenderData::default()
                },
                &Region::from_box(&texbox),
            );
            temp_fb.release();
            return;
        }

        match session.type_ {
            // TODO: could this be better? this is how screencopy works
            ScreenshareType::Region | ScreenshareType::Monitor => self.render_monitor(ctx),
            ScreenshareType::Window => self.render_window(ctx),
            _ => {}
        }
    }

    fn begin_copy(&self, framebuffer: Sp<dyn IFramebuffer>) -> bool {
        let session = self.session.pin();
        let renderer = G_RENDERER.pin();
        let workspace = session.type_ == ScreenshareType::Workspace;
        let mut options = RenderOptions::default();
        if workspace {
            if !session.scene_resources.get().valid() {
                session
                    .scene_resources
                    .set(make_shared(SceneResources::new_isolated(
                        renderer.create_fb("workspace capture blur"),
                        Some(SceneBufferDescription {
                            format: DRM_FORMAT_ARGB8888,
                            image_description: default_srgb_image_description(),
                        }),
                    )));
            }
            options.scene_resources = session.scene_resources.get();
        }

        // begin_render may replace scene damage. Preserve the client's export damage.
        let mut damage = self.damage.borrow().copy();
        let has_fb = framebuffer.valid();
        if !renderer.begin_render(
            &session.monitor(),
            &mut damage,
            if has_fb {
                RenderMode::FullFake
            } else {
                RenderMode::ToBuffer
            },
            if has_fb {
                Sp::null()
            } else {
                self.buffer.get()
            },
            framebuffer,
            !workspace,
            &options,
            None,
        ) {
            return false;
        }

        let ctx = renderer.context();
        let out_fb = ctx.data.borrow().out_fb.clone();
        out_fb.set_image_description(default_srgb_image_description());
        ctx.data.borrow_mut().block_screen_shader = true;
        ctx.rendering_capture.set(workspace);
        ctx.block_surface_feedback.set(workspace);
        true
    }

    fn copy_dmabuf(&self) -> bool {
        let renderer = G_RENDERER.pin();
        if renderer.context().active() || self.done() {
            return false;
        }

        if !self.begin_copy(Sp::null()) {
            log!(Err, "Can't copy: failed to begin rendering to dma frame");
            return false;
        }
        let mut cleanup = AbortRenderGuard::new();
        let ctx = renderer.context();
        self.render(ctx);

        self.copy_in_flight.set(true);

        cleanup.finishing = true;
        let this = self.self_.get();
        renderer.end_render(Some(Box::new(move || {
            let Some(this) = this.try_pin() else { return };
            if this.self_.expired() {
                return;
            }

            this.copy_in_flight.set(false);

            if this.copied.get() {
                return;
            }

            log!(Trace, "Copied frame via dma");
            this.call(ScreenshareResult::Copied);
            this.copied.set(true);
        })));

        true
    }

    fn copy_shm(&self) -> bool {
        let renderer = G_RENDERER.pin();
        if renderer.context().active() || self.done() {
            return false;
        }

        let buffer = self.buffer.get();
        let shm = buffer.shm();

        if get_pixel_format_from_drm(shm.format).is_none() {
            log!(Err, "Can't copy: failed to find a pixel format");
            return false;
        }

        let out_fb = renderer.create_fb("");
        if !out_fb.valid()
            || !out_fb.alloc(
                self.buffer_size.x as i32,
                self.buffer_size.y as i32,
                shm.format,
            )
        {
            return false;
        }
        out_fb.set_image_description(default_srgb_image_description());

        if !self.begin_copy(out_fb.clone()) {
            log!(Err, "Can't copy: failed to begin rendering");
            return false;
        }
        let mut cleanup = AbortRenderGuard::new();

        let ctx = renderer.context();
        self.render(ctx);

        cleanup.finishing = true;
        renderer.end_render(None);
        drop(cleanup);

        let mut read_succeeded = true;
        let rects = self.damage.borrow().get_rects();
        for rect in rects {
            if !read_succeeded {
                break;
            }

            let width = rect.x2 - rect.x1;
            let height = rect.y2 - rect.y1;
            if !out_fb.read_pixels(
                CompositorBufferReference::new(buffer.clone()),
                rect.x1 as u32,
                rect.y1 as u32,
                width as u32,
                height as u32,
            ) {
                read_succeeded = false;
            }
        }

        if !read_succeeded {
            log!(Err, "Can't copy: failed to read pixels to shm");
            return false;
        }

        if !self.copied.get() {
            log!(Trace, "Copied frame via shm");
            self.call(ScreenshareResult::Copied);
            self.copied.set(true);
        }

        true
    }

    fn store_temp_fb(&self) {
        let renderer = G_RENDERER.pin();
        if renderer.context().active() {
            return;
        }
        let session = self.session.pin();

        if !session.temp_fb.get().valid() {
            session.temp_fb.set(renderer.create_fb(""));
        }
        let temp_fb = session.temp_fb.get();
        // a renderer without a backend makes no framebuffer.
        if !temp_fb.valid() {
            return;
        }
        temp_fb.alloc(
            self.buffer_size.x as i32,
            self.buffer_size.y as i32,
            DRM_FORMAT_ARGB8888,
        );
        temp_fb.set_image_description(default_srgb_image_description());

        let mut fake_damage = Region::from_rect(0.0, 0.0, self.buffer_size.x, self.buffer_size.y);

        if !renderer.begin_full_fake_render(&session.monitor(), &mut fake_damage, temp_fb) {
            log!(Err, "Can't copy: failed to begin rendering to temp fb");
            return;
        }
        let mut cleanup = AbortRenderGuard::new();

        let ctx = renderer.context();
        match session.type_ {
            // TODO: could this be better? this is how screencopy works
            ScreenshareType::Region | ScreenshareType::Monitor => self.render_monitor(ctx),
            ScreenshareType::Window => self.render_window(ctx),
            _ => return,
        }

        cleanup.finishing = true;
        renderer.end_render(None);
    }

    pub fn buffer_size(&self) -> Vector2D {
        self.buffer_size
    }

    /// The transform the compositor applied to the buffer.
    pub fn transform(&self) -> WlOutputTransform {
        WlOutputTransform::NORMAL
    }

    pub fn damage(&self) -> Region {
        self.damage.borrow().copy()
    }

    /// The callback type the protocols hand to `share` (`FScreenshareCallback`).
    pub fn make_callback(f: impl Fn(ScreenshareResult) + 'static) -> ScreenshareCallback {
        Rc::new(f)
    }
}
