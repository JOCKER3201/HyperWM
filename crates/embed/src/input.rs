// HyperWM: input events offered to the shell before
// clients. They carry what the pointer, keyboard, touch and tablet events of the
// compositor carry (the cancellable input events of its event bus), in global
// logical coordinates.

//! Input offered to the shell first.
//!
//! The compositor offers every input event to the shell before clients see
//! it ([`crate::Shell::input`]). Pointer motions, buttons, touches, tablet
//! events and gestures reach the shell before the compositor's own key
//! bindings too; key presses and scrolling reach it after the compositor's
//! hotkeys and key bindings (contract 1.8, the compositor's own order): a key
//! or a scroll that triggers a binding is not offered. The shell answers
//! [`InputDisposition::Consume`] to keep an event (it then reaches neither
//! clients nor bindings) or [`InputDisposition::Pass`]. Pointer, touch and
//! tablet events over a shell element whose input region covers the position
//! and whose layer is the one [`crate::Host::input_layer_at`] names for that
//! position or above it (contract 1.7; an element on a lower layer lies under
//! a client's window there), and keyboard events while a shell element has
//! the keyboard focus, are the shell's to handle; the shell should consume
//! them. It passes every other event on.
//!
//! Presses and releases stay paired for clients: the answer to a press (a
//! key, a pointer button, a touch down, a tablet tool's tip or button)
//! decides for its release too (and for the motions of a touch point), so
//! that no client is left with a key or button held. The shell is offered
//! the release either way. While a client holds the session lock the shell
//! is offered nothing.

use crate::geometry::Point;
use crate::gesture::GestureEvent;
use crate::ids::{DeviceId, OutputId};
use crate::keyboard::ModifierState;

/// How a shell element holds the keyboard focus (contract 1.8,
/// [`crate::Host::set_keyboard_focus_mode`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyboardFocusMode {
    /// The element keeps the keyboard until the shell lets it go: no click
    /// on a client and no focus change of the compositor (a new window, a
    /// key binding, an activation) gives a client the keyboard meanwhile (a
    /// lock screen, a launcher that takes every key).
    #[default]
    Exclusive,
    /// The element has the keyboard until a client takes it: a click on a
    /// client's window or a focus change of the compositor gives the client
    /// the keyboard, the compositor drops the element's focus and tells the
    /// shell ([`crate::Event::KeyboardFocusLost`]); nothing is returned to a
    /// window (a desktop, a panel's text field).
    OnDemand,
}

/// State of a button.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButtonState {
    /// Released.
    Released,
    /// Pressed.
    Pressed,
}

/// State of a key.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyState {
    /// Released.
    Released,
    /// Pressed.
    Pressed,
}

/// Scroll axis.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Vertical scrolling.
    Vertical,
    /// Horizontal scrolling.
    Horizontal,
}

/// Source of scroll events (`wl_pointer.axis_source`).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AxisSource {
    /// A mouse wheel.
    Wheel,
    /// Fingers on a touch surface.
    Finger,
    /// Continuous movement (trackpoint button scrolling).
    Continuous,
    /// Side movement of a wheel.
    WheelTilt,
}

/// Kind of a tablet tool.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TabletToolKind {
    /// Pen.
    Pen,
    /// Eraser.
    Eraser,
    /// Brush.
    Brush,
    /// Pencil.
    Pencil,
    /// Airbrush.
    Airbrush,
    /// Mouse.
    Mouse,
    /// Lens.
    Lens,
    /// Totem.
    Totem,
}

/// A tablet tool.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabletTool {
    /// Identifies the tool for its lifetime.
    pub id: u64,
    /// Kind.
    pub kind: TabletToolKind,
    /// Hardware serial (0 when unknown).
    pub serial: u64,
}

impl TabletTool {
    /// A tool of `kind` without a hardware serial.
    pub fn new(id: u64, kind: TabletToolKind) -> TabletTool {
        TabletTool {
            id,
            kind,
            serial: 0,
        }
    }
}

/// Kind of a switch.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SwitchKind {
    /// Laptop lid.
    Lid,
    /// Tablet-mode switch of a convertible.
    TabletMode,
}

