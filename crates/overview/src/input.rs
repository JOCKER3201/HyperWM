// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (the pointer area: its exclusive PointHandler of the primary
//   button, `finger` for touchscreens and pens, the WheelHandler of mice and touchpads, the keys of the content item,
//   `qt_angle_delta`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the compositor routes input here instead of a layer window receiving it (docs/OVERVIEW.md section 4: the lock
// screen first, then the overview in the work area of its output while it shows, then the shell's elements, then
// clients); positions arrive output-local and are moved into the view (the work area). One point at a time, as the
// exclusive PointHandler took one: the compositor passes the first touch point and the primary button only. The wheel
// is HyperWM's (docs/OVERVIEW.md section 1 item 6), not the shell's `wheel_step`; `WheelInput::axes` is
// `qt_angle_delta` for libinput's events, without its undoing of natural scrolling (section 13.2 item 4). A press a button takes stays with that button until it ends
// (`Overview::chrome_press`), as a TapHandler's grab. Every event of a mouse, a touchpad or a pen, pressed or not, moves
// the hover first, as HyperTK updates it at every event of a hovering device. Docs/OVERVIEW.md section 13.2 items 6
// and 7: the wheel has two axes, each summed on its own (`WheelInput::axes`: the vertical one for desks, the horizontal
// one, a tilt or Shift with the wheel for windows), and keys and scrolls carry the keyboard's modifiers (`Modifiers`).
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14. The architect wrote the types and
// signatures.

//! Input entry points for the compositor.

use crate::geometry::Point;
use crate::overview::Overview;
use crate::overview::pointer::Cursor;
use crate::overviews::Overviews;
use crate::scene::chrome::ChromeTarget;
use crate::time::Time;

/// The device of a pointer event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerDevice {
    /// A mouse (or a trackball, a pointing stick).
    Mouse,
    /// A touchpad's pointer.
    TouchPad,
    /// A touchscreen's finger (`finger`).
    TouchScreen,
    /// A tablet's pen (`finger`).
    Stylus,
}

impl PointerDevice {
    /// The shell's `finger`: a touchscreen or a pen.
    pub fn finger(self) -> bool {
        matches!(self, PointerDevice::TouchScreen | PointerDevice::Stylus)
    }

    /// Whether its events move the hover (HyperTK's hovering devices: a mouse, a touchpad, a pen), and whether it hovers
    /// the selected cover as well as the buttons (`Some(true)`: a mouse or a touchpad, which their HoverHandlers
    /// take; `Some(false)`: a pen, which only the buttons' take); `None` for a touchscreen.
    pub fn hovering(self) -> Option<bool> {
        match self {
            PointerDevice::Mouse | PointerDevice::TouchPad => Some(true),
            PointerDevice::Stylus => Some(false),
            PointerDevice::TouchScreen => None,
        }
    }
}

/// Where a wheel event comes from (libinput's axis sources).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WheelSource {
    /// A mouse wheel (with high-resolution units).
    Wheel,
    /// Two fingers on a touchpad.
    Finger,
    /// A continuous device (a trackpoint's scrolling).
    Continuous,
    /// A tilted wheel.
    WheelTilt,
}

/// The keyboard's modifiers at an input event (docs/OVERVIEW.md section 13.2 items 6 and 7: Shift turns the wheel to
/// the windows' axis and makes Up and Down move the selected window, Shift+Tab, Shift+F10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The logo (Super) key.
    pub logo: bool,
}

/// A scroll event's units on the overview's two axes (docs/OVERVIEW.md section 13.2 item 6), each summed on its own:
/// `rows` positive towards the desk above (wheel up), `covers` positive towards the window on the left (wheel left).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WheelUnits {
    pub rows: f64,
    pub covers: f64,
}

