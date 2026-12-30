// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The constructor captures `this` in its listeners, so it takes `this: &Wp<Self>` and is built with `make_unique_cyclic` (docs/CONVENTIONS.md section 1).
// `IClientMappable` (a marker trait without members or methods) is listed in `impl_castable!` only, as in the Wayland backend.
// The atom sets of `traits_from` are built on every call (a static array would keep the atom ids of the first Xwayland), and `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE` is interned.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::valid_mapped;
use crate::desktop::view::window::window_backend::{
    BackendClientId, BackendMetadata, BackendState, BackendStateRequest, BackendTraits,
    BackendType, ClientGeometry, GeometryHints, IWindowBackend, WindowBackendBase,
};
use crate::managers::xwayland_manager::G_XWAYLAND_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::xwayland::x_surface::XWaylandSurface;
use crate::xwayland::xwayland::x_atom;
use hyperwm_config::shared::types::Integer;

/// The normalized x11 string.
fn normalized_x11_string(mut value: String) -> String {
    if let Some(null_pos) = value.find('\0') {
        value.truncate(null_pos);
    }

    value
}

/// The metadata from.
fn metadata_from(surface: &Sp<XWaylandSurface>) -> BackendMetadata {
    if !surface.valid() {
        return BackendMetadata::default();
    }

    let state = surface.state.borrow();
    BackendMetadata {
        title: normalized_x11_string(state.title.clone()),
        app_id: normalized_x11_string(state.appid.clone()),
        ..BackendMetadata::default()
    }
}

/// Whether it has atom.
fn has_atom(surface: &Sp<XWaylandSurface>, atom: u32) -> bool {
    surface.atoms.borrow().contains(&atom)
}

/// Whether it has any atom.
fn has_any_atom(surface: &Sp<XWaylandSurface>, atoms: &[u32]) -> bool {
    atoms.iter().any(|atom| has_atom(surface, *atom))
}

/// The traits from.
fn traits_from(surface: &Sp<XWaylandSurface>) -> BackendTraits {
    if !surface.valid() {
        return BackendTraits::default();
    }

    let mut floating_atom = false;
    let mut no_initial_focus_atom = false;
    let mut prevents_focus_atom = false;

    let floating_atoms = [
        x_atom("_NET_WM_WINDOW_TYPE_DIALOG"),
        x_atom("_NET_WM_WINDOW_TYPE_SPLASH"),
        x_atom("_NET_WM_WINDOW_TYPE_TOOLBAR"),
        x_atom("_NET_WM_WINDOW_TYPE_UTILITY"),
        x_atom("_NET_WM_WINDOW_TYPE_TOOLTIP"),
        x_atom("_NET_WM_WINDOW_TYPE_POPUP_MENU"),
        x_atom("_NET_WM_WINDOW_TYPE_DOCK"),
        x_atom("_NET_WM_WINDOW_TYPE_DROPDOWN_MENU"),
        x_atom("_NET_WM_WINDOW_TYPE_MENU"),
        x_atom("_KDE_NET_WM_WINDOW_TYPE_OVERRIDE"),
    ];
    let no_border_atoms = [
        x_atom("_NET_WM_WINDOW_TYPE_POPUP_MENU"),
        x_atom("_NET_WM_WINDOW_TYPE_NOTIFICATION"),
        x_atom("_NET_WM_WINDOW_TYPE_DROPDOWN_MENU"),
        x_atom("_NET_WM_WINDOW_TYPE_COMBO"),
        x_atom("_NET_WM_WINDOW_TYPE_MENU"),
        x_atom("_NET_WM_WINDOW_TYPE_SPLASH"),
        x_atom("_NET_WM_WINDOW_TYPE_TOOLTIP"),
    ];

    for atom in surface.atoms.get() {
        if !floating_atoms.contains(&atom) {
            continue;
        }

        floating_atom = true;
        no_initial_focus_atom = atom != x_atom("_NET_WM_WINDOW_TYPE_DIALOG");
        prevents_focus_atom = atom == x_atom("_NET_WM_WINDOW_TYPE_DROPDOWN_MENU")
            || atom == x_atom("_NET_WM_WINDOW_TYPE_MENU");
        break;
    }
    let no_border_atom = has_any_atom(surface, &no_border_atoms);

    let hints = surface.size_hints.get();
    let fixed_size = hints.is_some_and(|h| {
        h.min_width > 0
            && h.min_height > 0
            && h.max_width > 0
            && h.max_height > 0
            && h.min_width == h.max_width
            && h.min_height == h.max_height
    });
    let role = surface.role.get();
    let role_floats = role.contains("task_dialog") || role.contains("pop-up");
    let has_modal_child = surface.children.snapshot().iter().any(|child| {
        child
            .try_pin()
            .is_some_and(|c| c.mapped.get() && c.modal.get())
    });

    let override_redirect = surface.override_redirect.get();
    let modal = surface.modal.get();
    let transient = surface.transient.get();

    BackendTraits {
        override_redirect,
        modal,
        has_modal_child,
        transient,
        wants_focus: surface.wants_focus(),
        suggests_float: floating_atom
            || modal
            || transient
            || role_floats
            || override_redirect
            || surface.parent.valid()
            || fixed_size,
        suggests_no_initial_focus: no_initial_focus_atom,
        prevents_focus: prevents_focus_atom,
        suggests_no_border: no_border_atom || override_redirect,
        fullscreen: surface.fullscreen.get(),
    }
}

