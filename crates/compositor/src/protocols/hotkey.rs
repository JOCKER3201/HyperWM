// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - `HotkeyManager` and `Hotkey` are built with `make_shared_cyclic` because their handlers capture the object; the protocol's handlers use `PROTO_HOTKEY`.
// - The hotkey signals carry tuples (`SignalT<(u32, u32)>`).

use hyperwm_protocols::vicinae_hotkey_v1 as vicinae_hotkey;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::hotkeys::hotkey::{DenyReason, Hotkey, Trigger, TriggerType};
use crate::hotkeys::manager::{mgr, mods_from_protocol};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The xkb key no symbol constant.
const XKB_KEY_NO_SYMBOL: u32 = 0;

/// Returns the deny reason.
fn deny_reason(reason: DenyReason) -> vicinae_hotkey::VicinaeHotkeyV1DenyReason {
    match reason {
        DenyReason::AlreadyBound => vicinae_hotkey::VicinaeHotkeyV1DenyReason::ALREADY_BOUND,
        DenyReason::NotPermitted => vicinae_hotkey::VicinaeHotkeyV1DenyReason::NOT_PERMITTED,
    }
}

/// The hotkey manager: hotkeys are owned by the protocol, not this manager, so they outlive it.
pub struct VicinaeHotkeyManager {
    resource: Sp<vicinae_hotkey::VicinaeHotkeyManagerV1>,
}

impl Object for VicinaeHotkeyManager {}
hyperwm_utils::impl_castable!(VicinaeHotkeyManager);

impl VicinaeHotkeyManager {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<VicinaeHotkeyManager>,
        resource: Sp<vicinae_hotkey::VicinaeHotkeyManagerV1>,
    ) -> VicinaeHotkeyManager {
        let s = VicinaeHotkeyManager { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_HOTKEY.pin().destroy_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_HOTKEY.pin().destroy_manager(&this);
            }
        });

        let t = this.clone();
        s.resource
            .set_bind(move |_mgr, id, keysym, mods, _seat, appid, description| {
                let this = t.pin();
                PROTO_HOTKEY.pin().on_bind(
                    this.resource.clone(),
                    id,
                    keysym,
                    mods.0,
                    appid,
                    description,
                );
            });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signal listeners of the vicinae hotkey.
#[derive(Default)]
struct VicinaeHotkeyListeners {
    triggered: ListenerHandle,
    released: ListenerHandle,
    revoked: ListenerHandle,
}

/// The vicinae hotkey.
pub struct VicinaeHotkey {
    resource: Sp<vicinae_hotkey::VicinaeHotkeyV1>,
    hotkey: Mut<Sp<Hotkey>>,
    listeners: Mut<VicinaeHotkeyListeners>,
}

impl Object for VicinaeHotkey {}
hyperwm_utils::impl_castable!(VicinaeHotkey);

impl VicinaeHotkey {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<VicinaeHotkey>,
        resource: Sp<vicinae_hotkey::VicinaeHotkeyV1>,
        trigger: &Trigger,
        app_id: &str,
        description: &str,
    ) -> VicinaeHotkey {
        let s = VicinaeHotkey {
            resource,
            hotkey: Mut::new(Sp::null()),
            listeners: Mut::new(VicinaeHotkeyListeners::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_HOTKEY.pin().destroy_hotkey(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_HOTKEY.pin().destroy_hotkey(&this);
            }
        });

        if trigger.code == XKB_KEY_NO_SYMBOL {
            s.resource.send_denied(
                vicinae_hotkey::VicinaeHotkeyV1DenyReason::INVALID,
                "the keysym is not a valid trigger",
            );
            return s;
        }

        s.hotkey.set(mgr().pin().create());

        let hotkey = s.hotkey.get();
        let r = s.resource.clone();
        let triggered = hotkey
            .events
            .triggered
            .listen(move |(serial, time_ms)| r.send_pressed(*serial, *time_ms));
        let r = s.resource.clone();
        let released = hotkey
            .events
            .released
            .listen(move |(serial, time_ms)| r.send_released(*serial, *time_ms));
        let r = s.resource.clone();
        let revoked = hotkey.events.revoked.listen(move |message| {
            r.send_revoked(
                vicinae_hotkey::VicinaeHotkeyV1RevokeReason::SUPERSEDED,
                message,
            )
        });
        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.triggered = triggered;
            l.released = released;
            l.revoked = revoked;
        }

        let result = hotkey.commit(trigger, app_id, description);
        if let Some(denied) = result.denied {
            s.resource.send_denied(deny_reason(denied), &result.message);
            return s;
        }

        s.resource.send_bound();

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The hotkey protocol: its global and bound objects.
pub struct HotkeyProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<VicinaeHotkeyManager>>>,
    /// The hotkeys.
    hotkeys: Mut<Vec<Sp<VicinaeHotkey>>>,
}

impl Object for HotkeyProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(HotkeyProtocol: dyn IWaylandProtocol);

impl HotkeyProtocol {
    /// Creates the hotkey protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<HotkeyProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> HotkeyProtocol {
        HotkeyProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            hotkeys: Mut::new(Vec::new()),
        }
    }

    /// Removes a manager; hotkeys outlive their manager.
    fn destroy_manager(&self, mgr: &VicinaeHotkeyManager) {
        self.managers.erase_if(|other| other.points_to(mgr));
    }

    /// Destroys the hotkey.
    fn destroy_hotkey(&self, hk: &VicinaeHotkey) {
        self.hotkeys.erase_if(|other| other.points_to(hk));
    }

    /// Handles bind.
    fn on_bind(
        &self,
        mgr: Sp<vicinae_hotkey::VicinaeHotkeyManagerV1>,
        id: u32,
        keysym: u32,
        proto_mods: u32,
        appid: &str,
        description: &str,
    ) {
        let trigger = Trigger {
            type_: TriggerType::Key,
            code: keysym,
            mods: mods_from_protocol(proto_mods),
        };

        let resource = make_shared_cyclic(|this| {
            VicinaeHotkey::new(
                this,
                vicinae_hotkey::VicinaeHotkeyV1::new(&mgr.client(), mgr.version(), id),
                &trigger,
                appid,
                description,
            )
        });
        self.hotkeys.push(resource.clone());

        if !resource.good() {
            mgr.no_memory();
            let popped = self.hotkeys.pop();
            drop(popped);
        }
    }
}

impl IWaylandProtocol for HotkeyProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            VicinaeHotkeyManager::new(
                this,
                vicinae_hotkey::VicinaeHotkeyManagerV1::new(client, ver, id),
            )
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let popped = self.managers.pop();
            drop(popped);
        }
    }
}

global!(
    /// The process-wide `HotkeyProtocol` instance.
    pub static PROTO_HOTKEY: HotkeyProtocol
);
