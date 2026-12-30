// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - `ShortcutClient` is built with `make_shared_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_GLOBAL_SHORTCUTS`.
// - `Shortcut` is built with all its members at once (nothing reads them in between).
// - `is_taken` takes the app id and the trigger in the order its callers pass them.

use hyperwm_protocols::hyperwm_global_shortcuts_v1 as global_shortcuts;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface};

use crate::helpers::time::time;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The shortcut.
#[derive(Clone)]
pub struct Shortcut {
    pub resource: Sp<global_shortcuts::HyperwmGlobalShortcutV1>,
    pub id: String,
    pub description: String,
    pub appid: String,
    pub shortcut: u32,
}

impl Object for Shortcut {}
hyperwm_utils::impl_castable!(Shortcut);

/// The shortcut client.
pub struct ShortcutClient {
    resource: Sp<global_shortcuts::HyperwmGlobalShortcutsManagerV1>,
    shortcuts: Mut<Vec<Sp<Shortcut>>>,
}

impl Object for ShortcutClient {}
hyperwm_utils::impl_castable!(ShortcutClient);

impl ShortcutClient {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ShortcutClient>,
        resource: Sp<global_shortcuts::HyperwmGlobalShortcutsManagerV1>,
    ) -> ShortcutClient {
        let s = ShortcutClient {
            resource,
            shortcuts: Mut::new(Vec::new()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_GLOBAL_SHORTCUTS.pin().destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_GLOBAL_SHORTCUTS.pin().destroy_resource(&this);
            }
        });

        let t = this.clone();
        s.resource.set_register_shortcut(
            move |_p_mgr, shortcut, id, app_id, description, _trigger_description| {
                let this = t.pin();
                if PROTO_GLOBAL_SHORTCUTS.pin().is_taken(id, app_id) {
                    this.resource.error(
                        global_shortcuts::HyperwmGlobalShortcutsManagerV1Error::ALREADY_TAKEN,
                        "Combination is taken",
                    );
                    return;
                }

                let pshortcut = make_shared(Shortcut {
                    resource: global_shortcuts::HyperwmGlobalShortcutV1::new(
                        &this.resource.client(),
                        this.resource.version(),
                        shortcut,
                    ),
                    id: id.to_owned(),
                    description: description.to_owned(),
                    appid: app_id.to_owned(),
                    shortcut,
                });
                this.shortcuts.push(pshortcut.clone());

                if pshortcut.resource.resource().is_none() {
                    pshortcut.resource.no_memory();
                    let popped = this.shortcuts.pop();
                    drop(popped);
                    return;
                }

                let tt = t.clone();
                pshortcut.resource.set_destroy(move |p_mgr| {
                    if let Some(this) = tt.try_pin() {
                        this.shortcuts
                            .erase_if(|other| other.resource.points_to(p_mgr));
                    }
                });
            },
        );

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The global shortcuts protocol: its global and bound objects.
pub struct GlobalShortcutsProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The clients.
    clients: Mut<Vec<Sp<ShortcutClient>>>,
}

impl Object for GlobalShortcutsProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(GlobalShortcutsProtocol: dyn IWaylandProtocol);

impl GlobalShortcutsProtocol {
    /// Creates the global shortcuts protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<GlobalShortcutsProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> GlobalShortcutsProtocol {
        GlobalShortcutsProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            clients: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource.
    pub fn destroy_resource(&self, client: &ShortcutClient) {
        self.clients.erase_if(|other| other.points_to(client));
    }

    /// Returns whether it is taken.
    pub fn is_taken(&self, appid: &str, trigger: &str) -> bool {
        for c in self.clients.snapshot() {
            for sh in c.shortcuts.snapshot() {
                if sh.appid == appid && sh.id == trigger {
                    return true;
                }
            }
        }

        false
    }

    /// Sends the global shortcut event event.
    pub fn send_global_shortcut_event(&self, appid: &str, trigger: &str, pressed: bool) {
        for c in self.clients.snapshot() {
            for sh in c.shortcuts.snapshot() {
                if sh.appid == appid && sh.id == trigger {
                    let (sec, nsec) = time::sec_nsec_steady(&time::steady_now());
                    let tv_sec_hi = (sec >> 32) as u32;
                    let tv_sec_lo = (sec & 0xFFFF_FFFF) as u32;
                    if pressed {
                        sh.resource.send_pressed(tv_sec_hi, tv_sec_lo, nsec as u32);
                    } else {
                        sh.resource.send_released(tv_sec_hi, tv_sec_lo, nsec as u32);
                    }
                }
            }
        }
    }

    /// Returns the all shortcuts.
    pub fn get_all_shortcuts(&self) -> Vec<Shortcut> {
        // calculate the total number of shortcuts, precomputing size is linear
        // and potential reallocation is more costly then the added precompute overhead of looping
        // and finding the total size.
        let clients = self.clients.snapshot();
        let total_shortcuts: usize = clients.iter().map(|c| c.shortcuts.len()).sum();

        // reserve number of elements to avoid reallocations
        let mut copy = Vec::with_capacity(total_shortcuts);

        for c in &clients {
            for sh in c.shortcuts.snapshot() {
                copy.push((*sh).clone());
            }
        }

        copy
    }
}

impl IWaylandProtocol for GlobalShortcutsProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            ShortcutClient::new(
                this,
                global_shortcuts::HyperwmGlobalShortcutsManagerV1::new(client, ver, id),
            )
        });
        self.clients.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let popped = self.clients.pop();
            drop(popped);
        }
    }
}

global!(
    /// The process-wide `GlobalShortcutsProtocol` instance.
    pub static PROTO_GLOBAL_SHORTCUTS: GlobalShortcutsProtocol
);
