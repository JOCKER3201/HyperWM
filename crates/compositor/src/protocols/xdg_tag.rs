// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrapper is an `Sp` (docs/API.md, section 8); the manager resource is an `Up` built with `make_unique_cyclic` because its handlers capture the object.
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits).

use hyperwm_protocols::xdg_toplevel_tag_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::rule::rule::RULE_PROP_XDG_TAG;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::protocols::xdg_shell::XdgToplevelResource;

/// The xdg toplevel tag manager resource.
pub struct XdgToplevelTagManagerResource {
    resource: Sp<xdg_toplevel_tag_v1::XdgToplevelTagManagerV1>,
}

impl Object for XdgToplevelTagManagerResource {}
hyperwm_utils::impl_castable!(XdgToplevelTagManagerResource);

impl XdgToplevelTagManagerResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgToplevelTagManagerResource>,
        resource: Sp<xdg_toplevel_tag_v1::XdgToplevelTagManagerV1>,
    ) -> XdgToplevelTagManagerResource {
        let s = XdgToplevelTagManagerResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_TAG.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_TAG.pin().destroy_resource(&this);
            }
        });

        s.resource.set_set_toplevel_tag(|r, toplevel, tag| {
            let toplevel = XdgToplevelResource::from_resource(toplevel);

            if toplevel.is_null() {
                r.error(u32::MAX, "Invalid toplevel handle");
                return;
            }

            toplevel.toplevel_tag.set(Some(tag.to_owned()));
            let window = toplevel.window.get();
            if let Some(window) = window.try_pin() {
                window.rule_applicator.properties_changed(RULE_PROP_XDG_TAG);
            }
        });

        s.resource
            .set_set_toplevel_description(|r, toplevel, description| {
                let toplevel = XdgToplevelResource::from_resource(toplevel);

                if toplevel.is_null() {
                    r.error(u32::MAX, "Invalid toplevel handle");
                    return;
                }

                toplevel
                    .toplevel_description
                    .set(Some(description.to_owned()));
            });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The xdg toplevel tag protocol: its global and bound objects.
pub struct XdgToplevelTagProtocol {
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Up<XdgToplevelTagManagerResource>>>,
}

impl Object for XdgToplevelTagProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgToplevelTagProtocol: dyn IWaylandProtocol);

impl XdgToplevelTagProtocol {
    /// Creates the xdg toplevel tag protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgToplevelTagProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgToplevelTagProtocol {
        XdgToplevelTagProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource.
    fn destroy_resource(&self, res: &XdgToplevelTagManagerResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }
}

impl IWaylandProtocol for XdgToplevelTagProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let up = make_unique_cyclic(|this| {
            XdgToplevelTagManagerResource::new(
                this,
                xdg_toplevel_tag_v1::XdgToplevelTagManagerV1::new(client, ver, id),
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
    /// The process-wide `XdgToplevelTagProtocol` instance.
    pub static PROTO_XDG_TAG: XdgToplevelTagProtocol
);
