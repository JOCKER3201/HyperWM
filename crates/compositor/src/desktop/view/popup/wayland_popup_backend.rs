// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// The constructor captures `this` in its listeners: it is built with `make_shared_cyclic` and the listeners capture a `Wp`.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::desktop::view::popup::popup_backend::{IPopupBackend, PopupBackendEvents};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::xdg_shell::XdgPopupResource;

/// The listeners of the backend.
#[derive(Default)]
struct WaylandPopupBackendListeners {
    reposition: ListenerHandle,
    map: ListenerHandle,
    unmap: ListenerHandle,
    dismissed: ListenerHandle,
    destroy: ListenerHandle,
    commit: ListenerHandle,
    new_popup: ListenerHandle,
}

/// An xdg_popup as a popup backend.
pub struct WaylandPopupBackend {
    /// The events of the backend.
    events: PopupBackendEvents,
    /// The resource.
    resource: Wp<XdgPopupResource>,
    /// The surface.
    surface: Mut<Wp<WlSurfaceResource>>,
    /// The listeners.
    listeners: Mut<WaylandPopupBackendListeners>,
}

impl Object for WaylandPopupBackend {}
hyperwm_utils::impl_castable!(WaylandPopupBackend: dyn IPopupBackend);

impl WaylandPopupBackend {
    /// Creates the wayland popup backend.
    pub fn new(
        this: &Wp<WaylandPopupBackend>,
        resource: Sp<XdgPopupResource>,
    ) -> WaylandPopupBackend {
        let s = WaylandPopupBackend {
            events: PopupBackendEvents::default(),
            resource: resource.downgrade(),
            surface: Mut::new(Wp::null()),
            listeners: Mut::new(WaylandPopupBackendListeners::default()),
        };

        if !resource.valid() {
            return s;
        }

        let xdg_surface = resource.surface.lock();
        if xdg_surface.valid() {
            s.surface.set(xdg_surface.surface.get());
        }

        let mut l = WaylandPopupBackendListeners::default();
        let t = this.clone();
        l.reposition = resource
            .events
            .reposition
            .listen(move |_| t.pin().events.reposition.emit(()));
        let t = this.clone();
        l.dismissed = resource
            .events
            .dismissed
            .listen(move |_| t.pin().events.dismissed.emit(()));
        let t = this.clone();
        l.destroy = resource
            .events
            .destroy
            .listen(move |_| t.pin().events.destroy.emit(()));

        if !xdg_surface.valid() {
            s.listeners.set(l);
            return s;
        }

        let t = this.clone();
        l.map = xdg_surface
            .events
            .map
            .listen(move |_| t.pin().events.map.emit(()));
        let t = this.clone();
        l.unmap = xdg_surface
            .events
            .unmap
            .listen(move |_| t.pin().events.unmap.emit(()));
        let t = this.clone();
        l.commit = xdg_surface
            .events
            .commit
            .listen(move |_| t.pin().events.commit.emit(()));
        let t = this.clone();
        l.new_popup = xdg_surface.events.new_popup.listen(move |resource| {
            t.pin()
                .events
                .new_popup
                .emit(make_wayland_popup_backend(resource.clone()));
        });
        s.listeners.set(l);

        s
    }
}

impl IPopupBackend for WaylandPopupBackend {
    fn events(&self) -> &PopupBackendEvents {
        &self.events
    }

    /// The valid.
    fn valid(&self) -> bool {
        let resource = self.resource.lock();
        resource.valid() && resource.surface.valid()
    }

    /// The mapped.
    fn mapped(&self) -> bool {
        let resource = self.resource.lock();
        let surface = if resource.valid() {
            resource.surface.lock()
        } else {
            Sp::null()
        };
        surface.valid() && surface.mapped.get()
    }

    /// The initial commit.
    fn initial_commit(&self) -> bool {
        let resource = self.resource.lock();
        let surface = if resource.valid() {
            resource.surface.lock()
        } else {
            Sp::null()
        };
        surface.valid() && surface.initial_commit.get()
    }

    /// The surface.
    fn surface(&self) -> Sp<WlSurfaceResource> {
        self.surface.lock()
    }

    /// The popup geometry.
    fn popup_geometry(&self) -> CBox {
        let resource = self.resource.lock();
        if resource.valid() {
            resource.geometry.get()
        } else {
            CBox::default()
        }
    }

    /// The surface geometry.
    fn surface_geometry(&self) -> CBox {
        let resource = self.resource.lock();
        let surface = if resource.valid() {
            resource.surface.lock()
        } else {
            Sp::null()
        };
        if surface.valid() {
            surface.current.borrow().geometry
        } else {
            CBox::default()
        }
    }

    /// The surface size.
    fn surface_size(&self) -> Vector2D {
        let surface = self.surface.lock();
        if surface.valid() {
            surface.current.borrow().size
        } else {
            Vector2D::default()
        }
    }

    /// Applies the positioning.
    fn apply_positioning(&self, available_box: CBox, t1_coord: Vector2D) {
        let resource = self.resource.lock();
        if resource.valid() {
            resource.apply_positioning(&available_box, &t1_coord);
        }
    }

    /// Schedules the configure.
    fn schedule_configure(&self) {
        let resource = self.resource.lock();
        let surface = if resource.valid() {
            resource.surface.lock()
        } else {
            Sp::null()
        };
        if surface.valid() {
            surface.schedule_configure();
        }
    }
}

/// Makes the wayland popup backend.
pub fn make_wayland_popup_backend(resource: Sp<XdgPopupResource>) -> Sp<dyn IPopupBackend> {
    upcast!(
        make_shared_cyclic(|this| WaylandPopupBackend::new(this, resource)),
        dyn IPopupBackend
    )
}
