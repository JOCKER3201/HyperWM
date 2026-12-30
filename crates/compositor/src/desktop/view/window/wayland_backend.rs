// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The constructor captures `this` in its listeners, so it takes `this: &Wp<Self>` and is built with `make_unique_cyclic` (docs/CONVENTIONS.md, section 1).
// `IClientMappable` (a marker trait without members or methods) is listed in `impl_castable!` only.
// The client ID is the address of the owning xdg_wm_base resource.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};

use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::view::popup::wayland_popup_backend::make_wayland_popup_backend;
use crate::desktop::view::window::window::valid_mapped;
use crate::desktop::view::window::window_backend::{
    BackendClientId, BackendMetadata, BackendResizeEdge, BackendState, BackendStateRequest,
    BackendTraits, BackendType, ClientGeometry, GeometryHints, IWindowBackend, WindowBackendBase,
    WindowConfigureAckTracker,
};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::xdg_shell::{
    XdgSurfaceResource, XdgToplevelMoveRequest, XdgToplevelResizeRequest, XdgToplevelResource,
};
use hyperwm_protocols::xdg_shell::XdgToplevelResizeEdge;
use hyperwm_utils::signal::ListenerHandle;

/// The metadata from.
fn metadata_from(toplevel: &Sp<XdgToplevelResource>) -> BackendMetadata {
    if !toplevel.valid() {
        return BackendMetadata::default();
    }

    let state = toplevel.state.borrow();
    BackendMetadata {
        title: state.title.clone(),
        app_id: state.appid.clone(),
        tag: toplevel.toplevel_tag.get(),
        description: toplevel.toplevel_description.get(),
    }
}

/// The traits from.
fn traits_from(toplevel: &Sp<XdgToplevelResource>) -> BackendTraits {
    if !toplevel.valid() {
        return BackendTraits::default();
    }

    let current = toplevel.current.get();
    let fixed_size = current.min_size.x != 0.0
        && current.min_size.y != 0.0
        && (current.min_size.x == current.max_size.x || current.min_size.y == current.max_size.y);

    let dialog = toplevel.dialog.get();
    let has_parent = toplevel.parent.valid();

    BackendTraits {
        modal: dialog.valid() && dialog.pin().modal.get(),
        has_modal_child: toplevel.any_child_modal(),
        transient: has_parent,
        suggests_float: has_parent || fixed_size,
        ..BackendTraits::default()
    }
}

/// The geometry hints from.
fn geometry_hints_from(resource: &Sp<XdgSurfaceResource>, state: BackendState) -> GeometryHints {
    let toplevel = if resource.valid() {
        resource.toplevel.lock()
    } else {
        Sp::null()
    };
    if !toplevel.valid() {
        return GeometryHints::default();
    }

    let toplevel_state = if state == BackendState::Pending {
        toplevel.pending.get()
    } else {
        toplevel.current.get()
    };
    let xdg_state = if state == BackendState::Pending {
        resource.pending.get()
    } else {
        resource.current.get()
    };

    let mut min_size = Vector2D::default();
    if toplevel_state.min_size.x > 1.0 {
        min_size.x = toplevel_state.min_size.x + xdg_state.geometry.pos().x;
    }
    if toplevel_state.min_size.y > 1.0 {
        min_size.y = toplevel_state.min_size.y + xdg_state.geometry.pos().y;
    }
    min_size = min_size.clamp(&Vector2D::new(1.0, 1.0), &Vector2D::new(-1.0, -1.0));

    let mut max_size = Vector2D::default();
    if toplevel_state.max_size.x > 1.0 {
        max_size.x = toplevel_state.max_size.x + xdg_state.geometry.pos().x;
    }
    if toplevel_state.max_size.y > 1.0 {
        max_size.y = toplevel_state.max_size.y + xdg_state.geometry.pos().y;
    }
    if max_size.x < 5.0 {
        max_size.x = f64::MAX;
    }
    if max_size.y < 5.0 {
        max_size.y = f64::MAX;
    }

    GeometryHints {
        min_size: Some(min_size),
        max_size: Some(max_size),
    }
}

