// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The outputs of the protocol are `proto_outputs()`, a thread-local `BTreeMap` keyed by monitor name (iteration order is observable in global announcements); the defunct ones are `proto_defunct_outputs()`.
// - `destroy_resource` runs under a pin of the protocol, so the destruction of a resource (when the erase drops the last reference) waits until the handler returns.

use std::cell::RefCell;
use std::collections::BTreeMap;

use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::protocols::core::compositor::PROTO_COMPOSITOR;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The wl output resource.
pub struct WlOutputResource {
    pub monitor: Mut<MonitorWp>,
    pub owner: Mut<Wp<WlOutputProtocol>>,
    pub self_: Mut<Wp<WlOutputResource>>,
    pub(crate) resource: Sp<wayland::WlOutput>,
    pub(crate) client: Mut<Option<Client>>,
}

impl Object for WlOutputResource {}
hyperwm_utils::impl_castable!(WlOutputResource);

impl WlOutputResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<WlOutputResource>,
        resource: Sp<wayland::WlOutput>,
        monitor: MonitorSp,
        owner: Wp<WlOutputProtocol>,
    ) -> WlOutputResource {
        let s = WlOutputResource {
            monitor: Mut::new(monitor.downgrade()),
            owner: Mut::new(owner),
            self_: Mut::new(Wp::null()),
            resource,
            client: Mut::new(None),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        s.client.set(Some(s.resource.client()));

        // route through the owning protocol object, not a name lookup: after a monitor
        // unplug/replug the output protocol for that name is a *new* global, and releases meant for the
        // old defunct one would never drain it.
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            if let Some(owner) = this.owner.get().try_pin() {
                owner.destroy_resource(&this);
            }
        });
        let t = this.clone();
        s.resource.set_release(move |_r| {
            let this = t.pin();
            if let Some(owner) = this.owner.get().try_pin() {
                owner.destroy_resource(&this);
            }
        });

        if !s.is_live() {
            return s;
        }

        let m = s.monitor.pin();
        if s.resource.version() >= 4 {
            s.resource.send_name(&m.name.get());
            s.resource.send_description(&m.description.get());
        }
        drop(m);

        s.update_state();

        let pmonitor = s.monitor.lock();
        if pmonitor.is_null() {
            return s;
        }

        PROTO_COMPOSITOR.pin().for_each_surface(&mut |surf| {
            let desktop_surf = DesktopWlSurface::from_resource(surf.clone());

            if desktop_surf.is_null() {
                return;
            }

            let geometry = desktop_surf.get_surface_box_global();

            let Some(geometry) = geometry else {
                return;
            };

            if !pmonitor.logical_box().expand(-4.0).overlaps(&geometry) {
                return;
            }

            surf.enter(pmonitor.clone());
        });

        s
    }

    /// Returns whether it is live.
    fn is_live(&self) -> bool {
        let Some(monitor) = self.monitor.try_pin() else {
            return false;
        };
        if monitor.output.get().is_null() {
            return false;
        }
        match self.owner.try_pin() {
            Some(owner) => !owner.defunct.get(),
            None => false,
        }
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<WlOutputResource> {
        let data = wayland::WlOutput::from_resource(res).data::<Wp<WlOutputResource>>();
        match data.and_then(|d| d.try_pin()) {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }

    /// Returns the resource.
    pub fn get_resource(&self) -> Sp<wayland::WlOutput> {
        self.resource.clone()
    }

    /// Updates the state.
    pub fn update_state(&self) {
        if !self.is_live() {
            return;
        }

        let monitor = self.monitor.pin();
        let output = monitor.output.get();
        let output_base = output.output_base();

        if self.resource.version() >= 2 {
            self.resource.send_scale(monitor.scale.get().ceil() as i32);
        }

        let pixel_size = monitor.pixel_size.get();
        self.resource.send_mode(
            wayland::WlOutputMode::CURRENT,
            pixel_size.x as i32,
            pixel_size.y as i32,
            (monitor.refresh_rate.get() as f64 * 1000.0) as i32,
        );

        let position = monitor.position.get();
        let physical_size = output_base.physical_size.get();
        self.resource.send_geometry(
            position.x as i32,
            position.y as i32,
            physical_size.x as i32,
            physical_size.y as i32,
            wayland::WlOutputSubpixel(output_base.subpixel.get() as u32),
            &output_base.make.get(),
            &output_base.model.get(),
            monitor.transform.get(),
        );

        if self.resource.version() >= 2 {
            self.resource.send_done();
        }
    }
}

/// The signals emitted by the wl output protocol.
#[derive(Default)]
pub struct WlOutputProtocolEvents {
    pub output_bound: SignalT<Sp<WlOutputResource>>,
}

/// The signal listeners of the wl output protocol.
#[derive(Default)]
pub struct WlOutputProtocolListeners {
    pub mode_changed: ListenerHandle,
}

/// The wl_output protocol: one global per monitor.
pub struct WlOutputProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub monitor: Mut<MonitorWp>,
    pub self_: Mut<Wp<WlOutputProtocol>>,
    pub events: WlOutputProtocolEvents,
    pub(crate) outputs: Mut<Vec<Sp<WlOutputResource>>>,
    pub(crate) defunct: Mut<bool>,
    pub(crate) name: Mut<String>,
    pub(crate) listeners: Mut<WlOutputProtocolListeners>,
}

