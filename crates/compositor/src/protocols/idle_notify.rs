// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `ExtIdleNotification` is built with `make_shared_cyclic`: its handlers and the timer callback capture the object; the protocol's handlers use `PROTO_IDLE`.
// - The two `update` variants are `update` and `update_elapsed`.
// - `on_activity` and `set_timers` also reach the embedded shell's idle timeouts (crate::embed::idle, docs/DESKTOP.md section 4.12), so activity and `forceidle` count for them as for the clients' notifications.

use std::rc::Rc;
use std::time::Duration;

use hyperwm_protocols::ext_idle_notify_v1 as idle_notify;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The ext idle notification.
pub struct ExtIdleNotification {
    resource: Sp<idle_notify::ExtIdleNotificationV1>,
    timeout_ms: u32,
    timer: Mut<Sp<EventLoopTimer>>,
    idled: Mut<bool>,
    obey_inhibitors: bool,
}

impl Object for ExtIdleNotification {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let timer = self.timer.get();
        if timer.valid() {
            G_EVENT_LOOP_MANAGER.pin().remove_timer(timer);
        }
        self.timer.reset();
    }
}
hyperwm_utils::impl_castable!(ExtIdleNotification);

impl ExtIdleNotification {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ExtIdleNotification>,
        resource: Sp<idle_notify::ExtIdleNotificationV1>,
        timeout_ms: u32,
        obey_inhibitors: bool,
    ) -> ExtIdleNotification {
        let s = ExtIdleNotification {
            resource,
            timeout_ms,
            timer: Mut::new(Sp::null()),
            idled: Mut::new(false),
            obey_inhibitors,
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_IDLE.pin().destroy_notification(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_IDLE.pin().destroy_notification(&this);
            }
        });

        // onTimer
        let t = this.clone();
        s.timer.set(make_shared(EventLoopTimer::new(
            None,
            Rc::new(move |_self| {
                if let Some(notif) = t.try_pin() {
                    notif.on_timer_fired();
                }
            }),
        )));
        G_EVENT_LOOP_MANAGER.pin().add_timer(s.timer.get());

        s.update();

        crate::log!(Debug, "Registered idle-notification for {}ms", timeout_ms);

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Updates the elapsed.
    fn update_elapsed(&self, elapsed_ms: u32) {
        self.timer.pin().update_timeout(None);

        if elapsed_ms == 0 && PROTO_IDLE.pin().is_inhibited.get() && self.obey_inhibitors {
            self.reset();
            return;
        }

        if self.timeout_ms > elapsed_ms {
            self.reset();
            self.timer.pin().update_timeout(Some(Duration::from_millis(
                (self.timeout_ms - elapsed_ms) as u64,
            )));
        } else {
            self.on_timer_fired();
        }
    }

    /// Updates the object state.
    fn update(&self) {
        self.update_elapsed(0);
    }

    /// Handles timer fired.
    pub fn on_timer_fired(&self) {
        if self.idled.get() {
            return;
        }

        self.resource.send_idled();
        self.idled.set(true);
    }

    /// Resets the object state.
    fn reset(&self) {
        if !self.idled.get() {
            return;
        }

        self.resource.send_resumed();
        self.idled.set(false);
    }

    /// Returns whether inhibitors are obeyed.
    pub fn inhibitors_are_obeyed(&self) -> bool {
        self.obey_inhibitors
    }
}

/// The idle notify protocol: its global and bound objects.
pub struct IdleNotifyProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The is inhibited.
    is_inhibited: Mut<bool>,
    /// The managers.
    managers: Mut<Vec<Sp<idle_notify::ExtIdleNotifierV1>>>,
    /// The notifications.
    notifications: Mut<Vec<Sp<ExtIdleNotification>>>,
}

impl Object for IdleNotifyProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(IdleNotifyProtocol: dyn IWaylandProtocol);

impl IdleNotifyProtocol {
    /// Creates the idle notify protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<IdleNotifyProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> IdleNotifyProtocol {
        IdleNotifyProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            is_inhibited: Mut::new(false),
            managers: Mut::new(Vec::new()),
            notifications: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &idle_notify::ExtIdleNotifierV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the notification.
    fn destroy_notification(&self, notif: &ExtIdleNotification) {
        self.notifications.erase_if(|other| other.points_to(notif));
    }

    /// Handles get notification.
    fn on_get_notification(
        &self,
        p_mgr: &idle_notify::ExtIdleNotifierV1,
        id: u32,
        timeout: u32,
        _seat: &Resource,
        obey_inhibitors: bool,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            ExtIdleNotification::new(
                this,
                idle_notify::ExtIdleNotificationV1::new(&client, p_mgr.version(), id),
                timeout,
                obey_inhibitors,
            )
        });
        self.notifications.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            let popped = self.notifications.pop();
            drop(popped);
        }
    }

    /// Handles activity.
    pub fn on_activity(&self) {
        for n in self.notifications.snapshot() {
            n.update();
        }

        // HyperWM: the embedded shell's timeouts see the same activity (a
        // no-op without a shell).
        crate::embed::idle::on_activity();
    }

    /// Sets the inhibit.
    pub fn set_inhibit(&self, inhibited: bool) {
        self.is_inhibited.set(inhibited);
        for n in self.notifications.snapshot() {
            if n.inhibitors_are_obeyed() {
                n.update();
            }
        }
    }

    /// Sets the timers.
    pub fn set_timers(&self, elapsed_ms: u32) {
        for n in self.notifications.snapshot() {
            n.update_elapsed(elapsed_ms);
        }

        // HyperWM: the embedded shell's timeouts count the same time (a
        // no-op without a shell).
        crate::embed::idle::set_timers(elapsed_ms);
    }
}

impl IWaylandProtocol for IdleNotifyProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = idle_notify::ExtIdleNotifierV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_IDLE.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_IDLE.pin().on_manager_resource_destroy(p_mgr));
        resource.set_get_idle_notification(|p_mgr, id, timeout, seat| {
            PROTO_IDLE
                .pin()
                .on_get_notification(p_mgr, id, timeout, seat, true)
        });
        resource.set_get_input_idle_notification(|p_mgr, id, timeout, seat| {
            PROTO_IDLE
                .pin()
                .on_get_notification(p_mgr, id, timeout, seat, false)
        });
    }
}

global!(
    /// The process-wide `IdleNotifyProtocol` instance.
    pub static PROTO_IDLE: IdleNotifyProtocol
);
