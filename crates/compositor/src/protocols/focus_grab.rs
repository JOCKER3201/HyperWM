// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `FocusGrab` is built with `make_unique_cyclic` because its handlers capture the object; the back-reference the surface state's listener captures is a `Wp`. The protocol's handlers use `PROTO_FOCUS_GRAB`.
// - The surfaces are a `Vec` of pairs in insertion order; `refocus_keyboard` takes the first committed surface in it.
// - `commit` walks the list by index and re-finds an entry after `SeatGrab::remove`, which calls out (refocus), instead of holding an iterator across the call.

use hyperwm_protocols::hyperwm_focus_grab_v1 as focus_grab;
use hyperwm_utils::global;
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_unique, make_unique_cyclic,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::state::focus_state::focus_state;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::{G_SEAT_MANAGER, SeatGrab};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The focus grab surface state kind values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusGrabSurfaceStateKind {
    PendingAddition,
    PendingRemoval,
    Committed,
}

/// The signal listeners of the focus grab surface state.
#[derive(Default)]
struct FocusGrabSurfaceStateListeners {
    destroy: ListenerHandle,
}

/// The focus grab surface state.
pub struct FocusGrabSurfaceState {
    /// The state.
    pub state: Mut<FocusGrabSurfaceStateKind>,
    /// The signal listeners of this object.
    listeners: Mut<FocusGrabSurfaceStateListeners>,
}

impl Object for FocusGrabSurfaceState {}
hyperwm_utils::impl_castable!(FocusGrabSurfaceState);

impl FocusGrabSurfaceState {
    /// Creates a new instance.
    pub fn new(grab: Wp<FocusGrab>, surface: Sp<WlSurfaceResource>) -> FocusGrabSurfaceState {
        let s = FocusGrabSurfaceState {
            state: Mut::new(FocusGrabSurfaceStateKind::PendingAddition),
            listeners: Mut::new(FocusGrabSurfaceStateListeners::default()),
        };
        let surf = surface.clone();
        let listener = surface.events.destroy.listen(move |_| {
            grab.pin().erase_surface(surf.clone());
        });
        s.listeners.borrow_mut().destroy = listener;
        s
    }
}

/// The focus grab.
pub struct FocusGrab {
    /// The generated protocol resource.
    resource: Sp<focus_grab::HyperwmFocusGrabV1>,
    /// The surfaces.
    surfaces: Mut<Vec<(Wp<WlSurfaceResource>, Up<FocusGrabSurfaceState>)>>,
    /// The grab.
    grab: Mut<Sp<SeatGrab>>,
    /// The grab active.
    grab_active: Mut<bool>,
    /// The weak handle to this grab, which the surface states capture.
    self_: Wp<FocusGrab>,
}

impl Object for FocusGrab {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.finish(false);
    }
}
hyperwm_utils::impl_castable!(FocusGrab);

impl FocusGrab {
    /// Creates a new instance.
    pub fn new(this: &Wp<FocusGrab>, resource: Sp<focus_grab::HyperwmFocusGrabV1>) -> FocusGrab {
        let s = FocusGrab {
            resource,
            surfaces: Mut::new(Vec::new()),
            grab: Mut::new(Sp::null()),
            grab_active: Mut::new(false),
            self_: this.clone(),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        s.grab.set(make_shared(SeatGrab::default()));
        s.grab.pin().keyboard.set(true);
        s.grab.pin().pointer.set(true);
        let t = this.clone();
        s.grab.pin().set_callback(move || {
            if let Some(this) = t.try_pin() {
                this.finish(true);
            }
        });

        let t = this.clone();
        s.resource.set_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_FOCUS_GRAB.pin().destroy_grab(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_FOCUS_GRAB.pin().destroy_grab(&this);
            }
        });
        let t = this.clone();
        s.resource.set_add_surface(move |_p_mgr, surface| {
            t.pin()
                .add_surface(WlSurfaceResource::from_resource(surface))
        });
        let t = this.clone();
        s.resource.set_remove_surface(move |_p_mgr, surface| {
            t.pin()
                .remove_surface(WlSurfaceResource::from_resource(surface))
        });
        let t = this.clone();
        s.resource.set_commit(move |_p_mgr| t.pin().commit(false));

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns whether it is surface committed.
    pub fn is_surface_committed(&self, surface: Sp<WlSurfaceResource>) -> bool {
        let state = self
            .surfaces
            .borrow()
            .iter()
            .find(|o| o.0 == surface)
            .map(|o| o.1.state.get());
        let Some(state) = state else {
            return false;
        };

        state == FocusGrabSurfaceStateKind::Committed
    }

    /// Starts the object state.
    pub fn start(&self) {
        if !self.grab_active.get() {
            self.grab_active.set(true);
            G_SEAT_MANAGER.pin().set_grab(self.grab.get());
        }

        // Ensure new surfaces are focused if under the mouse when committed.
        G_INPUT_MANAGER.pin().simulate_mouse_movement();
        self.refocus_keyboard();
    }

    /// Finishes the object state.
    pub fn finish(&self, send_cleared: bool) {
        if self.grab_active.get() {
            self.grab_active.set(false);

            let current = G_SEAT_MANAGER.pin().seat_grab.get();
            if current == self.grab.get() {
                G_SEAT_MANAGER.pin().set_grab(Sp::null());
            }

            self.grab.pin().clear();
            self.surfaces.clear();

            if send_cleared {
                self.resource.send_cleared();
            }
        }
    }

