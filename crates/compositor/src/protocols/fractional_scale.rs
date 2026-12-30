// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The generated manager wrappers are created as `Sp`; the addons stay `Up`, built with `make_unique_cyclic` because their handlers capture the object.
// - Resource comparisons compare `Resource` handles; the manager's destroy handlers compare wrappers by identity because a resource the client destroyed has no handle left.
// - The protocol's handlers use `PROTO_FRACTIONAL` (the same object; the protocol keeps no pointer to itself).
// - The per-surface tables are `HashMap`s keyed by `Wp` (hashed on the control block).

use std::collections::HashMap;

use hyperwm_protocols::fractional_scale_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signal listeners of the fractional scale addon.
#[derive(Default)]
pub struct FractionalScaleAddonListeners {
    pub surface_unmap: ListenerHandle,
}

/// The fractional scale addon.
pub struct FractionalScaleAddon {
    pub(crate) resource: Sp<fractional_scale_v1::WpFractionalScaleV1>,
    pub(crate) scale: Mut<Option<f32>>,
    pub(crate) surface: Mut<Wp<WlSurfaceResource>>,
    pub(crate) listeners: Mut<FractionalScaleAddonListeners>,
}

impl Object for FractionalScaleAddon {}
hyperwm_utils::impl_castable!(FractionalScaleAddon);

impl FractionalScaleAddon {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<FractionalScaleAddon>,
        resource: Sp<fractional_scale_v1::WpFractionalScaleV1>,
        surf: Sp<WlSurfaceResource>,
    ) -> FractionalScaleAddon {
        let s = FractionalScaleAddon {
            resource,
            scale: Mut::new(None),
            surface: Mut::new(surf.downgrade()),
            listeners: Mut::new(FractionalScaleAddonListeners::default()),
        };

        let t = this.clone();
        s.resource.set_destroy(move |_self| {
            if let Some(this) = t.try_pin() {
                PROTO_FRACTIONAL.pin().remove_addon(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_self| {
            if let Some(this) = t.try_pin() {
                PROTO_FRACTIONAL.pin().remove_addon(&this);
            }
        });

        let t = this.clone();
        let listener = s.surface.get().pin().events.unmap.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.scale.set(None);
            }
        });
        s.listeners.borrow_mut().surface_unmap = listener;

        s
    }

    /// Sets the scale.
    pub fn set_scale(&self, scale: f32) {
        if self.scale.get().is_some_and(|s| s == scale) {
            return;
        }

        self.scale.set(Some(scale));
        self.resource
            .send_preferred_scale((f64::from(scale) * 120.0).round() as u32);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the surf.
    pub fn surf(&self) -> Sp<WlSurfaceResource> {
        self.surface.borrow().lock()
    }

    /// Returns whether it is resource.
    pub fn is_resource(&self, other: &Resource) -> bool {
        self.resource.resource().is_some_and(|r| r == *other)
    }
}

impl PartialEq for FractionalScaleAddon {
    /// Compares two values for equality.
    fn eq(&self, other: &Self) -> bool {
        other.resource == self.resource
    }
}

/// The fractional scale protocol: its global and bound objects.
pub struct FractionalScaleProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) surface_scales: Mut<HashMap<Wp<WlSurfaceResource>, f32>>,
    pub(crate) addons: Mut<HashMap<Wp<WlSurfaceResource>, Up<FractionalScaleAddon>>>,
    pub(crate) managers: Mut<Vec<Sp<fractional_scale_v1::WpFractionalScaleManagerV1>>>,
}

impl Object for FractionalScaleProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(FractionalScaleProtocol: dyn IWaylandProtocol);

impl FractionalScaleProtocol {
    /// Creates the fractional scale protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<FractionalScaleProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> FractionalScaleProtocol {
        FractionalScaleProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            surface_scales: Mut::new(HashMap::new()),
            addons: Mut::new(HashMap::new()),
            managers: Mut::new(Vec::new()),
        }
    }

    /// Removes the addon.
    fn remove_addon(&self, addon: &FractionalScaleAddon) {
        let key = addon.surf().downgrade();
        let removed = self.addons.borrow_mut().remove(&key);
        drop(removed);
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &fractional_scale_v1::WpFractionalScaleManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Handles get fractional scale.
    fn on_get_fractional_scale(
        &self,
        p_mgr: &fractional_scale_v1::WpFractionalScaleManagerV1,
        id: u32,
        surface: Sp<WlSurfaceResource>,
    ) {
        let exists = self.addons.borrow().keys().any(|k| *k == surface);
        if exists {
            crate::log!(
                Err,
                "Surface {:x} already has a fractionalScale addon",
                surface.addr()
            );
            p_mgr.error(
                fractional_scale_v1::WpFractionalScaleManagerV1Error::FRACTIONAL_SCALE_EXISTS,
                "Fractional scale already exists",
            );
            return;
        }

        let addon = make_unique_cyclic(|this| {
            FractionalScaleAddon::new(
                this,
                fractional_scale_v1::WpFractionalScaleV1::new(&p_mgr.client(), p_mgr.version(), id),
                surface.clone(),
            )
        });
        let paddon = addon.downgrade();
        self.addons
            .borrow_mut()
            .entry(surface.downgrade())
            .or_insert(addon);
        let paddon_pin = paddon.pin();

        if !paddon_pin.good() {
            drop(paddon_pin);
            let removed = self.addons.borrow_mut().remove(&surface.downgrade());
            drop(removed);
            p_mgr.no_memory();
            return;
        }

        let p = paddon.clone();
        paddon_pin.resource.set_on_destroy(move |_self| {
            if let Some(addon) = p.try_pin() {
                PROTO_FRACTIONAL.pin().remove_addon(&addon);
            }
        });
        let p = paddon.clone();
        paddon_pin.resource.set_destroy(move |_self| {
            if let Some(addon) = p.try_pin() {
                PROTO_FRACTIONAL.pin().remove_addon(&addon);
            }
        });

        // send known scale or default 1.0 if surface is already mapped without a known scale
        if self.has_known_scale(surface.clone()) {
            let scale = self.surface_scales.borrow()[&surface.downgrade()];
            paddon_pin.set_scale(scale);
        } else if surface.mapped.get() {
            paddon_pin.set_scale(1.0);
        }

        // clean old
        self.surface_scales.borrow_mut().retain(|k, _| !k.expired());
    }

    /// Sends the scale event.
    pub fn send_scale(&self, surf: Sp<WlSurfaceResource>, scale: f32) {
        self.surface_scales
            .borrow_mut()
            .insert(surf.downgrade(), scale);
        let addon = self
            .addons
            .borrow()
            .get(&surf.downgrade())
            .map(|a| a.downgrade());
        if let Some(addon) = addon {
            addon.pin().set_scale(scale);
        }
    }

    /// Returns whether it has known scale.
    pub fn has_known_scale(&self, surf: Sp<WlSurfaceResource>) -> bool {
        self.surface_scales.borrow().contains_key(&surf.downgrade())
    }
}

impl IWaylandProtocol for FractionalScaleProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = fractional_scale_v1::WpFractionalScaleManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_FRACTIONAL.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_FRACTIONAL.pin().on_manager_resource_destroy(p_mgr));
        resource.set_get_fractional_scale(|p_mgr, id, surface| {
            PROTO_FRACTIONAL.pin().on_get_fractional_scale(
                p_mgr,
                id,
                WlSurfaceResource::from_resource(surface),
            )
        });
    }
}

global!(
    /// The process-wide `FractionalScaleProtocol` instance.
    pub static PROTO_FRACTIONAL: FractionalScaleProtocol
);
