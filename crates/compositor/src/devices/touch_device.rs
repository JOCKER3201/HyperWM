// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::devices::i_hid::{HidBase, HidType, IHID};
use crate::devices::i_touch::{
    ITouch, TouchBase, TouchCancelEvent, TouchDownEvent, TouchMotionEvent, TouchUpEvent,
    i_touch_get_capabilities_base, i_touch_get_type_base,
};

/// The listeners of the touch device.
#[derive(Default)]
struct TouchDeviceListeners {
    destroy: ListenerHandle,
    down: ListenerHandle,
    up: ListenerHandle,
    motion: ListenerHandle,
    cancel: ListenerHandle,
    frame: ListenerHandle,
}

/// A touch device of the backend.
pub struct TouchDevice {
    hid: HidBase,
    touch_base: TouchBase,
    touch: Mut<Wp<dyn hyperwm_backend::input::input::ITouch>>,
    listeners: Mut<TouchDeviceListeners>,
}

impl Object for TouchDevice {}

hyperwm_utils::impl_castable!(TouchDevice: dyn IHID, dyn ITouch);

impl IHID for TouchDevice {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        i_touch_get_capabilities_base(self)
    }

    fn get_type(&self) -> HidType {
        i_touch_get_type_base(self)
    }
}

impl ITouch for TouchDevice {
    fn touch_base(&self) -> &TouchBase {
        &self.touch_base
    }

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool {
        false
    }

    /// The backend device.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::ITouch> {
        self.touch.lock()
    }
}

impl TouchDevice {
    pub fn create(touch: Sp<dyn hyperwm_backend::input::input::ITouch>) -> Sp<TouchDevice> {
        let p_touch = make_shared_cyclic(|this| TouchDevice::new(this, touch));

        p_touch
            .touch_base
            .self_
            .set(upcast!(p_touch.downgrade(), dyn ITouch));

        p_touch
    }

    fn new(
        this: &Wp<TouchDevice>,
        touch_: Sp<dyn hyperwm_backend::input::input::ITouch>,
    ) -> TouchDevice {
        let s = TouchDevice {
            hid: HidBase::default(),
            touch_base: TouchBase::default(),
            touch: Mut::new(touch_.downgrade()),
            listeners: Mut::new(TouchDeviceListeners::default()),
        };

        let touch = s.touch.lock();
        if touch.is_null() {
            return s;
        }

        let events = &touch.touch_base().events;
        let mut l = s.listeners.borrow_mut();

        let t = this.clone();
        l.destroy = events.destroy.listen(move |_| {
            let this = t.pin();
            this.hid.events.destroy.emit(());
            this.touch.reset();
        });

        let t = this.clone();
        l.down = events.down.listen(move |event| {
            let this = t.pin();
            this.touch_base.touch_events.down.emit(TouchDownEvent {
                time_ms: event.time_ms,
                touch_id: event.touch_id,
                pos: event.pos,
                device: this.touch_base.self_.lock(),
            });
        });

        let t = this.clone();
        l.up = events.up.listen(move |event| {
            t.pin().touch_base.touch_events.up.emit(TouchUpEvent {
                time_ms: event.time_ms,
                touch_id: event.touch_id,
            });
        });

        let t = this.clone();
        l.motion = events.move_.listen(move |event| {
            t.pin()
                .touch_base
                .touch_events
                .motion
                .emit(TouchMotionEvent {
                    time_ms: event.time_ms,
                    touch_id: event.touch_id,
                    pos: event.pos,
                });
        });

        let t = this.clone();
        l.cancel = events.cancel.listen(move |event| {
            t.pin()
                .touch_base
                .touch_events
                .cancel
                .emit(TouchCancelEvent {
                    time_ms: event.time_ms,
                    touch_id: event.touch_id,
                });
        });

        let t = this.clone();
        l.frame = events.frame.listen(move |_| {
            t.pin().touch_base.touch_events.frame.emit(());
        });

        drop(l);

        s.hid.device_name.set(touch.get_name());

        s
    }
}