/// A scroll event as the compositor's input manager has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelInput {
    /// The source.
    pub source: WheelSource,
    /// libinput's high-resolution wheel units (`v120`), horizontal and vertical, positive right and down; 0 for
    /// sources without them.
    pub v120: Point,
    /// The scroll distance in logical pixels (touchpads), positive right and down.
    pub delta: Point,
    /// Whether natural scrolling inverted the deltas (they carry the inversion already: [`WheelInput::axes`]).
    pub inverted: bool,
    /// The keyboard's modifiers (Shift with the wheel moves between windows).
    pub modifiers: Modifiers,
}

/// The multiplier of a touchpad's (or another continuous source's) logical pixels into wheel units: Qt's Wayland
/// plugin makes a touchpad's `angleDelta` from its pixels times 12, which the shell's wheel took.
pub const PIXELS_TO_V120: f64 = 12.0;

impl WheelInput {
    /// The event's units on the two axes, positive up and to the left (the sign the shell's `angleDelta` has): the
    /// high-resolution units when the event has them, else the scroll distance times [`PIXELS_TO_V120`]; vertical
    /// `-y`, horizontal `-x`. The vertical units go to the rows, the horizontal ones (a horizontal wheel, a tilt, two
    /// fingers sideways) to the covers; with Shift the vertical units go to the covers too (Shift with the wheel moves
    /// between windows: docs/OVERVIEW.md section 13.2 item 6).
    ///
    /// Natural scrolling reverses the wheel, as it does elsewhere (docs/OVERVIEW.md section 13.2 item 4): the deltas
    /// already carry the reversal (libinput inverts them, and `inverted` only reports that), so they are taken as they
    /// are, as clients take them.
    pub fn axes(&self) -> WheelUnits {
        // PORT: the shell took a touchpad's pixels times 12 (Qt's Wayland plugin); HyperWM keeps that for the sources
        // without high-resolution units (two fingers, continuous scrolling). A tilted wheel has high-resolution units
        // like a wheel. The shell negated the deltas of an inverted event (Qt's rule for following the wheel's
        // direction whatever the system's setting), which undid natural scrolling; section 13.2 item 4 keeps it.
        let (x, y) = if self.v120.x != 0.0 || self.v120.y != 0.0 {
            (-self.v120.x, -self.v120.y)
        } else {
            (
                -PIXELS_TO_V120 * self.delta.x,
                -PIXELS_TO_V120 * self.delta.y,
            )
        };
        if self.modifiers.shift {
            WheelUnits {
                rows: 0.0,
                covers: x + y,
            }
        } else {
            WheelUnits { rows: y, covers: x }
        }
    }
}

impl Overviews {
    /// A point of `output` (output-local) in its overview's view (the work area's coordinates).
    fn view_point(&self, output: &str, pos: Point) -> Option<Point> {
        let area = self.outputs.get(output)?.area();
        Some(Point::new(pos.x - area.x, pos.y - area.y))
    }

    /// Whether the overview takes pointer and touch input at `pos` (output-local logical) on `output`: it shows there
    /// and `pos` is inside the work area.
    pub fn takes_input_at(&self, output: &str, pos: Point) -> bool {
        !self.shared.locked
            && self
                .outputs
                .get(output)
                .is_some_and(|overview| overview.shown() && overview.area().contains(pos.x, pos.y))
    }

    /// A press of the primary button or a touch's down at `pos` (output-local). Buttons (Clear all, a row's dismiss
    /// button, the selected window's chip and close button, the menu's entries) take it first, as their TapHandlers
    /// did. Returns whether the overview took it.
    pub fn pointer_press(
        &mut self,
        output: &str,
        pos: Point,
        device: PointerDevice,
        now: Time,
    ) -> bool {
        if !self.takes_input_at(output, pos) {
            return false;
        }
        let Some(at) = self.view_point(output, pos) else {
            return false;
        };
        let finger = device.finger();
        self.with_output(output, now, |overview, cx| {
            overview.press_device = Some(device);
            // A hovering device's event moves the hover before it is delivered (HyperTK).
            if let Some(pointer) = device.hovering() {
                overview.hover_at(at.x, at.y, pointer);
            }
            overview.chrome_press = None;
            // With the window menu open only its entries are buttons: a press anywhere else closes the menu and does
            // nothing else (`Overview::pointer_press`).
            match overview.chrome_at(at.x, at.y) {
                Some(target)
                    if !overview.menu.open() || matches!(target, ChromeTarget::Menu(_)) =>
                {
                    overview.press_chrome(target, at.x, at.y, now);
                }
                _ => overview.pointer_press(cx, at.x, at.y, finger),
            }
        });
        true
    }

