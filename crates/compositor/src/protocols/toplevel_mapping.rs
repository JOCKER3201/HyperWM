// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The manager is an `Up` built with `make_unique_cyclic` because its handlers capture the object; the window address is the window's `addr()`.
// - `destroy_handle` compares the generated wrapper by address (`points_to`).

use hyperwm_protocols::hyperwm_toplevel_mapping_v1 as toplevel_mapping;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::desktop_types::WindowSp;
use crate::log;
use crate::protocols::foreign_toplevel::PROTO_FOREIGN_TOPLEVEL;
use crate::protocols::foreign_toplevel_wlr::PROTO_FOREIGN_TOPLEVEL_WLR;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The toplevel window mapping handle.
pub struct ToplevelWindowMappingHandle {
    resource: Sp<toplevel_mapping::HyperwmToplevelWindowMappingHandleV1>,
}

impl Object for ToplevelWindowMappingHandle {}
hyperwm_utils::impl_castable!(ToplevelWindowMappingHandle);

impl ToplevelWindowMappingHandle {
    /// Creates a new instance.
    pub fn new(
        resource: Sp<toplevel_mapping::HyperwmToplevelWindowMappingHandleV1>,
    ) -> ToplevelWindowMappingHandle {
        ToplevelWindowMappingHandle { resource }
    }
}

/// The body both `get_window_for_toplevel` requests share: a new mapping
/// handle that answers with the window's address, or `failed`.
fn new_mapping_handle(
    m_resource: &toplevel_mapping::HyperwmToplevelMappingManagerV1,
    handle: u32,
    window: impl FnOnce() -> WindowSp,
) {
    let newhandle = make_shared(ToplevelWindowMappingHandle::new(
        toplevel_mapping::HyperwmToplevelWindowMappingHandleV1::new(
            &m_resource.client(),
            m_resource.version(),
            handle,
        ),
    ));
    PROTO_TOPLEVEL_MAPPING.pin().handles.push(newhandle.clone());

    if newhandle.resource.resource().is_none() {
        log!(Err, "Couldn't alloc mapping handle! (no memory)");
        m_resource.no_memory();
        return;
    }

    newhandle
        .resource
        .set_on_destroy(|h| PROTO_TOPLEVEL_MAPPING.pin().destroy_handle(h));
    newhandle
        .resource
        .set_destroy(|h| PROTO_TOPLEVEL_MAPPING.pin().destroy_handle(h));

    let window = window();
    if window.is_null() {
        newhandle.resource.send_failed();
    } else {
        let address = window.addr() as u64;
        newhandle.resource.send_window_address(
            ((address >> 32) & 0xFFFF_FFFF) as u32,
            (address & 0xFFFF_FFFF) as u32,
        );
    }
}

/// The toplevel mapping manager.
pub struct ToplevelMappingManager {
    resource: Sp<toplevel_mapping::HyperwmToplevelMappingManagerV1>,
}

impl Object for ToplevelMappingManager {}
hyperwm_utils::impl_castable!(ToplevelMappingManager);

impl ToplevelMappingManager {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ToplevelMappingManager>,
        resource: Sp<toplevel_mapping::HyperwmToplevelMappingManagerV1>,
    ) -> ToplevelMappingManager {
        let s = ToplevelMappingManager { resource };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_TOPLEVEL_MAPPING
                    .pin()
                    .on_manager_resource_destroy(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_TOPLEVEL_MAPPING
                    .pin()
                    .on_manager_resource_destroy(&this);
            }
        });

        let t = this.clone();
        s.resource
            .set_get_window_for_toplevel(move |_mgr, handle, toplevel| {
                let this = t.pin();
                new_mapping_handle(&this.resource, handle, || {
                    PROTO_FOREIGN_TOPLEVEL
                        .pin()
                        .window_from_handle_resource(toplevel)
                });
            });
        let t = this.clone();
        s.resource
            .set_get_window_for_toplevel_wlr(move |_mgr, handle, toplevel| {
                let this = t.pin();
                new_mapping_handle(&this.resource, handle, || {
                    PROTO_FOREIGN_TOPLEVEL_WLR
                        .pin()
                        .window_from_handle_resource(toplevel)
                });
            });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The toplevel mapping protocol: its global and bound objects.
pub struct ToplevelMappingProtocol {
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Up<ToplevelMappingManager>>>,
    handles: Mut<Vec<Sp<ToplevelWindowMappingHandle>>>,
}

impl Object for ToplevelMappingProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ToplevelMappingProtocol: dyn IWaylandProtocol);

impl ToplevelMappingProtocol {
    /// Creates the toplevel mapping protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ToplevelMappingProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ToplevelMappingProtocol {
        ToplevelMappingProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            handles: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, mgr: &ToplevelMappingManager) {
        self.managers.erase_if(|other| other.points_to(mgr));
    }

    /// Destroys the handle.
    fn destroy_handle(&self, handle: &toplevel_mapping::HyperwmToplevelWindowMappingHandleV1) {
        self.handles
            .erase_if(|other| other.resource.points_to(handle));
    }
}

impl IWaylandProtocol for ToplevelMappingProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let up = make_unique_cyclic(|this| {
            ToplevelMappingManager::new(
                this,
                toplevel_mapping::HyperwmToplevelMappingManagerV1::new(client, ver, id),
            )
        });
        let resource = up.downgrade();
        self.managers.push(up);

        if !resource.pin().good() {
            log!(Err, "Couldn't create a toplevel mapping manager");
            client.post_no_memory();
            self.managers.pop();
        }
    }
}

global!(
    /// The process-wide `ToplevelMappingProtocol` instance.
    pub static PROTO_TOPLEVEL_MAPPING: ToplevelMappingProtocol
);
