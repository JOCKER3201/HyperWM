// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Each device class is a trait plus a `*Base` struct with its data members and
// events (docs/CONVENTIONS.md, section 6).
// The libinput device is `Sp<hypertk_libinput::evdev::EvdevDevice>` (null when
// none), the tablet tool is `Sp<LibinputTabletTool>`.
// Nested event structs live at module level with the device prefix (the pointer
// move event is `PointerMoveEvent`).
// `get_name()` returns an owned `String`; the flag enums are `u32` constants.

//! Input devices: keyboards, pointers, touch, switches, tablets, tablet
//! tools and pads.

use hypertk_libinput::evdev::EvdevDevice;
use hypertk_libinput::libinput_private::LibinputTabletTool;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Mut, Sp, Wp};
use hyperwm_utils::signal::SignalT;

use crate::output::output::IOutput;

// ---------------------------------------------------------------- keyboard

/// The key event of the keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyboardKeyEvent {
    pub time_ms: u32,
    pub key: u32,
    pub pressed: bool,
}

/// The modifiers event of the keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyboardModifiersEvent {
    pub depressed: u32,
    pub latched: u32,
    pub locked: u32,
    pub group: u32,
}

/// The events of the keyboard.
#[derive(Default)]
pub struct KeyboardEvents {
    pub destroy: SignalT<()>,
    pub key: SignalT<KeyboardKeyEvent>,
    pub modifiers: SignalT<KeyboardModifiersEvent>,
}

/// The data members of `IKeyboard`.
#[derive(Default)]
pub struct KeyboardBase {
    pub events: KeyboardEvents,
}

/// `the IKeyboard destructor()`: emits `destroy`.
pub fn keyboard_base_destructor(base: &KeyboardBase) {
    base.events.destroy.emit(());
}

/// The keyboard interface.
pub trait IKeyboard: Castable {
    fn keyboard_base(&self) -> &KeyboardBase;

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        i_keyboard_get_libinput_handle_base(self)
    }

    fn get_name(&self) -> String;

    fn update_leds(&self, leds: u32) {
        i_keyboard_update_leds_base(self, leds)
    }
}

pub fn i_keyboard_get_libinput_handle_base(_this: &(impl IKeyboard + ?Sized)) -> Sp<EvdevDevice> {
    Sp::null()
}

pub fn i_keyboard_update_leds_base(_this: &(impl IKeyboard + ?Sized), _leds: u32) {
    // empty
}

// ---------------------------------------------------------------- pointer

/// The pointer axis of the pointer.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerAxis {
    #[default]
    Vertical = 0,
    Horizontal,
}

/// The pointer axis source of the pointer.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerAxisSource {
    #[default]
    Wheel = 0,
    Finger,
    Continuous,
    Tilt,
}

/// The pointer axis relative direction of the pointer.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerAxisRelativeDirection {
    #[default]
    Identical = 0,
    Inverted,
}

/// The move event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerMoveEvent {
    pub time_ms: u32,
    pub delta: Vector2D,
    pub unaccel: Vector2D,
}

/// The warp event of the pointer.
#[derive(Clone, Default)]
pub struct PointerWarpEvent {
    pub time_ms: u32,
    pub absolute: Vector2D,
    /// absolute is local to this output when present
    pub output: Wp<dyn IOutput>,
}

/// The button event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerButtonEvent {
    pub time_ms: u32,
    pub button: u32,
    pub pressed: bool,
}

/// The axis event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerAxisEvent {
    pub time_ms: u32,
    pub axis: PointerAxis,
    pub source: PointerAxisSource,
    pub direction: PointerAxisRelativeDirection,
    pub delta: f64,
    pub discrete: f64,
}

/// The swipe begin event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerSwipeBeginEvent {
    pub time_ms: u32,
    pub fingers: u32,
}

/// The swipe update event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointerSwipeUpdateEvent {
    pub time_ms: u32,
    pub fingers: u32,
    pub delta: Vector2D,
}

/// The swipe end event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerSwipeEndEvent {
    pub time_ms: u32,
    pub cancelled: bool,
}

/// The pinch begin event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerPinchBeginEvent {
    pub time_ms: u32,
    pub fingers: u32,
}

/// The pinch update event of the pointer.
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
        Self {
            time_ms: 0,
            fingers: 0,
            delta: Vector2D::default(),
            scale: 1.0,
            rotation: 0.0,
        }
    }
}

