// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrapper is an `Sp` (docs/API.md, section 8); the manager resource is an `Up` built with `make_unique_cyclic` because its handlers capture the object.
// - The IPC event socket is reached through `sock().try_pin()`: the compositor creates it at startup, and code that runs without one (tests) posts nothing.

use hyperwm_protocols::xdg_system_bell_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Interface};

use crate::bell::bell_player;
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::view::ViewType;
use crate::event::event_bus::{CallbackInfo, bus};
use crate::ipc::s2::s2::{Event as S2Event, sock};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The xdg system bell manager resource.
pub struct XdgSystemBellManagerResource {
    resource: Sp<xdg_system_bell_v1::XdgSystemBellV1>,
}

impl Object for XdgSystemBellManagerResource {}
hyperwm_utils::impl_castable!(XdgSystemBellManagerResource);

impl XdgSystemBellManagerResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgSystemBellManagerResource>,
        resource: Sp<xdg_system_bell_v1::XdgSystemBellV1>,
    ) -> XdgSystemBellManagerResource {
        let s = XdgSystemBellManagerResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_BELL.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_BELL.pin().destroy_resource(&this);
            }
        });

        s.resource.set_ring(|_r, surface| {
            let window = match surface {
                Some(surface) => view_state()
                    .query()
                    .surface(WlSurfaceResource::from_resource(surface))
                    .type_(ViewType::Window)
                    .run_window(),
                None => Sp::null(),
            };

            let mut args = (window.clone(), CallbackInfo::default());
            bus().events.window.bell.emit_ref(&mut args);
            if args.1.cancelled {
                return;
            }

            if let Some(sock) = sock().try_pin() {
                sock.post_event(S2Event {
                    event: "bell".to_owned(),
                    data: if window.valid() {
                        format!("{:x}", window.addr())
                    } else {
                        String::new()
                    },
                });
            }
            bell_player::player().play();
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The xdg system bell protocol: its global and bound objects.
pub struct XdgSystemBellProtocol {
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Up<XdgSystemBellManagerResource>>>,
}

impl Object for XdgSystemBellProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgSystemBellProtocol: dyn IWaylandProtocol);

impl XdgSystemBellProtocol {
    /// Creates the xdg system bell protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgSystemBellProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgSystemBellProtocol {
        XdgSystemBellProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource.
    fn destroy_resource(&self, res: &XdgSystemBellManagerResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }
}

impl IWaylandProtocol for XdgSystemBellProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let up = make_unique_cyclic(|this| {
            XdgSystemBellManagerResource::new(
                this,
                xdg_system_bell_v1::XdgSystemBellV1::new(client, ver, id),
            )
        });
        let resource = up.downgrade();
        self.managers.push(up);

        if !resource.pin().good() {
            client.post_no_memory();
        }
    }
}

global!(
    /// The process-wide `XdgSystemBellProtocol` instance.
    pub static PROTO_XDG_BELL: XdgSystemBellProtocol
);
