// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - The two constructors of `PointerConstraint` are `new_locked` and `new_confined`, built with `make_shared_cyclic` because their handlers capture the object; the protocol's handlers use `PROTO_CONSTRAINTS`.
// - The data members are `pub` (the contract of docs/DESKTOP.md section 4.5; input-core's controller and tests read them).
// - Clearing the surface's constraint is `append_constraint(Wp::default())`, which stores a null pointer.

use hyperwm_protocols::pointer_constraints_unstable_v1 as pointer_constraints;
use hyperwm_utils::global;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::input::pointer_constraint_state::{Lifetime, PointerConstraintState};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::{WlRegionResource, WlSurfaceResource};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signal listeners of the pointer constraint.
#[derive(Default)]
pub struct PointerConstraintListeners {
    pub destroy_surface: ListenerHandle,
}

/// The pointer constraint.
pub struct PointerConstraint {
    /// The resource locked.
    resource_locked: Sp<pointer_constraints::ZwpLockedPointerV1>,
    /// The resource confined.
    resource_confined: Sp<pointer_constraints::ZwpConfinedPointerV1>,
    /// The compositor surface.
    pub desktop_surface: Mut<Wp<WlSurface>>,
    /// The region.
    pub region: Mut<Region>,
    /// The hint set.
    pub hint_set: Mut<bool>,
    /// The position hint (default (-1, -1)).
    pub position_hint: Mut<Vector2D>,
    /// The cursor position on activation (default (-1, -1)).
    pub cursor_pos_on_activate: Mut<Vector2D>,
    /// The locked.
    pub locked: Mut<bool>,
    /// The state.
    pub state: Mut<PointerConstraintState>,
    /// The signal listeners of this object.
    pub listeners: Mut<PointerConstraintListeners>,
}

impl Object for PointerConstraint {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.detach();
    }
}
hyperwm_utils::impl_castable!(PointerConstraint);

/// Returns the lifetime of.
fn lifetime_of(lifetime: pointer_constraints::ZwpPointerConstraintsV1Lifetime) -> Lifetime {
    if lifetime == pointer_constraints::ZwpPointerConstraintsV1Lifetime::ONESHOT {
        Lifetime::Oneshot
    } else {
        Lifetime::Persistent
    }
}

impl PointerConstraint {
    fn empty(
        resource_locked: Sp<pointer_constraints::ZwpLockedPointerV1>,
        resource_confined: Sp<pointer_constraints::ZwpConfinedPointerV1>,
        locked: bool,
        lifetime: pointer_constraints::ZwpPointerConstraintsV1Lifetime,
    ) -> PointerConstraint {
        PointerConstraint {
            resource_locked,
            resource_confined,
            desktop_surface: Mut::new(Wp::default()),
            region: Mut::new(Region::default()),
            hint_set: Mut::new(false),
            position_hint: Mut::new(Vector2D::new(-1.0, -1.0)),
            cursor_pos_on_activate: Mut::new(Vector2D::new(-1.0, -1.0)),
            locked: Mut::new(locked),
            state: Mut::new(PointerConstraintState::new(lifetime_of(lifetime))),
            listeners: Mut::new(PointerConstraintListeners::default()),
        }
    }

