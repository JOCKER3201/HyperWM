// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated wrappers are held as `Sp`; `on_manager_resource_destroy` and `on_device_resource_destroy` compare the wrappers by identity, because a resource the client destroyed has no handle left.
// - The handlers use `PROTO_CURSOR_SHAPE` (the same object; the protocol keeps no pointer to itself).
// - The set-shape event is only read for its client: the event carries `client` (docs/DESKTOP.md, section 4.5).

use hyperwm_protocols::cursor_shape_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::signal::SignalT;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::helpers::cursor_shapes::CURSOR_SHAPE_NAMES;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The set shape event.
#[derive(Clone)]
pub struct SetShapeEvent {
    pub client: Option<Client>,
    pub shape: cursor_shape_v1::WpCursorShapeDeviceV1Shape,
    pub shape_name: String,
}

/// The signals emitted by the cursor shape protocol.
#[derive(Default)]
pub struct CursorShapeProtocolEvents {
    pub set_shape: SignalT<SetShapeEvent>,
}

/// The cursor shape protocol: its global and bound objects.
pub struct CursorShapeProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: CursorShapeProtocolEvents,
    /// The devices.
    devices: Mut<Vec<Sp<cursor_shape_v1::WpCursorShapeDeviceV1>>>,
    /// The managers.
    managers: Mut<Vec<Sp<cursor_shape_v1::WpCursorShapeManagerV1>>>,
}

impl Object for CursorShapeProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(CursorShapeProtocol: dyn IWaylandProtocol);

impl CursorShapeProtocol {
    /// Creates the cursor shape protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<CursorShapeProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> CursorShapeProtocol {
        CursorShapeProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: CursorShapeProtocolEvents::default(),
            devices: Mut::new(Vec::new()),
            managers: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &cursor_shape_v1::WpCursorShapeManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Handles device resource destroy.
    fn on_device_resource_destroy(&self, res: &cursor_shape_v1::WpCursorShapeDeviceV1) {
        self.devices.erase_if(|other| other.points_to(res));
    }

    /// Handles get pointer.
    fn on_get_pointer(
        &self,
        p_mgr: &cursor_shape_v1::WpCursorShapeManagerV1,
        id: u32,
        pointer: &Resource,
    ) {
        self.create_cursor_shape_device(p_mgr, id, pointer);
    }

    /// Handles get tablet tool v2.
    fn on_get_tablet_tool_v2(
        &self,
        p_mgr: &cursor_shape_v1::WpCursorShapeManagerV1,
        id: u32,
        tablet: &Resource,
    ) {
        self.create_cursor_shape_device(p_mgr, id, tablet);
    }

    /// Creates the cursor shape device.
    fn create_cursor_shape_device(
        &self,
        p_mgr: &cursor_shape_v1::WpCursorShapeManagerV1,
        id: u32,
        _resource: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = cursor_shape_v1::WpCursorShapeDeviceV1::new(&client, p_mgr.version(), id);
        self.devices.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_CURSOR_SHAPE.pin().on_device_resource_destroy(p));

        resource.set_destroy(|p| PROTO_CURSOR_SHAPE.pin().on_device_resource_destroy(p));
        resource.set_set_shape(|p, serial, shape| {
            PROTO_CURSOR_SHAPE.pin().on_set_shape(p, serial, shape)
        });
    }

    /// Handles set shape.
    fn on_set_shape(
        &self,
        p_mgr: &cursor_shape_v1::WpCursorShapeDeviceV1,
        _serial: u32,
        shape: cursor_shape_v1::WpCursorShapeDeviceV1Shape,
    ) {
        if shape.0 == 0 || shape.0 as usize >= CURSOR_SHAPE_NAMES.len() {
            p_mgr.error(
                cursor_shape_v1::WpCursorShapeDeviceV1Error::INVALID_SHAPE,
                "The shape is invalid",
            );
            return;
        }

        let event = SetShapeEvent {
            client: Some(p_mgr.client()),
            shape,
            shape_name: CURSOR_SHAPE_NAMES[shape.0 as usize].to_owned(),
        };

        self.events.set_shape.emit(event);
    }
}

impl IWaylandProtocol for CursorShapeProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = cursor_shape_v1::WpCursorShapeManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_CURSOR_SHAPE.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_CURSOR_SHAPE.pin().on_manager_resource_destroy(p_mgr));
        resource.set_get_pointer(|p_mgr, id, pointer| {
            PROTO_CURSOR_SHAPE.pin().on_get_pointer(p_mgr, id, pointer)
        });
        resource.set_get_tablet_tool_v2(|p_mgr, id, tablet| {
            PROTO_CURSOR_SHAPE
                .pin()
                .on_get_tablet_tool_v2(p_mgr, id, tablet)
        });
    }
}

global!(
    /// The process-wide `CursorShapeProtocol` instance.
    pub static PROTO_CURSOR_SHAPE: CursorShapeProtocol
);
