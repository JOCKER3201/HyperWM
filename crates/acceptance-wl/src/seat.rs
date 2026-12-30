// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Keyboard and pointer input of a client.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::client::wayland::{
    CcWlKeyboard, CcWlPointer, CcWlSeat, WlKeyboardKeyState, WlPointerButtonState, WlSeatCapability,
};
use crate::{Sink, Sp, Wl, bind, fmt_num};

/// Highest `wl_seat` version bound (`wl_pointer.axis_value120` is version 8;
/// repeated key events of version 10 are not wanted).
const SEAT_VERSION: u32 = 9;

struct Inner {
    seat: Sp<CcWlSeat>,
    pointer: RefCell<Option<Sp<CcWlPointer>>>,
    keyboard: RefCell<Option<Sp<CcWlKeyboard>>>,
    last_serial: Cell<u32>,
    sink: Sink,
}

/// A `wl_seat` with a keyboard and a pointer that appear and disappear with
/// the seat's capabilities. Every event becomes one line through the sink:
///
/// * `keyboard-enter`, `keyboard-leave`
/// * `key <evdev keycode> pressed|released`
/// * `modifiers <depressed> <latched> <locked> <group>`
/// * `pointer-enter <x> <y>`, `pointer-leave`, `motion <x> <y>`
/// * `button <code> pressed|released`
/// * `axis <axis> <value>` (axis 0 vertical, 1 horizontal),
///   `axis-value120 <axis> <value>`
pub struct Seat {
    inner: Rc<Inner>,
}

impl Seat {
    /// Binds the seat. `None` when the compositor announces none. The
    /// capabilities arrive with the next round trip.
    pub fn new(wl: &Wl, sink: Sink) -> Option<Seat> {
        let seat = bind!(wl, CcWlSeat, SEAT_VERSION)?;
        let inner = Rc::new(Inner {
            seat,
            pointer: RefCell::new(None),
            keyboard: RefCell::new(None),
            last_serial: Cell::new(0),
            sink,
        });
        let weak = Rc::downgrade(&inner);
        inner.seat.set_capabilities(move |_, caps| {
            if let Some(this) = weak.upgrade() {
                this.update_capabilities(&this, caps);
            }
        });
        Some(Seat { inner })
    }

    /// The `wl_seat`.
    pub fn seat(&self) -> &Sp<CcWlSeat> {
        &self.inner.seat
    }

    /// The pointer, once the seat has one.
    pub fn pointer(&self) -> Option<Sp<CcWlPointer>> {
        self.inner.pointer.borrow().clone()
    }

    /// The keyboard, once the seat has one.
    pub fn keyboard(&self) -> Option<Sp<CcWlKeyboard>> {
        self.inner.keyboard.borrow().clone()
    }

    /// The serial of the last keyboard enter, key or pointer button/enter
    /// event: what requests such as `xdg_toplevel.move` need.
    pub fn last_serial(&self) -> u32 {
        self.inner.last_serial.get()
    }
}

impl Inner {
    fn update_capabilities(&self, this: &Rc<Inner>, caps: WlSeatCapability) {
        if caps.contains(WlSeatCapability::POINTER) {
            if self.pointer.borrow().is_none()
                && let Some(proxy) = self.seat.send_get_pointer()
            {
                let pointer = CcWlPointer::new(proxy);
                install_pointer(this, &pointer);
                *self.pointer.borrow_mut() = Some(pointer);
            }
        } else if let Some(pointer) = self.pointer.borrow_mut().take() {
            pointer.send_release();
        }
        if caps.contains(WlSeatCapability::KEYBOARD) {
            if self.keyboard.borrow().is_none()
                && let Some(proxy) = self.seat.send_get_keyboard()
            {
                let keyboard = CcWlKeyboard::new(proxy);
                install_keyboard(this, &keyboard);
                *self.keyboard.borrow_mut() = Some(keyboard);
            }
        } else if let Some(keyboard) = self.keyboard.borrow_mut().take() {
            keyboard.send_release();
        }
    }
}

fn press_name(pressed: bool) -> &'static str {
    if pressed { "pressed" } else { "released" }
}

fn install_keyboard(inner: &Rc<Inner>, keyboard: &CcWlKeyboard) {
    let weak: Weak<Inner> = Rc::downgrade(inner);
    // The keymap descriptor is closed by dropping it.
    keyboard.set_keymap(|_, _, _fd, _size| {});
    let w = weak.clone();
    keyboard.set_enter(move |_, serial, _, _| {
        if let Some(this) = w.upgrade() {
            this.last_serial.set(serial);
            (this.sink)("keyboard-enter");
        }
    });
    let w = weak.clone();
    keyboard.set_leave(move |_, serial, _| {
        if let Some(this) = w.upgrade() {
            this.last_serial.set(serial);
            (this.sink)("keyboard-leave");
        }
    });
    let w = weak.clone();
    keyboard.set_key(move |_, serial, _time, key, state| {
        if let Some(this) = w.upgrade() {
            this.last_serial.set(serial);
            let pressed = state != WlKeyboardKeyState::RELEASED;
            (this.sink)(&format!("key {key} {}", press_name(pressed)));
        }
    });
    let w = weak;
    keyboard.set_modifiers(move |_, serial, depressed, latched, locked, group| {
        if let Some(this) = w.upgrade() {
            this.last_serial.set(serial);
            (this.sink)(&format!("modifiers {depressed} {latched} {locked} {group}"));
        }
    });
}

fn install_pointer(inner: &Rc<Inner>, pointer: &CcWlPointer) {
    let weak: Weak<Inner> = Rc::downgrade(inner);
    let w = weak.clone();
    pointer.set_enter(move |_, serial, _, x, y| {
        if let Some(this) = w.upgrade() {
            this.last_serial.set(serial);
            (this.sink)(&format!(
                "pointer-enter {} {}",
                fmt_num(x.to_f64()),
                fmt_num(y.to_f64())
            ));
        }
    });
    let w = weak.clone();
    pointer.set_leave(move |_, serial, _| {
        if let Some(this) = w.upgrade() {
            this.last_serial.set(serial);
            (this.sink)("pointer-leave");
        }
    });
    let w = weak.clone();
    pointer.set_motion(move |_, _time, x, y| {
        if let Some(this) = w.upgrade() {
            (this.sink)(&format!(
                "motion {} {}",
                fmt_num(x.to_f64()),
                fmt_num(y.to_f64())
            ));
        }
    });
    let w = weak.clone();
    pointer.set_button(move |_, serial, _time, button, state| {
        if let Some(this) = w.upgrade() {
            this.last_serial.set(serial);
            let pressed = state == WlPointerButtonState::PRESSED;
            (this.sink)(&format!("button {button} {}", press_name(pressed)));
        }
    });
    let w = weak.clone();
    pointer.set_axis(move |_, _time, axis, value| {
        if let Some(this) = w.upgrade() {
            (this.sink)(&format!("axis {} {}", axis.0, fmt_num(value.to_f64())));
        }
    });
    let w = weak;
    pointer.set_axis_value120(move |_, axis, value| {
        if let Some(this) = w.upgrade() {
            (this.sink)(&format!("axis-value120 {} {value}", axis.0));
        }
    });
}
