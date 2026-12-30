// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - The gesture objects are built with `make_unique_cyclic` because their handlers capture the object; the protocol's handlers use `PROTO_POINTER_GESTURES`.
// - `on_gesture_destroy_swipe`, `_pinch` and `_hold` remove one kind of gesture each.
// - The `cancelled` argument of the end events is a protocol `int`: `bool` converts to 0 or 1.

use hyperwm_protocols::pointer_gestures_unstable_v1 as pointer_gestures;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Fixed, Interface, Resource};

use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::seat::WlSeatResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The pointer gesture swipe.
pub struct PointerGestureSwipe {
    resource: Sp<pointer_gestures::ZwpPointerGestureSwipeV1>,
}

impl Object for PointerGestureSwipe {}
hyperwm_utils::impl_castable!(PointerGestureSwipe);

impl PointerGestureSwipe {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PointerGestureSwipe>,
        resource: Sp<pointer_gestures::ZwpPointerGestureSwipeV1>,
    ) -> PointerGestureSwipe {
        let s = PointerGestureSwipe { resource };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_POINTER_GESTURES.pin().on_gesture_destroy_swipe(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_POINTER_GESTURES.pin().on_gesture_destroy_swipe(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The pointer gesture pinch.
pub struct PointerGesturePinch {
    resource: Sp<pointer_gestures::ZwpPointerGesturePinchV1>,
}

impl Object for PointerGesturePinch {}
hyperwm_utils::impl_castable!(PointerGesturePinch);

impl PointerGesturePinch {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PointerGesturePinch>,
        resource: Sp<pointer_gestures::ZwpPointerGesturePinchV1>,
    ) -> PointerGesturePinch {
        let s = PointerGesturePinch { resource };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_POINTER_GESTURES.pin().on_gesture_destroy_pinch(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_POINTER_GESTURES.pin().on_gesture_destroy_pinch(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The pointer gesture hold.
pub struct PointerGestureHold {
    resource: Sp<pointer_gestures::ZwpPointerGestureHoldV1>,
}

impl Object for PointerGestureHold {}
hyperwm_utils::impl_castable!(PointerGestureHold);

impl PointerGestureHold {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PointerGestureHold>,
        resource: Sp<pointer_gestures::ZwpPointerGestureHoldV1>,
    ) -> PointerGestureHold {
        let s = PointerGestureHold { resource };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_POINTER_GESTURES.pin().on_gesture_destroy_hold(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_POINTER_GESTURES.pin().on_gesture_destroy_hold(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The focused pointer's seat resource and client (the seat manager's pointer focus resource), or `None` when nothing has the pointer focus.
fn pointer_focus_resource() -> Option<(Sp<WlSeatResource>, Option<Client>)> {
    let focus = G_SEAT_MANAGER
        .pin()
        .state
        .borrow()
        .pointer_focus_resource
        .lock();
    if !focus.valid() {
        return None;
    }
    let client = focus.client();
    Some((focus, client))
}

/// Returns the pointer focus surface.
fn pointer_focus_surface() -> Sp<hyperwm_protocols::wayland::WlSurface> {
    let focus = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.clone();
    focus.pin().get_resource()
}

/// The pointer gestures protocol: its global and bound objects.
pub struct PointerGesturesProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<pointer_gestures::ZwpPointerGesturesV1>>>,
    /// The swipes.
    swipes: Mut<Vec<Up<PointerGestureSwipe>>>,
    /// The pinches.
    pinches: Mut<Vec<Up<PointerGesturePinch>>>,
    /// The holds.
    holds: Mut<Vec<Up<PointerGestureHold>>>,
}

impl Object for PointerGesturesProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(PointerGesturesProtocol: dyn IWaylandProtocol);

impl PointerGesturesProtocol {
    /// Creates the pointer gestures protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<PointerGesturesProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> PointerGesturesProtocol {
        PointerGesturesProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            swipes: Mut::new(Vec::new()),
            pinches: Mut::new(Vec::new()),
            holds: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &pointer_gestures::ZwpPointerGesturesV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Handles gesture destroy swipe.
    fn on_gesture_destroy_swipe(&self, gesture: &PointerGestureSwipe) {
        self.swipes.erase_if(|other| other.points_to(gesture));
    }

    /// Handles gesture destroy pinch.
    fn on_gesture_destroy_pinch(&self, gesture: &PointerGesturePinch) {
        self.pinches.erase_if(|other| other.points_to(gesture));
    }

    /// Handles gesture destroy hold.
    fn on_gesture_destroy_hold(&self, gesture: &PointerGestureHold) {
        self.holds.erase_if(|other| other.points_to(gesture));
    }

    /// Handles get pinch gesture.
    fn on_get_pinch_gesture(
        &self,
        p_mgr: &pointer_gestures::ZwpPointerGesturesV1,
        id: u32,
        _pointer: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = make_unique_cyclic(|this| {
            PointerGesturePinch::new(
                this,
                pointer_gestures::ZwpPointerGesturePinchV1::new(&client, p_mgr.version(), id),
            )
        });
        let good = resource.good();
        self.pinches.push(resource);

        if !good {
            p_mgr.no_memory();
            crate::log!(Err, "Couldn't create gesture");
        }
    }

    /// Handles get swipe gesture.
    fn on_get_swipe_gesture(
        &self,
        p_mgr: &pointer_gestures::ZwpPointerGesturesV1,
        id: u32,
        _pointer: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = make_unique_cyclic(|this| {
            PointerGestureSwipe::new(
                this,
                pointer_gestures::ZwpPointerGestureSwipeV1::new(&client, p_mgr.version(), id),
            )
        });
        let good = resource.good();
        self.swipes.push(resource);

        if !good {
            p_mgr.no_memory();
            crate::log!(Err, "Couldn't create gesture");
        }
    }

    /// Handles get hold gesture.
    fn on_get_hold_gesture(
        &self,
        p_mgr: &pointer_gestures::ZwpPointerGesturesV1,
        id: u32,
        _pointer: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = make_unique_cyclic(|this| {
            PointerGestureHold::new(
                this,
                pointer_gestures::ZwpPointerGestureHoldV1::new(&client, p_mgr.version(), id),
            )
        });
        let good = resource.good();
        self.holds.push(resource);

        if !good {
            p_mgr.no_memory();
            crate::log!(Err, "Couldn't create gesture");
        }
    }

    /// The swipe resources (a snapshot).
    fn swipe_resources(&self) -> Vec<Sp<pointer_gestures::ZwpPointerGestureSwipeV1>> {
        self.swipes
            .borrow()
            .iter()
            .map(|sw| sw.resource.clone())
            .collect()
    }

    /// The pinch resources (a snapshot).
    fn pinch_resources(&self) -> Vec<Sp<pointer_gestures::ZwpPointerGesturePinchV1>> {
        self.pinches
            .borrow()
            .iter()
            .map(|sw| sw.resource.clone())
            .collect()
    }

    /// The hold resources (a snapshot).
    fn hold_resources(&self) -> Vec<Sp<pointer_gestures::ZwpPointerGestureHoldV1>> {
        self.holds
            .borrow()
            .iter()
            .map(|sw| sw.resource.clone())
            .collect()
    }

    /// Handles swipe begin.
    pub fn swipe_begin(&self, time_ms: u32, fingers: u32) {
        let Some((focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        let serial = G_SEAT_MANAGER.pin().next_serial(focus, false);

        for sw in self.swipe_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_begin(serial, time_ms, &pointer_focus_surface(), fingers);
        }
    }

    /// Handles swipe update.
    pub fn swipe_update(&self, time_ms: u32, delta: Vector2D) {
        let Some((_focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        for sw in self.swipe_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_update(time_ms, Fixed::from_f64(delta.x), Fixed::from_f64(delta.y));
        }
    }

    /// Handles swipe end.
    pub fn swipe_end(&self, time_ms: u32, cancelled: bool) {
        let Some((focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        let serial = G_SEAT_MANAGER.pin().next_serial(focus, false);

        for sw in self.swipe_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_end(serial, time_ms, cancelled as i32);
        }
    }

    /// Handles pinch begin.
    pub fn pinch_begin(&self, time_ms: u32, fingers: u32) {
        let Some((focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        let serial = G_SEAT_MANAGER.pin().next_serial(focus, false);

        for sw in self.pinch_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_begin(serial, time_ms, &pointer_focus_surface(), fingers);
        }
    }

    /// Handles pinch update.
    pub fn pinch_update(&self, time_ms: u32, delta: Vector2D, scale: f64, rotation: f64) {
        let Some((_focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        for sw in self.pinch_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_update(
                time_ms,
                Fixed::from_f64(delta.x),
                Fixed::from_f64(delta.y),
                Fixed::from_f64(scale),
                Fixed::from_f64(rotation),
            );
        }
    }

    /// Handles pinch end.
    pub fn pinch_end(&self, time_ms: u32, cancelled: bool) {
        let Some((focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        let serial = G_SEAT_MANAGER.pin().next_serial(focus, false);

        for sw in self.pinch_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_end(serial, time_ms, cancelled as i32);
        }
    }

    /// Handles hold begin.
    pub fn hold_begin(&self, time_ms: u32, fingers: u32) {
        let Some((focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        let serial = G_SEAT_MANAGER.pin().next_serial(focus, false);

        for sw in self.hold_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_begin(serial, time_ms, &pointer_focus_surface(), fingers);
        }
    }

    /// Handles hold end.
    pub fn hold_end(&self, time_ms: u32, cancelled: bool) {
        let Some((focus, focusedclient)) = pointer_focus_resource() else {
            return;
        };

        let serial = G_SEAT_MANAGER.pin().next_serial(focus, false);

        for sw in self.hold_resources() {
            if Some(sw.client()) != focusedclient {
                continue;
            }

            sw.send_end(serial, time_ms, cancelled as i32);
        }
    }
}

impl IWaylandProtocol for PointerGesturesProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = pointer_gestures::ZwpPointerGesturesV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_POINTER_GESTURES.pin().on_manager_resource_destroy(p));
        resource.set_release(|p_mgr| {
            PROTO_POINTER_GESTURES
                .pin()
                .on_manager_resource_destroy(p_mgr)
        });

        resource.set_get_hold_gesture(|p_mgr, id, pointer| {
            PROTO_POINTER_GESTURES
                .pin()
                .on_get_hold_gesture(p_mgr, id, pointer)
        });
        resource.set_get_pinch_gesture(|p_mgr, id, pointer| {
            PROTO_POINTER_GESTURES
                .pin()
                .on_get_pinch_gesture(p_mgr, id, pointer)
        });
        resource.set_get_swipe_gesture(|p_mgr, id, pointer| {
            PROTO_POINTER_GESTURES
                .pin()
                .on_get_swipe_gesture(p_mgr, id, pointer)
        });
    }
}

global!(
    /// The process-wide `PointerGesturesProtocol` instance.
    pub static PROTO_POINTER_GESTURES: PointerGesturesProtocol
);