/// The metadata equal.
fn metadata_equal(lhs: &BackendMetadata, rhs: &BackendMetadata) -> bool {
    lhs.title == rhs.title
        && lhs.app_id == rhs.app_id
        && lhs.tag == rhs.tag
        && lhs.description == rhs.description
}

/// The traits equal.
fn traits_equal(lhs: &BackendTraits, rhs: &BackendTraits) -> bool {
    lhs == rhs
}

/// The normalize resize edge.
fn normalize_resize_edge(edge: XdgToplevelResizeEdge) -> BackendResizeEdge {
    match edge {
        XdgToplevelResizeEdge::TOP => BackendResizeEdge::Top,
        XdgToplevelResizeEdge::BOTTOM => BackendResizeEdge::Bottom,
        XdgToplevelResizeEdge::LEFT => BackendResizeEdge::Left,
        XdgToplevelResizeEdge::RIGHT => BackendResizeEdge::Right,
        XdgToplevelResizeEdge::TOP_LEFT => BackendResizeEdge::TopLeft,
        XdgToplevelResizeEdge::TOP_RIGHT => BackendResizeEdge::TopRight,
        XdgToplevelResizeEdge::BOTTOM_LEFT => BackendResizeEdge::BottomLeft,
        XdgToplevelResizeEdge::BOTTOM_RIGHT => BackendResizeEdge::BottomRight,
        XdgToplevelResizeEdge::NONE => BackendResizeEdge::None,
        _ => BackendResizeEdge::None,
    }
}

/// The listeners of the backend.
#[derive(Default)]
struct WaylandBackendListeners {
    map: ListenerHandle,
    unmap: ListenerHandle,
    commit: ListenerHandle,
    destroy: ListenerHandle,
    ack: ListenerHandle,
    metadata: ListenerHandle,
    state: ListenerHandle,
    size_limits: ListenerHandle,
    move_: ListenerHandle,
    resize: ListenerHandle,
    pong: ListenerHandle,
    new_popup: ListenerHandle,
}

/// The window backend of an xdg toplevel.
pub struct WaylandBackend {
    /// The embedded `IWindowBackend` members.
    base: WindowBackendBase,
    /// The resource.
    pub resource: Wp<XdgSurfaceResource>,
    /// The surface.
    surface: Mut<Wp<WlSurfaceResource>>,
    /// The window.
    window: Mut<WindowWp>,

    /// The pid.
    pid: Mut<i32>,
    /// The client id.
    client_id: Mut<BackendClientId>,
    /// The destroyed.
    destroyed: Mut<bool>,
    /// The mapped.
    mapped: Mut<bool>,
    /// The initial commit.
    initial_commit: Mut<bool>,

    /// The geometry.
    geometry: Mut<ClientGeometry>,
    /// The current geometry hints.
    current_geometry_hints: Mut<GeometryHints>,
    /// The pending geometry hints.
    pending_geometry_hints: Mut<GeometryHints>,
    /// The metadata.
    metadata: Mut<BackendMetadata>,
    /// The traits.
    traits: Mut<BackendTraits>,
    /// The reported size.
    reported_size: Mut<Vector2D>,
    /// The pending reported size.
    pending_reported_size: Mut<Option<Vector2D>>,

    /// The configure acks.
    configure_acks: Mut<WindowConfigureAckTracker>,

    /// The listeners.
    listeners: Mut<WaylandBackendListeners>,
}

impl Object for WaylandBackend {}
hyperwm_utils::impl_castable!(WaylandBackend: dyn IWindowBackend);