/// The pinch end event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerPinchEndEvent {
    pub time_ms: u32,
    pub cancelled: bool,
}

/// The hold begin event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerHoldBeginEvent {
    pub time_ms: u32,
    pub fingers: u32,
}

/// The hold end event of the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerHoldEndEvent {
    pub time_ms: u32,
    pub cancelled: bool,
}

/// The events of the pointer.
#[derive(Default)]
pub struct PointerEvents {
    pub destroy: SignalT<()>,
    pub move_: SignalT<PointerMoveEvent>,
    pub warp: SignalT<PointerWarpEvent>,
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

/// The data members of `IPointer`.
#[derive(Default)]
pub struct PointerBase {
    pub events: PointerEvents,
}

/// `the IPointer destructor()`: emits `destroy`.
pub fn pointer_base_destructor(base: &PointerBase) {
    base.events.destroy.emit(());
}

/// The pointer interface.
pub trait IPointer: Castable {
    fn pointer_base(&self) -> &PointerBase;

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        i_pointer_get_libinput_handle_base(self)
    }

    fn get_name(&self) -> String;
}

pub fn i_pointer_get_libinput_handle_base(_this: &(impl IPointer + ?Sized)) -> Sp<EvdevDevice> {
    Sp::null()
}

// ---------------------------------------------------------------- touch

/// The down event of the touch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchDownEvent {
    pub time_ms: u32,
    pub touch_id: i32,
    pub pos: Vector2D,
}

/// The up event of the touch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TouchUpEvent {
    pub time_ms: u32,
    pub touch_id: i32,
}

/// The motion event of the touch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchMotionEvent {
    pub time_ms: u32,
    pub touch_id: i32,
    pub pos: Vector2D,
}

/// The cancel event of the touch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TouchCancelEvent {
    pub time_ms: u32,
    pub touch_id: i32,
}

/// The events of the touch.
#[derive(Default)]
pub struct TouchEvents {
    pub destroy: SignalT<()>,
    pub move_: SignalT<TouchMotionEvent>,
    pub down: SignalT<TouchDownEvent>,
    pub up: SignalT<TouchUpEvent>,
    pub cancel: SignalT<TouchCancelEvent>,
    pub frame: SignalT<()>,
}

/// The data members of `ITouch`.
pub struct TouchBase {
    /// in mm, 0,0 if unknown
    pub physical_size: Mut<Vector2D>,
    pub events: TouchEvents,
}

impl Default for TouchBase {
    fn default() -> Self {
        Self {
            physical_size: Mut::new(Vector2D::default()),
            events: TouchEvents::default(),
        }
    }
}

/// `the ITouch destructor()`: emits `destroy`.
pub fn touch_base_destructor(base: &TouchBase) {
    base.events.destroy.emit(());
}

/// The touch interface.
pub trait ITouch: Castable {
    fn touch_base(&self) -> &TouchBase;

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        i_touch_get_libinput_handle_base(self)
    }

    fn get_name(&self) -> String;
}

pub fn i_touch_get_libinput_handle_base(_this: &(impl ITouch + ?Sized)) -> Sp<EvdevDevice> {
    Sp::null()
}

// ---------------------------------------------------------------- switch

/// The switch type of the switch.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchType {
    #[default]
    Unknown = 0,
    Lid,
    TabletMode,
}

/// The fire event of the switch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwitchFireEvent {
    pub time_ms: u32,
    pub type_: SwitchType,
    pub enable: bool,
}

/// The events of the switch.
#[derive(Default)]
pub struct SwitchEvents {
    pub destroy: SignalT<()>,
    pub fire: SignalT<SwitchFireEvent>,
}

/// The data members of `ISwitch`.
#[derive(Default)]
pub struct SwitchBase {
    pub events: SwitchEvents,
}

/// `the ISwitch destructor()`: emits `destroy`.
pub fn switch_base_destructor(base: &SwitchBase) {
    base.events.destroy.emit(());
}

/// The switch interface.
pub trait ISwitch: Castable {
    fn switch_base(&self) -> &SwitchBase;

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        i_switch_get_libinput_handle_base(self)
    }

    fn get_name(&self) -> String;
}

pub fn i_switch_get_libinput_handle_base(_this: &(impl ISwitch + ?Sized)) -> Sp<EvdevDevice> {
    Sp::null()
}

// ---------------------------------------------------------------- tablet

