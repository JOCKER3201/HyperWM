// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp` (their constructors return `Sp`).
// - `OutputPower` is built with `make_unique_cyclic` because its handlers capture the object.
// - Resetting the listeners drops them, which unregisters them.
// - `on_manager_resource_destroy` compares wrappers by identity, because a resource the client destroyed has no handle left.
// - The protocol's handlers use `PROTO_OUTPUT_POWER` (the same object).

use hyperwm_protocols::wlr_output_power_management_unstable_v1 as power;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signal listeners of the output power.
#[derive(Default)]
pub struct OutputPowerListeners {
    pub monitor_destroy: ListenerHandle,
    pub monitor_state: ListenerHandle,
    pub monitor_dpms: ListenerHandle,
}

/// The output power.
pub struct OutputPower {
    pub(crate) resource: Sp<power::ZwlrOutputPowerV1>,
    pub(crate) monitor: Mut<MonitorWp>,
    pub(crate) failed: Mut<bool>,
    pub(crate) listeners: Mut<OutputPowerListeners>,
}

impl Object for OutputPower {}
hyperwm_utils::impl_castable!(OutputPower);

impl OutputPower {
    /// Creates the output power; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<OutputPower>,
        resource: Sp<power::ZwlrOutputPowerV1>,
        p_monitor: MonitorSp,
    ) -> OutputPower {
        let s = OutputPower {
            resource,
            monitor: Mut::new(p_monitor.downgrade()),
            failed: Mut::new(false),
            listeners: Mut::new(OutputPowerListeners::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_POWER.pin().destroy_output_power(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_POWER.pin().destroy_output_power(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_mode(move |_r, mode| {
            let this = t.pin();
            if this.failed.get() {
                return;
            }

            let monitor = this.monitor.get().lock();
            if !monitor.valid() || !monitor.output.get().valid() {
                this.fail();
                return;
            }

            monitor.set_dpms(mode == power::ZwlrOutputPowerV1Mode::ON);
        });

        s.send_mode();
        if s.failed.get() {
            return s;
        }

        let t = this.clone();
        let monitor_destroy = crate::event::event_bus::bus()
            .events
            .monitor
            .destroy_mon
            .listen(move |m| {
                let this = t.pin();
                if *m != this.monitor.get() {
                    return;
                }
                this.fail();
            });

        let t = this.clone();
        let monitor_dpms = s.monitor.get().pin().events.dpms_changed.listen(move |_| {
            t.pin().send_mode();
        });
        let t = this.clone();
        let monitor_state = s.monitor.get().pin().events.mode_changed.listen(move |_| {
            t.pin().send_mode();
        });

        {
            let mut listeners = s.listeners.borrow_mut();
            listeners.monitor_destroy = monitor_destroy;
            listeners.monitor_dpms = monitor_dpms;
            listeners.monitor_state = monitor_state;
        }

        s
    }

    /// Handles fail.
    fn fail(&self) {
        if self.failed.get() {
            return;
        }

        self.failed.set(true);
        let old = self.listeners.take();
        drop(old);
        self.monitor.reset();
        self.resource.send_failed();
    }

    /// Sends the mode event.
    fn send_mode(&self) {
        if self.failed.get() {
            return;
        }

        let monitor = self.monitor.get().lock();
        if !monitor.valid() || !monitor.output.get().valid() {
            drop(monitor);
            self.fail();
            return;
        }

        self.resource.send_mode(if monitor.dpms_status.get() {
            power::ZwlrOutputPowerV1Mode::ON
        } else {
            power::ZwlrOutputPowerV1Mode::OFF
        });
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The output power protocol: its global and bound objects.
pub struct OutputPowerProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<power::ZwlrOutputPowerManagerV1>>>,
    pub(crate) output_powers: Mut<Vec<Up<OutputPower>>>,
}

impl Object for OutputPowerProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(OutputPowerProtocol: dyn IWaylandProtocol);

impl OutputPowerProtocol {
    /// Creates the output power protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<OutputPowerProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> OutputPowerProtocol {
        OutputPowerProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            output_powers: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &power::ZwlrOutputPowerManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the output power.
    fn destroy_output_power(&self, power: &OutputPower) {
        self.output_powers.erase_if(|other| other.points_to(power));
    }

    /// Handles get output power.
    fn on_get_output_power(
        &self,
        p_mgr: &power::ZwlrOutputPowerManagerV1,
        id: u32,
        output: &Resource,
    ) {
        let output = WlOutputResource::from_resource(output);

        if !output.valid() {
            p_mgr.error(0u32, "Invalid output resource");
            return;
        }

        let client = p_mgr.client();
        let monitor = output.monitor.get().lock();
        let resource = make_unique_cyclic(|this| {
            OutputPower::new(
                this,
                power::ZwlrOutputPowerV1::new(&client, p_mgr.version(), id),
                monitor.clone(),
            )
        });
        let good = resource.good();
        self.output_powers.push(resource);

        if !good {
            p_mgr.no_memory();
            let removed = self.output_powers.pop();
            drop(removed);
        }
    }
}

impl IWaylandProtocol for OutputPowerProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = power::ZwlrOutputPowerManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_OUTPUT_POWER.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_OUTPUT_POWER.pin().on_manager_resource_destroy(p_mgr));
        resource.set_get_output_power(|hi_there_friend, id, output| {
            PROTO_OUTPUT_POWER
                .pin()
                .on_get_output_power(hi_there_friend, id, output)
        });
    }
}

global!(
    /// The process-wide `OutputPowerProtocol` instance.
    pub static PROTO_OUTPUT_POWER: OutputPowerProtocol
);
