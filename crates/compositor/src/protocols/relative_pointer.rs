// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `RelativePointer` is built with `make_unique_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_RELATIVE_POINTER`.
// - `send_relative_motion` takes the time and vectors; `send_relative_motion_raw` takes the wire values.

use hyperwm_protocols::relative_pointer_unstable_v1 as relative_pointer;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Fixed, Interface, Resource};

use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The relative pointer.
pub struct RelativePointer {
    resource: Sp<relative_pointer::ZwpRelativePointerV1>,
    client: Mut<Option<Client>>,
}

impl Object for RelativePointer {}
hyperwm_utils::impl_castable!(RelativePointer);

impl RelativePointer {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<RelativePointer>,
        resource: Sp<relative_pointer::ZwpRelativePointerV1>,
    ) -> RelativePointer {
        let s = RelativePointer {
            resource,
            client: Mut::new(None),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_RELATIVE_POINTER.pin().destroy_relative_pointer(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_RELATIVE_POINTER.pin().destroy_relative_pointer(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }

    /// Sends a relative motion; `time` is in microseconds.
    pub fn send_relative_motion(&self, time: u64, delta: Vector2D, delta_unaccel: Vector2D) {
        self.send_relative_motion_raw(
            (time >> 32) as u32,
            (time & 0xFFFF_FFFF) as u32,
            Fixed::from_f64(delta.x),
            Fixed::from_f64(delta.y),
            Fixed::from_f64(delta_unaccel.x),
            Fixed::from_f64(delta_unaccel.y),
        );
    }

    /// Sends the relative motion raw event.
    pub fn send_relative_motion_raw(
        &self,
        time_hi: u32,
        time_lo: u32,
        dx: Fixed,
        dy: Fixed,
        dx_unaccel: Fixed,
        dy_unaccel: Fixed,
    ) {
        self.resource
            .send_relative_motion(time_hi, time_lo, dx, dy, dx_unaccel, dy_unaccel);
    }
}

/// The relative pointer protocol: its global and bound objects.
pub struct RelativePointerProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<relative_pointer::ZwpRelativePointerManagerV1>>>,
    /// The relative pointers.
    relative_pointers: Mut<Vec<Up<RelativePointer>>>,
}

impl Object for RelativePointerProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(RelativePointerProtocol: dyn IWaylandProtocol);

impl RelativePointerProtocol {
    /// Creates the relative pointer protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<RelativePointerProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> RelativePointerProtocol {
        RelativePointerProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            relative_pointers: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &relative_pointer::ZwpRelativePointerManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the relative pointer.
    fn destroy_relative_pointer(&self, pointer: &RelativePointer) {
        self.relative_pointers
            .erase_if(|other| other.points_to(pointer));
    }

    /// Handles get relative pointer.
    fn on_get_relative_pointer(
        &self,
        p_mgr: &relative_pointer::ZwpRelativePointerManagerV1,
        id: u32,
        _pointer: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = make_unique_cyclic(|this| {
            RelativePointer::new(
                this,
                relative_pointer::ZwpRelativePointerV1::new(&client, p_mgr.version(), id),
            )
        });
        let good = resource.good();
        self.relative_pointers.push(resource);

        if !good {
            p_mgr.no_memory();
            let popped = self.relative_pointers.pop();
            drop(popped);
        }
    }

    /// Sends a relative motion; `time` is in microseconds.
    pub fn send_relative_motion(&self, time: u64, delta: Vector2D, delta_unaccel: Vector2D) {
        let focus = G_SEAT_MANAGER
            .pin()
            .state
            .borrow()
            .pointer_focus_resource
            .clone();
        let Some(focus) = focus.try_pin() else {
            return;
        };

        let focused = focus.client();
        let timehi = (time >> 32) as u32;
        let timelo = (time & 0xFFFF_FFFF) as u32;
        let dx = Fixed::from_f64(delta.x);
        let dy = Fixed::from_f64(delta.y);
        let dxunaccel = Fixed::from_f64(delta_unaccel.x);
        let dyunaccel = Fixed::from_f64(delta_unaccel.y);

        let pointers: Vec<Wp<RelativePointer>> = self
            .relative_pointers
            .borrow()
            .iter()
            .map(|rp| rp.downgrade())
            .collect();
        for rp in pointers {
            let Some(rp) = rp.try_pin() else {
                continue;
            };
            if focused != rp.client() {
                continue;
            }

            rp.send_relative_motion_raw(timehi, timelo, dx, dy, dxunaccel, dyunaccel);
        }
    }
}

impl IWaylandProtocol for RelativePointerProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = relative_pointer::ZwpRelativePointerManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_RELATIVE_POINTER.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| {
            PROTO_RELATIVE_POINTER
                .pin()
                .on_manager_resource_destroy(p_mgr)
        });
        resource.set_get_relative_pointer(|p_mgr, id, pointer| {
            PROTO_RELATIVE_POINTER
                .pin()
                .on_get_relative_pointer(p_mgr, id, pointer)
        });
    }
}

global!(
    /// The process-wide `RelativePointerProtocol` instance.
    pub static PROTO_RELATIVE_POINTER: RelativePointerProtocol
);
