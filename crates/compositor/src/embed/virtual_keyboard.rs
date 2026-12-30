// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM: the embedded shell's virtual keyboard (contract 1.9;
// docs/DESKTOP.md section 4.12). `Host::virtual_keyboard_type` and
// `Host::virtual_keyboard_key` queue their keys here; they are sent after the
// running call into the shell returns (`crate::embed::isolation`), because a
// key may be offered to the shell again and a call into the shell never
// nests. Outside a call into the shell they are sent at once. The device
// (`devices::shell_keyboard`) is made when the shell registers (or on first
// use) and stays.

//! The shell's virtual keyboard: queue and typing.

use std::cell::RefCell;

use hyperwm_embed::keyboard::HeldModifiers;
use hyperwm_utils::memory::Sp;
use hyperwm_utils::upcast;
use hyperwm_xkb::Keysym;
use hyperwm_xkb::keysym_utf::xkb_utf32_to_keysym;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::{
    XKB_KEY_BackSpace, XKB_KEY_NoSymbol, XKB_KEY_Return, XKB_KEY_Tab,
};

use crate::devices::i_keyboard::IKeyboard;
use crate::devices::shell_keyboard::{MAX_EXTRAS, ShellKeyboard, us_place};

/// The real modifiers' masks in every keymap (Shift, Control, Mod1, Mod4).
const SHIFT_MASK: u32 = 1 << 0;
const CONTROL_MASK: u32 = 1 << 2;
const ALT_MASK: u32 = 1 << 3;
const LOGO_MASK: u32 = 1 << 6;

/// A request of the shell, in the order it came.
enum Pending {
    Text(String),
    Key(Keysym, HeldModifiers),
}

thread_local! {
    static PENDING: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
    static DEVICE: RefCell<Sp<ShellKeyboard>> = const { RefCell::new(Sp::null()) };
}

/// Queues `text` (`Host::virtual_keyboard_type`).
pub(crate) fn type_text(text: &str) {
    queue(Pending::Text(text.to_owned()));
}

/// Queues the key `keysym` with `modifiers` held (`Host::virtual_keyboard_key`).
pub(crate) fn press_key(keysym: Keysym, modifiers: HeldModifiers) {
    queue(Pending::Key(keysym, modifiers));
}

fn queue(request: Pending) {
    PENDING.with(|p| p.borrow_mut().push(request)); // leaf
    if !super::isolation::in_shell_call() {
        run_pending();
    }
}

/// Sends the queued keys (after a call into the shell returned).
pub(crate) fn run_pending() {
    loop {
        let requests: Vec<Pending> = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut())); // leaf
        if requests.is_empty() {
            return;
        }
        let Some(device) = device() else {
            crate::log!(
                Err,
                "shell keyboard: no input manager, the keys are dropped"
            );
            return;
        };
        for request in requests {
            match request {
                Pending::Text(text) => type_now(&device, &text),
                Pending::Key(keysym, modifiers) => key_now(&device, keysym, modifiers),
            }
        }
    }
}

/// Makes the device when the embedded shell registers, so that clients see
/// a keyboard on the seat from the start, also on a machine without a
/// physical one: a key sent right after the device appeared would reach a
/// client that has no `wl_keyboard` yet.
pub(crate) fn ensure_device() {
    let _ = device();
}

/// The device, made and announced to the input manager on first use (or when
/// the shell registers). `None` without an input manager, a seat or its
/// protocol (tests of other units).
fn device() -> Option<Sp<ShellKeyboard>> {
    let existing = DEVICE.with(|d| d.borrow().clone()); // leaf
    if existing.valid() {
        return Some(existing);
    }
    let input = crate::managers::input::input_manager::G_INPUT_MANAGER.try_pin()?;
    if !crate::protocols::core::seat::PROTO_SEAT.valid() {
        return None;
    }
    let previous = crate::managers::seat_manager::G_SEAT_MANAGER
        .try_pin()?
        .keyboard
        .get()
        .lock();
    let device = ShellKeyboard::create();
    // A keymap before the device is announced (the input manager reads its layout): the US layout, whose keys never
    // change the keymap.
    if !device.ensure_extras(&[]) {
        return None;
    }
    DEVICE.with(|d| *d.borrow_mut() = device.clone()); // leaf
    input.new_keyboard(upcast!(device.clone(), dyn IKeyboard));
    // Announcing a keyboard makes it the seat's active one. A keyboard that was active stays so until the device types
    // (`InputManager::on_keyboard_key` makes the sending keyboard active). With none, the device stays the active one:
    // the seat keeps a keyboard while clients hold `wl_keyboard`s, and a physical keyboard that comes later takes over.
    if previous.valid()
        && let Some(seat) = crate::managers::seat_manager::G_SEAT_MANAGER.try_pin()
    {
        seat.set_keyboard(previous);
    }
    // Clients learn that the seat has a keyboard and hold a `wl_keyboard` before the first key.
    input.update_capabilities();
    Some(device)
}

