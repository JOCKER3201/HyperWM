// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp` (their constructors return `Sp`); `resource` is a `Mut` because `set_resource` and `destroy` replace it.
// - `BackgroundEffect` is built with `make_unique_cyclic` because its handlers capture the object; `set_resource` installs them with the object's own `Wp`. The protocol's handlers use `PROTO_BACKGROUND_EFFECT`.
// - The per-surface table is a `HashMap` keyed by `Wp` (hashed on the control block).
// - Damage goes through `G_RENDERER.try_pin()`: without a renderer (none is installed in tests of other units) nothing is damaged.

use std::collections::HashMap;

use hyperwm_protocols::ext_background_effect_v1;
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

/// The signal listeners of the background effect.
#[derive(Default)]
pub struct BackgroundEffectListeners {
    pub surface_committed: ListenerHandle,
    pub surface_destroyed: ListenerHandle,
}

/// The background effect.
pub struct BackgroundEffect {
    pub(crate) resource: Mut<Sp<ext_background_effect_v1::ExtBackgroundEffectSurfaceV1>>,
    pub(crate) surface: Wp<WlSurfaceResource>,
    pub(crate) blur_region: Mut<Region>,
    pub(crate) listeners: Mut<BackgroundEffectListeners>,
    pub(crate) self_: Wp<BackgroundEffect>,
}

impl Object for BackgroundEffect {}
hyperwm_utils::impl_castable!(BackgroundEffect);

/// Damages `box_` on the renderer; nothing happens without a renderer.
fn damage_box(box_: Option<hyperwm_utils::math::CBox>) {
    if let Some(box_) = box_
        && let Some(renderer) = G_RENDERER.try_pin()
    {
        renderer.damage_box(&box_);
    }
}

