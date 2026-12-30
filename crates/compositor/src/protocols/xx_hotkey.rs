// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - `XxHotkeyManagerResource` and `XxHotkeyResource` are built with `make_shared_cyclic` because their handlers capture the object; the protocol's handlers use `PROTO_XX_HOTKEY`.
// - The hotkey signals carry tuples (`SignalT<(u32, u32)>`).
// - The string arguments are non-nullable in the XML, so the checks of `app_id` and `description` reduce to empty-string checks.

use hyperwm_protocols::xx_hotkey_v1 as xx_hotkey;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::hotkeys::hotkey::{DenyReason, Hotkey, Trigger, TriggerType};
use crate::hotkeys::manager::{mgr, mods_from_protocol, valid_protocol_mods};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The xkb key no symbol constant.
const XKB_KEY_NO_SYMBOL: u32 = 0;

/// Returns the deny reason.
fn deny_reason(reason: DenyReason) -> xx_hotkey::XxHotkeyV1DenyReason {
    match reason {
        DenyReason::AlreadyBound => xx_hotkey::XxHotkeyV1DenyReason::ALREADY_BOUND,
        DenyReason::NotPermitted => xx_hotkey::XxHotkeyV1DenyReason::NOT_PERMITTED,
    }
}

/// The xx hotkey manager resource.
pub struct XxHotkeyManagerResource {
    resource: Sp<xx_hotkey::XxHotkeyManagerV1>,
    app_id: Mut<String>,
    app_id_set: Mut<bool>,
    committed: Mut<bool>,
    self_: Mut<Wp<XxHotkeyManagerResource>>,
}

impl Object for XxHotkeyManagerResource {}
hyperwm_utils::impl_castable!(XxHotkeyManagerResource);

