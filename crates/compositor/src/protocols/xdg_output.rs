// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp` (their constructors return `Sp`).
// - The bus listeners of the constructor are members (`listeners`): statics would outlive the protocol and the bus the compositor resets; they capture the protocol's own `Wp`.
// - `on_manager_resource_destroy` and `on_output_resource_destroy` compare wrappers by identity, because a resource the client destroyed has no handle left.
// - Client handles are `Option<Client>`; `error(-1, ...)` posts the error code `u32::MAX` (the same bits).
// - The XWayland client check reads `G_XWAYLAND` through `try_pin()` (no XWayland, no client is XWayland's).

use hyperwm_protocols::xdg_output_unstable_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::log;
use crate::protocols::core::output::{WlOutputProtocol, WlOutputResource};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::xwayland::xwayland::G_XWAYLAND;

const OUTPUT_MANAGER_VERSION: u32 = 3;
const OUTPUT_DONE_DEPRECATED_SINCE_VERSION: u32 = 3;
const OUTPUT_DESCRIPTION_MUTABLE_SINCE_VERSION: u32 = 3;
const OUTPUT_NAME_SINCE_VERSION: u32 = 2;
const OUTPUT_DESCRIPTION_SINCE_VERSION: u32 = 2;
/// The wl_output version since which the `done` event exists (wayland.xml).
const WL_OUTPUT_DONE_SINCE_VERSION: u32 = 2;

/// The xdg output.
pub struct XdgOutput {
    pub(crate) monitor: MonitorWp,
    pub(crate) resource: Sp<xdg_output_unstable_v1::ZxdgOutputV1>,
    pub(crate) output_proto: Mut<Wp<WlOutputProtocol>>,
    pub(crate) client: Mut<Option<Client>>,
    pub(crate) is_xwayland: Mut<bool>,
}

impl Object for XdgOutput {}
hyperwm_utils::impl_castable!(XdgOutput);

impl XdgOutput {
    /// Creates a new instance.
    pub fn new(
        resource: Sp<xdg_output_unstable_v1::ZxdgOutputV1>,
        monitor: MonitorSp,
    ) -> XdgOutput {
        let s = XdgOutput {
            monitor: monitor.downgrade(),
            resource,
            output_proto: Mut::new(Wp::null()),
            client: Mut::new(None),
            is_xwayland: Mut::new(false),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        s.resource.set_destroy(|p_mgr| {
            PROTO_XDG_OUTPUT.pin().on_output_resource_destroy(p_mgr);
        });
        s.resource.set_on_destroy(|p_mgr| {
            PROTO_XDG_OUTPUT.pin().on_output_resource_destroy(p_mgr);
        });

        s
    }

    /// Returns whether it is inert.
    fn is_inert(&self) -> bool {
        let Some(monitor) = self.monitor.try_pin() else {
            return true;
        };
        if !monitor.output.get().valid() {
            return true;
        }
        match self.output_proto.get().try_pin() {
            Some(proto) => proto.is_defunct(),
            None => true,
        }
    }

    /// Sends the details event.
    pub fn send_details(&self) {
        if self.is_inert() {
            return;
        }

        let pxwlforcescalezero = ConfigValue::<bool>::new("xwayland:force_zero_scaling");

        let monitor = self.monitor.pin();
        let is_xwayland = self.is_xwayland.get();
        let pos = if is_xwayland {
            monitor.xwayland_position.get()
        } else {
            monitor.position.get()
        };
        self.resource
            .send_logical_position(pos.x as i32, pos.y as i32);

        if pxwlforcescalezero.get() && is_xwayland {
            let size = monitor.transformed_size.get();
            self.resource
                .send_logical_size(size.x as i32, size.y as i32);
        } else {
            let size = monitor.size.get();
            self.resource
                .send_logical_size(size.x as i32, size.y as i32);
        }

        if self.resource.version() < OUTPUT_DONE_DEPRECATED_SINCE_VERSION {
            self.resource.send_done();
        }
    }
}

/// The bus listeners of the constructor.
#[derive(Default)]
pub struct XdgOutputProtocolListeners {
    pub layout_changed: ListenerHandle,
    pub config_reloaded: ListenerHandle,
}

/// The xdg output protocol: its global and bound objects.
pub struct XdgOutputProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) manager_resources: Mut<Vec<Sp<xdg_output_unstable_v1::ZxdgOutputManagerV1>>>,
    pub(crate) xdg_outputs: Mut<Vec<Up<XdgOutput>>>,
    pub(crate) listeners: Mut<XdgOutputProtocolListeners>,
}

impl Object for XdgOutputProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgOutputProtocol: dyn IWaylandProtocol);

