// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The bindings come from HyperWM's own description of the protocol (`crates/protocols/protocols/hyperwm/kde-server-decoration.xml`, module `kde_server_decoration`; the LGPL XML of KDE is not vendored), which keeps the names, order, types and values clients depend on.

use hyperwm_protocols::kde_server_decoration;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The server decoration KDE.
pub struct ServerDecorationKde {
    /// The surf.
    pub surf: Sp<WlSurfaceResource>,

    /// The most recently sent.
    pub most_recently_sent: Mut<u32>,
    /// The most recently requested.
    pub most_recently_requested: Mut<u32>,

    resource: Sp<kde_server_decoration::OrgKdeKwinServerDecoration>,

    requests_sent: Mut<u32>,
}

impl Object for ServerDecorationKde {}
hyperwm_utils::impl_castable!(ServerDecorationKde);

impl ServerDecorationKde {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ServerDecorationKde>,
        resource: Sp<kde_server_decoration::OrgKdeKwinServerDecoration>,
        surf: Sp<WlSurfaceResource>,
    ) -> ServerDecorationKde {
        let s = ServerDecorationKde {
            surf,
            most_recently_sent: Mut::new(0),
            most_recently_requested: Mut::new(0),
            resource,
            requests_sent: Mut::new(0),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_release(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_SERVER_DECORATION_KDE.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_SERVER_DECORATION_KDE.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_request_mode(move |_r, mode| {
            let this = t.pin();
            if this.requests_sent.get() > 3 {
                return; // don't start a tug of war
            }

            let send_mode = this.kde_mode_on_request_csd(mode);
            this.resource.send_mode(send_mode);
            this.most_recently_sent.set(send_mode);
            this.most_recently_requested.set(mode);
            this.requests_sent.set(this.requests_sent.get() + 1);
        });

        // we send this and ignore request_mode.
        let send_mode = s.kde_default_mode_csd();
        s.resource.send_mode(send_mode);
        s.most_recently_sent.set(send_mode);

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the KDE default mode CSD.
    fn kde_default_mode_csd(&self) -> u32 {
        kde_server_decoration::OrgKdeKwinServerDecorationManagerMode::SERVER.0
    }

    /// Returns the KDE mode on request CSD.
    fn kde_mode_on_request_csd(&self, mode_requested_by_client: u32) -> u32 {
        let _ = mode_requested_by_client;
        self.kde_default_mode_csd()
    }

    /// Returns the KDE default mode for client-side decorations; currently unused.
    #[allow(dead_code)]
    fn kde_mode_on_release_csd(&self) -> u32 {
        self.kde_default_mode_csd()
    }
}

/// The server decoration KDE protocol: its global and bound objects.
pub struct ServerDecorationKdeProtocol {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<ServerDecorationKdeProtocol>,
    managers: Mut<Vec<Sp<kde_server_decoration::OrgKdeKwinServerDecorationManager>>>,
    decos: Mut<Vec<Sp<ServerDecorationKde>>>,
}

impl Object for ServerDecorationKdeProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ServerDecorationKdeProtocol: dyn IWaylandProtocol);

impl ServerDecorationKdeProtocol {
    /// Creates the server decoration KDE protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ServerDecorationKdeProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ServerDecorationKdeProtocol {
        ServerDecorationKdeProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            managers: Mut::new(Vec::new()),
            decos: Mut::new(Vec::new()),
        }
    }

    /// Returns the KDE default manager mode CSD.
    fn kde_default_manager_mode_csd(&self) -> u32 {
        kde_server_decoration::OrgKdeKwinServerDecorationManagerMode::SERVER.0
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: Option<Resource>) {
        self.managers.erase_if(|other| other.resource() == res);
    }

    /// Destroys the resource.
    fn destroy_resource(&self, hayperlaaaand: &ServerDecorationKde) {
        self.decos.erase_if(|other| other.points_to(hayperlaaaand));
    }

    /// Creates the decoration.
    fn create_decoration(
        &self,
        p_mgr: &kde_server_decoration::OrgKdeKwinServerDecorationManager,
        id: u32,
        surf: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            ServerDecorationKde::new(
                this,
                kde_server_decoration::OrgKdeKwinServerDecoration::new(
                    &client,
                    p_mgr.version(),
                    id,
                ),
                WlSurfaceResource::from_resource(surf),
            )
        });
        self.decos.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            self.decos.pop();
        }
    }
}

impl IWaylandProtocol for ServerDecorationKdeProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource =
            kde_server_decoration::OrgKdeKwinServerDecorationManager::new(client, ver, id);
        self.managers.push(resource.clone());
        let t = self.self_.clone();
        resource.set_on_destroy(move |p| t.pin().on_manager_resource_destroy(p.resource()));

        let t = self.self_.clone();
        resource.set_create(move |p_mgr, id, pointer| {
            t.pin().create_decoration(p_mgr, id, pointer);
        });

        // Send the default mode of SSD: HyperWM never asks for CSD.
        resource.send_default_mode(self.kde_default_manager_mode_csd());
    }
}

global!(
    /// The process-wide `ServerDecorationKdeProtocol` instance.
    pub static PROTO_SERVER_DECORATION_KDE: ServerDecorationKdeProtocol
);