impl XxHotkeyManagerResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XxHotkeyManagerResource>,
        resource: Sp<xx_hotkey::XxHotkeyManagerV1>,
    ) -> XxHotkeyManagerResource {
        let s = XxHotkeyManagerResource {
            resource,
            app_id: Mut::new(String::new()),
            app_id_set: Mut::new(false),
            committed: Mut::new(false),
            self_: Mut::new(Wp::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XX_HOTKEY.pin().destroy_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XX_HOTKEY.pin().destroy_manager(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_app_id(move |_r, app_id| {
            let this = t.pin();
            if app_id.is_empty() {
                this.resource.error(
                    xx_hotkey::XxHotkeyManagerV1Error::INVALID_APP_ID,
                    "app_id must not be empty",
                );
                return;
            }

            if this.app_id_set.get() {
                this.resource.error(
                    xx_hotkey::XxHotkeyManagerV1Error::INVALID_APP_ID,
                    "app_id was already set",
                );
                return;
            }

            if this.committed.get() {
                this.resource.error(
                    xx_hotkey::XxHotkeyManagerV1Error::INVALID_APP_ID,
                    "app_id must be set before the first commit",
                );
                return;
            }

            this.app_id.set(app_id.to_owned());
            this.app_id_set.set(true);
        });

        let t = this.clone();
        s.resource.set_create_hotkey(move |_r, id| {
            let this = t.pin();
            PROTO_XX_HOTKEY.pin().create_hotkey(this.self_.get(), id);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signal listeners of the xx hotkey.
#[derive(Default)]
struct XxHotkeyListeners {
    triggered: ListenerHandle,
    released: ListenerHandle,
    revoked: ListenerHandle,
}

/// The hotkey resource: hotkeys are owned by the protocol, not their
/// manager, so they outlive it.
pub struct XxHotkeyResource {
    resource: Sp<xx_hotkey::XxHotkeyV1>,
    manager: Wp<XxHotkeyManagerResource>,
    hotkey: Mut<Sp<Hotkey>>,
    pending_trigger: Mut<Option<Trigger>>,
    pending_description: Mut<String>,
    listeners: Mut<XxHotkeyListeners>,
}

impl Object for XxHotkeyResource {}
hyperwm_utils::impl_castable!(XxHotkeyResource);

impl XxHotkeyResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XxHotkeyResource>,
        resource: Sp<xx_hotkey::XxHotkeyV1>,
        manager: Wp<XxHotkeyManagerResource>,
    ) -> XxHotkeyResource {
        let s = XxHotkeyResource {
            resource,
            manager,
            hotkey: Mut::new(Sp::null()),
            pending_trigger: Mut::new(None),
            pending_description: Mut::new(String::new()),
            listeners: Mut::new(XxHotkeyListeners::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XX_HOTKEY.pin().destroy_hotkey(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XX_HOTKEY.pin().destroy_hotkey(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_description(move |_r, description| {
            t.pin().pending_description.set(description.to_owned());
        });

        s.resource.set_set_seat(|_r, _seat| {});

        let t = this.clone();
        s.resource.set_set_key_trigger(move |_r, keysym, mods| {
            let this = t.pin();
            if keysym == XKB_KEY_NO_SYMBOL {
                this.resource.error(
                    xx_hotkey::XxHotkeyV1Error::INVALID_TRIGGER,
                    "keysym must not be null",
                );
                return;
            }

            if !valid_protocol_mods(mods.0) {
                this.resource.error(
                    xx_hotkey::XxHotkeyV1Error::INVALID_TRIGGER,
                    "unknown modifier bits",
                );
                return;
            }

            this.pending_trigger.set(Some(Trigger {
                type_: TriggerType::Key,
                code: keysym,
                mods: mods_from_protocol(mods.0),
            }));
        });

        let t = this.clone();
        s.resource.set_set_button_trigger(move |_r, button, mods| {
            let this = t.pin();
            if !valid_protocol_mods(mods.0) {
                this.resource.error(
                    xx_hotkey::XxHotkeyV1Error::INVALID_TRIGGER,
                    "unknown modifier bits",
                );
                return;
            }

            this.pending_trigger.set(Some(Trigger {
                type_: TriggerType::Button,
                code: button,
                mods: mods_from_protocol(mods.0),
            }));
        });

        let t = this.clone();
        s.resource.set_commit(move |_r| t.pin().commit());

        s.hotkey.set(mgr().pin().create());

        let hotkey = s.hotkey.get();
        let r = s.resource.clone();
        let triggered = hotkey
            .events
            .triggered
            .listen(move |(serial, time_ms)| r.send_triggered(*serial, *time_ms));
        let r = s.resource.clone();
        let released = hotkey
            .events
            .released
            .listen(move |(serial, time_ms)| r.send_released(*serial, *time_ms));
        let r = s.resource.clone();
        let revoked = hotkey
            .events
            .revoked
            .listen(move |message| r.send_revoked(message));
        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.triggered = triggered;
            l.released = released;
            l.revoked = revoked;
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Commits the object state.
    fn commit(&self) {
        let Some(pending_trigger) = self.pending_trigger.get() else {
            self.resource.error(
                xx_hotkey::XxHotkeyV1Error::NO_TRIGGER,
                "commit sent before a trigger was described",
            );
            return;
        };

        let app_id = if let Some(mgr) = self.manager.try_pin() {
            mgr.committed.set(true);
            mgr.app_id.get()
        } else {
            self.hotkey.pin().app_id()
        };

        let result =
            self.hotkey
                .pin()
                .commit(&pending_trigger, &app_id, &self.pending_description.get());
        if let Some(denied) = result.denied {
            self.resource
                .send_denied(deny_reason(denied), &result.message);
            return;
        }

        self.resource.send_bound();
    }
}

/// The xx hotkey protocol: its global and bound objects.
pub struct XxHotkeyProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<XxHotkeyManagerResource>>>,
    /// The hotkeys.
    hotkeys: Mut<Vec<Sp<XxHotkeyResource>>>,
}

impl Object for XxHotkeyProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XxHotkeyProtocol: dyn IWaylandProtocol);

impl XxHotkeyProtocol {
    /// Creates the xx hotkey protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XxHotkeyProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XxHotkeyProtocol {
        XxHotkeyProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            hotkeys: Mut::new(Vec::new()),
        }
    }

    /// Creates the hotkey.
    fn create_hotkey(&self, mgr: Wp<XxHotkeyManagerResource>, id: u32) {
        let mgr_resource = mgr.pin().resource.clone();
        let resource = make_shared_cyclic(|this| {
            XxHotkeyResource::new(
                this,
                xx_hotkey::XxHotkeyV1::new(&mgr_resource.client(), mgr_resource.version(), id),
                mgr,
            )
        });
        self.hotkeys.push(resource.clone());

        if !resource.good() {
            mgr_resource.no_memory();
            let popped = self.hotkeys.pop();
            drop(popped);
        }
    }

    /// Destroys the manager.
    fn destroy_manager(&self, mgr: &XxHotkeyManagerResource) {
        self.managers.erase_if(|other| other.points_to(mgr));
    }

    /// Destroys the hotkey.
    fn destroy_hotkey(&self, hk: &XxHotkeyResource) {
        self.hotkeys.erase_if(|other| other.points_to(hk));
    }
}

impl IWaylandProtocol for XxHotkeyProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            XxHotkeyManagerResource::new(this, xx_hotkey::XxHotkeyManagerV1::new(client, ver, id))
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let popped = self.managers.pop();
            drop(popped);
            return;
        }

        resource.self_.set(resource.downgrade());
    }
}

global!(
    /// The process-wide `XxHotkeyProtocol` instance.
    pub static PROTO_XX_HOTKEY: XxHotkeyProtocol
);
