// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The protocol's manager vector holds `Sp`s: generated constructors return `Sp` (docs/API.md, section 8); nothing else owns them.
// - The protocol keeps the `Wp` its constructor gets (`self_`), which the manager-bind handlers capture.
// - `on_manager_resource_destroy` takes `Option<Resource>` (the resource is null inside the destroy callback).

use hyperwm_protocols::hyperwm_lock_notify_v1 as lock_notify_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::log;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The lock notification.
pub struct LockNotification {
    resource: Sp<lock_notify_v1::HyperwmLockNotificationV1>,
    locked: Mut<bool>,
}

impl Object for LockNotification {}
hyperwm_utils::impl_castable!(LockNotification);

impl LockNotification {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<LockNotification>,
        resource: Sp<lock_notify_v1::HyperwmLockNotificationV1>,
    ) -> LockNotification {
        let s = LockNotification {
            resource,
            locked: Mut::new(false),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_LOCK_NOTIFY.pin().destroy_notification(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_LOCK_NOTIFY.pin().destroy_notification(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Handles locked.
    pub fn on_locked(&self) {
        if !self.locked.get() {
            self.resource.send_locked();
        }

        self.locked.set(true);
    }

    /// Handles unlocked.
    pub fn on_unlocked(&self) {
        if self.locked.get() {
            self.resource.send_unlocked();
        }

        self.locked.set(false);
    }
}

/// The lock notify protocol: its global and bound objects.
pub struct LockNotifyProtocol {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<LockNotifyProtocol>,
    is_locked: Mut<bool>,
    managers: Mut<Vec<Sp<lock_notify_v1::HyperwmLockNotifierV1>>>,
    notifications: Mut<Vec<Sp<LockNotification>>>,
}

impl Object for LockNotifyProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(LockNotifyProtocol: dyn IWaylandProtocol);

impl LockNotifyProtocol {
    /// Creates the lock notify protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<LockNotifyProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> LockNotifyProtocol {
        LockNotifyProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            is_locked: Mut::new(false),
            managers: Mut::new(Vec::new()),
            notifications: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: Option<Resource>) {
        self.managers.erase_if(|other| other.resource() == res);
    }

    /// Destroys the notification.
    fn destroy_notification(&self, notif: &LockNotification) {
        self.notifications.erase_if(|other| other.points_to(notif));
    }

    /// Handles get notification.
    fn on_get_notification(&self, p_mgr: &lock_notify_v1::HyperwmLockNotifierV1, id: u32) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            LockNotification::new(
                this,
                lock_notify_v1::HyperwmLockNotificationV1::new(&client, p_mgr.version(), id),
            )
        });
        self.notifications.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            self.notifications.pop();
            return;
        }

        // Already locked?? Send locked right away
        if self.is_locked.get() {
            resource.on_locked();
        }
    }

    /// Handles locked.
    pub fn on_locked(&self) {
        if self.is_locked.get() {
            log!(Err, "Not sending lock notification. Already locked!");
            return;
        }

        for n in self.notifications.snapshot() {
            n.on_locked();
        }

        self.is_locked.set(true);
    }

    /// Handles unlocked.
    pub fn on_unlocked(&self) {
        if !self.is_locked.get() {
            log!(Err, "Not sending unlock notification. Not locked!");
            return;
        }

        for n in self.notifications.snapshot() {
            n.on_unlocked();
        }

        self.is_locked.set(false);
    }
}

impl IWaylandProtocol for LockNotifyProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = lock_notify_v1::HyperwmLockNotifierV1::new(client, ver, id);
        self.managers.push(resource.clone());
        let t = self.self_.clone();
        resource.set_on_destroy(move |p| t.pin().on_manager_resource_destroy(p.resource()));

        let t = self.self_.clone();
        resource.set_destroy(move |p_mgr| t.pin().on_manager_resource_destroy(p_mgr.resource()));
        let t = self.self_.clone();
        resource.set_get_lock_notification(move |p_mgr, id| {
            t.pin().on_get_notification(p_mgr, id);
        });
    }
}

global!(
    /// The process-wide `LockNotifyProtocol` instance.
    pub static PROTO_LOCK_NOTIFY: LockNotifyProtocol
);
