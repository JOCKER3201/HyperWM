// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated wrappers are held as `Sp` (their constructors return `Sp`); `resource` is a `Mut` because `set_resource` and `destroy` replace it.
// - `AlphaModifier` is built with `make_unique_cyclic` because its handlers capture the object; `set_resource` takes the object's own `Wp` to install them. The protocol's handlers use `PROTO_ALPHA_MODIFIER`; the protocol keeps no pointer to itself.
// - The per-surface table is a `HashMap` keyed by `Wp` (hashed on the control block).
// - Damage goes through `G_RENDERER.try_pin()`: without a renderer (none is installed in tests of other units) nothing is damaged.

use std::collections::HashMap;

use hyperwm_protocols::alpha_modifier_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The signal listeners of the alpha modifier.
#[derive(Default)]
pub struct AlphaModifierListeners {
    pub surface_committed: ListenerHandle,
    pub surface_destroyed: ListenerHandle,
}

/// The alpha modifier.
pub struct AlphaModifier {
    pub(crate) resource: Mut<Sp<alpha_modifier_v1::WpAlphaModifierSurfaceV1>>,
    pub(crate) surface: Wp<WlSurfaceResource>,
    pub(crate) alpha: Mut<f32>,
    pub(crate) listeners: Mut<AlphaModifierListeners>,
    pub(crate) self_: Wp<AlphaModifier>,
}

impl Object for AlphaModifier {}
hyperwm_utils::impl_castable!(AlphaModifier);

