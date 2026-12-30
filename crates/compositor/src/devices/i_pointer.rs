// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The event structs are module-level `Pointer*Event` types.
// The data members of the base live in `PointerBase` (docs/CONVENTIONS.md, section 6).

use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Sp, Wp};
use hyperwm_utils::signal::SignalT;

use crate::devices::i_hid::{HidCapabilityType, HidType, IHID};

/// The interface of a pointer.
///
/// Implementors also implement [`IHID`]: `get_capabilities` and `get_type`
/// with [`i_pointer_get_capabilities_base`] and [`i_pointer_get_type_base`].
pub trait IPointer: IHID {
    /// The embedded data members of `IPointer`.
    fn pointer_base(&self) -> &PointerBase;

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool;

    /// The backend pointer.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IPointer>;
}

/// The capabilities of a pointer.
pub fn i_pointer_get_capabilities_base(_this: &(impl IPointer + ?Sized)) -> u32 {
    HidCapabilityType::Pointer as u32
}

/// The HID type of a pointer.
pub fn i_pointer_get_type_base(_this: &(impl IPointer + ?Sized)) -> HidType {
    HidType::Pointer
}

/// The pointer events.
#[derive(Default)]
pub struct PointerEvents {
    pub motion: SignalT<PointerMotionEvent>,
    pub motion_absolute: SignalT<PointerMotionAbsoluteEvent>,
    pub button: SignalT<PointerButtonEvent>,
    pub axis: SignalT<PointerAxisEvent>,
    pub frame: SignalT<()>,
    pub swipe_begin: SignalT<PointerSwipeBeginEvent>,
    pub swipe_end: SignalT<PointerSwipeEndEvent>,
    pub swipe_update: SignalT<PointerSwipeUpdateEvent>,
    pub pinch_begin: SignalT<PointerPinchBeginEvent>,
    pub pinch_end: SignalT<PointerPinchEndEvent>,
    pub pinch_update: SignalT<PointerPinchUpdateEvent>,
    pub hold_begin: SignalT<PointerHoldBeginEvent>,
    pub hold_end: SignalT<PointerHoldEndEvent>,
}

/// The data members of `IPointer`.
#[derive(Default)]
pub struct PointerBase {
    pub pointer_events: PointerEvents,
    /// Whether the pointer is connected to the cursor.
    pub connected: Mut<bool>,
    pub bound_output: Mut<String>,
    /// Whether to invert the horizontal movement.
    pub flip_x: Mut<bool>,
    /// Whether to invert the vertical movement.
    pub flip_y: Mut<bool>,
    pub is_touchpad: Mut<bool>,
    pub scroll_factor: Mut<Option<f32>>,
    pub self_: Mut<Wp<dyn IPointer>>,
}

/// The pointer motion absolute event.
#[derive(Clone, Default)]
pub struct PointerMotionAbsoluteEvent {
    pub time_ms: u32,
    /// 0.0 - 1.0
    pub absolute: Vector2D,
    pub device: Sp<dyn IHID>,
    pub output: Wp<dyn hyperwm_backend::output::output::IOutput>,
    pub mouse: bool,
}

/// The pointer motion event.
#[derive(Clone, Default)]
pub struct PointerMotionEvent {
    pub time_ms: u32,
    pub delta: Vector2D,
    pub unaccel: Vector2D,
    pub mouse: bool,
    pub device: Sp<dyn IPointer>,
}

/// The pointer button event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerButtonEvent {
    pub time_ms: u32,
    pub button: u32,
    pub state: wayland::WlPointerButtonState,
    pub mouse: bool,
}

impl Default for PointerButtonEvent {
    fn default() -> Self {
        PointerButtonEvent {
            time_ms: 0,
            button: 0,
            state: wayland::WlPointerButtonState::PRESSED,
            mouse: false,
        }
    }
}

/// The pointer axis event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerAxisEvent {
    pub time_ms: u32,
    pub source: wayland::WlPointerAxisSource,
    pub axis: wayland::WlPointerAxis,
    pub relative_direction: wayland::WlPointerAxisRelativeDirection,
    pub delta: f64,
    pub delta_discrete: i32,
    pub mouse: bool,
}

impl Default for PointerAxisEvent {
    fn default() -> Self {
        PointerAxisEvent {
            time_ms: 0,
            source: wayland::WlPointerAxisSource::WHEEL,
            axis: wayland::WlPointerAxis::VERTICAL_SCROLL,
            relative_direction: wayland::WlPointerAxisRelativeDirection::IDENTICAL,
            delta: 0.0,
            delta_discrete: 0,
            mouse: false,
        }
    }
}

/// The pointer swipe begin event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerSwipeBeginEvent {
    pub time_ms: u32,
    pub fingers: u32,
}

/// The pointer swipe update event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerSwipeUpdateEvent {
    pub time_ms: u32,
    pub fingers: u32,
    pub delta: Vector2D,
}

/// The pointer swipe end event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerSwipeEndEvent {
    pub time_ms: u32,
    pub cancelled: bool,
}

/// The pointer pinch begin event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerPinchBeginEvent {
    pub time_ms: u32,
    pub fingers: u32,
}

/// The pointer pinch update event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerPinchUpdateEvent {
    pub time_ms: u32,
    pub fingers: u32,
    pub delta: Vector2D,
    pub scale: f64,
    pub rotation: f64,
}

impl Default for PointerPinchUpdateEvent {
    fn default() -> Self {
        PointerPinchUpdateEvent {
            time_ms: 0,
            fingers: 0,
            delta: Vector2D::default(),
            scale: 1.0,
            rotation: 0.0,
        }
    }
}

/// The pointer pinch end event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerPinchEndEvent {
    pub time_ms: u32,
    pub cancelled: bool,
}

/// The pointer hold begin event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerHoldBeginEvent {
    pub time_ms: u32,
    pub fingers: u32,
}

/// The pointer hold end event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerHoldEndEvent {
    pub time_ms: u32,
    pub cancelled: bool,
}
