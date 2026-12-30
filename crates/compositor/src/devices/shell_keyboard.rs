// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM: the embedded shell's virtual keyboard (contract 1.9;
// docs/DESKTOP.md section 4.12). A keyboard device of the compositor's own,
// without a client. Its keymap is a US PC layout on the real PC keycodes
// (evdev codes of linux/input-event-codes.h plus 8): every keysym that has a
// key there is typed on that key, with Shift for the shifted characters, so
// clients that read the physical key (Chromium and Electron take the DOM
// `code` from it) see the right one: Return on KEY_ENTER, not on some spare
// key. Characters without a key there (letters with diacritics, the euro
// sign) go on the spare keys F13 to F24, at most twelve at a time; a new one
// rebuilds the keymap. No key ever uses keycode 8 (evdev 0), which clients
// drop. Its keys go through the input manager like a client's virtual
// keyboard that an input method owns: past the hotkeys and key bindings
// (`InputManager::should_ignore_virtual_keyboard`).

//! The shell's virtual keyboard device.

use std::cell::RefCell;

use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Object, Sp, make_shared_cyclic};
use hyperwm_utils::upcast;
use hyperwm_xkb::context::xkb_context_new;
use hyperwm_xkb::keymap::xkb_keymap_new_from_string;
use hyperwm_xkb::keysym::xkb_keysym_get_name;
use hyperwm_xkb::{
    Keysym, XKB_CONTEXT_NO_FLAGS, XKB_KEYMAP_COMPILE_NO_FLAGS, XKB_KEYMAP_FORMAT_TEXT_V1,
};

use crate::devices::i_hid::{HidBase, HidType, IHID};
use crate::devices::i_keyboard::{
    IKeyboard, KeyboardBase, KeyboardKeyEvent, KeyboardKeymapEvent, i_keyboard_destructor,
    i_keyboard_get_capabilities_base, i_keyboard_get_type_base,
};
use crate::helpers::time::time;

/// The device's name (`hyperctl devices`).
pub const SHELL_KEYBOARD_NAME: &str = "hyperwm-shell-keyboard";

/// The spare keys for characters without a key on the US layout: F13 to F24
/// (evdev 183 to 194), keys that keyboards rarely have and that clients map
/// to a key of their own.
const EXTRA_CODES: [u32; 12] = [183, 184, 185, 186, 187, 188, 189, 190, 191, 192, 193, 194];

/// How many characters without a US key the keymap holds at once.
pub const MAX_EXTRAS: usize = EXTRA_CODES.len();

