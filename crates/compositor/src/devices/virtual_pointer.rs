// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// Each of the resource's events is re-emitted on the device's signal by a listener that goes through the device's `this` (a `Wp` cannot be projected to a field of an object under construction).

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::devices::i_hid::{HidBase, HidType, IHID};
use crate::devices::i_pointer::{
    IPointer, PointerBase, i_pointer_get_capabilities_base, i_pointer_get_type_base,
};
use crate::protocols::virtual_pointer::VirtualPointerV1Resource;

/// The listeners of the virtual pointer.
#[derive(Default)]
struct VirtualPointerListeners {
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

/// A pointer a client created through
/// wlr-virtual-pointer-unstable-v1.
pub struct VirtualPointer {
    hid: HidBase,
    pointer_base: PointerBase,
    pointer: Mut<Wp<VirtualPointerV1Resource>>,
    listeners: Mut<VirtualPointerListeners>,
}

impl Object for VirtualPointer {}

hyperwm_utils::impl_castable!(VirtualPointer: dyn IHID, dyn IPointer);

impl IHID for VirtualPointer {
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

impl IPointer for VirtualPointer {
    fn pointer_base(&self) -> &PointerBase {
        &self.pointer_base
    }

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool {
        true
    }

    /// The backend device.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IPointer> {
        Sp::null()
    }
}

/// Listens to an event of the resource and re-emits it on the device's pointer event.
macro_rules! forward {
    ($l:ident . $field:ident, $resource:ident, $this:ident, $event:ident) => {{
        let t = $this.clone();
        $l.$field = $resource.events.$event.listen(move |event| {
            t.pin()
                .pointer_base
                .pointer_events
                .$event
                .emit(event.clone());
        });
    }};
}

impl VirtualPointer {
    pub fn create(resource: Sp<VirtualPointerV1Resource>) -> Sp<VirtualPointer> {
        let p_pointer = make_shared_cyclic(|this| VirtualPointer::new(this, resource));

        p_pointer
            .pointer_base
            .self_
            .set(upcast!(p_pointer.downgrade(), dyn IPointer));

        p_pointer
    }

    fn new(this: &Wp<VirtualPointer>, resource: Sp<VirtualPointerV1Resource>) -> VirtualPointer {
        let s = VirtualPointer {
            hid: HidBase::default(),
            pointer_base: PointerBase::default(),
            pointer: Mut::new(resource.downgrade()),
            listeners: Mut::new(VirtualPointerListeners::default()),
        };

        if !resource.good() {
            return s;
        }

        let mut l = s.listeners.borrow_mut();

        let t = this.clone();
        l.destroy = resource.events.destroy.listen(move |_| {
            let this = t.pin();
            this.pointer.reset();
            this.hid.events.destroy.emit(());
        });

        let t = this.clone();
        l.motion = resource.events.move_.listen(move |event| {
            let this = t.pin();
            let mut event = event.clone();
            event.device = this.pointer_base.self_.lock();
            this.pointer_base.pointer_events.motion.emit(event);
        });

        let t = this.clone();
        l.motion_absolute = resource.events.warp.listen(move |event| {
            let this = t.pin();
            // we need to unpack the event and add our device here because it's required to calculate the position correctly
            let mut event = event.clone();
            event.device = upcast!(this.pointer_base.self_.lock(), dyn IHID);
            this.pointer_base.pointer_events.motion_absolute.emit(event);
        });

        forward!(l.button, resource, this, button);
        forward!(l.axis, resource, this, axis);
        forward!(l.frame, resource, this, frame);
        forward!(l.swipe_begin, resource, this, swipe_begin);
        forward!(l.swipe_end, resource, this, swipe_end);
        forward!(l.swipe_update, resource, this, swipe_update);
        forward!(l.pinch_begin, resource, this, pinch_begin);
        forward!(l.pinch_end, resource, this, pinch_end);
        forward!(l.pinch_update, resource, this, pinch_update);
        forward!(l.hold_begin, resource, this, hold_begin);
        forward!(l.hold_end, resource, this, hold_end);

        drop(l);

        let bound_output = resource.bound_output.get();
        s.pointer_base
            .bound_output
            .set(match bound_output.try_pin() {
                Some(monitor) => monitor.name.get(),
                None => String::new(),
            });

        s.hid.device_name.set(resource.name.get());

        s
    }
}