pub const TABLET_TOOL_AXIS_X: u32 = 1 << 0;
pub const TABLET_TOOL_AXIS_Y: u32 = 1 << 1;
pub const TABLET_TOOL_AXIS_DISTANCE: u32 = 1 << 2;
pub const TABLET_TOOL_AXIS_PRESSURE: u32 = 1 << 3;
pub const TABLET_TOOL_AXIS_TILT_X: u32 = 1 << 4;
pub const TABLET_TOOL_AXIS_TILT_Y: u32 = 1 << 5;
pub const TABLET_TOOL_AXIS_ROTATION: u32 = 1 << 6;
pub const TABLET_TOOL_AXIS_SLIDER: u32 = 1 << 7;
pub const TABLET_TOOL_AXIS_WHEEL: u32 = 1 << 8;

/// The axis event of the tablet.
#[derive(Clone, Default)]
pub struct TabletAxisEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub time_ms: u32,
    /// `TABLET_TOOL_AXIS_*` bits.
    pub updated_axes: u32,
    pub absolute: Vector2D,
    pub delta: Vector2D,
    pub tilt: Vector2D,
    pub pressure: f64,
    pub distance: f64,
    pub rotation: f64,
    pub slider: f64,
    pub wheel_delta: f64,
}

/// The proximity event of the tablet.
#[derive(Clone, Default)]
pub struct TabletProximityEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub time_ms: u32,
    pub absolute: Vector2D,
    pub in_: bool,
}

/// The tip event of the tablet.
#[derive(Clone, Default)]
pub struct TabletTipEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub time_ms: u32,
    pub absolute: Vector2D,
    pub down: bool,
}

/// The button event of the tablet.
#[derive(Clone, Default)]
pub struct TabletButtonEvent {
    pub tool: Sp<dyn ITabletTool>,
    pub time_ms: u32,
    pub button: u32,
    pub down: bool,
}

/// The events of the tablet.
#[derive(Default)]
pub struct TabletEvents {
    pub axis: SignalT<TabletAxisEvent>,
    pub proximity: SignalT<TabletProximityEvent>,
    pub tip: SignalT<TabletTipEvent>,
    pub button: SignalT<TabletButtonEvent>,
    pub destroy: SignalT<()>,
}

/// The data members of `ITablet`.
pub struct TabletBase {
    pub usb_vendor_id: Mut<u16>,
    pub usb_product_id: Mut<u16>,
    /// mm
    pub physical_size: Mut<Vector2D>,
    pub paths: Mut<Vec<String>>,
    pub events: TabletEvents,
}

impl Default for TabletBase {
    fn default() -> Self {
        Self {
            usb_vendor_id: Mut::new(0),
            usb_product_id: Mut::new(0),
            physical_size: Mut::new(Vector2D::default()),
            paths: Mut::new(Vec::new()),
            events: TabletEvents::default(),
        }
    }
}

/// `the ITablet destructor()`: emits `destroy`.
pub fn tablet_base_destructor(base: &TabletBase) {
    base.events.destroy.emit(());
}

/// The tablet interface.
pub trait ITablet: Castable {
    fn tablet_base(&self) -> &TabletBase;

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        i_tablet_get_libinput_handle_base(self)
    }

    fn get_name(&self) -> String;
}

pub fn i_tablet_get_libinput_handle_base(_this: &(impl ITablet + ?Sized)) -> Sp<EvdevDevice> {
    Sp::null()
}

// ---------------------------------------------------------------- tablet tool

/// The tablet tool type of the tablet tool.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabletToolType {
    #[default]
    Invalid = 0,
    Pen,
    Eraser,
    Brush,
    Pencil,
    Airbrush,
    Mouse,
    Lens,
    Totem,
}

/// The tablet tool capabilities of the tablet tool.
pub const TABLET_TOOL_CAPABILITY_TILT: u32 = 1 << 0;
pub const TABLET_TOOL_CAPABILITY_PRESSURE: u32 = 1 << 1;
pub const TABLET_TOOL_CAPABILITY_DISTANCE: u32 = 1 << 2;
pub const TABLET_TOOL_CAPABILITY_ROTATION: u32 = 1 << 3;
pub const TABLET_TOOL_CAPABILITY_SLIDER: u32 = 1 << 4;
pub const TABLET_TOOL_CAPABILITY_WHEEL: u32 = 1 << 5;

/// The events of the tablet tool.
#[derive(Default)]
pub struct TabletToolEvents {
    pub destroy: SignalT<()>,
}