/// The US PC layout: a keysym, its evdev code, and whether Shift types it.
/// Letters, digits and the US punctuation are their Latin-1 keysyms (equal
/// to the characters' codes); the named keys are XKB keysyms.
#[rustfmt::skip]
const US_LAYOUT: &[(Keysym, u32, bool)] = &[
    // Letters.
    (0x61, 30, false), (0x41, 30, true), // a A
    (0x62, 48, false), (0x42, 48, true), // b B
    (0x63, 46, false), (0x43, 46, true), // c C
    (0x64, 32, false), (0x44, 32, true), // d D
    (0x65, 18, false), (0x45, 18, true), // e E
    (0x66, 33, false), (0x46, 33, true), // f F
    (0x67, 34, false), (0x47, 34, true), // g G
    (0x68, 35, false), (0x48, 35, true), // h H
    (0x69, 23, false), (0x49, 23, true), // i I
    (0x6a, 36, false), (0x4a, 36, true), // j J
    (0x6b, 37, false), (0x4b, 37, true), // k K
    (0x6c, 38, false), (0x4c, 38, true), // l L
    (0x6d, 50, false), (0x4d, 50, true), // m M
    (0x6e, 49, false), (0x4e, 49, true), // n N
    (0x6f, 24, false), (0x4f, 24, true), // o O
    (0x70, 25, false), (0x50, 25, true), // p P
    (0x71, 16, false), (0x51, 16, true), // q Q
    (0x72, 19, false), (0x52, 19, true), // r R
    (0x73, 31, false), (0x53, 31, true), // s S
    (0x74, 20, false), (0x54, 20, true), // t T
    (0x75, 22, false), (0x55, 22, true), // u U
    (0x76, 47, false), (0x56, 47, true), // v V
    (0x77, 17, false), (0x57, 17, true), // w W
    (0x78, 45, false), (0x58, 45, true), // x X
    (0x79, 21, false), (0x59, 21, true), // y Y
    (0x7a, 44, false), (0x5a, 44, true), // z Z
    // Digits and what Shift types on them.
    (0x31, 2, false), (0x21, 2, true), // 1 !
    (0x32, 3, false), (0x40, 3, true), // 2 @
    (0x33, 4, false), (0x23, 4, true), // 3 #
    (0x34, 5, false), (0x24, 5, true), // 4 $
    (0x35, 6, false), (0x25, 6, true), // 5 %
    (0x36, 7, false), (0x5e, 7, true), // 6 ^
    (0x37, 8, false), (0x26, 8, true), // 7 &
    (0x38, 9, false), (0x2a, 9, true), // 8 *
    (0x39, 10, false), (0x28, 10, true), // 9 (
    (0x30, 11, false), (0x29, 11, true), // 0 )
    // Punctuation and space.
    (0x2d, 12, false), (0x5f, 12, true), // - _
    (0x3d, 13, false), (0x2b, 13, true), // = +
    (0x5b, 26, false), (0x7b, 26, true), // [ {
    (0x5d, 27, false), (0x7d, 27, true), // ] }
    (0x3b, 39, false), (0x3a, 39, true), // ; :
    (0x27, 40, false), (0x22, 40, true), // ' "
    (0x60, 41, false), (0x7e, 41, true), // ` ~
    (0x5c, 43, false), (0x7c, 43, true), // \ |
    (0x2c, 51, false), (0x3c, 51, true), // , <
    (0x2e, 52, false), (0x3e, 52, true), // . >
    (0x2f, 53, false), (0x3f, 53, true), // / ?
    (0x20, 57, false), // space
    // Named keys.
    (0xff1b, 1, false),   // Escape
    (0xff08, 14, false),  // BackSpace
    (0xff09, 15, false),  // Tab
    (0xff0d, 28, false),  // Return
    (0xffe3, 29, false),  // Control_L
    (0xffe1, 42, false),  // Shift_L
    (0xffe2, 54, false),  // Shift_R
    (0xffe9, 56, false),  // Alt_L
    (0xffe5, 58, false),  // Caps_Lock
    (0xffbe, 59, false),  // F1
    (0xffbf, 60, false),  // F2
    (0xffc0, 61, false),  // F3
    (0xffc1, 62, false),  // F4
    (0xffc2, 63, false),  // F5
    (0xffc3, 64, false),  // F6
    (0xffc4, 65, false),  // F7
    (0xffc5, 66, false),  // F8
    (0xffc6, 67, false),  // F9
    (0xffc7, 68, false),  // F10
    (0xff7f, 69, false),  // Num_Lock
    (0xff14, 70, false),  // Scroll_Lock
    (0xffc8, 87, false),  // F11
    (0xffc9, 88, false),  // F12
    (0xffe4, 97, false),  // Control_R
    (0xff61, 99, false),  // Print
    (0xffea, 100, false), // Alt_R
    (0xff50, 102, false), // Home
    (0xff52, 103, false), // Up
    (0xff55, 104, false), // Page_Up
    (0xff51, 105, false), // Left
    (0xff53, 106, false), // Right
    (0xff57, 107, false), // End
    (0xff54, 108, false), // Down
    (0xff56, 109, false), // Page_Down
    (0xff63, 110, false), // Insert
    (0xffff, 111, false), // Delete
    (0xff13, 119, false), // Pause
    (0xffeb, 125, false), // Super_L
    (0xffec, 126, false), // Super_R
    (0xff67, 127, false), // Menu
];

/// The real modifiers of the US layout's modifier keys (`modifier_map`).
const MODIFIER_KEYS: &[(&str, &[u32])] = &[
    ("Shift", &[42, 54]),
    ("Lock", &[58]),
    ("Control", &[29, 97]),
    ("Mod1", &[56, 100]),
    ("Mod4", &[125, 126]),
];

/// Where a keysym is typed: the evdev code of its key, and whether Shift is
/// held for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyPlace {
    /// The evdev code (`wl_keyboard` key).
    pub code: u32,
    /// Whether the keysym is on the key's shifted level.
    pub shift: bool,
}

/// The place of `keysym` on the US layout, if it has a key there.
pub fn us_place(keysym: Keysym) -> Option<KeyPlace> {
    US_LAYOUT
        .iter()
        .find(|(k, _, _)| *k == keysym)
        .map(|(_, code, shift)| KeyPlace {
            code: *code,
            shift: *shift,
        })
}

/// The shell's virtual keyboard.
pub struct ShellKeyboard {
    hid: HidBase,
    keyboard: KeyboardBase,
    /// The characters on the spare keys, in `EXTRA_CODES` order.
    extras: RefCell<Vec<Keysym>>,
}

impl Object for ShellKeyboard {
    fn destructor(&self) {
        i_keyboard_destructor(self);
    }
}

hyperwm_utils::impl_castable!(ShellKeyboard: dyn IHID, dyn IKeyboard);