    /// Returns the new locked.
    pub fn new_locked(
        this: &Wp<PointerConstraint>,
        resource: Sp<pointer_constraints::ZwpLockedPointerV1>,
        surf: Sp<WlSurfaceResource>,
        region: Option<&Resource>,
        lifetime: pointer_constraints::ZwpPointerConstraintsV1Lifetime,
    ) -> PointerConstraint {
        let s = PointerConstraint::empty(resource.clone(), Sp::null(), true, lifetime);

        if resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        resource.set_on_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_CONSTRAINTS.pin().destroy_pointer_constraint(&this);
            }
        });
        let t = this.clone();
        resource.set_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_CONSTRAINTS.pin().destroy_pointer_constraint(&this);
            }
        });

        s.desktop_surface
            .set(WlSurface::from_resource(surf).downgrade());

        if !s.desktop_surface.valid() {
            return s;
        }

        if let Some(region) = region {
            let rg = WlRegionResource::from_resource(region).pin().region.get();
            s.region.borrow_mut().set(&rg);
        }

        let t = this.clone();
        resource.set_set_region(move |_p, region| t.pin().on_set_region(region));
        let t = this.clone();
        resource.set_set_cursor_position_hint(move |_p, x, y| {
            let this = t.pin();
            let surface = this.desktop_surface.get();
            let Some(surface) = surface.try_pin() else {
                return;
            };

            this.hint_set.set(true);

            this.position_hint
                .set(Vector2D::new(x.to_f64(), y.to_f64()));
            let pwindow = Window::from_view(&surface.view());
            if pwindow.valid() && pwindow.backend().is_x11() {
                let hint = this.position_hint.get();
                this.position_hint
                    .set(pwindow.backend().buffer_to_surface_local(hint));
            }

            if this.is_active() {
                G_INPUT_MANAGER.pin().pointer_constraints().enforce();
            }
        });

        s.shared_constructions(this);

        s
    }

    /// Returns the new confined.
    pub fn new_confined(
        this: &Wp<PointerConstraint>,
        resource: Sp<pointer_constraints::ZwpConfinedPointerV1>,
        surf: Sp<WlSurfaceResource>,
        region: Option<&Resource>,
        lifetime: pointer_constraints::ZwpPointerConstraintsV1Lifetime,
    ) -> PointerConstraint {
        let s = PointerConstraint::empty(Sp::null(), resource.clone(), false, lifetime);

        if resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        resource.set_on_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_CONSTRAINTS.pin().destroy_pointer_constraint(&this);
            }
        });
        let t = this.clone();
        resource.set_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_CONSTRAINTS.pin().destroy_pointer_constraint(&this);
            }
        });

        s.desktop_surface
            .set(WlSurface::from_resource(surf).downgrade());

        if !s.desktop_surface.valid() {
            return s;
        }

        if let Some(region) = region {
            let rg = WlRegionResource::from_resource(region).pin().region.get();
            s.region.borrow_mut().set(&rg);
        }

        let t = this.clone();
        resource.set_set_region(move |_p, region| t.pin().on_set_region(region));

        s.shared_constructions(this);

        s
    }

    /// Handles shared constructions.
    fn shared_constructions(&self, this: &Wp<PointerConstraint>) {
        let surface = self.desktop_surface.get();
        if let Some(surface) = surface.try_pin() {
            let t = this.clone();
            let listener = surface.events.destroy.listen(move |_| {
                let this = t.pin();
                this.desktop_surface.reset();
                this.deactivate();

                G_INPUT_MANAGER.pin().constraints.erase_if(|c| {
                    let shp = c.lock();
                    !shp.valid() || shp.points_to(&this)
                });
            });
            self.listeners.borrow_mut().destroy_surface = listener;
        }
    }

    /// Takes the constraint out of the places that reach it without owning it: the input manager's list and its surface, and ends its state without telling the client (the client destroyed the resource, so there is nobody to tell).
    ///
    /// The destructor runs it, and so does the destruction handler, because the handler's own pin keeps the object alive while the controller refreshes: a constraint that were still reachable then would shadow the `confine_pointer` rule of its window. It can run more than once.
    fn detach(&self) {
        // The input manager is reached through `try_pin()`: the protocol outlives it only at teardown, where there is nothing left to erase.
        if let Some(im) = G_INPUT_MANAGER.try_pin() {
            im.constraints.erase_if(|c| {
                let shp = c.lock();
                !shp.valid() || shp.points_to(self)
            });
        }

        self.state.borrow_mut().deactivate();

        let surface = self.desktop_surface.get();
        if let Some(surface) = surface.try_pin() {
            // Only this constraint's own slot is cleared: a refused duplicate must not drop the constraint the surface already has.
            let current = surface.constraint();
            if !current.valid() || current.points_to(self) {
                surface.append_constraint(Wp::default());
            }
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        if self.locked.get() {
            self.resource_locked.resource().is_some()
        } else {
            self.resource_confined.resource().is_some()
        }
    }

    /// Deactivates the object state.
    pub fn deactivate(&self) {
        if !self.state.borrow_mut().deactivate() {
            return;
        }

        if self.locked.get() {
            self.resource_locked.send_unlocked();
        } else {
            self.resource_confined.send_unconfined();
        }

        if self.state.borrow().exhausted() {
            // remove from inputmgr
            G_INPUT_MANAGER.pin().constraints.erase_if(|c| {
                let shp = c.lock();
                !shp.valid() || shp.points_to(self)
            });
        }
    }

    /// Activates the object state.
    pub fn activate(&self) {
        if !self.desktop_surface.valid() || !self.state.borrow_mut().activate() {
            return;
        }

        self.cursor_pos_on_activate
            .set(G_INPUT_MANAGER.pin().get_mouse_coords_internal());

        if self.locked.get() {
            self.resource_locked.send_locked();
        } else {
            self.resource_confined.send_confined();
        }
    }

    /// Returns whether it is active.
    pub fn is_active(&self) -> bool {
        self.state.borrow().active()
    }

    /// Handles set region.
    fn on_set_region(&self, wl_region: Option<&Resource>) {
        let Some(wl_region) = wl_region else {
            self.region.borrow_mut().clear();
            return;
        };

        let rg = WlRegionResource::from_resource(wl_region)
            .pin()
            .region
            .get();
        let region = self.region.borrow_mut().set(&rg).clone();

        self.region.borrow_mut().set(&region);
        let closest = self
            .region
            .borrow()
            .closest_point(&self.position_hint.get());
        self.position_hint.set(closest);
        if self.is_active() {
            G_INPUT_MANAGER.pin().pointer_constraints().enforce();
        }
    }

    /// Returns the owner.
    pub fn owner(&self) -> Sp<WlSurface> {
        self.desktop_surface.lock()
    }

    /// Returns the logic constraint region.
    pub fn logic_constraint_region(&self) -> Region {
        let mut rg = self.region.get();
        let surfbox = self.desktop_surface.pin().get_surface_box_global();

        // if region wasn't set in pointer-constraints request take surface region
        if rg.empty()
            && let Some(surfbox) = surfbox
        {
            rg.set(&Region::from(&surfbox));
            return rg;
        }

        let constraintpos = surfbox.map(|b| b.pos()).unwrap_or_default();
        rg.translate(&constraintpos);
        rg
    }

    /// Returns whether it is locked.
    pub fn is_locked(&self) -> bool {
        self.locked.get()
    }

    /// Returns the logic position hint.
    pub fn logic_position_hint(&self) -> Vector2D {
        let surface = self.desktop_surface.get();
        let Some(surface) = surface.try_pin() else {
            return Vector2D::default();
        };

        let surfbox = surface.get_surface_box_global();
        let constraintpos = surfbox.map(|b| b.pos()).unwrap_or_default();

        if self.hint_set.get() {
            constraintpos + self.position_hint.get()
        } else {
            self.cursor_pos_on_activate.get()
        }
    }
}