impl WaylandBackend {
    /// Creates the wayland backend.
    pub fn new(this: &Wp<WaylandBackend>, resource: Sp<XdgSurfaceResource>) -> WaylandBackend {
        let s = WaylandBackend {
            base: WindowBackendBase::new(),
            resource: resource.downgrade(),
            surface: Mut::new(Wp::default()),
            window: Mut::new(Wp::default()),
            pid: Mut::new(-1),
            client_id: Mut::new(BackendClientId::default()),
            destroyed: Mut::new(false),
            mapped: Mut::new(false),
            initial_commit: Mut::new(true),
            geometry: Mut::new(ClientGeometry::default()),
            current_geometry_hints: Mut::new(GeometryHints::default()),
            pending_geometry_hints: Mut::new(GeometryHints::default()),
            metadata: Mut::new(BackendMetadata::default()),
            traits: Mut::new(BackendTraits::default()),
            reported_size: Mut::new(Vector2D::default()),
            pending_reported_size: Mut::new(None),
            configure_acks: Mut::new(WindowConfigureAckTracker::default()),
            listeners: Mut::new(WaylandBackendListeners::default()),
        };

        if !resource.valid() {
            return s;
        }

        s.surface.set(resource.surface.get());
        s.mapped.set(resource.mapped.get());
        s.initial_commit.set(resource.initial_commit.get());

        let surface = s.surface.get().lock();
        if surface.valid() {
            s.reported_size.set(surface.current.borrow().acked_size);
        }

        let owner = resource.owner.get().lock();
        if owner.valid() {
            s.client_id.set(BackendClientId {
                type_: BackendType::Wayland,
                id: owner.addr() as u64,
            });
            if let Some(client) = owner.client() {
                let (pid, _, _) = client.get_credentials();
                s.pid.set(pid);
            }
        }

        s.update_geometry(false);
        s.update_geometry_hints();
        s.update_metadata(false);
        s.update_traits(false);

        let t = this.clone();
        s.listeners.borrow_mut().map = resource.events.map.listen(move |_| {
            let this = t.pin();
            this.mapped.set(true);
            this.update_geometry(true);
            this.update_geometry_hints();
            this.update_traits(true);
            this.base.events.map.emit(());
        });
        let t = this.clone();
        s.listeners.borrow_mut().unmap = resource.events.unmap.listen(move |_| {
            let this = t.pin();
            this.mapped.set(false);
            this.base.events.unmap.emit(());
            this.initial_commit.set(true);
            this.pending_reported_size.set(None);
        });
        let t = this.clone();
        s.listeners.borrow_mut().commit = resource.events.commit.listen(move |_| {
            let this = t.pin();
            let initial = this.initial_commit.get();

            this.update_geometry(true);
            this.update_geometry_hints();
            this.update_metadata(true);
            this.update_traits(true);

            let surface = this.surface();
            if surface.valid() {
                this.reported_size.set(surface.current.borrow().acked_size);
            }

            this.base.events.commit.emit(initial);
            this.initial_commit.set(false);
        });
        let t = this.clone();
        s.listeners.borrow_mut().destroy = resource.events.destroy.listen(move |_| {
            let this = t.pin();
            this.update_geometry(false);
            this.update_geometry_hints();
            this.update_metadata(false);
            this.update_traits(false);

            this.destroyed.set(true);
            this.mapped.set(false);
            let old = this.listeners.replace(WaylandBackendListeners::default());
            drop(old);
            this.base.events.destroy.emit(());
        });
        let t = this.clone();
        s.listeners.borrow_mut().ack = resource
            .events
            .ack
            .listen(move |serial| t.pin().on_ack(*serial));

        let toplevel = resource.toplevel.get().lock();
        if toplevel.valid() {
            let t = this.clone();
            s.listeners.borrow_mut().metadata = toplevel
                .events
                .metadata_changed
                .listen(move |_| t.pin().update_metadata(true));
            let t = this.clone();
            s.listeners.borrow_mut().state = toplevel.events.state_changed.listen(move |_| {
                let this = t.pin();
                let resource = this.resource.lock();
                let toplevel = if resource.valid() {
                    resource.toplevel.get().lock()
                } else {
                    Sp::null()
                };
                if !toplevel.valid() {
                    return;
                }

                this.update_traits(true);

                // This is tricky, but we essentially check if the app requested any type of maximize.
                // If it did, we send the inverse of our internal state.
                // This is because apps are always "maximized" under HyperWM + Wayland, check `set_maximized`.
                let state = toplevel.state.get();
                let requested_maximize = state.requests_maximize.is_some();
                let mut requests_maximize: Option<bool> = None;
                if requested_maximize {
                    requests_maximize = Some(!fullscreen_controller().is_fullscreen_mode(
                        &this.window.get().lock(),
                        Some(FullscreenMode::Maximized),
                    ));
                }

                this.base.events.state_request.emit(BackendStateRequest {
                    fullscreen: state.requests_fullscreen,
                    fullscreen_monitor: state.requests_fullscreen_monitor,
                    maximized: requests_maximize,
                    minimized: state.requests_minimize,
                });
            });
            let t = this.clone();
            s.listeners.borrow_mut().size_limits =
                toplevel.events.size_limits_changed.listen(move |_| {
                    let this = t.pin();
                    this.update_geometry_hints();
                    this.update_traits(true);
                });
            let t = this.clone();
            s.listeners.borrow_mut().move_ =
                toplevel
                    .events
                    .request_move
                    .listen(move |_: &XdgToplevelMoveRequest| {
                        t.pin().base.events.move_request.emit(())
                    });
            let t = this.clone();
            s.listeners.borrow_mut().resize =
                toplevel
                    .events
                    .request_resize
                    .listen(move |request: &XdgToplevelResizeRequest| {
                        t.pin()
                            .base
                            .events
                            .resize_request
                            .emit(normalize_resize_edge(request.edges))
                    });
        }

        if owner.valid() {
            let t = this.clone();
            s.listeners.borrow_mut().pong = owner
                .events
                .pong
                .listen(move |_| t.pin().base.events.pong.emit(()));
        }

        let t = this.clone();
        s.listeners.borrow_mut().new_popup = resource.events.new_popup.listen(move |resource| {
            t.pin()
                .base
                .events
                .new_popup
                .emit(make_wayland_popup_backend(resource.clone()))
        });

        s
    }