impl XdgOutputProtocol {
    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &xdg_output_unstable_v1::ZxdgOutputManagerV1) {
        self.manager_resources
            .erase_if(|other| other.points_to(res));
    }

    /// Handles output resource destroy.
    fn on_output_resource_destroy(&self, res: &xdg_output_unstable_v1::ZxdgOutputV1) {
        self.xdg_outputs
            .erase_if(|other| other.resource.points_to(res));
    }

    /// Creates the xdg output protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgOutputProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgOutputProtocol {
        let s = XdgOutputProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            manager_resources: Mut::new(Vec::new()),
            xdg_outputs: Mut::new(Vec::new()),
            listeners: Mut::new(XdgOutputProtocolListeners::default()),
        };

        let t = this.clone();
        let p = crate::event::event_bus::bus()
            .events
            .monitor
            .layout_changed
            .listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.update_all_outputs();
                }
            });
        let t = this.clone();
        let p2 = crate::event::event_bus::bus()
            .events
            .config
            .reloaded
            .listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.update_all_outputs();
                }
            });
        {
            let mut listeners = s.listeners.borrow_mut();
            listeners.layout_changed = p;
            listeners.config_reloaded = p2;
        }

        s
    }

    /// Handles manager get xdg output.
    fn on_manager_get_xdg_output(
        &self,
        mgr: &xdg_output_unstable_v1::ZxdgOutputManagerV1,
        id: u32,
        output_resource: &Resource,
    ) {
        let output = WlOutputResource::from_resource(output_resource);
        if !output.valid() {
            log!(
                Err,
                "New xdg_output from client {:x} has invalid wl_output resource",
                mgr.client().addr()
            );
            mgr.error(u32::MAX, "Invalid output resource");
            return;
        }

        let pmonitor = output.monitor.get().lock();
        let client = mgr.client();

        let xdg_output = make_unique(XdgOutput::new(
            xdg_output_unstable_v1::ZxdgOutputV1::new(&client, mgr.version(), id),
            pmonitor.clone(),
        ));
        let p_xdg_output = xdg_output.downgrade();
        self.xdg_outputs.push(xdg_output);
        let p_xdg_output = p_xdg_output.pin();

        if let Some(xwayland) = G_XWAYLAND.try_pin()
            && let Some(server) = xwayland.server.get().try_deref()
            && server.xwayland_client.get().as_ref() == Some(&client)
        {
            p_xdg_output.is_xwayland.set(true);
        }
        p_xdg_output.client.set(Some(client.clone()));

        p_xdg_output.output_proto.set(output.owner.get());

        if p_xdg_output.resource.resource().is_none() {
            drop(p_xdg_output);
            let removed = self.xdg_outputs.pop();
            drop(removed);
            mgr.no_memory();
            return;
        }

        if p_xdg_output.is_inert() {
            return;
        }

        log!(
            Debug,
            "New xdg_output for {}: client {:x} ({})",
            pmonitor.name.get(),
            client.addr(),
            if p_xdg_output.is_xwayland.get() {
                "xwayland"
            } else {
                "not xwayland"
            }
        );

        let xdgver = p_xdg_output.resource.version();

        if xdgver >= OUTPUT_NAME_SINCE_VERSION {
            p_xdg_output.resource.send_name(&pmonitor.name.get());
        }
        let description = pmonitor.output.get().output_base().description.get();
        if xdgver >= OUTPUT_DESCRIPTION_SINCE_VERSION && !description.is_empty() {
            p_xdg_output.resource.send_description(&description);
        }

        p_xdg_output.send_details();

        let outputver = output_resource.version();
        if outputver >= WL_OUTPUT_DONE_SINCE_VERSION
            && xdgver >= OUTPUT_DONE_DEPRECATED_SINCE_VERSION
        {
            output.get_resource().send_done();
        }
    }

    /// Updates the all outputs.
    pub fn update_all_outputs(&self) {
        log!(Debug, "updating all xdg_output heads");

        let outputs: Vec<Wp<XdgOutput>> = self
            .xdg_outputs
            .borrow()
            .iter()
            .map(|o| o.downgrade())
            .collect();
        for o in outputs {
            let Some(o) = o.try_pin() else {
                continue;
            };
            if o.is_inert() {
                continue;
            }

            o.send_details();

            o.monitor.pin().schedule_done();
        }
    }
}

impl IWaylandProtocol for XdgOutputProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = xdg_output_unstable_v1::ZxdgOutputManagerV1::new(client, ver, id);
        self.manager_resources.push(resource.clone());

        if resource.resource().is_none() {
            log!(Debug, "Couldn't bind XDGOutputMgr");
            client.post_no_memory();
            return;
        }

        resource.set_destroy(|res| PROTO_XDG_OUTPUT.pin().on_manager_resource_destroy(res));
        resource.set_on_destroy(|res| PROTO_XDG_OUTPUT.pin().on_manager_resource_destroy(res));
        resource.set_get_xdg_output(|mgr, id, output| {
            PROTO_XDG_OUTPUT
                .pin()
                .on_manager_get_xdg_output(mgr, id, output)
        });
    }
}

global!(
    /// The process-wide `XdgOutputProtocol` instance.
    pub static PROTO_XDG_OUTPUT: XdgOutputProtocol
);

// These are defined without being used.
const _: (u32, u32) = (
    OUTPUT_MANAGER_VERSION,
    OUTPUT_DESCRIPTION_MUTABLE_SINCE_VERSION,
);
