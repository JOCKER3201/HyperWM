// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// Whether the device has a size comes from `libinput_device_get_size(..).is_some()` (hypertk-libinput returns the size as an option).

use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::devices::i_hid::{HidBase, HidType, IHID};
use crate::devices::i_pointer::{
    IPointer, PointerAxisEvent, PointerBase, PointerButtonEvent, PointerHoldBeginEvent,
    PointerHoldEndEvent, PointerMotionAbsoluteEvent, PointerMotionEvent, PointerPinchBeginEvent,
    PointerPinchEndEvent, PointerPinchUpdateEvent, PointerSwipeBeginEvent, PointerSwipeEndEvent,
    PointerSwipeUpdateEvent, i_pointer_get_capabilities_base, i_pointer_get_type_base,
};

/// The listeners of the mouse.
#[derive(Default)]
struct MouseListeners {
    destroy: ListenerHandle,

    motion: ListenerHandle,
    motion_absolute: ListenerHandle,
    button: ListenerHandle,
    axis: ListenerHandle,
    frame: ListenerHandle,

    swipe_begin: ListenerHandle,
    swipe_end: ListenerHandle,
    swipe_update: ListenerHandle,

    pinch_begin: ListenerHandle,
    pinch_end: ListenerHandle,
    pinch_update: ListenerHandle,

    hold_begin: ListenerHandle,
    hold_end: ListenerHandle,
}

/// A pointer of the backend.
pub struct Mouse {
    hid: HidBase,
    pointer: PointerBase,
    mouse: Mut<Wp<dyn hyperwm_backend::input::input::IPointer>>,
    listeners: Mut<MouseListeners>,
}

impl Object for Mouse {}

hyperwm_utils::impl_castable!(Mouse: dyn IHID, dyn IPointer);

impl IHID for Mouse {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        i_pointer_get_capabilities_base(self)
    }

    fn get_type(&self) -> HidType {
        i_pointer_get_type_base(self)
    }
}

impl IPointer for Mouse {
    fn pointer_base(&self) -> &PointerBase {
        &self.pointer
    }

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool {
        false
    }

    /// The backend device.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IPointer> {
        self.mouse.lock()
    }
}

impl Mouse {
    pub fn create(mouse: Sp<dyn hyperwm_backend::input::input::IPointer>) -> Sp<Mouse> {
        let p_mouse = make_shared_cyclic(|this| Mouse::new(this, mouse));

        p_mouse
            .pointer
            .self_
            .set(upcast!(p_mouse.downgrade(), dyn IPointer));

        p_mouse
    }

    /// The device as a shared `IPointer`.
    fn self_pointer(&self) -> Sp<dyn IPointer> {
        self.pointer.self_.lock()
    }