/// The data members of `ITabletTool`.
pub struct TabletToolBase {
    pub type_: Mut<TabletToolType>,
    pub serial: Mut<u64>,
    pub id: Mut<u64>,
    /// `TABLET_TOOL_CAPABILITY_*` bits.
    pub capabilities: Mut<u32>,
    pub events: TabletToolEvents,
}

impl Default for TabletToolBase {
    fn default() -> Self {
        Self {
            type_: Mut::new(TabletToolType::Invalid),
            serial: Mut::new(0),
            id: Mut::new(0),
            capabilities: Mut::new(0),
            events: TabletToolEvents::default(),
        }
    }
}

/// `the ITabletTool destructor()`: emits `destroy`.
pub fn tablet_tool_base_destructor(base: &TabletToolBase) {
    base.events.destroy.emit(());
}

/// The tablet tool interface.
pub trait ITabletTool: Castable {
    fn tablet_tool_base(&self) -> &TabletToolBase;

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        i_tablet_tool_get_libinput_handle_base(self)
    }

    fn get_libinput_tool(&self) -> Sp<LibinputTabletTool> {
        i_tablet_tool_get_libinput_tool_base(self)
    }

    fn get_name(&self) -> String;
}

pub fn i_tablet_tool_get_libinput_handle_base(
    _this: &(impl ITabletTool + ?Sized),
) -> Sp<EvdevDevice> {
    Sp::null()
}

pub fn i_tablet_tool_get_libinput_tool_base(
    _this: &(impl ITabletTool + ?Sized),
) -> Sp<LibinputTabletTool> {
    Sp::null()
}

// ---------------------------------------------------------------- tablet pad

/// The tablet pad group of the tablet pad.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabletPadGroup {
    pub buttons: Vec<u32>,
    pub strips: Vec<u32>,
    pub rings: Vec<u32>,
    pub modes: u16,
}

impl hyperwm_utils::memory::Object for TabletPadGroup {}
hyperwm_utils::impl_castable!(TabletPadGroup);

/// The button event of the tablet pad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabletPadButtonEvent {
    pub time_ms: u32,
    pub button: u32,
    pub down: bool,
    pub mode: u16,
    pub group: u16,
}

/// The tablet pad ring source of the tablet pad.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabletPadRingSource {
    #[default]
    Unknown = 0,
    Finger,
}

/// The tablet pad strip source of the tablet pad.
#[repr(u16)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabletPadStripSource {
    #[default]
    Unknown = 0,
    Finger,
}

/// The ring event of the tablet pad.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabletPadRingEvent {
    pub time_ms: u32,
    pub source: TabletPadRingSource,
    pub ring: u16,
    pub pos: f64,
    pub mode: u16,
}

/// The strip event of the tablet pad.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabletPadStripEvent {
    pub time_ms: u32,
    pub source: TabletPadStripSource,
    pub strip: u16,
    pub pos: f64,
    pub mode: u16,
}

/// The events of the tablet pad.
#[derive(Default)]
pub struct TabletPadEvents {
    pub destroy: SignalT<()>,
    pub button: SignalT<TabletPadButtonEvent>,
    pub ring: SignalT<TabletPadRingEvent>,
    pub strip: SignalT<TabletPadStripEvent>,
    pub attach: SignalT<()>,
}

/// The data members of `ITabletPad`.
pub struct TabletPadBase {
    pub buttons: Mut<u16>,
    pub rings: Mut<u16>,
    pub strips: Mut<u16>,
    pub paths: Mut<Vec<String>>,
    pub groups: Mut<Vec<Sp<TabletPadGroup>>>,
    pub events: TabletPadEvents,
}

impl Default for TabletPadBase {
    fn default() -> Self {
        Self {
            buttons: Mut::new(0),
            rings: Mut::new(0),
            strips: Mut::new(0),
            paths: Mut::new(Vec::new()),
            groups: Mut::new(Vec::new()),
            events: TabletPadEvents::default(),
        }
    }
}

/// `the ITabletPad destructor()`: emits `destroy`.
pub fn tablet_pad_base_destructor(base: &TabletPadBase) {
    base.events.destroy.emit(());
}

/// The tablet pad interface.
pub trait ITabletPad: Castable {
    fn tablet_pad_base(&self) -> &TabletPadBase;

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        i_tablet_pad_get_libinput_handle_base(self)
    }

    fn get_name(&self) -> String;
}

pub fn i_tablet_pad_get_libinput_handle_base(
    _this: &(impl ITabletPad + ?Sized),
) -> Sp<EvdevDevice> {
    Sp::null()
}