    /// Updates the geometry.
    fn update_geometry(&self, emit_event: bool) {
        let resource = self.resource.lock();
        if !resource.valid() {
            return;
        }

        let geometry = ClientGeometry {
            box_: resource.current.borrow().geometry,
            position_authoritative: false,
        };
        let old = self.geometry.get();
        if geometry.box_ == old.box_
            && geometry.position_authoritative == old.position_authoritative
        {
            return;
        }

        self.geometry.set(geometry);
        if emit_event {
            self.base.events.geometry_changed.emit(geometry.box_);
        }
    }

    /// Updates the geometry hints.
    fn update_geometry_hints(&self) {
        let resource = self.resource.lock();
        if !resource.valid() {
            return;
        }

        self.current_geometry_hints
            .set(geometry_hints_from(&resource, BackendState::Current));
        self.pending_geometry_hints
            .set(geometry_hints_from(&resource, BackendState::Pending));
    }

    /// Updates the metadata.
    fn update_metadata(&self, emit_event: bool) {
        let resource = self.resource.lock();
        let toplevel = if resource.valid() {
            resource.toplevel.get().lock()
        } else {
            Sp::null()
        };
        if !toplevel.valid() {
            return;
        }

        let metadata = metadata_from(&toplevel);
        if metadata_equal(&metadata, &self.metadata.borrow()) {
            return;
        }

        self.metadata.set(metadata.clone());
        if emit_event {
            self.base.events.metadata_changed.emit(metadata);
        }
    }