/// The pointer constraints protocol: its global and bound objects.
pub struct PointerConstraintsProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<pointer_constraints::ZwpPointerConstraintsV1>>>,
    /// The constraints.
    constraints: Mut<Vec<Sp<PointerConstraint>>>,
}

impl Object for PointerConstraintsProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(PointerConstraintsProtocol: dyn IWaylandProtocol);

impl PointerConstraintsProtocol {
    /// Creates the pointer constraints protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<PointerConstraintsProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> PointerConstraintsProtocol {
        PointerConstraintsProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            constraints: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &pointer_constraints::ZwpPointerConstraintsV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the pointer constraint.
    fn destroy_pointer_constraint(&self, hyperwm_egg: &PointerConstraint) {
        self.constraints
            .erase_if(|other| other.points_to(hyperwm_egg));
        // The caller still holds the object, so it is detached by hand before the controller looks at the surface again.
        hyperwm_egg.detach();
        G_INPUT_MANAGER.pin().pointer_constraints().refresh(false);
    }

    /// Handles new constraint.
    fn on_new_constraint(
        &self,
        constraint: Sp<PointerConstraint>,
        p_mgr: &pointer_constraints::ZwpPointerConstraintsV1,
    ) {
        if !constraint.good() {
            crate::log!(Err, "Couldn't create constraint??");
            p_mgr.no_memory();
            let popped = self.constraints.pop();
            drop(popped);
            return;
        }

        if !constraint.owner().valid() {
            crate::log!(Err, "New constraint has no WlSurface owner??");
            return;
        }

        let owner = constraint.owner();

        let dupes = self
            .constraints
            .snapshot()
            .iter()
            .filter(|c| c.owner() == owner)
            .count();

        if dupes > 1 {
            crate::log!(Err, "Constraint for surface duped");
            p_mgr.error(
                pointer_constraints::ZwpPointerConstraintsV1Error::ALREADY_CONSTRAINED,
                "Surface already confined",
            );
            let popped = self.constraints.pop();
            drop(popped);
            return;
        }

        owner.append_constraint(constraint.downgrade());

        G_INPUT_MANAGER
            .pin()
            .constraints
            .push(constraint.downgrade());

        let focused = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.clone() == owner.resource();
        G_INPUT_MANAGER.pin().pointer_constraints().refresh(focused);
        if constraint.is_active() {
            G_INPUT_MANAGER.pin().pointer_constraints().enforce();
        }
    }