/// The keysym a character types: line breaks are Return, a tab is Tab, a
/// backspace is BackSpace; `None` for a character without a keysym.
pub(crate) fn keysym_of(c: char) -> Option<Keysym> {
    match c {
        '\n' | '\r' => Some(XKB_KEY_Return),
        '\t' => Some(XKB_KEY_Tab),
        '\u{8}' => Some(XKB_KEY_BackSpace),
        _ => {
            let keysym = xkb_utf32_to_keysym(c as u32);
            (keysym != XKB_KEY_NoSymbol).then_some(keysym)
        }
    }
}

/// The real modifiers' mask of `modifiers`.
fn mask_of(modifiers: HeldModifiers) -> u32 {
    let mut mask = 0;
    if modifiers.contains(HeldModifiers::SHIFT) {
        mask |= SHIFT_MASK;
    }
    if modifiers.contains(HeldModifiers::CONTROL) {
        mask |= CONTROL_MASK;
    }
    if modifiers.contains(HeldModifiers::ALT) {
        mask |= ALT_MASK;
    }
    if modifiers.contains(HeldModifiers::LOGO) {
        mask |= LOGO_MASK;
    }
    mask
}

/// Types `text`, in runs of at most `MAX_EXTRAS` distinct characters without
/// a US key (one keymap per run); a shifted character gets Shift around it.
fn type_now(device: &ShellKeyboard, text: &str) {
    let keysyms: Vec<Keysym> = text.chars().filter_map(keysym_of).collect();
    let mut run: Vec<Keysym> = Vec::new();
    let mut extras: Vec<Keysym> = Vec::new();
    for keysym in keysyms {
        if us_place(keysym).is_none() && !extras.contains(&keysym) {
            if extras.len() == MAX_EXTRAS {
                tap_run(device, &run, &extras);
                run.clear();
                extras.clear();
            }
            extras.push(keysym);
        }
        run.push(keysym);
    }
    tap_run(device, &run, &extras);
}

fn tap_run(device: &ShellKeyboard, run: &[Keysym], extras: &[Keysym]) {
    if run.is_empty() || !device.ensure_extras(extras) {
        return;
    }
    for keysym in run {
        tap(device, *keysym, 0);
    }
}

/// The key `keysym` with `modifiers` held around it (and Shift when the
/// keysym is on its key's shifted level).
fn key_now(device: &ShellKeyboard, keysym: Keysym, modifiers: HeldModifiers) {
    if !device.ensure_extras(&[keysym]) {
        return;
    }
    tap(device, keysym, mask_of(modifiers));
}

/// Presses and releases the key of `keysym` with the modifiers `mask` held,
/// plus Shift for a shifted keysym.
fn tap(device: &ShellKeyboard, keysym: Keysym, mask: u32) {
    let Some(place) = device.place_of(keysym) else {
        return;
    };
    let mask = if place.shift { mask | SHIFT_MASK } else { mask };
    if mask != 0 {
        device.set_modifiers(mask);
    }
    device.key(place.code, true);
    device.key(place.code, false);
    if mask != 0 {
        device.set_modifiers(0);
    }
}

/// Forgets the device (the compositor's teardown, tests).
pub fn reset() {
    PENDING.with(|p| p.borrow_mut().clear()); // leaf
    DEVICE.with(|d| *d.borrow_mut() = Sp::null()); // leaf
}