impl BackgroundEffect {
    /// Creates the effect for `surface`; built with `make_unique_cyclic`, then `set_resource` runs (the constructor body hands out the object).
    pub fn new(this: &Wp<BackgroundEffect>, surface: Sp<WlSurfaceResource>) -> BackgroundEffect {
        BackgroundEffect {
            resource: Mut::new(Sp::null()),
            surface: surface.downgrade(),
            blur_region: Mut::new(Region::default()),
            listeners: Mut::new(BackgroundEffectListeners::default()),
            self_: this.clone(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.pin().resource().is_some()
    }

    /// Sets the resource.
    pub fn set_resource(
        &self,
        resource: Sp<ext_background_effect_v1::ExtBackgroundEffectSurfaceV1>,
    ) {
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
        resource.set_set_blur_region(move |_r, region| {
            let this = t.pin();
            if !this.surface.valid() {
                this.resource.pin().error(
                    ext_background_effect_v1::ExtBackgroundEffectSurfaceV1Error::SURFACE_DESTROYED,
                    "set_blur_region called for destroyed wl_surface",
                );
                return;
            }

            let Some(region) = region else {
                this.blur_region.borrow_mut().clear();
                this.mark_pending();
                return;
            };

            this.blur_region
                .set(WlRegionResource::from_resource(region).region.get());
            this.mark_pending();
        });

        let t = self.self_.clone();
        let committed = self.surface.pin().events.commit.listen(move |_| {
            let this = t.pin();
            let desktop_surface = DesktopWlSurface::from_resource(this.surface.lock());

            if !desktop_surface.valid() {
                return;
            }

            if !this.resource.get().valid() {
                // effect was destroyed, clear state on commit per spec
                desktop_surface.has_background_effect.set(false);
                desktop_surface.blur_region.borrow_mut().clear();
                damage_box(desktop_surface.get_surface_box_global());
                PROTO_BACKGROUND_EFFECT.pin().destroy_effect(&this);
                return;
            }

            desktop_surface.has_background_effect.set(true);
            desktop_surface.blur_region.set(this.blur_region.get());
            damage_box(desktop_surface.get_surface_box_global());
        });
        self.listeners.borrow_mut().surface_committed = committed;

        let t = self.self_.clone();
        let destroyed = self.surface.pin().events.destroy.listen(move |_| {
            let this = t.pin();
            if !this.resource.get().valid() {
                PROTO_BACKGROUND_EFFECT.pin().destroy_effect(&this);
            }
        });
        self.listeners.borrow_mut().surface_destroyed = destroyed;
    }

    /// Marks the pending.
    fn mark_pending(&self) {
        if let Some(surface) = self.surface.try_pin() {
            surface.pending.borrow_mut().updated.background_effect = true;
        }
    }

    /// Destroys the object state.
    fn destroy(&self) {
        self.resource.reset();
        self.blur_region.borrow_mut().clear();
        self.mark_pending();
        // The spec requires effect removal to be double-buffered: state is cleared on next wl_surface commit.
        // If the surface is already destroyed, clean up immediately.
        if !self.surface.valid() {
            PROTO_BACKGROUND_EFFECT.pin().destroy_effect(self);
        }
    }

    /// The blur region (read by the tests).
    pub fn blur_region(&self) -> Region {
        self.blur_region.get()
    }
}

/// The background effect protocol: its global and bound objects.
pub struct BackgroundEffectProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<ext_background_effect_v1::ExtBackgroundEffectManagerV1>>>,
    pub(crate) effects: Mut<HashMap<Wp<WlSurfaceResource>, Up<BackgroundEffect>>>,
}

impl Object for BackgroundEffectProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(BackgroundEffectProtocol: dyn IWaylandProtocol);

impl BackgroundEffectProtocol {
    /// Creates the background effect protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<BackgroundEffectProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> BackgroundEffectProtocol {
        BackgroundEffectProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            effects: Mut::new(HashMap::new()),
        }
    }

    /// Destroys the manager.
    fn destroy_manager(&self, manager: &ext_background_effect_v1::ExtBackgroundEffectManagerV1) {
        self.managers.erase_if(|p| p.points_to(manager));
    }

    /// Destroys the effect.
    fn destroy_effect(&self, effect: &BackgroundEffect) {
        let removed: Vec<Up<BackgroundEffect>> = {
            let mut map = self.effects.borrow_mut();
            let keys: Vec<Wp<WlSurfaceResource>> = map
                .iter()
                .filter(|(_, v)| v.points_to(effect))
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| map.remove(k)).collect()
        };
        drop(removed);
    }

    /// Returns the background effect.
    fn get_background_effect(
        &self,
        manager: &ext_background_effect_v1::ExtBackgroundEffectManagerV1,
        id: u32,
        surface: Sp<WlSurfaceResource>,
    ) {
        let existing = self
            .effects
            .borrow()
            .values()
            .find(|v| v.surface == surface)
            .map(|v| v.downgrade());

        let effect: Wp<BackgroundEffect> = if let Some(existing) = existing {
            let existing = existing.pin();
            if existing.resource.get().valid() {
                crate::log!(
                    Err,
                    "BackgroundEffect already present for surface {:x}",
                    surface.addr()
                );
                manager.error(
                    ext_background_effect_v1::ExtBackgroundEffectManagerV1Error::BACKGROUND_EFFECT_EXISTS,
                    "BackgroundEffect already present",
                );
                return;
            } else {
                existing.set_resource(ext_background_effect_v1::ExtBackgroundEffectSurfaceV1::new(
                    &manager.client(),
                    manager.version(),
                    id,
                ));
                existing.self_.clone()
            }
        } else {
            let created = make_unique_cyclic(|this| BackgroundEffect::new(this, surface.clone()));
            let weak = created.downgrade();
            self.effects
                .borrow_mut()
                .entry(surface.downgrade())
                .or_insert(created);
            weak.pin()
                .set_resource(ext_background_effect_v1::ExtBackgroundEffectSurfaceV1::new(
                    &manager.client(),
                    manager.version(),
                    id,
                ));
            weak
        };

        if !effect.pin().good() {
            manager.no_memory();
            let removed = self.effects.borrow_mut().remove(&surface.downgrade());
            drop(removed);
            return;
        }

        let desktop_surface = DesktopWlSurface::from_resource(surface);
        if desktop_surface.valid() {
            desktop_surface.has_background_effect.set(true);
        }
    }

    /// The effect of `surface`, if any (tests read it).
    pub fn effect_for(&self, surface: &Sp<WlSurfaceResource>) -> Wp<BackgroundEffect> {
        self.effects
            .borrow()
            .get(&surface.downgrade())
            .map(|v| v.downgrade())
            .unwrap_or_default()
    }
}

impl IWaylandProtocol for BackgroundEffectProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let manager = ext_background_effect_v1::ExtBackgroundEffectManagerV1::new(client, ver, id);
        self.managers.push(manager.clone());
        manager.set_on_destroy(|manager| PROTO_BACKGROUND_EFFECT.pin().destroy_manager(manager));
        manager.set_destroy(|manager| PROTO_BACKGROUND_EFFECT.pin().destroy_manager(manager));

        manager.send_capabilities(
            ext_background_effect_v1::ExtBackgroundEffectManagerV1Capability::BLUR,
        );

        manager.set_get_background_effect(|manager, id, surface| {
            PROTO_BACKGROUND_EFFECT.pin().get_background_effect(
                manager,
                id,
                WlSurfaceResource::from_resource(surface),
            )
        });
    }
}

global!(
    /// The process-wide `BackgroundEffectProtocol` instance.
    pub static PROTO_BACKGROUND_EFFECT: BackgroundEffectProtocol
);