impl IHID for ShellKeyboard {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        i_keyboard_get_capabilities_base(self)
    }

    fn get_type(&self) -> HidType {
        i_keyboard_get_type_base(self)
    }
}

impl IKeyboard for ShellKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.keyboard
    }

    fn is_virtual(&self) -> bool {
        true
    }

    fn is_shell_keyboard(&self) -> bool {
        true
    }

    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        Sp::null()
    }
}

impl ShellKeyboard {
    /// A new device without a keymap. It is not announced: the caller gives
    /// it its keymap ([`ShellKeyboard::ensure_extras`]) and hands it to the
    /// input manager.
    pub fn create() -> Sp<ShellKeyboard> {
        let keyboard = make_shared_cyclic(|_| ShellKeyboard {
            hid: HidBase::default(),
            keyboard: KeyboardBase::default(),
            extras: RefCell::new(Vec::new()),
        });
        keyboard
            .keyboard
            .self_
            .set(upcast!(keyboard.downgrade(), dyn IKeyboard));
        keyboard.hid.device_name.set(SHELL_KEYBOARD_NAME.into());
        // Its modifiers are its own: they never join a physical keyboard's.
        keyboard.keyboard.share_states.set(false);
        keyboard.keyboard.share_states_auto.set(false);
        // Its keymap is its own: the configured layout (`kb_layout`, ...) never replaces it.
        keyboard.keyboard.keymap_overridden.set(true);
        keyboard
    }

    /// Makes sure the keymap holds the US layout and every character of
    /// `extras` (keysyms without a US key, at most [`MAX_EXTRAS`] distinct
    /// ones) on a spare key: when one is missing, the keymap is rebuilt with
    /// the spare keys' old characters and the new ones (or with the new ones
    /// alone when both do not fit) and announced. False when the keymap
    /// cannot be compiled.
    pub fn ensure_extras(&self, extras: &[Keysym]) -> bool {
        let missing: Vec<Keysym> = {
            let known = self.extras.borrow();
            let mut missing = Vec::new();
            for keysym in extras {
                if us_place(*keysym).is_none()
                    && !known.contains(keysym)
                    && !missing.contains(keysym)
                {
                    missing.push(*keysym);
                }
            }
            missing
        };
        if missing.is_empty() && self.keyboard.xkb_keymap.get().is_some() {
            return true;
        }
        let mut next = self.extras.borrow().clone();
        if next.len() + missing.len() > MAX_EXTRAS {
            next.clear();
            for keysym in extras {
                if us_place(*keysym).is_none() && !next.contains(keysym) {
                    next.push(*keysym);
                }
            }
        } else {
            next.extend(missing);
        }
        next.truncate(MAX_EXTRAS);

        let Some(context) = xkb_context_new(XKB_CONTEXT_NO_FLAGS) else {
            crate::log!(Err, "shell keyboard: no xkb context");
            return false;
        };
        let Some(keymap) = xkb_keymap_new_from_string(
            &context,
            &keymap_text(&next),
            XKB_KEYMAP_FORMAT_TEXT_V1,
            XKB_KEYMAP_COMPILE_NO_FLAGS,
        ) else {
            crate::log!(Err, "shell keyboard: its keymap does not compile");
            return false;
        };
        *self.extras.borrow_mut() = next;

        // As a client's virtual keyboard takes a new keymap (devices::virtual_keyboard).
        self.keyboard.xkb_keymap.set(Some(keymap.clone()));
        self.keyboard.keymap_overridden.set(true);
        self.update_xkb_translation_state(self.keyboard.xkb_keymap.get());
        self.update_keymap_fd();
        self.keyboard
            .keyboard_events
            .keymap
            .emit(KeyboardKeymapEvent {
                keymap: Some(keymap),
            });
        true
    }

    /// Where `keysym` is typed in the current keymap: its US key, or the
    /// spare key it is on.
    pub fn place_of(&self, keysym: Keysym) -> Option<KeyPlace> {
        us_place(keysym).or_else(|| {
            self.extras
                .borrow()
                .iter()
                .position(|k| *k == keysym)
                .map(|index| KeyPlace {
                    code: EXTRA_CODES[index],
                    shift: false,
                })
        })
    }

    /// Presses or releases the key with the evdev code `code`.
    pub fn key(&self, code: u32, pressed: bool) {
        self.update_pressed(code, pressed);
        self.keyboard.keyboard_events.key.emit(KeyboardKeyEvent {
            time_ms: time::millis_steady(&time::steady_now()) as u32,
            keycode: code,
            state: if pressed {
                wayland::WlKeyboardKeyState::PRESSED
            } else {
                wayland::WlKeyboardKeyState::RELEASED
            },
            ..Default::default()
        });
    }