    /// Handles lock pointer.
    fn on_lock_pointer(
        &self,
        p_mgr: &pointer_constraints::ZwpPointerConstraintsV1,
        id: u32,
        surface: &Resource,
        _pointer: &Resource,
        region: Option<&Resource>,
        lifetime: pointer_constraints::ZwpPointerConstraintsV1Lifetime,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            PointerConstraint::new_locked(
                this,
                pointer_constraints::ZwpLockedPointerV1::new(&client, p_mgr.version(), id),
                WlSurfaceResource::from_resource(surface),
                region,
                lifetime,
            )
        });
        self.constraints.push(resource.clone());

        self.on_new_constraint(resource, p_mgr);
    }

    /// Handles confine pointer.
    fn on_confine_pointer(
        &self,
        p_mgr: &pointer_constraints::ZwpPointerConstraintsV1,
        id: u32,
        surface: &Resource,
        _pointer: &Resource,
        region: Option<&Resource>,
        lifetime: pointer_constraints::ZwpPointerConstraintsV1Lifetime,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            PointerConstraint::new_confined(
                this,
                pointer_constraints::ZwpConfinedPointerV1::new(&client, p_mgr.version(), id),
                WlSurfaceResource::from_resource(surface),
                region,
                lifetime,
            )
        });
        self.constraints.push(resource.clone());

        self.on_new_constraint(resource, p_mgr);
    }
}

impl IWaylandProtocol for PointerConstraintsProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = pointer_constraints::ZwpPointerConstraintsV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_CONSTRAINTS.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_CONSTRAINTS.pin().on_manager_resource_destroy(p_mgr));
        resource.set_confine_pointer(|p_mgr, id, surface, pointer, region, lifetime| {
            PROTO_CONSTRAINTS
                .pin()
                .on_confine_pointer(p_mgr, id, surface, pointer, region, lifetime)
        });
        resource.set_lock_pointer(|p_mgr, id, surface, pointer, region, lifetime| {
            PROTO_CONSTRAINTS
                .pin()
                .on_lock_pointer(p_mgr, id, surface, pointer, region, lifetime)
        });
    }
}

global!(
    /// The process-wide `PointerConstraintsProtocol` instance.
    pub static PROTO_CONSTRAINTS: PointerConstraintsProtocol
);
