// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp` (their constructors return `Sp`).
// - The bus listener of the constructor is a member (`window_destroy`): a static would outlive the protocol and the bus the compositor resets; it captures the protocol's own `Wp`.
// - `TearingControl` is built with `make_unique_cyclic` because its handlers capture the object; `set_data` stores its `Wp`.
// - `on_manager_resource_destroy` compares wrappers by identity, because a resource the client destroyed has no handle left.
// - The protocol's handlers use `PROTO_TEARING` (the same object).

use hyperwm_protocols::tearing_control_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::WindowHints;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The tearing control.
pub struct TearingControl {
    pub(crate) resource: Sp<tearing_control_v1::WpTearingControlV1>,
    pub(crate) window: Mut<WindowWp>,
    pub(crate) hint: Mut<tearing_control_v1::WpTearingControlV1PresentationHint>,
}

impl Object for TearingControl {}
hyperwm_utils::impl_castable!(TearingControl);

impl TearingControl {
    /// Creates the tearing control for `surface`; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<TearingControl>,
        resource: Sp<tearing_control_v1::WpTearingControlV1>,
        surf: Sp<WlSurfaceResource>,
    ) -> TearingControl {
        let s = TearingControl {
            resource,
            window: Mut::new(Wp::null()),
            hint: Mut::new(tearing_control_v1::WpTearingControlV1PresentationHint::VSYNC),
        };

        s.resource.set_data(this.clone());
        let t = this.clone();
        s.resource.set_on_destroy(move |_res| {
            if let Some(this) = t.try_pin() {
                PROTO_TEARING.pin().on_controller_destroy(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_res| {
            if let Some(this) = t.try_pin() {
                PROTO_TEARING.pin().on_controller_destroy(&this);
            }
        });
        let t = this.clone();
        s.resource.set_set_presentation_hint(move |_res, hint| {
            t.pin().on_hint(hint);
        });

        for w in window_state().windows() {
            if w.wl_surface().resource() == surf {
                s.window.set(w.downgrade());
                break;
            }
        }

        s
    }

    /// Handles hint.
    pub fn on_hint(&self, hint: tearing_control_v1::WpTearingControlV1PresentationHint) {
        self.hint.set(hint);
        self.update_window();
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns whether it is resource.
    pub fn is_resource(&self, other: &Resource) -> bool {
        self.resource.resource().is_some_and(|r| r == *other)
    }

    /// Updates the window.
    fn update_window(&self) {
        if self.window.expired() {
            return;
        }

        let window = self.window.get().pin();
        let mut hints = window.hints.get();
        if self.hint.get() == tearing_control_v1::WpTearingControlV1PresentationHint::ASYNC {
            hints |= WindowHints::TEAR;
        } else {
            hints &= !WindowHints::TEAR;
        }
        window.hints.set(hints);
    }

    /// The window of the surface (read by the tests).
    pub fn window(&self) -> WindowWp {
        self.window.get()
    }

    /// The presentation hint (read by the tests).
    pub fn hint(&self) -> tearing_control_v1::WpTearingControlV1PresentationHint {
        self.hint.get()
    }
}

impl PartialEq for TearingControl {
    /// Compares two values for equality.
    fn eq(&self, other: &Self) -> bool {
        other.resource == self.resource
    }
}

/// The tearing control protocol: its global and bound objects.
pub struct TearingControlProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<tearing_control_v1::WpTearingControlManagerV1>>>,
    pub(crate) tearing_controllers: Mut<Vec<Up<TearingControl>>>,
    pub(crate) window_destroy: Mut<ListenerHandle>,
}

impl Object for TearingControlProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(TearingControlProtocol: dyn IWaylandProtocol);

impl TearingControlProtocol {
    /// Creates the tearing control protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<TearingControlProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> TearingControlProtocol {
        let s = TearingControlProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            tearing_controllers: Mut::new(Vec::new()),
            window_destroy: Mut::new(ListenerHandle::default()),
        };

        let t = this.clone();
        s.window_destroy
            .set(
                crate::event::event_bus::bus()
                    .events
                    .window
                    .destroy
                    .listen(move |window| {
                        if let Some(this) = t.try_pin() {
                            this.on_window_destroy(window.lock());
                        }
                    }),
            );

        s
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &tearing_control_v1::WpTearingControlManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Handles get controller.
    fn on_get_controller(
        &self,
        client: &Client,
        p_mgr: &tearing_control_v1::WpTearingControlManagerV1,
        id: u32,
        surf: Sp<WlSurfaceResource>,
    ) {
        let controller = make_unique_cyclic(|this| {
            TearingControl::new(
                this,
                tearing_control_v1::WpTearingControlV1::new(client, p_mgr.version(), id),
                surf.clone(),
            )
        });
        let good = controller.good();
        self.tearing_controllers.push(controller);

        if !good {
            p_mgr.no_memory();
            let removed = self.tearing_controllers.pop();
            drop(removed);
        }
    }

    /// Handles controller destroy.
    fn on_controller_destroy(&self, control: &TearingControl) {
        self.tearing_controllers
            .erase_if(|other| other.points_to(control));
    }

    /// Handles window destroy.
    fn on_window_destroy(&self, p_window: WindowSp) {
        for c in self.tearing_controllers.snapshot_refs() {
            let c = c.pin();
            if c.window.get().lock() == p_window {
                c.window.reset();
            }
        }
    }

    /// The controllers, for the tests.
    pub fn controllers(&self) -> Vec<Wp<TearingControl>> {
        self.tearing_controllers.snapshot_refs()
    }
}

/// `Mut<Vec<Up<T>>>` iterated by weak references (an `Up` cannot be cloned).
trait SnapshotRefs<T> {
    fn snapshot_refs(&self) -> Vec<Wp<T>>;
}

impl<T: Object + 'static> SnapshotRefs<T> for Mut<Vec<Up<T>>> {
    fn snapshot_refs(&self) -> Vec<Wp<T>> {
        self.borrow().iter().map(|u| u.downgrade()).collect()
    }
}

impl IWaylandProtocol for TearingControlProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = tearing_control_v1::WpTearingControlManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_TEARING.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_TEARING.pin().on_manager_resource_destroy(p_mgr));
        resource.set_get_tearing_control(|p_mgr, id, surface| {
            PROTO_TEARING.pin().on_get_controller(
                &p_mgr.client(),
                p_mgr,
                id,
                WlSurfaceResource::from_resource(surface),
            )
        });
    }
}

global!(
    /// The process-wide `TearingControlProtocol` instance.
    pub static PROTO_TEARING: TearingControlProtocol
);
