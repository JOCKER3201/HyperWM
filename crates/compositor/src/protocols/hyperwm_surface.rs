// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp` (their constructors return `Sp`); `resource` is a `Mut` because `set_resource` and `destroy` replace it.
// - `HyperwmSurface` is built with `make_unique_cyclic` because its handlers capture the object; `set_resource` installs them with the object's own `Wp`. The protocol's handlers use `PROTO_HYPERWM_SURFACE`.
// - The per-surface table is a `HashMap` keyed by `Wp` (hashed on the control block).
// - The opacity argument is the XML's `fixed`.
// - Damage goes through `G_RENDERER.try_pin()`: no damage without a renderer (none is installed in tests of other units).

use std::collections::HashMap;

use hyperwm_protocols::hyperwm_surface_v1;
use hyperwm_utils::global;
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::protocols::core::compositor::{WlRegionResource, WlSurfaceResource};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The signal listeners of the hyperwm surface.
#[derive(Default)]
pub struct HyperwmSurfaceListeners {
    pub surface_committed: ListenerHandle,
    pub surface_destroyed: ListenerHandle,
}

/// The hyperwm surface.
pub struct HyperwmSurface {
    pub(crate) resource: Mut<Sp<hyperwm_surface_v1::HyperwmSurfaceV1>>,
    pub(crate) surface: Wp<WlSurfaceResource>,
    pub(crate) opacity: Mut<f32>,
    pub(crate) visible_region_changed: Mut<bool>,
    pub(crate) visible_region: Mut<Region>,
    pub(crate) listeners: Mut<HyperwmSurfaceListeners>,
    pub(crate) self_: Wp<HyperwmSurface>,
}

impl Object for HyperwmSurface {}
hyperwm_utils::impl_castable!(HyperwmSurface);

impl HyperwmSurface {
    /// Creates the surface object for `surface`; built with `make_unique_cyclic`, then `set_resource` runs (the constructor body hands out the object).
    pub fn new(this: &Wp<HyperwmSurface>, surface: Sp<WlSurfaceResource>) -> HyperwmSurface {
        HyperwmSurface {
            resource: Mut::new(Sp::null()),
            surface: surface.downgrade(),
            opacity: Mut::new(1.0),
            visible_region_changed: Mut::new(false),
            visible_region: Mut::new(Region::default()),
            listeners: Mut::new(HyperwmSurfaceListeners::default()),
            self_: this.clone(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.pin().resource().is_some()
    }

    /// Sets the resource.
    pub fn set_resource(&self, resource: Sp<hyperwm_surface_v1::HyperwmSurfaceV1>) {
        let old = self.resource.replace(resource);
        drop(old);

        let resource = self.resource.get();
        if resource.resource().is_none() {
            return;
        }

        let t = self.self_.clone();
        resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                this.destroy();
            }
        });
        let t = self.self_.clone();
        resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                this.destroy();
            }
        });

        let t = self.self_.clone();
        resource.set_set_opacity(move |_r, opacity| {
            let this = t.pin();
            if !this.surface.valid() {
                this.resource.pin().error(
                    hyperwm_surface_v1::HyperwmSurfaceV1Error::NO_SURFACE,
                    "set_opacity called for destroyed wl_surface",
                );
                return;
            }

            let f_opacity = opacity.to_f64();
            if !(0.0..=1.0).contains(&f_opacity) {
                this.resource.pin().error(
                    hyperwm_surface_v1::HyperwmSurfaceV1Error::OUT_OF_RANGE,
                    "set_opacity called with an opacity value larger than 1.0 or smaller than 0.0.",
                );
                return;
            }

            this.opacity.set(f_opacity as f32);
            this.mark_pending();
        });

        let t = self.self_.clone();
        resource.set_set_visible_region(move |_r, region| {
            let this = t.pin();
            let Some(region) = region else {
                if !this.visible_region.borrow().empty() {
                    this.visible_region_changed.set(true);
                }

                this.visible_region.borrow_mut().clear();
                this.mark_pending();
                return;
            };

            this.visible_region_changed.set(true);
            this.visible_region
                .set(WlRegionResource::from_resource(region).region.get());
            this.mark_pending();
        });

        let t = self.self_.clone();
        let committed = self.surface.pin().events.commit.listen(move |_| {
            let this = t.pin();
            let surface = DesktopWlSurface::from_resource(this.surface.lock());

            if surface.valid()
                && (surface.overall_opacity.get() != this.opacity.get()
                    || this.visible_region_changed.get())
            {
                surface.overall_opacity.set(this.opacity.get());
                surface.visible_region.set(this.visible_region.get());
                let box_ = surface.get_surface_box_global();

                if let Some(box_) = box_ {
                    if let Some(renderer) = G_RENDERER.try_pin() {
                        renderer.damage_box(&box_);
                    }
                }

                if !this.resource.get().valid() {
                    PROTO_HYPERWM_SURFACE.pin().destroy_surface(&this);
                }
            }
        });
        self.listeners.borrow_mut().surface_committed = committed;

        let t = self.self_.clone();
        let destroyed = self.surface.pin().events.destroy.listen(move |_| {
            let this = t.pin();
            if !this.resource.get().valid() {
                PROTO_HYPERWM_SURFACE.pin().destroy_surface(&this);
            }
        });
        self.listeners.borrow_mut().surface_destroyed = destroyed;
    }

    /// Destroys the object state.
    fn destroy(&self) {
        self.resource.reset();
        self.opacity.set(1.0);

        if !self.visible_region.borrow().empty() {
            self.visible_region_changed.set(true);
        }

        self.visible_region.borrow_mut().clear();
        self.mark_pending();

        if !self.surface.valid() {
            PROTO_HYPERWM_SURFACE.pin().destroy_surface(self);
        }
    }

    /// Marks the pending.
    fn mark_pending(&self) {
        if let Some(surface) = self.surface.try_pin() {
            surface.pending.borrow_mut().updated.hyperwm_surface = true;
        }
    }

    /// The surface opacity (read by the tests).
    pub fn opacity(&self) -> f32 {
        self.opacity.get()
    }

    /// The visible region (read by the tests).
    pub fn visible_region(&self) -> Region {
        self.visible_region.get()
    }
}

