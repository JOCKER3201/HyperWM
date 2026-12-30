// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `VirtualPointerV1Resource` is built with `make_shared_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_VIRTUAL_POINTER`.
// - The axis arguments arrive as `wl_pointer_axis` newtypes; the range checks compare their raw values.

use hyperwm_protocols::wayland;
use hyperwm_protocols::wlr_virtual_pointer_unstable_v1 as virtual_pointer;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::SignalT;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::MonitorWp;
use crate::devices::i_pointer::{
    PointerAxisEvent, PointerButtonEvent, PointerHoldBeginEvent, PointerHoldEndEvent,
    PointerMotionAbsoluteEvent, PointerMotionEvent, PointerPinchBeginEvent, PointerPinchEndEvent,
    PointerPinchUpdateEvent, PointerSwipeBeginEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signals emitted by the virtual pointer v1 resource.
#[derive(Default)]
pub struct VirtualPointerV1ResourceEvents {
    pub destroy: SignalT<()>,
    pub move_: SignalT<PointerMotionEvent>,
    pub warp: SignalT<PointerMotionAbsoluteEvent>,
    pub button: SignalT<PointerButtonEvent>,
    pub axis: SignalT<PointerAxisEvent>,
    pub frame: SignalT<()>,
    pub swipe_begin: SignalT<PointerSwipeBeginEvent>,
    pub swipe_update: SignalT<PointerSwipeUpdateEvent>,
    pub swipe_end: SignalT<PointerSwipeEndEvent>,
    pub pinch_begin: SignalT<PointerPinchBeginEvent>,
    pub pinch_update: SignalT<PointerPinchUpdateEvent>,
    pub pinch_end: SignalT<PointerPinchEndEvent>,
    pub hold_begin: SignalT<PointerHoldBeginEvent>,
    pub hold_end: SignalT<PointerHoldEndEvent>,
}

/// The virtual pointer v1 resource.
pub struct VirtualPointerV1Resource {
    /// The signals this object emits.
    pub events: VirtualPointerV1ResourceEvents,
    /// The name.
    pub name: Mut<String>,
    /// The bound output.
    pub bound_output: Mut<MonitorWp>,
    /// The generated protocol resource.
    resource: Sp<virtual_pointer::ZwlrVirtualPointerV1>,
    /// The axis.
    axis: Mut<u32>,
    /// The axis events.
    axis_events: Mut<[PointerAxisEvent; 2]>,
    /// The axis event pending.
    axis_event_pending: Mut<[bool; 2]>,
}

impl Object for VirtualPointerV1Resource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(VirtualPointerV1Resource);

/// The highest axis the protocol accepts (`WL_POINTER_AXIS_HORIZONTAL_SCROLL`).
const MAX_AXIS: u32 = wayland::WlPointerAxis::HORIZONTAL_SCROLL.0;

impl VirtualPointerV1Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<VirtualPointerV1Resource>,
        resource: Sp<virtual_pointer::ZwlrVirtualPointerV1>,
        bound_output: MonitorWp,
    ) -> VirtualPointerV1Resource {
        let s = VirtualPointerV1Resource {
            events: VirtualPointerV1ResourceEvents::default(),
            name: Mut::new(String::new()),
            bound_output: Mut::new(bound_output),
            resource,
            axis: Mut::new(0),
            axis_events: Mut::new([PointerAxisEvent::default(); 2]),
            axis_event_pending: Mut::new([false, false]),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_VIRTUAL_POINTER.pin().destroy_resource(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_VIRTUAL_POINTER.pin().destroy_resource(&this);
        });

        let t = this.clone();
        s.resource.set_motion(move |_r, time_ms, dx, dy| {
            t.pin().events.move_.emit(PointerMotionEvent {
                time_ms,
                delta: Vector2D::new(dx.to_f64(), dy.to_f64()),
                unaccel: Vector2D::new(dx.to_f64(), dy.to_f64()),
                device: Sp::null(),
                ..Default::default()
            });
        });

        let t = this.clone();
        s.resource
            .set_motion_absolute(move |_r, time_ms, x, y, x_extent, y_extent| {
                if x_extent == 0 || y_extent == 0 {
                    return;
                }

                t.pin().events.warp.emit(PointerMotionAbsoluteEvent {
                    time_ms,
                    absolute: Vector2D::new(x as f64 / x_extent as f64, y as f64 / y_extent as f64),
                    ..Default::default()
                });
            });

        let t = this.clone();
        s.resource.set_button(move |_r, time_ms, button, state| {
            t.pin().events.button.emit(PointerButtonEvent {
                time_ms,
                button,
                state,
                ..Default::default()
            });
        });

        let t = this.clone();
        s.resource.set_axis(move |r, time_ms, axis, value| {
            let this = t.pin();
            if axis.0 > MAX_AXIS {
                r.error(
                    virtual_pointer::ZwlrVirtualPointerV1Error::INVALID_AXIS,
                    "Invalid axis",
                );
                return;
            }

            if axis.0 as usize > this.axis_events.borrow().len() {
                // this could silently happen if the protocol gets updated, in theory.
                crate::log!(
                    Err,
                    "FIXME: Axis is accepted by protocol, but not accepted by backend."
                );
                return;
            }

            this.axis.set(axis.0);
            let a = this.axis.get() as usize;
            this.axis_events.borrow_mut()[a] = PointerAxisEvent {
                time_ms,
                axis: wayland::WlPointerAxis(a as u32),
                delta: value.to_f64(),
                ..Default::default()
            };
            this.axis_event_pending.borrow_mut()[a] = true;
        });

        let t = this.clone();
        s.resource.set_frame(move |_r| {
            let this = t.pin();
            let len = this.axis_events.borrow().len();
            for i in 0..len {
                if !this.axis_event_pending.borrow()[i] {
                    continue;
                }
                let event = this.axis_events.borrow()[i];
                this.events.axis.emit(event);
                this.axis_event_pending.borrow_mut()[i] = false;
            }

            this.events.frame.emit(());
        });

        let t = this.clone();
        s.resource.set_axis_source(move |_r, source| {
            let this = t.pin();
            let a = this.axis.get() as usize;
            this.axis_events.borrow_mut()[a].source = source;
        });

        let t = this.clone();
        s.resource.set_axis_stop(move |r, time_ms, axis| {
            let this = t.pin();
            if axis.0 > MAX_AXIS {
                r.error(
                    virtual_pointer::ZwlrVirtualPointerV1Error::INVALID_AXIS,
                    "Invalid axis",
                );
                return;
            }

            if axis.0 as usize > this.axis_events.borrow().len() {
                crate::log!(
                    Err,
                    "FIXME: Axis is accepted by protocol, but not accepted by backend."
                );
                return;
            }

            this.axis.set(axis.0);
            let a = this.axis.get() as usize;
            {
                let mut events = this.axis_events.borrow_mut(); // leaf
                events[a].time_ms = time_ms;
                events[a].axis = wayland::WlPointerAxis(a as u32);
                events[a].delta = 0.0;
                events[a].delta_discrete = 0;
            }
            this.axis_event_pending.borrow_mut()[a] = true;
        });

        let t = this.clone();
        s.resource
            .set_axis_discrete(move |r, time_ms, axis, value, discrete| {
                let this = t.pin();
                if axis.0 > MAX_AXIS {
                    r.error(
                        virtual_pointer::ZwlrVirtualPointerV1Error::INVALID_AXIS,
                        "Invalid axis",
                    );
                    return;
                }

                if axis.0 as usize > this.axis_events.borrow().len() {
                    crate::log!(
                        Err,
                        "FIXME: Axis is accepted by protocol, but not accepted by backend."
                    );
                    return;
                }

                this.axis.set(axis.0);
                let a = this.axis.get() as usize;
                {
                    let mut events = this.axis_events.borrow_mut(); // leaf
                    events[a].time_ms = time_ms;
                    events[a].axis = wayland::WlPointerAxis(a as u32);
                    events[a].delta = value.to_f64();
                    events[a].delta_discrete = discrete.wrapping_mul(120);
                }
                this.axis_event_pending.borrow_mut()[a] = true;
            });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        Some(self.resource.client())
    }
}