/// The geometry hints from.
fn geometry_hints_from(surface: &Sp<XWaylandSurface>, scale: f64) -> GeometryHints {
    if !surface.valid() {
        return GeometryHints::default();
    }
    let Some(hints) = surface.size_hints.get() else {
        return GeometryHints::default();
    };

    let min_size = Vector2D::new(f64::from(hints.min_width), f64::from(hints.min_height))
        .clamp(&Vector2D::new(1.0, 1.0), &Vector2D::new(-1.0, -1.0))
        / scale;
    let mut max_size = Vector2D::new(f64::from(hints.max_width), f64::from(hints.max_height));

    if max_size.x < 5.0 {
        max_size.x = f64::MAX;
    } else {
        max_size.x /= scale;
    }
    if max_size.y < 5.0 {
        max_size.y = f64::MAX;
    } else {
        max_size.y /= scale;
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

/// The listeners of the backend.
#[derive(Default)]
struct X11BackendListeners {
    map: ListenerHandle,
    unmap: ListenerHandle,
    commit: ListenerHandle,
    destroy: ListenerHandle,
    resource_change: ListenerHandle,
    state: ListenerHandle,
    metadata: ListenerHandle,
    configure_request: ListenerHandle,
    set_geometry: ListenerHandle,
    activate: ListenerHandle,
    pong: ListenerHandle,
}

/// The window backend of an X window.
pub struct X11Backend {
    /// The embedded `IWindowBackend` members.
    base: WindowBackendBase,
    /// The xwayland surface.
    pub xwayland_surface: Wp<XWaylandSurface>,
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

    /// The geometry.
    geometry: Mut<ClientGeometry>,
    /// The geometry hints.
    geometry_hints: Mut<GeometryHints>,
    /// The metadata.
    metadata: Mut<BackendMetadata>,
    /// The traits.
    traits: Mut<BackendTraits>,
    /// The reported position.
    reported_position: Mut<Vector2D>,
    /// The reported size.
    reported_size: Mut<Vector2D>,
    /// The pending reported size.
    pending_reported_size: Mut<Option<Vector2D>>,

    /// The listeners.
    listeners: Mut<X11BackendListeners>,
}

impl Object for X11Backend {}
hyperwm_utils::impl_castable!(X11Backend: dyn IWindowBackend);

impl X11Backend {
    /// Creates the x11 backend.
    pub fn new(this: &Wp<X11Backend>, surface: Sp<XWaylandSurface>) -> X11Backend {
        let s = X11Backend {
            base: WindowBackendBase::new(),
            xwayland_surface: surface.downgrade(),
            surface: Mut::new(Wp::default()),
            window: Mut::new(Wp::default()),
            pid: Mut::new(-1),
            client_id: Mut::new(BackendClientId {
                type_: BackendType::X11,
                id: 0,
            }),
            destroyed: Mut::new(false),
            mapped: Mut::new(false),
            geometry: Mut::new(ClientGeometry::default()),
            geometry_hints: Mut::new(GeometryHints::default()),
            metadata: Mut::new(BackendMetadata::default()),
            traits: Mut::new(BackendTraits::default()),
            reported_position: Mut::new(Vector2D::default()),
            reported_size: Mut::new(Vector2D::default()),
            pending_reported_size: Mut::new(None),
            listeners: Mut::new(X11BackendListeners::default()),
        };

        if !surface.valid() {
            return s;
        }

        s.pid.set(surface.pid.get());
        s.mapped.set(surface.mapped.get());
        s.client_id.borrow_mut().id = u64::from(surface.x_id);
        s.reported_position.set(surface.geometry.get().pos());
        s.reported_size.set(surface.geometry.get().size());
        s.pending_reported_size.set(Some(s.reported_size.get()));
        s.surface.set(surface.surface.get());
        s.geometry_hints
            .set(geometry_hints_from(&surface, s.surface_scale()));
        s.update_geometry(false);
        s.update_metadata(false);
        s.update_traits(false);

        let mut l = X11BackendListeners::default();

        let t = this.clone();
        l.map = surface.events.map.listen(move |_| {
            let this = t.pin();
            this.mapped.set(true);
            this.update_surface(true);
            this.update_geometry(true);
            this.update_metadata(true);
            this.update_traits(true);
            this.base.events.map.emit(());
        });
        let t = this.clone();
        l.unmap = surface.events.unmap.listen(move |_| {
            let this = t.pin();
            this.mapped.set(false);
            this.base.events.unmap.emit(());
        });
        let t = this.clone();
        l.commit = surface.events.commit.listen(move |_| {
            let this = t.pin();
            if let Some(pending) = this.pending_reported_size.get() {
                this.reported_size.set(pending);
            }

            this.update_geometry(true);
            this.update_metadata(true);
            this.update_traits(true);
            this.base.events.commit.emit(false);
        });
        let t = this.clone();
        l.destroy = surface.events.destroy.listen(move |_| {
            let this = t.pin();
            this.update_geometry(false);
            this.update_metadata(false);
            this.update_traits(false);

            this.destroyed.set(true);
            this.mapped.set(false);
            let old = this.listeners.replace(X11BackendListeners::default());
            drop(old);
            this.base.events.destroy.emit(());
        });
        let t = this.clone();
        l.resource_change = surface.events.resource_change.listen(move |_| {
            let this = t.pin();
            this.update_surface(true);
            this.update_metadata(true);
            this.update_traits(true);
        });
        let t = this.clone();
        l.state = surface.events.state_changed.listen(move |_| {
            let this = t.pin();
            let surface = this.xwayland_surface.lock();
            if !surface.valid() {
                return;
            }

            let request = {
                let mut state = surface.state.borrow_mut();
                let request = BackendStateRequest {
                    fullscreen: state.requests_fullscreen,
                    maximized: state.requests_maximize,
                    minimized: state.requests_minimize,
                    ..BackendStateRequest::default()
                };

                state.requests_fullscreen = None;
                state.requests_maximize = None;
                state.requests_minimize = None;
                request
            };

            this.update_traits(true);
            this.base.events.state_request.emit(request);
        });
        let t = this.clone();
        l.metadata = surface.events.metadata_changed.listen(move |_| {
            let this = t.pin();
            this.update_metadata(true);
            this.update_traits(true);
        });
        let t = this.clone();
        l.configure_request = surface.events.configure_request.listen(move |box_| {
            let this = t.pin();
            let logical = this.client_to_logical(box_, this.preferred_monitor(Sp::null()));
            this.base.events.configure_request.emit(logical);
        });
        let t = this.clone();
        l.set_geometry = surface.events.set_geometry.listen(move |_| {
            let this = t.pin();
            this.update_geometry(true);
            this.update_traits(true);
        });
        let t = this.clone();
        l.activate = surface
            .events
            .activate
            .listen(move |_| t.pin().base.events.activation_request.emit(()));
        let t = this.clone();
        l.pong = surface
            .events
            .pong
            .listen(move |_| t.pin().base.events.pong.emit(()));

        s.listeners.set(l);
        s
    }

    /// The preferred monitor.
    fn preferred_monitor(&self, monitor: MonitorSp) -> MonitorSp {
        if monitor.valid() {
            return monitor;
        }

        let window = self.window.get().lock();
        if window.valid() {
            window.monitor.get().lock()
        } else {
            Sp::null()
        }
    }

    /// Updates the geometry.
    fn update_geometry(&self, emit_event: bool) {
        let surface = self.xwayland_surface.lock();
        if !surface.valid() {
            return;
        }

        let geometry = ClientGeometry {
            box_: surface.geometry.get(),
            position_authoritative: surface.override_redirect.get(),
        };
        let current = self.geometry.get();
        if geometry.box_ == current.box_
            && geometry.position_authoritative == current.position_authoritative
        {
            return;
        }

        self.geometry.set(geometry);
        if emit_event {
            let logical = self.client_to_logical(
                &self.geometry.get().box_,
                self.preferred_monitor(Sp::null()),
            );
            self.base.events.geometry_changed.emit(logical);
        }
    }

    /// Updates the metadata.
    fn update_metadata(&self, emit_event: bool) {
        let surface = self.xwayland_surface.lock();
        if !surface.valid() {
            return;
        }

        let metadata = metadata_from(&surface);
        if metadata_equal(&metadata, &self.metadata.borrow()) {
            return;
        }

        self.metadata.set(metadata);
        if emit_event {
            self.base.events.metadata_changed.emit(self.metadata.get());
        }
    }

    /// Updates the traits.
    fn update_traits(&self, emit_event: bool) {
        let surface = self.xwayland_surface.lock();
        if !surface.valid() {
            return;
        }

        self.geometry_hints
            .set(geometry_hints_from(&surface, self.surface_scale()));
        let traits = traits_from(&surface);
        if traits_equal(&traits, &self.traits.get()) {
            return;
        }

        self.traits.set(traits);
        if emit_event {
            self.base.events.traits_changed.emit(self.traits.get());
        }
    }

    /// Updates the surface.
    fn update_surface(&self, emit_event: bool) {
        let xsurface = self.xwayland_surface.lock();
        if !xsurface.valid() {
            return;
        }

        let surface = xsurface.surface.get().lock();
        if self.surface.get() == surface {
            return;
        }

        self.surface.set(surface.downgrade());
        if emit_event {
            self.base.events.surface_changed.emit(surface);
        }
    }

    /// `xwayland:force_zero_scaling` with the monitor's scale.
    fn scale_for(&self, monitor: &MonitorSp) -> f64 {
        let pxwlforcescalezero = ConfigValue::<Integer>::new("xwayland:force_zero_scaling");
        if pxwlforcescalezero.get() != 0 && monitor.valid() {
            f64::from(monitor.scale.get())
        } else {
            1.0
        }
    }
}

impl IWindowBackend for X11Backend {
    fn window_backend_base(&self) -> &WindowBackendBase {
        &self.base
    }

    /// The valid.
    fn valid(&self) -> bool {
        !self.destroyed.get() && self.xwayland_surface.valid()
    }

    /// Whether mapped.
    fn is_mapped(&self) -> bool {
        self.mapped.get()
    }

    /// The type .
    fn type_(&self) -> BackendType {
        BackendType::X11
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
        let xsurface = self.xwayland_surface.lock();
        if !xsurface.valid() || !xsurface.parent.valid() {
            return Sp::null();
        }

        let parent_id = BackendClientId {
            type_: BackendType::X11,
            id: u64::from(xsurface.parent.pin().x_id),
        };
        for window in window_state().windows() {
            if window.valid() && window.backend().client_id() == parent_id {
                return if valid_mapped(&window) {
                    window
                } else {
                    Sp::null()
                };
            }
        }

        Sp::null()
    }

    /// The client id.
    fn client_id(&self) -> BackendClientId {
        self.client_id.get()
    }

    /// The initial commit.
    fn initial_commit(&self) -> bool {
        false
    }

    /// The geometry.
    fn geometry(&self) -> ClientGeometry {
        let surface = self.xwayland_surface.lock();
        let client_geometry = if surface.valid() {
            surface.geometry.get()
        } else {
            self.geometry.get().box_
        };
        let scale = self.surface_scale();

        let pos = G_XWAYLAND_MANAGER
            .pin()
            .xwayland_to_wayland_coords(&client_geometry.pos());
        let size = client_geometry.size() / scale;
        ClientGeometry {
            box_: CBox::new(pos.x, pos.y, size.x, size.y),
            position_authoritative: if surface.valid() {
                surface.override_redirect.get()
            } else {
                self.geometry.get().position_authoritative
            },
        }
    }

    /// The geometry hints.
    fn geometry_hints(&self, _state: BackendState) -> GeometryHints {
        let surface = self.xwayland_surface.lock();
        if surface.valid() {
            return geometry_hints_from(&surface, self.surface_scale());
        }

        self.geometry_hints.get()
    }

    /// The metadata.
    fn metadata(&self) -> BackendMetadata {
        let surface = self.xwayland_surface.lock();
        if surface.valid() {
            return metadata_from(&surface);
        }

        self.metadata.get()
    }

    /// The traits.
    fn traits(&self) -> BackendTraits {
        let surface = self.xwayland_surface.lock();
        if surface.valid() {
            return traits_from(&surface);
        }

        self.traits.get()
    }

    /// The surface scale.
    fn surface_scale(&self) -> f64 {
        let monitor = self.preferred_monitor(Sp::null());
        self.scale_for(&monitor)
    }

    /// The reported size.
    fn reported_size(&self) -> Vector2D {
        self.reported_size.get()
    }

    /// The client to logical.
    fn client_to_logical(&self, box_: &CBox, preferred_monitor: MonitorSp) -> CBox {
        let monitor = self.preferred_monitor(preferred_monitor);
        let scale = self.scale_for(&monitor);
        let pos = G_XWAYLAND_MANAGER
            .pin()
            .xwayland_to_wayland_coords_monitor(&box_.pos(), monitor);
        let size = box_.size() / scale;
        CBox::new(pos.x, pos.y, size.x, size.y)
    }

    /// The logical to client.
    fn logical_to_client(&self, box_: &CBox, preferred_monitor: MonitorSp) -> CBox {
        let monitor = self.preferred_monitor(preferred_monitor);
        let scale = self.scale_for(&monitor);
        let pos = G_XWAYLAND_MANAGER
            .pin()
            .wayland_to_xwayland_coords_monitor(&box_.pos(), monitor);
        let size = (box_
            .size()
            .clamp(&Vector2D::new(1.0, 1.0), &Vector2D::new(-1.0, -1.0))
            * scale)
            .round();
        CBox::new(pos.x, pos.y, size.x, size.y)
    }

    /// The surface local to buffer.
    fn surface_local_to_buffer(&self, local: Vector2D) -> Vector2D {
        local * self.surface_scale()
    }

    /// The buffer to surface local.
    fn buffer_to_surface_local(&self, buffer: Vector2D) -> Vector2D {
        buffer / self.surface_scale()
    }

    /// The configure.
    fn configure(&self, logical_box: &CBox, preferred_monitor: MonitorSp, force: bool) {
        let surface = self.xwayland_surface.lock();
        if !surface.valid() {
            return;
        }

        let client_box = self.logical_to_client(logical_box, preferred_monitor);
        if !force
            && self.pending_reported_size.get() == Some(client_box.size())
            && self.reported_position.get() == client_box.pos()
        {
            return;
        }

        self.reported_position.set(client_box.pos());
        self.pending_reported_size.set(Some(client_box.size()));
        surface.configure(&client_box);
    }

    /// The acknowledge configure.
    fn acknowledge_configure(&self, client_box: &CBox) {
        self.reported_position.set(client_box.pos());
        self.reported_size.set(client_box.size());
        self.pending_reported_size.set(Some(client_box.size()));
    }

    /// Sets the active.
    fn set_active(&self, active: bool) {
        if let Some(surface) = self.xwayland_surface.try_pin() {
            surface.activate(active);
        }
    }

    /// Sets the fullscreen.
    fn set_fullscreen(&self, fullscreen: bool) {
        if let Some(surface) = self.xwayland_surface.try_pin() {
            surface.set_fullscreen(fullscreen);
        }
    }

    /// Sets the maximized.
    fn set_maximized(&self, maximized: bool) {
        let surface = self.xwayland_surface.lock();
        if !surface.valid() || surface.maximized.get() == maximized {
            return;
        }

        surface.maximized.set(maximized);
        surface.set_fullscreen(surface.fullscreen.get());
    }

    /// Sets the resizing.
    fn set_resizing(&self, _resizing: bool) {}

    /// Sets the suspended.
    fn set_suspended(&self, _suspended: bool) -> bool {
        false
    }

    /// Sets the minimized.
    fn set_minimized(&self, minimized: bool) {
        if let Some(surface) = self.xwayland_surface.try_pin() {
            surface.set_minimized(minimized);
        }
    }

    /// The restack to top.
    fn restack_to_top(&self) {
        if let Some(surface) = self.xwayland_surface.try_pin() {
            surface.restack_to_top();
        }
    }

    /// Closes it.
    fn close(&self) {
        if let Some(surface) = self.xwayland_surface.try_pin() {
            surface.close();
        }
    }

    /// The ping.
    fn ping(&self) {
        if let Some(surface) = self.xwayland_surface.try_pin() {
            surface.ping();
        }
    }

    /// The attach.
    fn attach(&self, window: WindowWp) {
        self.window.set(window);
        self.update_geometry(false);
        self.update_traits(false);
    }
}