    /// Updates the traits.
    fn update_traits(&self, emit_event: bool) {
        let resource = self.resource.lock();
        let toplevel = if resource.valid() {
            resource.toplevel.get().lock()
        } else {
            Sp::null()
        };
        if !toplevel.valid() {
            return;
        }

        let traits = traits_from(&toplevel);
        if traits_equal(&traits, &self.traits.get()) {
            return;
        }

        self.traits.set(traits);
        if emit_event {
            self.base.events.traits_changed.emit(traits);
        }
    }

    /// Handles the ack.
    fn on_ack(&self, serial: u32) {
        let acked_size = self.configure_acks.borrow_mut().acknowledge(serial);
        let Some(acked_size) = acked_size else {
            return;
        };

        self.acknowledge_configure(&CBox::from_pos_size(Vector2D::default(), acked_size));
    }
}

impl IWindowBackend for WaylandBackend {
    fn window_backend_base(&self) -> &WindowBackendBase {
        &self.base
    }

    /// The attach.
    fn attach(&self, window: WindowWp) {
        self.window.set(window.clone());

        let resource = self.resource.lock();
        let toplevel = if resource.valid() {
            resource.toplevel.get().lock()
        } else {
            Sp::null()
        };
        if toplevel.valid() {
            toplevel.window.set(window);
        }
    }

    /// The valid.
    fn valid(&self) -> bool {
        let resource = self.resource.lock();
        !self.destroyed.get() && resource.valid() && resource.good() && resource.toplevel.valid()
    }

    /// Whether mapped.
    fn is_mapped(&self) -> bool {
        self.mapped.get()
    }

    /// The type .
    fn type_(&self) -> BackendType {
        BackendType::Wayland
    }

    /// The pid.
    fn pid(&self) -> i32 {
        self.pid.get()
    }

    /// The surface.
    fn surface(&self) -> Sp<WlSurfaceResource> {
        self.surface.get().lock()
    }

    /// The parent.
    fn parent(&self) -> WindowSp {
        let resource = self.resource.lock();
        let toplevel = if resource.valid() {
            resource.toplevel.get().lock()
        } else {
            Sp::null()
        };
        if !toplevel.valid() || !toplevel.parent.valid() || !toplevel.parent.pin().window.valid() {
            return Sp::null();
        }

        let parent = toplevel.parent.pin().window.get().lock();
        if valid_mapped(&parent) {
            parent
        } else {
            Sp::null()
        }
    }

    /// The client id.
    fn client_id(&self) -> BackendClientId {
        self.client_id.get()
    }

    /// The initial commit.
    fn initial_commit(&self) -> bool {
        self.initial_commit.get()
    }

    /// The geometry.
    fn geometry(&self) -> ClientGeometry {
        self.geometry.get()
    }

    /// The geometry hints.
    fn geometry_hints(&self, state: BackendState) -> GeometryHints {
        let resource = self.resource.lock();
        if resource.valid() && resource.toplevel.valid() {
            return geometry_hints_from(&resource, state);
        }

        if state == BackendState::Pending {
            self.pending_geometry_hints.get()
        } else {
            self.current_geometry_hints.get()
        }
    }

    /// The metadata.
    fn metadata(&self) -> BackendMetadata {
        let resource = self.resource.lock();
        let toplevel = if resource.valid() {
            resource.toplevel.get().lock()
        } else {
            Sp::null()
        };
        if toplevel.valid() {
            metadata_from(&toplevel)
        } else {
            self.metadata.get()
        }
    }

    /// The traits.
    fn traits(&self) -> BackendTraits {
        let resource = self.resource.lock();
        let toplevel = if resource.valid() {
            resource.toplevel.get().lock()
        } else {
            Sp::null()
        };
        if toplevel.valid() {
            traits_from(&toplevel)
        } else {
            self.traits.get()
        }
    }

    /// HyperWM: the toplevel has an xdg-dialog-v1 object.
    fn marked_dialog(&self) -> bool {
        let resource = self.resource.lock();
        if !resource.valid() {
            return false;
        }
        let toplevel = resource.toplevel.get().lock();
        toplevel.valid() && toplevel.dialog.get().valid()
    }