    /// The pressed pointer or touch moved to `pos`.
    pub fn pointer_move(&mut self, output: &str, pos: Point, now: Time) {
        let Some(at) = self.view_point(output, pos) else {
            return;
        };
        self.with_output(output, now, |overview, cx| {
            if let Some(pointer) = overview.press_device.and_then(PointerDevice::hovering) {
                overview.hover_at(at.x, at.y, pointer);
            }
            if overview.chrome_press.is_some() {
                overview.move_chrome(at.x, at.y);
            } else {
                overview.pointer_move(cx, at.x, at.y);
            }
        });
    }

    /// The press ended at `pos`.
    pub fn pointer_release(&mut self, output: &str, pos: Point, now: Time) {
        let Some(at) = self.view_point(output, pos) else {
            return;
        };
        self.with_output(output, now, |overview, cx| {
            if let Some(pointer) = overview
                .press_device
                .take()
                .and_then(PointerDevice::hovering)
            {
                overview.hover_at(at.x, at.y, pointer);
            }
            if !overview.release_chrome(cx, at.x, at.y) {
                overview.pointer_release(cx, at.x, at.y);
            }
        });
    }

    /// The press was cancelled (a touch cancel, the overview closed under it).
    pub fn pointer_cancel(&mut self, output: &str, now: Time) {
        self.with_output(output, now, |overview, cx| {
            overview.press_device = None;
            if !overview.cancel_chrome() {
                overview.pointer_cancel(cx);
            }
        });
    }

    /// The cursor `output`'s overview wants now (the hand over a button), also while a mouse, touchpad or pen press is
    /// under way: its events move the hover too (`pointer_move`), as HyperTK sets the cursor at every event of a
    /// hovering device.
    pub fn cursor(&self, output: &str) -> Cursor {
        self.outputs
            .get(output)
            .map_or(Cursor::Default, Overview::cursor)
    }

    /// The pointer moved without a press (mouse or touchpad): hover, and the cursor the overview wants.
    pub fn pointer_hover(&mut self, output: &str, pos: Point, now: Time) -> Cursor {
        if !self.takes_input_at(output, pos) {
            self.pointer_leave(output);
            return Cursor::Default;
        }
        let Some(at) = self.view_point(output, pos) else {
            return Cursor::Default;
        };
        self.with_output(output, now, |overview, cx| overview.hover(cx, at.x, at.y))
            .unwrap_or_default()
    }

    /// The pointer left `output`'s overview.
    pub fn pointer_leave(&mut self, output: &str) {
        if let Some(overview) = self.outputs.get_mut(output) {
            overview.hover_leave();
        }
    }

    /// A scroll event over `output`'s overview; whether it took it (every scroll while the overview shows there: its
    /// WheelHandler covered the whole view).
    pub fn wheel(&mut self, output: &str, wheel: WheelInput, now: Time) -> bool {
        if self.shared.locked || !self.outputs.get(output).is_some_and(Overview::shown) {
            return false;
        }
        let units = wheel.axes();
        self.with_output(output, now, |overview, cx| overview.wheel(cx, units));
        true
    }

    /// A key press or repeat (an xkb keysym, with the keyboard's `modifiers`) while `output`'s overview holds the
    /// keyboard; whether it took it.
    pub fn key(&mut self, output: &str, keysym: u32, modifiers: Modifiers, now: Time) -> bool {
        self.with_output(output, now, |overview, cx| {
            overview.press_key(cx, keysym, modifiers)
        })
        .unwrap_or(false)
    }
}
