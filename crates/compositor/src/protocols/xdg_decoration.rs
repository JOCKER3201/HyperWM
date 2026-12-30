// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The protocol's manager vector holds `Sp`s: generated constructors return `Sp` (docs/API.md, section 8); nothing else owns them.
// - The decorations are keyed by the toplevel's `Resource` handle (identity hash); they are `Sp`s built with `make_shared_cyclic` because their handlers capture the object.
// - The protocol keeps the `Wp` its constructor gets (`self_`), which the manager-bind handlers capture.
// - `on_manager_resource_destroy` takes `Option<Resource>` (the resource is null inside the destroy callback).

use std::collections::HashMap;

use hyperwm_protocols::xdg_decoration_unstable_v1 as xdg_decoration;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::log;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The xdg decoration.
pub struct XdgDecoration {
    /// The most recently sent.
    pub most_recently_sent: Mut<u32>,
    /// The most recently requested.
    pub most_recently_requested: Mut<u32>,

    resource: Sp<xdg_decoration::ZxdgToplevelDecorationV1>,
    /// The toplevel resource (read-only).
    toplevel_resource: Resource,
}

impl Object for XdgDecoration {}
hyperwm_utils::impl_castable!(XdgDecoration);

impl XdgDecoration {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgDecoration>,
        resource: Sp<xdg_decoration::ZxdgToplevelDecorationV1>,
        toplevel: Resource,
    ) -> XdgDecoration {
        let s = XdgDecoration {
            most_recently_sent: Mut::new(0),
            most_recently_requested: Mut::new(0),
            resource,
            toplevel_resource: toplevel,
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_DECORATION.pin().destroy_decoration(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_DECORATION.pin().destroy_decoration(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_mode(move |_r, mode| {
            let this = t.pin();
            let mode_string = match mode {
                xdg_decoration::ZxdgToplevelDecorationV1Mode::CLIENT_SIDE => "MODE_CLIENT_SIDE",
                xdg_decoration::ZxdgToplevelDecorationV1Mode::SERVER_SIDE => "MODE_SERVER_SIDE",
                _ => "INVALID",
            };

            log!(
                Debug,
                "set_mode: {}. {} MODE_SERVER_SIDE as reply.",
                mode_string,
                if mode == xdg_decoration::ZxdgToplevelDecorationV1Mode::SERVER_SIDE {
                    "Sending"
                } else {
                    "Ignoring and sending"
                }
            );
            let send_mode = this.xdg_mode_on_request_csd(mode.0);
            this.resource.send_configure(send_mode);
            this.most_recently_sent.set(send_mode.0);
            this.most_recently_requested.set(mode.0);
        });

        let t = this.clone();
        s.resource.set_unset_mode(move |_r| {
            let this = t.pin();
            log!(Debug, "unsetMode. Sending MODE_SERVER_SIDE.");
            let send_mode = this.xdg_mode_on_release_csd();
            this.resource.send_configure(send_mode);
            this.most_recently_sent.set(send_mode.0);
            this.most_recently_requested.set(0);
        });

        let send_mode = s.xdg_default_mode_csd();
        s.resource.send_configure(send_mode);
        s.most_recently_sent.set(send_mode.0);

        s
    }

    /// Returns the xdg default mode CSD.
    fn xdg_default_mode_csd(&self) -> xdg_decoration::ZxdgToplevelDecorationV1Mode {
        xdg_decoration::ZxdgToplevelDecorationV1Mode::SERVER_SIDE
    }

    /// Returns the xdg mode on request CSD.
    fn xdg_mode_on_request_csd(
        &self,
        mode_requested_by_client: u32,
    ) -> xdg_decoration::ZxdgToplevelDecorationV1Mode {
        let _ = mode_requested_by_client;
        self.xdg_default_mode_csd()
    }

    /// Returns the xdg mode on release CSD.
    fn xdg_mode_on_release_csd(&self) -> xdg_decoration::ZxdgToplevelDecorationV1Mode {
        self.xdg_default_mode_csd()
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the toplevel resource.
    pub fn toplevel_resource(&self) -> Resource {
        self.toplevel_resource.clone()
    }
}

/// The xdg decoration protocol: its global and bound objects.
pub struct XdgDecorationProtocol {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<XdgDecorationProtocol>,
    managers: Mut<Vec<Sp<xdg_decoration::ZxdgDecorationManagerV1>>>,
    /// xdg_toplevel -> deco
    decorations: Mut<HashMap<Resource, Sp<XdgDecoration>>>,
}

impl Object for XdgDecorationProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgDecorationProtocol: dyn IWaylandProtocol);

impl XdgDecorationProtocol {
    /// Creates the xdg decoration protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgDecorationProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgDecorationProtocol {
        XdgDecorationProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            managers: Mut::new(Vec::new()),
            decorations: Mut::new(HashMap::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: Option<Resource>) {
        self.managers.erase_if(|other| other.resource() == res);
    }

    /// Destroys the decoration.
    fn destroy_decoration(&self, decoration: &XdgDecoration) {
        let old = self
            .decorations
            .borrow_mut()
            .remove(&decoration.toplevel_resource());
        drop(old);
    }

    /// Handles get decoration.
    fn on_get_decoration(
        &self,
        p_mgr: &xdg_decoration::ZxdgDecorationManagerV1,
        id: u32,
        xdg_toplevel: &Resource,
    ) {
        if self.decorations.borrow().contains_key(xdg_toplevel) {
            p_mgr.error(
                xdg_decoration::ZxdgToplevelDecorationV1Error::ALREADY_CONSTRUCTED,
                "Decoration object already exists",
            );
            return;
        }

        let client = p_mgr.client();
        let toplevel = xdg_toplevel.clone();
        let resource = make_shared_cyclic(|this| {
            XdgDecoration::new(
                this,
                xdg_decoration::ZxdgToplevelDecorationV1::new(&client, p_mgr.version(), id),
                toplevel,
            )
        });
        let old = self
            .decorations
            .borrow_mut()
            .insert(xdg_toplevel.clone(), resource.clone());
        drop(old);

        if !resource.good() {
            p_mgr.no_memory();
            let old = self.decorations.borrow_mut().remove(xdg_toplevel);
            drop(old);
        }
    }
}

impl IWaylandProtocol for XdgDecorationProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = xdg_decoration::ZxdgDecorationManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        let t = self.self_.clone();
        resource.set_on_destroy(move |p| t.pin().on_manager_resource_destroy(p.resource()));

        let t = self.self_.clone();
        resource.set_destroy(move |p_mgr| t.pin().on_manager_resource_destroy(p_mgr.resource()));
        let t = self.self_.clone();
        resource.set_get_toplevel_decoration(move |p_mgr, id, xdg_toplevel| {
            t.pin().on_get_decoration(p_mgr, id, xdg_toplevel);
        });
    }
}

global!(
    /// The process-wide `XdgDecorationProtocol` instance.
    pub static PROTO_XDG_DECORATION: XdgDecorationProtocol
);