/// The hyperwm surface protocol: its global and bound objects.
pub struct HyperwmSurfaceProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<hyperwm_surface_v1::HyperwmSurfaceManagerV1>>>,
    pub(crate) surfaces: Mut<HashMap<Wp<WlSurfaceResource>, Up<HyperwmSurface>>>,
}

impl Object for HyperwmSurfaceProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(HyperwmSurfaceProtocol: dyn IWaylandProtocol);

impl HyperwmSurfaceProtocol {
    /// Creates the HyperWM surface protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<HyperwmSurfaceProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> HyperwmSurfaceProtocol {
        HyperwmSurfaceProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            surfaces: Mut::new(HashMap::new()),
        }
    }

    /// Destroys the manager.
    fn destroy_manager(&self, manager: &hyperwm_surface_v1::HyperwmSurfaceManagerV1) {
        self.managers.erase_if(|p| p.points_to(manager));
    }

    /// Destroys the surface.
    fn destroy_surface(&self, surface: &HyperwmSurface) {
        let removed: Vec<Up<HyperwmSurface>> = {
            let mut map = self.surfaces.borrow_mut();
            let keys: Vec<Wp<WlSurfaceResource>> = map
                .iter()
                .filter(|(_, v)| v.points_to(surface))
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| map.remove(k)).collect()
        };
        drop(removed);
    }

    /// Returns the surface.
    fn get_surface(
        &self,
        manager: &hyperwm_surface_v1::HyperwmSurfaceManagerV1,
        id: u32,
        surface: Sp<WlSurfaceResource>,
    ) {
        let existing = self
            .surfaces
            .borrow()
            .values()
            .find(|v| v.surface == surface)
            .map(|v| v.downgrade());

        let hyperwm_surface: Wp<HyperwmSurface> = if let Some(existing) = existing {
            let existing = existing.pin();
            if existing.resource.get().valid() {
                crate::log!(
                    Err,
                    "HyperwmSurface already present for surface {:x}",
                    surface.addr()
                );
                manager.error(
                    hyperwm_surface_v1::HyperwmSurfaceManagerV1Error::ALREADY_CONSTRUCTED,
                    "HyperwmSurface already present",
                );
                return;
            } else {
                existing.set_resource(hyperwm_surface_v1::HyperwmSurfaceV1::new(
                    &manager.client(),
                    manager.version(),
                    id,
                ));
                existing.self_.clone()
            }
        } else {
            let created = make_unique_cyclic(|this| HyperwmSurface::new(this, surface.clone()));
            let weak = created.downgrade();
            self.surfaces
                .borrow_mut()
                .entry(surface.downgrade())
                .or_insert(created);
            weak.pin()
                .set_resource(hyperwm_surface_v1::HyperwmSurfaceV1::new(
                    &manager.client(),
                    manager.version(),
                    id,
                ));
            weak
        };

        if !hyperwm_surface.pin().good() {
            manager.no_memory();
            let removed = self.surfaces.borrow_mut().remove(&surface.downgrade());
            drop(removed);
        }
    }

    /// The object of `surface`, if any (tests read it).
    pub fn surface_for(&self, surface: &Sp<WlSurfaceResource>) -> Wp<HyperwmSurface> {
        self.surfaces
            .borrow()
            .get(&surface.downgrade())
            .map(|v| v.downgrade())
            .unwrap_or_default()
    }
}

impl IWaylandProtocol for HyperwmSurfaceProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let manager = hyperwm_surface_v1::HyperwmSurfaceManagerV1::new(client, ver, id);
        self.managers.push(manager.clone());
        manager.set_on_destroy(|manager| PROTO_HYPERWM_SURFACE.pin().destroy_manager(manager));

        manager.set_destroy(|manager| PROTO_HYPERWM_SURFACE.pin().destroy_manager(manager));
        manager.set_get_hyperwm_surface(|manager, id, surface| {
            PROTO_HYPERWM_SURFACE.pin().get_surface(
                manager,
                id,
                WlSurfaceResource::from_resource(surface),
            )
        });
    }
}

global!(
    /// The process-wide `HyperwmSurfaceProtocol` instance.
    pub static PROTO_HYPERWM_SURFACE: HyperwmSurfaceProtocol
);