    /// Adds the surface.
    fn add_surface(&self, surface: Sp<WlSurfaceResource>) {
        let found = self.surfaces.any(|e| e.0 == surface);
        if !found {
            let state = make_unique(FocusGrabSurfaceState::new(
                self.self_.clone(),
                surface.clone(),
            ));
            self.surfaces.push((surface.downgrade(), state));
        }
    }

    /// Removes the surface.
    fn remove_surface(&self, surface: Sp<WlSurfaceResource>) {
        let pos = self.surfaces.position(|e| e.0 == surface);
        if let Some(pos) = pos {
            let state = self.surfaces.borrow()[pos].1.state.get();
            if state == FocusGrabSurfaceStateKind::PendingAddition {
                let removed = self.surfaces.remove(pos);
                drop(removed);
            } else {
                self.surfaces.borrow()[pos]
                    .1
                    .state
                    .set(FocusGrabSurfaceStateKind::PendingRemoval);
            }
        }
    }

    /// Erases the surface.
    fn erase_surface(&self, surface: Sp<WlSurfaceResource>) {
        self.remove_surface(surface);
        self.commit(true);
    }

    /// Handles refocus keyboard.
    fn refocus_keyboard(&self) {
        let keyboard_surface = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.clone();
        if keyboard_surface.valid() && self.is_surface_committed(keyboard_surface.lock()) {
            return;
        }

        let surface = self
            .surfaces
            .borrow()
            .iter()
            .find(|(_, state)| state.state.get() == FocusGrabSurfaceStateKind::Committed)
            .map(|(surf, _)| surf.lock())
            .unwrap_or_default();

        if surface.valid() {
            focus_state().raw_surface_focus(surface, Sp::null());
        } else {
            crate::log!(
                Err,
                "FocusGrab::refocus_keyboard called with no committed surfaces. This should never happen."
            );
        }
    }

    /// Commits the grab state; `remove_only` skips adding surfaces (callers pass `false` for a full commit).
    fn commit(&self, remove_only: bool) {
        let mut surfaces_changed = false;
        let mut any_committed = false;
        let mut i = 0;
        loop {
            let entry = {
                let surfaces = self.surfaces.borrow(); // leaf
                surfaces
                    .get(i)
                    .map(|(surf, state)| (surf.clone(), state.state.get()))
            };
            let Some((surf, state)) = entry else {
                break;
            };

            match state {
                FocusGrabSurfaceStateKind::PendingRemoval => {
                    self.grab.pin().remove(surf.lock());
                    let pos = self.surfaces.position(|e| e.0 == surf);
                    if let Some(pos) = pos {
                        let removed = self.surfaces.remove(pos);
                        drop(removed);
                    }
                    surfaces_changed = true;
                    continue;
                }
                FocusGrabSurfaceStateKind::PendingAddition => {
                    if !remove_only {
                        self.surfaces.borrow()[i]
                            .1
                            .state
                            .set(FocusGrabSurfaceStateKind::Committed);
                        self.grab.pin().add(surf.lock());
                        surfaces_changed = true;
                        any_committed = true;
                    }
                }
                FocusGrabSurfaceStateKind::Committed => any_committed = true,
            }

            i += 1;
        }

        if surfaces_changed {
            if any_committed {
                self.start();
            } else {
                self.finish(true);
            }
        }
    }
}

/// The focus grab protocol: its global and bound objects.
pub struct FocusGrabProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<focus_grab::HyperwmFocusGrabManagerV1>>>,
    /// The grabs.
    grabs: Mut<Vec<Up<FocusGrab>>>,
}

impl Object for FocusGrabProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(FocusGrabProtocol: dyn IWaylandProtocol);

impl FocusGrabProtocol {
    /// Creates the focus grab protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<FocusGrabProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> FocusGrabProtocol {
        FocusGrabProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            grabs: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &focus_grab::HyperwmFocusGrabManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the grab.
    fn destroy_grab(&self, grab: &FocusGrab) {
        self.grabs.erase_if(|other| other.points_to(grab));
    }

    /// Handles create grab.
    fn on_create_grab(&self, p_mgr: &focus_grab::HyperwmFocusGrabManagerV1, id: u32) {
        let grab = make_unique_cyclic(|this| {
            FocusGrab::new(
                this,
                focus_grab::HyperwmFocusGrabV1::new(&p_mgr.client(), p_mgr.version(), id),
            )
        });
        let good = grab.good();
        self.grabs.push(grab);

        if !good {
            p_mgr.no_memory();
            let popped = self.grabs.pop();
            drop(popped);
        }
    }
}

impl IWaylandProtocol for FocusGrabProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = focus_grab::HyperwmFocusGrabManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_FOCUS_GRAB.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p| PROTO_FOCUS_GRAB.pin().on_manager_resource_destroy(p));
        resource.set_create_grab(|p_mgr, id| PROTO_FOCUS_GRAB.pin().on_create_grab(p_mgr, id));
    }
}

global!(
    /// The process-wide `FocusGrabProtocol` instance.
    pub static PROTO_FOCUS_GRAB: FocusGrabProtocol
);
