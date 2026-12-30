// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The bus listeners of the constructor are members (`bus_listeners`): they capture the protocol, which the compositor resets at teardown, and a static would outlive the bus.
// - The handles and lists are built with `make_shared_cyclic`/`make_unique_cyclic` because their handlers capture the object; `set_data` stores a `Wp<ForeignToplevelHandle>`.
// - The bus listeners iterate `Wp`s of the lists taken before the loop (a handler may destroy a list), as the `Up`s are not copyable.
// - `window_from_handle_resource` returns null for a resource that is not a live handle.

use hyperwm_protocols::ext_foreign_toplevel_list_v1 as foreign_toplevel_list;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared_cyclic, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::valid_mapped;
use crate::event::event_bus::bus;
use crate::log;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The foreign toplevel handle.
pub struct ForeignToplevelHandle {
    resource: Sp<foreign_toplevel_list::ExtForeignToplevelHandleV1>,
    window: WindowWp,
    closed: Mut<bool>,
}

impl Object for ForeignToplevelHandle {}
hyperwm_utils::impl_castable!(ForeignToplevelHandle);

impl ForeignToplevelHandle {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ForeignToplevelHandle>,
        resource: Sp<foreign_toplevel_list::ExtForeignToplevelHandleV1>,
        p_window: WindowSp,
    ) -> ForeignToplevelHandle {
        let s = ForeignToplevelHandle {
            resource,
            window: p_window.downgrade(),
            closed: Mut::new(false),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_on_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_FOREIGN_TOPLEVEL.pin().destroy_handle(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_FOREIGN_TOPLEVEL.pin().destroy_handle(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the window.
    pub fn window(&self) -> WindowSp {
        self.window.lock()
    }
}

/// The foreign toplevel list.
pub struct ForeignToplevelList {
    resource: Sp<foreign_toplevel_list::ExtForeignToplevelListV1>,
    finished: Mut<bool>,
    handles: Mut<Vec<Wp<ForeignToplevelHandle>>>,
}

impl Object for ForeignToplevelList {}
hyperwm_utils::impl_castable!(ForeignToplevelList);

impl ForeignToplevelList {
    /// Creates the foreign toplevel list; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ForeignToplevelList>,
        resource: Sp<foreign_toplevel_list::ExtForeignToplevelListV1>,
    ) -> ForeignToplevelList {
        let s = ForeignToplevelList {
            resource,
            finished: Mut::new(false),
            handles: Mut::new(Vec::new()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_FOREIGN_TOPLEVEL
                    .pin()
                    .on_manager_resource_destroy(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_FOREIGN_TOPLEVEL
                    .pin()
                    .on_manager_resource_destroy(&this);
            }
        });

        let t = this.clone();
        s.resource.set_stop(move |_h| {
            let this = t.pin();
            this.resource.send_finished();
            this.finished.set(true);
            log!(Debug, "ForeignToplevelList: finished");
        });

        for w in window_state().windows() {
            if !PROTO_FOREIGN_TOPLEVEL.pin().window_valid_for_foreign(&w) {
                continue;
            }

            s.on_map(&w);
        }

        s
    }

    /// Handles map.
    pub fn on_map(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        // check if the window already had a handle in the past
        let oldhandle = self.handle_for_window(p_window);
        if oldhandle.valid() {
            if !oldhandle.closed.get() {
                oldhandle.resource.send_closed();
            }

            self.handles.erase_if(|other| *other == oldhandle);
        }

        let new_handle = make_shared_cyclic(|this| {
            ForeignToplevelHandle::new(
                this,
                foreign_toplevel_list::ExtForeignToplevelHandleV1::new(
                    &self.resource.client(),
                    self.resource.version(),
                    0,
                ),
                p_window.clone(),
            )
        });
        PROTO_FOREIGN_TOPLEVEL
            .pin()
            .handles
            .push(new_handle.clone());

        if !new_handle.good() {
            log!(Err, "Couldn't create a foreign handle");
            self.resource.no_memory();
            PROTO_FOREIGN_TOPLEVEL.pin().handles.pop();
            return;
        }

        let identifier = format!("{:x}", p_window.metadata().stable_id());

        log!(
            Debug,
            "Newly mapped window gets an identifier of {}",
            identifier
        );
        self.resource.send_toplevel(&new_handle.resource);
        new_handle.resource.send_identifier(&identifier);
        new_handle
            .resource
            .send_app_id(&p_window.metadata().app_id());
        new_handle.resource.send_title(&p_window.metadata().title());
        new_handle.resource.send_done();

        self.handles.push(new_handle.downgrade());
    }

    /// Handles the for window.
    fn handle_for_window(&self, p_window: &WindowSp) -> Sp<ForeignToplevelHandle> {
        self.handles.erase_if(|wp| wp.expired());
        self.handles
            .find(|h| h.pin().window() == *p_window)
            .map(|h| h.lock())
            .unwrap_or_default()
    }

    /// Handles title.
    pub fn on_title(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() || h.closed.get() {
            return;
        }

        h.resource.send_title(&p_window.metadata().title());
        h.resource.send_done();
    }

    /// Handles class.
    pub fn on_class(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() || h.closed.get() {
            return;
        }

        h.resource.send_app_id(&p_window.metadata().app_id());
        h.resource.send_done();
    }

    /// Handles unmap.
    pub fn on_unmap(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() {
            return;
        }

        h.resource.send_closed();
        h.closed.set(true);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The foreign toplevel protocol: its global and bound objects.
pub struct ForeignToplevelProtocol {
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Up<ForeignToplevelList>>>,
    handles: Mut<Vec<Sp<ForeignToplevelHandle>>>,
    /// The bus listeners of the protocol constructor.
    bus_listeners: Mut<Vec<ListenerHandle>>,
}

impl Object for ForeignToplevelProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ForeignToplevelProtocol: dyn IWaylandProtocol);

impl ForeignToplevelProtocol {
    /// Creates the foreign toplevel protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ForeignToplevelProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ForeignToplevelProtocol {
        let s = ForeignToplevelProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            handles: Mut::new(Vec::new()),
            bus_listeners: Mut::new(Vec::new()),
        };

        let events = &bus().events;

        let t = this.clone();
        s.bus_listeners
            .push(events.window.open.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_map(window);
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.close.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_unmap(window);
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.title.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_title(window);
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.class_.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_class(window);
                    }
                }
            }));

        s
    }

    /// The lists, as `Wp`s taken before a loop that calls out.
    fn manager_refs(&self) -> Vec<Wp<ForeignToplevelList>> {
        self.managers
            .borrow()
            .iter()
            .map(|m| m.downgrade())
            .collect()
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, mgr: &ForeignToplevelList) {
        self.managers.erase_if(|other| other.points_to(mgr));
    }

    /// Destroys the handle.
    fn destroy_handle(&self, handle: &ForeignToplevelHandle) {
        self.handles.erase_if(|other| other.points_to(handle));
    }

    /// Returns whether window valid for foreign.
    fn window_valid_for_foreign(&self, p_window: &WindowSp) -> bool {
        // HyperWM: a kiosk window is not listed (docs/KIOSK.md section 3)
        valid_mapped(p_window)
            && !p_window.backend().traits().override_redirect
            && !crate::kiosk::kiosk_manager::is_kiosk_window(p_window)
    }

    /// Returns the window from handle resource.
    pub fn window_from_handle_resource(&self, res: &Resource) -> WindowSp {
        let handle = foreign_toplevel_list::ExtForeignToplevelHandleV1::from_resource(res);
        if handle.is_null() {
            return Sp::null();
        }
        match handle.data::<Wp<ForeignToplevelHandle>>() {
            Some(data) => match data.try_pin() {
                Some(data) => data.window(),
                None => Sp::null(),
            },
            None => Sp::null(),
        }
    }
}

impl IWaylandProtocol for ForeignToplevelProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let up = make_unique_cyclic(|this| {
            ForeignToplevelList::new(
                this,
                foreign_toplevel_list::ExtForeignToplevelListV1::new(client, ver, id),
            )
        });
        let resource = up.downgrade();
        self.managers.push(up);

        if !resource.pin().good() {
            log!(Err, "Couldn't create a foreign list");
            client.post_no_memory();
            self.managers.pop();
        }
    }
}

global!(
    /// The process-wide `ForeignToplevelProtocol` instance.
    pub static PROTO_FOREIGN_TOPLEVEL: ForeignToplevelProtocol
);
