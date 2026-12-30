// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The event structs are module-level `Touch*Event` types.
// The data members of the base live in `TouchBase` (docs/CONVENTIONS.md, section 6).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Sp, Wp};
use hyperwm_utils::signal::SignalT;

use crate::devices::i_hid::{HidCapabilityType, HidType, IHID};

/// The touch interface.
///
/// Implementors also implement [`IHID`]: `get_capabilities` and `get_type`
/// with [`i_touch_get_capabilities_base`] and [`i_touch_get_type_base`].
pub trait ITouch: IHID {
    /// The embedded data members of `ITouch`.
    fn touch_base(&self) -> &TouchBase;

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool;

    /// The backend touch device.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::ITouch>;
}

/// The capabilities of a touch device.
pub fn i_touch_get_capabilities_base(_this: &(impl ITouch + ?Sized)) -> u32 {
    HidCapabilityType::Touch as u32
}

/// The HID type of a touch device.
pub fn i_touch_get_type_base(_this: &(impl ITouch + ?Sized)) -> HidType {
    HidType::Touch
}

/// The touch events.
#[derive(Default)]
pub struct TouchEvents {
    pub down: SignalT<TouchDownEvent>,
    pub up: SignalT<TouchUpEvent>,
    pub motion: SignalT<TouchMotionEvent>,
    pub cancel: SignalT<TouchCancelEvent>,
    pub frame: SignalT<()>,
}

/// The data members of `ITouch`.
#[derive(Default)]
pub struct TouchBase {
    pub touch_events: TouchEvents,
    pub bound_output: Mut<String>,
    pub self_: Mut<Wp<dyn ITouch>>,
}

/// The touch down event.
#[derive(Clone, Default)]
pub struct TouchDownEvent {
    pub time_ms: u32,
    pub touch_id: i32,
    pub pos: Vector2D,
    pub device: Sp<dyn ITouch>,
}

/// The touch up event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TouchUpEvent {
    pub time_ms: u32,
    pub touch_id: i32,
}

/// The touch motion event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchMotionEvent {
    pub time_ms: u32,
    pub touch_id: i32,
    pub pos: Vector2D,
}

/// The touch cancel event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TouchCancelEvent {
    pub time_ms: u32,
    pub touch_id: i32,
}