    fn new(this: &Wp<Mouse>, mouse_: Sp<dyn hyperwm_backend::input::input::IPointer>) -> Mouse {
        let s = Mouse {
            hid: HidBase::default(),
            pointer: PointerBase::default(),
            mouse: Mut::new(mouse_.downgrade()),
            listeners: Mut::new(MouseListeners::default()),
        };

        let mouse = s.mouse.lock();
        if mouse.is_null() {
            return s;
        }

        let handle = mouse.get_libinput_handle();
        if handle.valid() {
            use hypertk_libinput::libinput::{
                LibinputDeviceCapability, libinput_device_get_size, libinput_device_has_capability,
            };
            s.pointer.is_touchpad.set(
                libinput_device_has_capability(&handle, LibinputDeviceCapability::Pointer) != 0
                    && libinput_device_get_size(&handle).is_some(),
            );
        }

        let events = &mouse.pointer_base().events;
        let mut l = s.listeners.borrow_mut();

        let t = this.clone();
        l.destroy = events.destroy.listen(move |_| {
            let this = t.pin();
            this.mouse.reset();
            this.hid.events.destroy.emit(());
        });

        let t = this.clone();
        l.motion = events.move_.listen(move |event| {
            let this = t.pin();
            this.pointer.pointer_events.motion.emit(PointerMotionEvent {
                time_ms: event.time_ms,
                delta: event.delta,
                unaccel: event.unaccel,
                mouse: true,
                device: this.self_pointer(),
            });
        });

        let t = this.clone();
        l.motion_absolute = events.warp.listen(move |event| {
            let this = t.pin();
            this.pointer
                .pointer_events
                .motion_absolute
                .emit(PointerMotionAbsoluteEvent {
                    time_ms: event.time_ms,
                    absolute: event.absolute,
                    device: upcast!(this.self_pointer(), dyn IHID),
                    output: event.output.clone(),
                    mouse: true,
                });
        });

        let t = this.clone();
        l.button = events.button.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .button
                .emit(PointerButtonEvent {
                    time_ms: event.time_ms,
                    button: event.button,
                    state: if event.pressed {
                        wayland::WlPointerButtonState::PRESSED
                    } else {
                        wayland::WlPointerButtonState::RELEASED
                    },
                    mouse: true,
                });
        });

        let t = this.clone();
        l.axis = events.axis.listen(move |event| {
            t.pin().pointer.pointer_events.axis.emit(PointerAxisEvent {
                time_ms: event.time_ms,
                source: wayland::WlPointerAxisSource(event.source as u32),
                axis: wayland::WlPointerAxis(event.axis as u32),
                relative_direction: wayland::WlPointerAxisRelativeDirection(event.direction as u32),
                delta: event.delta,
                // the backend's `discrete` is a double that is truncated to an i32
                delta_discrete: event.discrete as i32,
                mouse: true,
            });
        });

        let t = this.clone();
        l.frame = events.frame.listen(move |_| {
            t.pin().pointer.pointer_events.frame.emit(());
        });

        let t = this.clone();
        l.swipe_begin = events.swipe_begin.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .swipe_begin
                .emit(PointerSwipeBeginEvent {
                    time_ms: event.time_ms,
                    fingers: event.fingers,
                });
        });

        let t = this.clone();
        l.swipe_end = events.swipe_end.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .swipe_end
                .emit(PointerSwipeEndEvent {
                    time_ms: event.time_ms,
                    cancelled: event.cancelled,
                });
        });

        let t = this.clone();
        l.swipe_update = events.swipe_update.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .swipe_update
                .emit(PointerSwipeUpdateEvent {
                    time_ms: event.time_ms,
                    fingers: event.fingers,
                    delta: event.delta,
                });
        });

        let t = this.clone();
        l.pinch_begin = events.pinch_begin.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .pinch_begin
                .emit(PointerPinchBeginEvent {
                    time_ms: event.time_ms,
                    fingers: event.fingers,
                });
        });

        let t = this.clone();
        l.pinch_end = events.pinch_end.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .pinch_end
                .emit(PointerPinchEndEvent {
                    time_ms: event.time_ms,
                    cancelled: event.cancelled,
                });
        });

        let t = this.clone();
        l.pinch_update = events.pinch_update.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .pinch_update
                .emit(PointerPinchUpdateEvent {
                    time_ms: event.time_ms,
                    fingers: event.fingers,
                    delta: event.delta,
                    scale: event.scale,
                    rotation: event.rotation,
                });
        });

        let t = this.clone();
        l.hold_begin = events.hold_begin.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .hold_begin
                .emit(PointerHoldBeginEvent {
                    time_ms: event.time_ms,
                    fingers: event.fingers,
                });
        });

        let t = this.clone();
        l.hold_end = events.hold_end.listen(move |event| {
            t.pin()
                .pointer
                .pointer_events
                .hold_end
                .emit(PointerHoldEndEvent {
                    time_ms: event.time_ms,
                    cancelled: event.cancelled,
                });
        });

        drop(l);

        s.hid.device_name.set(mouse.get_name());

        s
    }
}