impl AlphaModifier {
    /// Creates the modifier for `surface`; built with `make_unique_cyclic`, then `set_resource` runs (the constructor body hands out the object).
    pub fn new(this: &Wp<AlphaModifier>, surface: Sp<WlSurfaceResource>) -> AlphaModifier {
        AlphaModifier {
            resource: Mut::new(Sp::null()),
            surface: surface.downgrade(),
            alpha: Mut::new(1.0),
            listeners: Mut::new(AlphaModifierListeners::default()),
            self_: this.clone(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.pin().resource().is_some()
    }

    /// Sets the resource.
    pub fn set_resource(&self, resource: Sp<alpha_modifier_v1::WpAlphaModifierSurfaceV1>) {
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
        resource.set_set_multiplier(move |_r, alpha| {
            let this = t.pin();
            if !this.surface.valid() {
                this.resource.pin().error(
                    alpha_modifier_v1::WpAlphaModifierSurfaceV1Error::NO_SURFACE,
                    "set_multiplier called for destroyed wl_surface",
                );
                return;
            }

            this.alpha.set(alpha as f32 / u32::MAX as f32);
            this.mark_pending();
        });

        let t = self.self_.clone();
        let committed = self.surface.pin().events.commit.listen(move |_| {
            let this = t.pin();
            let surface = DesktopWlSurface::from_resource(this.surface.lock());

            if surface.valid() && surface.alpha_modifier.get() != this.alpha.get() {
                surface.alpha_modifier.set(this.alpha.get());
                let box_ = surface.get_surface_box_global();

                if let Some(box_) = box_ {
                    if let Some(renderer) = G_RENDERER.try_pin() {
                        renderer.damage_box(&box_);
                    }
                }

                if !this.resource.get().valid() {
                    PROTO_ALPHA_MODIFIER.pin().destroy_alpha_modifier(&this);
                }
            }
        });
        self.listeners.borrow_mut().surface_committed = committed;

        let t = self.self_.clone();
        let destroyed = self.surface.pin().events.destroy.listen(move |_| {
            let this = t.pin();
            if !this.resource.get().valid() {
                PROTO_ALPHA_MODIFIER.pin().destroy_alpha_modifier(&this);
            }
        });
        self.listeners.borrow_mut().surface_destroyed = destroyed;
    }

    /// Destroys the object state.
    fn destroy(&self) {
        self.resource.reset();
        self.alpha.set(1.0);
        self.mark_pending();

        if !self.surface.valid() {
            PROTO_ALPHA_MODIFIER.pin().destroy_alpha_modifier(self);
        }
    }

    /// Marks the pending.
    fn mark_pending(&self) {
        if let Some(surface) = self.surface.try_pin() {
            surface.pending.borrow_mut().updated.alpha_modifier = true;
        }
    }

    /// The alpha multiplier (read by the tests and the shell).
    pub fn alpha(&self) -> f32 {
        self.alpha.get()
    }
}

/// The alpha modifier protocol: its global and bound objects.
pub struct AlphaModifierProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<alpha_modifier_v1::WpAlphaModifierV1>>>,
    pub(crate) alpha_modifiers: Mut<HashMap<Wp<WlSurfaceResource>, Up<AlphaModifier>>>,
}

impl Object for AlphaModifierProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(AlphaModifierProtocol: dyn IWaylandProtocol);

impl AlphaModifierProtocol {
    /// Creates the alpha modifier protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<AlphaModifierProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> AlphaModifierProtocol {
        AlphaModifierProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            alpha_modifiers: Mut::new(HashMap::new()),
        }
    }

    /// Destroys the manager.
    fn destroy_manager(&self, manager: &alpha_modifier_v1::WpAlphaModifierV1) {
        self.managers.erase_if(|p| p.points_to(manager));
    }

    /// Destroys the alpha modifier.
    fn destroy_alpha_modifier(&self, modifier: &AlphaModifier) {
        let removed: Vec<Up<AlphaModifier>> = {
            let mut map = self.alpha_modifiers.borrow_mut();
            let keys: Vec<Wp<WlSurfaceResource>> = map
                .iter()
                .filter(|(_, v)| v.points_to(modifier))
                .map(|(k, _)| k.clone())
                .collect();
            keys.iter().filter_map(|k| map.remove(k)).collect()
        };
        drop(removed);
    }

    /// Returns the surface.
    fn get_surface(
        &self,
        manager: &alpha_modifier_v1::WpAlphaModifierV1,
        id: u32,
        surface: Sp<WlSurfaceResource>,
    ) {
        let existing = self
            .alpha_modifiers
            .borrow()
            .values()
            .find(|v| v.surface == surface)
            .map(|v| v.downgrade());

        let alpha_modifier: Wp<AlphaModifier> = if let Some(existing) = existing {
            let existing = existing.pin();
            if existing.resource.get().valid() {
                crate::log!(
                    Err,
                    "AlphaModifier already present for surface {:x}",
                    surface.addr()
                );
                manager.error(
                    alpha_modifier_v1::WpAlphaModifierV1Error::ALREADY_CONSTRUCTED,
                    "AlphaModifier already present",
                );
                return;
            } else {
                existing.set_resource(alpha_modifier_v1::WpAlphaModifierSurfaceV1::new(
                    &manager.client(),
                    manager.version(),
                    id,
                ));
                existing.self_.clone()
            }
        } else {
            let modifier = make_unique_cyclic(|this| AlphaModifier::new(this, surface.clone()));
            let weak = modifier.downgrade();
            self.alpha_modifiers
                .borrow_mut()
                .entry(surface.downgrade())
                .or_insert(modifier);
            weak.pin()
                .set_resource(alpha_modifier_v1::WpAlphaModifierSurfaceV1::new(
                    &manager.client(),
                    manager.version(),
                    id,
                ));
            weak
        };

        if !alpha_modifier.pin().good() {
            manager.no_memory();
            let removed = self
                .alpha_modifiers
                .borrow_mut()
                .remove(&surface.downgrade());
            drop(removed);
        }
    }

    /// The modifier of `surface`, if any (tests and the shell read it).
    pub fn modifier_for(&self, surface: &Sp<WlSurfaceResource>) -> Wp<AlphaModifier> {
        self.alpha_modifiers
            .borrow()
            .get(&surface.downgrade())
            .map(|v| v.downgrade())
            .unwrap_or_default()
    }
}

impl IWaylandProtocol for AlphaModifierProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = alpha_modifier_v1::WpAlphaModifierV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|manager| PROTO_ALPHA_MODIFIER.pin().destroy_manager(manager));

        resource.set_destroy(|manager| PROTO_ALPHA_MODIFIER.pin().destroy_manager(manager));
        resource.set_get_surface(|manager, id, surface| {
            PROTO_ALPHA_MODIFIER.pin().get_surface(
                manager,
                id,
                WlSurfaceResource::from_resource(surface),
            )
        });
    }
}

global!(
    /// The process-wide `AlphaModifierProtocol` instance.
    pub static PROTO_ALPHA_MODIFIER: AlphaModifierProtocol
);