/// An input event offered to the shell.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    /// The pointer moved.
    PointerMotion {
        /// Time in milliseconds.
        time_ms: u32,
        /// New position.
        position: Point,
        /// Accelerated movement.
        delta: Point,
        /// Movement without acceleration.
        unaccelerated: Point,
        /// Device, when known.
        device: Option<DeviceId>,
    },
    /// A pointer button changed.
    PointerButton {
        /// Time in milliseconds.
        time_ms: u32,
        /// Button code (linux/input-event-codes.h, `BTN_LEFT` = 0x110).
        button: u32,
        /// New state.
        state: ButtonState,
        /// Device, when known.
        device: Option<DeviceId>,
    },
    /// Scrolling.
    PointerAxis {
        /// Time in milliseconds.
        time_ms: u32,
        /// Source.
        source: AxisSource,
        /// Axis.
        axis: Axis,
        /// Distance in logical pixels.
        delta: f64,
        /// High-resolution wheel value (120 per detent; 0 for other sources).
        value120: i32,
        /// Whether the direction is inverted (natural scrolling).
        inverted: bool,
        /// Device, when known.
        device: Option<DeviceId>,
    },
    /// End of a group of pointer events.
    PointerFrame,
    /// A key changed.
    Key {
        /// Time in milliseconds.
        time_ms: u32,
        /// Evdev key code (without the +8 offset of xkb).
        keycode: u32,
        /// New state.
        state: KeyState,
        /// Device, when known.
        device: Option<DeviceId>,
    },
    /// Modifiers or the layout group changed.
    Modifiers(ModifierState),
    /// A touch point went down.
    TouchDown {
        /// Time in milliseconds.
        time_ms: u32,
        /// Touch point id.
        id: i32,
        /// Position.
        position: Point,
        /// Output of the touchscreen.
        output: Option<OutputId>,
        /// Device, when known.
        device: Option<DeviceId>,
    },
    /// A touch point moved.
    TouchMotion {
        /// Time in milliseconds.
        time_ms: u32,
        /// Touch point id.
        id: i32,
        /// Position.
        position: Point,
    },
    /// A touch point went up.
    TouchUp {
        /// Time in milliseconds.
        time_ms: u32,
        /// Touch point id.
        id: i32,
    },
    /// The touch sequence was cancelled.
    TouchCancel,
    /// End of a group of touch events.
    TouchFrame,
    /// A tablet tool entered or left proximity.
    TabletToolProximity {
        /// Time in milliseconds.
        time_ms: u32,
        /// Tool.
        tool: TabletTool,
        /// Whether it is now in proximity.
        in_proximity: bool,
        /// Position.
        position: Point,
    },
    /// Tablet tool axes changed.
    TabletToolAxis {
        /// Time in milliseconds.
        time_ms: u32,
        /// Tool.
        tool: TabletTool,
        /// Position.
        position: Point,
        /// Pressure, 0.0 to 1.0.
        pressure: f64,
        /// Distance, 0.0 to 1.0.
        distance: f64,
        /// Tilt in degrees around x and y.
        tilt: Point,
        /// Rotation in degrees.
        rotation: f64,
        /// Slider, -1.0 to 1.0.
        slider: f64,
        /// Wheel movement in degrees.
        wheel_delta: f64,
    },
    /// The tablet tool touched or left the surface.
    TabletToolTip {
        /// Time in milliseconds.
        time_ms: u32,
        /// Tool.
        tool: TabletTool,
        /// Whether it touches now.
        down: bool,
    },
    /// A tablet tool button changed.
    TabletToolButton {
        /// Time in milliseconds.
        time_ms: u32,
        /// Tool.
        tool: TabletTool,
        /// Button code.
        button: u32,
        /// New state.
        state: ButtonState,
    },
    /// A tablet pad button changed.
    TabletPadButton {
        /// Time in milliseconds.
        time_ms: u32,
        /// Pad device.
        device: Option<DeviceId>,
        /// Button index.
        button: u32,
        /// New state.
        state: ButtonState,
    },
    /// A tablet pad ring moved.
    TabletPadRing {
        /// Time in milliseconds.
        time_ms: u32,
        /// Pad device.
        device: Option<DeviceId>,
        /// Ring index.
        ring: u32,
        /// Position in degrees (-1.0: the finger left).
        position: f64,
    },
    /// A tablet pad strip moved.
    TabletPadStrip {
        /// Time in milliseconds.
        time_ms: u32,
        /// Pad device.
        device: Option<DeviceId>,
        /// Strip index.
        strip: u32,
        /// Position, 0.0 to 1.0 (-1.0: the finger left).
        position: f64,
    },
    /// A recognised gesture.
    Gesture(GestureEvent),
    /// A switch toggled.
    Switch {
        /// Kind of switch.
        kind: SwitchKind,
        /// Whether it is on now.
        on: bool,
    },
}

/// The shell's answer to an offered input event.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputDisposition {
    /// The event goes on to key bindings and clients.
    #[default]
    Pass,
    /// The shell keeps the event.
    Consume,
}

/// Cursor shapes the shell can set over its elements: the shapes of
/// cursor-shape-v1.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorShape {
    /// The default arrow.
    #[default]
    Default,
    /// A context menu is available.
    ContextMenu,
    /// Help is available.
    Help,
    /// A link.
    Pointer,
    /// Busy in the background.
    Progress,
    /// Busy.
    Wait,
    /// A cell or set of cells.
    Cell,
    /// A crosshair.
    Crosshair,
    /// Text.
    Text,
    /// Vertical text.
    VerticalText,
    /// An alias or shortcut will be created.
    Alias,
    /// Something will be copied.
    Copy,
    /// Something will be moved.
    Move,
    /// Dropping is not possible here.
    NoDrop,
    /// The action is not allowed.
    NotAllowed,
    /// Something can be grabbed.
    Grab,
    /// Something is being grabbed.
    Grabbing,
    /// Resize east.
    EResize,
    /// Resize north.
    NResize,
    /// Resize north-east.
    NeResize,
    /// Resize north-west.
    NwResize,
    /// Resize south.
    SResize,
    /// Resize south-east.
    SeResize,
    /// Resize south-west.
    SwResize,
    /// Resize west.
    WResize,
    /// Resize east and west.
    EwResize,
    /// Resize north and south.
    NsResize,
    /// Resize north-east and south-west.
    NeswResize,
    /// Resize north-west and south-east.
    NwseResize,
    /// Resize a column.
    ColResize,
    /// Resize a row.
    RowResize,
    /// Scroll in any direction.
    AllScroll,
    /// Zoom in.
    ZoomIn,
    /// Zoom out.
    ZoomOut,
    /// No cursor.
    Hidden,
}

/// The kind of an input grab of the shell.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GrabKind {
    /// A popup grab: pointer and keyboard go to the shell; a click outside
    /// the grabbing element's input region ends the grab
    /// ([`crate::Event::GrabEnded`]) and is not passed on.
    #[default]
    Popup,
}