    /// Sets the depressed modifiers (a mask of the keymap's real modifiers);
    /// `update_modifiers` announces them when they change.
    pub fn set_modifiers(&self, depressed: u32) {
        self.update_modifiers(depressed, 0, 0, 0);
    }
}

/// The name of `keysym` in a keymap's text.
fn keysym_name(keysym: Keysym) -> String {
    xkb_keysym_get_name(keysym).unwrap_or_else(|| format!("0x{keysym:x}"))
}

/// The keymap text: the US layout on its PC keycodes, with the modifier map
/// of its modifier keys, and `extras` on the spare keys; the complete types
/// and compatibility of the system's XKB data give the real modifiers their
/// usual meaning.
pub fn keymap_text(extras: &[Keysym]) -> String {
    // The keys of the US layout with their levels, in code order.
    let mut keys: Vec<(u32, Vec<Keysym>, Vec<Keysym>)> = Vec::new();
    for (keysym, code, shift) in US_LAYOUT {
        let index = match keys.iter().position(|(c, _, _)| c == code) {
            Some(index) => index,
            None => {
                keys.push((*code, Vec::new(), Vec::new()));
                keys.len() - 1
            }
        };
        if *shift {
            keys[index].2.push(*keysym);
        } else {
            keys[index].1.push(*keysym);
        }
    }
    keys.sort_by_key(|(code, _, _)| *code);

    let mut keycodes = String::new();
    let mut symbols = String::new();
    for (code, plain, shifted) in &keys {
        let keycode = code + 8;
        keycodes.push_str(&format!("    <I{keycode}> = {keycode};\n"));
        let mut levels: Vec<String> = plain.iter().map(|k| keysym_name(*k)).collect();
        if !shifted.is_empty() {
            if levels.is_empty() {
                levels.push("NoSymbol".into());
            }
            levels.extend(shifted.iter().map(|k| keysym_name(*k)));
        }
        symbols.push_str(&format!(
            "    key <I{keycode}> {{ [ {} ] }};\n",
            levels.join(", ")
        ));
    }
    for (modifier, codes) in MODIFIER_KEYS {
        let names: Vec<String> = codes.iter().map(|c| format!("<I{}>", c + 8)).collect();
        symbols.push_str(&format!(
            "    modifier_map {modifier} {{ {} }};\n",
            names.join(", ")
        ));
    }
    for (index, keysym) in extras.iter().enumerate() {
        let keycode = EXTRA_CODES[index] + 8;
        keycodes.push_str(&format!("    <I{keycode}> = {keycode};\n"));
        symbols.push_str(&format!(
            "    key <I{keycode}> {{ [ {} ] }};\n",
            keysym_name(*keysym)
        ));
    }
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes \"(unnamed)\" {{\n    minimum = 8;\n    maximum = 255;\n{keycodes}}};\n\
         xkb_types \"(unnamed)\" {{ include \"complete\" }};\n\
         xkb_compatibility \"(unnamed)\" {{ include \"complete\" }};\n\
         xkb_symbols \"(unnamed)\" {{\n{symbols}}};\n\
         }};\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_us_keysym_has_one_place_and_no_key_uses_evdev_zero() {
        for (index, (keysym, code, _)) in US_LAYOUT.iter().enumerate() {
            assert_ne!(*code, 0, "keysym 0x{keysym:x}");
            assert!(
                !US_LAYOUT[..index].iter().any(|(k, _, _)| k == keysym),
                "keysym 0x{keysym:x} twice"
            );
            assert!(
                !EXTRA_CODES.contains(code),
                "keysym 0x{keysym:x} on a spare key"
            );
        }
        // A key holds one plain and at most one shifted keysym.
        for (_, code, _) in US_LAYOUT {
            let plain = US_LAYOUT.iter().filter(|(_, c, s)| c == code && !s).count();
            let shifted = US_LAYOUT.iter().filter(|(_, c, s)| c == code && *s).count();
            assert_eq!(plain, 1, "evdev {code}");
            assert!(shifted <= 1, "evdev {code}");
        }
    }

    #[test]
    fn the_keymap_compiles_with_and_without_extras() {
        let context = xkb_context_new(XKB_CONTEXT_NO_FLAGS).expect("xkb context");
        for extras in [&[][..], &[0x1bf, 0x20ac][..]] {
            assert!(
                xkb_keymap_new_from_string(
                    &context,
                    &keymap_text(extras),
                    XKB_KEYMAP_FORMAT_TEXT_V1,
                    XKB_KEYMAP_COMPILE_NO_FLAGS,
                )
                .is_some(),
                "{extras:x?}"
            );
        }
    }
}