    /// The surface scale.
    fn surface_scale(&self) -> f64 {
        1.0
    }

    /// The reported size.
    fn reported_size(&self) -> Vector2D {
        let surface = self.surface();
        if surface.valid() {
            return surface.current.borrow().acked_size;
        }

        self.reported_size.get()
    }

    /// The client to logical.
    fn client_to_logical(&self, box_: &CBox, _preferred_monitor: MonitorSp) -> CBox {
        *box_
    }

    /// The logical to client.
    fn logical_to_client(&self, box_: &CBox, _preferred_monitor: MonitorSp) -> CBox {
        *box_
    }

    /// The surface local to buffer.
    fn surface_local_to_buffer(&self, local: Vector2D) -> Vector2D {
        local
    }

    /// The buffer to surface local.
    fn buffer_to_surface_local(&self, buffer: Vector2D) -> Vector2D {
        buffer
    }

    /// The configure.
    fn configure(&self, logical_box: &CBox, preferred_monitor: MonitorSp, force: bool) {
        let resource = self.resource.lock();
        let toplevel = if resource.valid() {
            resource.toplevel.get().lock()
        } else {
            Sp::null()
        };
        if !toplevel.valid() {
            return;
        }

        let client_box = self.logical_to_client(logical_box, preferred_monitor);
        if !force && self.pending_reported_size.get() == Some(client_box.size()) {
            return;
        }

        self.pending_reported_size.set(Some(client_box.size()));
        let serial = toplevel.set_size(&client_box.size());
        self.configure_acks
            .borrow_mut()
            .add(serial, client_box.size().floor());
    }

    /// The acknowledge configure.
    fn acknowledge_configure(&self, client_box: &CBox) {
        let surface = self.surface();
        if !surface.valid() {
            return;
        }

        let mut pending = surface.pending.borrow_mut(); // leaf
        pending.acked_size = client_box.size();
        pending.updated.acked = true;
    }

    /// Sets the active.
    fn set_active(&self, active: bool) {
        let resource = self.resource.lock();
        if resource.valid() && resource.toplevel.valid() {
            resource.toplevel.pin().set_active(active);
        }
    }

    /// Sets the fullscreen.
    fn set_fullscreen(&self, fullscreen: bool) {
        let resource = self.resource.lock();
        if resource.valid() && resource.toplevel.valid() {
            resource.toplevel.pin().set_fullscreen(fullscreen);
        }
    }

    /// Sets the maximized.
    fn set_maximized(&self, _maximized: bool) {
        // Do not let Wayland propagate maximized states.
        // HyperWM always sets Maximized for apps to force them to not draw CSD.
        // Even in 2026, GTK can still draw CSD even with tiled properties,
        // and the proposal to wayland-protocols to fix this problem was turned down, so there is
        // nothing to do here.
    }

    /// Sets the resizing.
    fn set_resizing(&self, resizing: bool) {
        let resource = self.resource.lock();
        if resource.valid() && resource.toplevel.valid() {
            resource.toplevel.pin().set_resizing(resizing);
        }
    }

    /// Sets the suspended.
    fn set_suspended(&self, suspended: bool) -> bool {
        let resource = self.resource.lock();
        if !resource.valid() || !resource.toplevel.valid() {
            return false;
        }

        resource.toplevel.pin().set_suspeneded(suspended);
        true
    }

    /// Sets the minimized.
    fn set_minimized(&self, _minimized: bool) {}

    /// The restack to top.
    fn restack_to_top(&self) {}

    /// Closes it.
    fn close(&self) {
        let resource = self.resource.lock();
        if resource.valid() && resource.toplevel.valid() {
            resource.toplevel.pin().close();
        }
    }

    /// The ping.
    fn ping(&self) {
        let resource = self.resource.lock();
        if resource.valid() && resource.owner.valid() {
            resource.owner.pin().ping();
        }
    }
}
