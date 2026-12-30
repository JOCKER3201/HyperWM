// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// Notes:
// - The resources capture the object, so they are built with `make_shared_cyclic` (docs/CONVENTIONS.md section 1); `self_` holds that `Wp`.
// - `client` is the generated resource's `Client`.

use hyperwm_protocols::xwayland_shell_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::SignalT;
use hyperwm_wayland_server::{Client, Interface};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signals emitted by the X Wayland surface resource.
#[derive(Default)]
pub struct XWaylandSurfaceResourceEvents {
    pub destroy: SignalT<()>,
}

/// The X Wayland surface resource.
pub struct XWaylandSurfaceResource {
    /// The signals this object emits.
    pub events: XWaylandSurfaceResourceEvents,
    /// The serial.
    pub serial: Mut<u64>,
    /// The surface.
    pub surface: Mut<Wp<WlSurfaceResource>>,
    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub self_: Mut<Wp<XWaylandSurfaceResource>>,

    /// The generated protocol resource.
    resource: Sp<xwayland_shell_v1::XwaylandSurfaceV1>,
    /// The client.
    client: Mut<Option<Client>>,
}

impl Object for XWaylandSurfaceResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(XWaylandSurfaceResource);

impl XWaylandSurfaceResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XWaylandSurfaceResource>,
        resource: Sp<xwayland_shell_v1::XwaylandSurfaceV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> XWaylandSurfaceResource {
        let s = XWaylandSurfaceResource {
            events: XWaylandSurfaceResourceEvents::default(),
            serial: Mut::new(0),
            surface: Mut::new(surface.downgrade()),
            self_: Mut::new(Wp::default()),
            resource,
            client: Mut::new(None),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_XWAYLAND_SHELL.pin().destroy_resource_surface(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_XWAYLAND_SHELL.pin().destroy_resource_surface(&this);
        });

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_set_serial(move |_r, lo, hi| {
            let this = t.pin();
            this.serial
                .set((u64::from(hi) << 32).wrapping_add(u64::from(lo)));
            PROTO_XWAYLAND_SHELL
                .pin()
                .events
                .new_surface
                .emit(this.self_.lock());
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
}

/// The X Wayland shell resource.
pub struct XWaylandShellResource {
    /// The generated protocol resource.
    resource: Sp<xwayland_shell_v1::XwaylandShellV1>,
}

impl Object for XWaylandShellResource {}
hyperwm_utils::impl_castable!(XWaylandShellResource);

impl XWaylandShellResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XWaylandShellResource>,
        resource: Sp<xwayland_shell_v1::XwaylandShellV1>,
    ) -> XWaylandShellResource {
        let s = XWaylandShellResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XWAYLAND_SHELL.pin().destroy_resource_shell(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XWAYLAND_SHELL.pin().destroy_resource_shell(&this);
            }
        });

        s.resource.set_get_xwayland_surface(|r, id, surface| {
            let resource = make_shared_cyclic(|this| {
                XWaylandSurfaceResource::new(
                    this,
                    xwayland_shell_v1::XwaylandSurfaceV1::new(&r.client(), r.version(), id),
                    WlSurfaceResource::from_resource(surface),
                )
            });
            let proto = PROTO_XWAYLAND_SHELL.pin();
            proto.surfaces.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = proto.surfaces.pop();
                drop(proto);
                drop(last);
                return;
            }

            resource.self_.set(resource.downgrade());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signals emitted by the X Wayland shell protocol.
#[derive(Default)]
pub struct XWaylandShellProtocolEvents {
    /// Fired when it sets a serial, otherwise it's useless
    pub new_surface: SignalT<Sp<XWaylandSurfaceResource>>,
}

/// The X Wayland shell protocol: its global and bound objects.
pub struct XWaylandShellProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: XWaylandShellProtocolEvents,
    /// The managers.
    managers: Mut<Vec<Sp<XWaylandShellResource>>>,
    /// The surfaces.
    surfaces: Mut<Vec<Sp<XWaylandSurfaceResource>>>,
}

impl Object for XWaylandShellProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XWaylandShellProtocol: dyn IWaylandProtocol);

impl XWaylandShellProtocol {
    /// Creates the x wayland shell protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XWaylandShellProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XWaylandShellProtocol {
        XWaylandShellProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: XWaylandShellProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource shell.
    fn destroy_resource_shell(&self, resource: &XWaylandShellResource) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource surface.
    fn destroy_resource_surface(&self, resource: &XWaylandSurfaceResource) {
        self.surfaces.erase_if(|other| other.points_to(resource));
    }
}

impl IWaylandProtocol for XWaylandShellProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            XWaylandShellResource::new(
                this,
                xwayland_shell_v1::XwaylandShellV1::new(client, ver, id),
            )
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let last = self.managers.pop();
            drop(last);
        }
    }
}

global!(
    /// The process-wide `XWaylandShellProtocol` instance.
    pub static PROTO_XWAYLAND_SHELL: XWaylandShellProtocol
);