impl Object for WlOutputProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(WlOutputProtocol: dyn IWaylandProtocol);

impl WlOutputProtocol {
    /// Creates the wl output protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlOutputProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
        monitor: MonitorSp,
    ) -> WlOutputProtocol {
        let s = WlOutputProtocol {
            // HyperWM: the display's global filter is asked while the global is made (docs/KIOSK.md section 3)
            base: crate::kiosk::kiosk_manager::publishing_output(&monitor, || {
                WaylandProtocolBase::new(this.clone(), iface, ver, name)
            }),
            monitor: Mut::new(monitor.downgrade()),
            self_: Mut::new(Wp::null()),
            events: WlOutputProtocolEvents::default(),
            outputs: Mut::new(Vec::new()),
            defunct: Mut::new(false),
            name: Mut::new(monitor.name.get()),
            listeners: Mut::new(WlOutputProtocolListeners::default()),
        };

        let t = this.clone();
        s.listeners.borrow_mut().mode_changed =
            s.monitor.pin().events.mode_changed.listen(move |_| {
                for o in t.pin().outputs.snapshot() {
                    o.update_state();
                }
            });

        s
    }

    /// Destroys the resource.
    fn destroy_resource(&self, resource: &WlOutputResource) {
        self.outputs.erase_if(|other| other.points_to(resource));

        if self.outputs.is_empty() && self.defunct.get() {
            // only erase the map entry if it is actually us: a new global with the same name may
            // have replaced us (monitor replug), in which case we live in defunctOutputs.
            // NOTE: either erase drops the last ref to `this` — nothing may run after it.
            let name = self.name.get();
            let is_us = proto_outputs(|o| o.get(&name).is_some_and(|p| p.points_to(self)));
            if is_us {
                let removed = proto_outputs(|o| o.remove(&name));
                drop(removed);
            } else {
                let removed = proto_defunct_outputs(|d| {
                    let mut removed = Vec::new();
                    let mut i = 0;
                    while i < d.len() {
                        if d[i].points_to(self) {
                            removed.push(d.remove(i));
                        } else {
                            i += 1;
                        }
                    }
                    removed
                });
                drop(removed);
            }
        }
    }

    /// Whether any client still holds a wl_output resource of ours.
    pub fn has_bound_resources(&self) -> bool {
        !self.outputs.is_empty()
    }

    /// Returns the output resources from.
    pub fn output_resources_from(&self, client: &Client) -> Vec<Sp<WlOutputResource>> {
        let mut ret = Vec::new();

        for r in self.outputs.snapshot() {
            if r.client().as_ref() != Some(client) {
                continue;
            }

            ret.push(r);
        }

        ret
    }

    /// `remove`: marks the protocol for removal, removed when no output is
    /// bound any more (or when a new global replaces it).
    pub fn remove(&self) {
        if self.defunct.get() {
            return;
        }

        self.defunct.set(true);
        self.remove_global();
    }

    /// Whether `remove` was called.
    pub fn is_defunct(&self) -> bool {
        self.defunct.get()
    }

    /// Sends the done event.
    pub fn send_done(&self) {
        if self.defunct.get() {
            return;
        }

        for r in self.outputs.snapshot() {
            r.resource.send_done();
        }
    }
}

impl IWaylandProtocol for WlOutputProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let monitor = self.monitor.lock();
        let owner = self.self_.get();
        let resource = make_shared_cyclic(|this| {
            WlOutputResource::new(
                this,
                wayland::WlOutput::new(client, ver, id),
                monitor,
                owner,
            )
        });
        self.outputs.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let last = self.outputs.pop();
            drop(last);
            return;
        }

        resource.self_.set(resource.downgrade());

        let live_monitor = self
            .monitor
            .try_pin()
            .is_some_and(|m| m.output.get().valid());
        if self.defunct.get() || !live_monitor {
            return;
        }

        self.events.output_bound.emit(resource);
    }
}

thread_local! {
    static OUTPUTS: RefCell<BTreeMap<String, Sp<WlOutputProtocol>>> = const { RefCell::new(BTreeMap::new()) };
    static DEFUNCT_OUTPUTS: RefCell<Vec<Sp<WlOutputProtocol>>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` on the map of outputs by monitor name (never call out from `f`).
pub fn proto_outputs<R>(f: impl FnOnce(&mut BTreeMap<String, Sp<WlOutputProtocol>>) -> R) -> R {
    OUTPUTS.with(|o| f(&mut o.borrow_mut()))
}

/// Runs `f` on the list of defunct outputs (never call out from `f`).
pub fn proto_defunct_outputs<R>(f: impl FnOnce(&mut Vec<Sp<WlOutputProtocol>>) -> R) -> R {
    DEFUNCT_OUTPUTS.with(|o| f(&mut o.borrow_mut()))
}