/// The signals emitted by the virtual pointer protocol.
#[derive(Default)]
pub struct VirtualPointerProtocolEvents {
    pub new_pointer: SignalT<Sp<VirtualPointerV1Resource>>,
}

/// The virtual pointer protocol: its global and bound objects.
pub struct VirtualPointerProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: VirtualPointerProtocolEvents,
    /// The managers.
    managers: Mut<Vec<Sp<virtual_pointer::ZwlrVirtualPointerManagerV1>>>,
    /// The pointers.
    pointers: Mut<Vec<Sp<VirtualPointerV1Resource>>>,
}

impl Object for VirtualPointerProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(VirtualPointerProtocol: dyn IWaylandProtocol);

impl VirtualPointerProtocol {
    /// Creates the virtual pointer protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<VirtualPointerProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> VirtualPointerProtocol {
        VirtualPointerProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: VirtualPointerProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            pointers: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &virtual_pointer::ZwlrVirtualPointerManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource.
    fn destroy_resource(&self, pointer: &VirtualPointerV1Resource) {
        self.pointers.erase_if(|other| other.points_to(pointer));
    }

    /// Handles create pointer.
    fn on_create_pointer(
        &self,
        p_mgr: &virtual_pointer::ZwlrVirtualPointerManagerV1,
        _seat: Option<&Resource>,
        id: u32,
        output: MonitorWp,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            VirtualPointerV1Resource::new(
                this,
                virtual_pointer::ZwlrVirtualPointerV1::new(&client, p_mgr.version(), id),
                output,
            )
        });
        self.pointers.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            let popped = self.pointers.pop();
            drop(popped);
            return;
        }

        crate::log!(Debug, "New VPointer at id {}", id);

        self.events.new_pointer.emit(resource);
    }
}

impl IWaylandProtocol for VirtualPointerProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = virtual_pointer::ZwlrVirtualPointerManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_VIRTUAL_POINTER.pin().on_manager_resource_destroy(p));
        resource.set_destroy(|p| PROTO_VIRTUAL_POINTER.pin().on_manager_resource_destroy(p));

        resource.set_create_virtual_pointer(|p_mgr, seat, id| {
            PROTO_VIRTUAL_POINTER
                .pin()
                .on_create_pointer(p_mgr, seat, id, Wp::default())
        });
        resource.set_create_virtual_pointer_with_output(|p_mgr, seat, output, id| {
            if let Some(output) = output {
                let res = WlOutputResource::from_resource(output);
                if !res.valid() {
                    PROTO_VIRTUAL_POINTER
                        .pin()
                        .on_create_pointer(p_mgr, seat, id, Wp::default());
                    return;
                }

                let monitor = res.monitor.get();
                PROTO_VIRTUAL_POINTER
                    .pin()
                    .on_create_pointer(p_mgr, seat, id, monitor);
            } else {
                PROTO_VIRTUAL_POINTER
                    .pin()
                    .on_create_pointer(p_mgr, seat, id, Wp::default());
            }
        });
    }
}

global!(
    /// The process-wide `VirtualPointerProtocol` instance.
    pub static PROTO_VIRTUAL_POINTER: VirtualPointerProtocol
);
