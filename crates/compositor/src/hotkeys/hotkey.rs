// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// The trigger and deny-reason enums are `TriggerType` and `DenyReason`; `Trigger` has `type_` for its type, and `BindResult` is the hotkeys' own result type (the keybinds have another).
// The string and trigger accessors (`app_id`, `description`, `trigger`) return copies, since the members are `Mut`.
// The `triggered` and `released` signals carry `(serial, time_ms)` as one tuple argument.
// The Linux input event codes of the auxiliary buttons (`linux/input-event-codes.h`) are constants of this file.
// The manager's access to the hotkey's internals is `pub(crate)`.

use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::signal::SignalT;
use hyperwm_utils::upcast;
use hyperwm_xkb::keymap::{xkb_keymap_key_get_syms_by_level, xkb_keymap_num_layouts_for_key};
use hyperwm_xkb::keysym::xkb_keysym_get_name;
use hyperwm_xkb::keysym_case_mappings::xkb_keysym_to_lower;
use hyperwm_xkb::keysym_utf::xkb_keysym_to_utf32;
use hyperwm_xkb::xkbcommon::xkbcommon::Keysym;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::{
    XKB_KEY_Hyper_R, XKB_KEY_ISO_Level3_Latch, XKB_KEY_ISO_Level3_Lock, XKB_KEY_ISO_Level3_Shift,
    XKB_KEY_ISO_Level5_Latch, XKB_KEY_ISO_Level5_Lock, XKB_KEY_ISO_Level5_Shift, XKB_KEY_KP_Equal,
    XKB_KEY_KP_Space, XKB_KEY_Mode_switch, XKB_KEY_Num_Lock, XKB_KEY_Scroll_Lock, XKB_KEY_Shift_L,
};

use crate::compositor::G_COMPOSITOR;
use crate::devices::i_hid::IHID;
use crate::devices::i_keyboard::IKeyboard;
use crate::hotkeys::manager::mgr;
use crate::input::keys::{
    MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_META, MODIFIER_NONE, MODIFIER_SHIFT, ModifierMask,
};

/// `BTN_SIDE` (linux/input-event-codes.h).
const BTN_SIDE: u32 = 0x113;
const BTN_EXTRA: u32 = 0x114;
const BTN_FORWARD: u32 = 0x115;
const BTN_BACK: u32 = 0x116;
const BTN_TASK: u32 = 0x117;

/// The kind of input a hotkey triggers on: a key or a button.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TriggerType {
    #[default]
    Key = 0,
    Button,
}

/// Why a hotkey was denied.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DenyReason {
    AlreadyBound = 0,
    NotPermitted,
}

/// Whether the keysym is a modifier key.
#[allow(non_upper_case_globals)] // the keysym constants are named as libxkbcommon's
fn is_modifier_keysym(sym: Keysym) -> bool {
    match sym {
        XKB_KEY_ISO_Level3_Shift
        | XKB_KEY_ISO_Level3_Latch
        | XKB_KEY_ISO_Level3_Lock
        | XKB_KEY_ISO_Level5_Shift
        | XKB_KEY_ISO_Level5_Latch
        | XKB_KEY_ISO_Level5_Lock
        | XKB_KEY_Mode_switch
        | XKB_KEY_Num_Lock
        | XKB_KEY_Scroll_Lock => return true,
        _ => {}
    }
    (XKB_KEY_Shift_L..=XKB_KEY_Hyper_R).contains(&sym)
}

/// Whether the keysym is a keypad key.
fn is_keypad_keysym(sym: Keysym) -> bool {
    (XKB_KEY_KP_Space..=XKB_KEY_KP_Equal).contains(&sym)
}

/// The name of the keysym, or an empty string without one.
fn keysym_name(sym: Keysym) -> String {
    // the name is cut to 63 characters, as a 64-byte buffer with its NUL would hold
    match xkb_keysym_get_name(sym) {
        Some(name) if !name.is_empty() => name.chars().take(63).collect(),
        _ => String::new(),
    }
}

/// Whether the keysym is a dead key.
fn is_dead_keysym(sym: Keysym) -> bool {
    keysym_name(sym).starts_with("dead_")
}

/// Whether the button is one of the auxiliary buttons.
fn is_auxiliary_button(button: u32) -> bool {
    matches!(
        button,
        BTN_SIDE | BTN_EXTRA | BTN_FORWARD | BTN_BACK | BTN_TASK
    )
}

/// Whether the keycode produces the keysym on the keyboard's keymap.
fn key_produces_keysym(keyboard: &Sp<dyn IKeyboard>, keycode: u32, sym: Keysym) -> bool {
    let Some(keymap) = keyboard.keyboard_base().xkb_keymap.get() else {
        return false;
    };

    let layouts = xkb_keymap_num_layouts_for_key(&keymap, keycode);
    for layout in 0..layouts {
        let syms = xkb_keymap_key_get_syms_by_level(&keymap, keycode, layout, 0);
        if syms.contains(&sym) {
            return true;
        }
    }

    false
}

/// The label of the modifiers, such as `SUPER+`.
fn mods_label(mods: ModifierMask) -> String {
    let mut out = String::new();
    if mods & MODIFIER_META != MODIFIER_NONE {
        out += "SUPER+";
    }
    if mods & MODIFIER_CTRL != MODIFIER_NONE {
        out += "CTRL+";
    }
    if mods & MODIFIER_ALT != MODIFIER_NONE {
        out += "ALT+";
    }
    if mods & MODIFIER_SHIFT != MODIFIER_NONE {
        out += "SHIFT+";
    }
    out
}

/// The next serial of the display.
fn next_serial() -> u32 {
    G_COMPOSITOR.pin().display().next_serial()
}

/// What a hotkey triggers on: a key or a button, its code and the modifiers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trigger {
    pub type_: TriggerType,
    /// A keysym or a button code.
    pub code: u32,
    pub mods: ModifierMask,
}

impl Trigger {
    /// Whether the trigger is a tap of a modifier key.
    pub fn is_tap(&self) -> bool {
        self.type_ == TriggerType::Key && is_modifier_keysym(self.code)
    }

    /// Whether a client may bind the trigger: triggers with Ctrl, Alt or Super, auxiliary buttons, modifier and keypad keys, and keys that produce no text.
    pub fn permitted(&self) -> bool {
        if self.mods & (MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_META) != MODIFIER_NONE {
            return true;
        }

        if self.type_ == TriggerType::Button {
            return is_auxiliary_button(self.code);
        }

        if is_modifier_keysym(self.code) {
            return true;
        }
        if is_keypad_keysym(self.code) {
            return true;
        }
        if is_dead_keysym(self.code) {
            return false;
        }
        xkb_keysym_to_utf32(self.code) == 0
    }

    /// The label of the trigger, such as `SUPER+Return` or `mouse:272`.
    pub fn label(&self) -> String {
        if self.type_ == TriggerType::Button {
            return format!("{}mouse:{}", mods_label(self.mods), self.code);
        }
        format!("{}{}", mods_label(self.mods), keysym_name(self.code))
    }
}

/// The result of binding a hotkey: the deny reason, if any, and a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BindResult {
    pub denied: Option<DenyReason>,
    pub message: String,
}

/// The signals of a hotkey.
#[derive(Default)]
pub struct HotkeyEvents {
    /// Emitted when the hotkey triggers: serial, time in milliseconds.
    pub triggered: SignalT<(u32, u32)>,
    /// Emitted when the hotkey is released: serial, time in milliseconds.
    pub released: SignalT<(u32, u32)>,
    /// Emitted when the binding is revoked: message.
    pub revoked: SignalT<String>,
}

/// One global hotkey. Owned by the protocol object that
/// requested it, tracked weakly by the manager.
#[derive(Default)]
pub struct Hotkey {
    /// The hotkey's signals.
    pub events: HotkeyEvents,

    trigger: Mut<Trigger>,
    app_id: Mut<String>,
    description: Mut<String>,
    pub(crate) bound: Mut<bool>,

    held: Mut<bool>,
    tap_pending: Mut<bool>,
    held_code: Mut<u32>,
    held_device: Mut<Wp<dyn IHID>>,
}

impl Object for Hotkey {}
hyperwm_utils::impl_castable!(Hotkey);

impl Hotkey {
    /// Binds the hotkey to `trigger` unless the manager denies it.
    pub fn commit(&self, trigger: &Trigger, app_id: &str, description: &str) -> BindResult {
        let mut normalized = *trigger;
        if normalized.type_ == TriggerType::Key {
            normalized.code = xkb_keysym_to_lower(normalized.code);
        }

        let result = mgr().pin().check(self, &normalized);
        if result.denied.is_some() {
            return result;
        }

        if self.trigger.get() != normalized {
            self.reset_held();
        }

        self.trigger.set(normalized);
        self.app_id.set(app_id.to_string());
        self.description.set(description.to_string());
        self.bound.set(true);
        result
    }

    /// Whether the hotkey is bound.
    pub fn bound(&self) -> bool {
        self.bound.get()
    }

    /// The trigger of the hotkey.
    pub fn trigger(&self) -> Trigger {
        self.trigger.get()
    }

    /// The application id the hotkey was bound with.
    pub fn app_id(&self) -> String {
        self.app_id.get()
    }

    /// The description the hotkey was bound with.
    pub fn description(&self) -> String {
        self.description.get()
    }

    /// Revokes the binding and emits `revoked` with `message`.
    pub(crate) fn revoke(&self, message: &str) {
        if !self.bound.get() {
            return;
        }

        self.bound.set(false);
        self.reset_held();
        self.events.revoked.emit(message.to_string());
    }

    /// Forgets the held key or button and a pending tap.
    fn reset_held(&self) {
        self.held.set(false);
        self.tap_pending.set(false);
        self.held_code.set(0);
        self.held_device.reset();
    }

    /// Cancels a pending tap, unless it is the one of `except_code` on `except_device`.
    pub(crate) fn cancel_tap(&self, except_code: u32, except_device: &Wp<dyn IHID>) {
        if !self.held.get() || !self.tap_pending.get() {
            return;
        }
        if except_code != 0
            && self.held_code.get() == except_code
            && self.held_device.get() == *except_device
        {
            return;
        }

        self.reset_held();
    }

    /// Handles the press of the trigger; returns true if the event is consumed.
    fn press(&self, code: u32, device: Wp<dyn IHID>, time_ms: u32) -> bool {
        self.held.set(true);
        self.held_code.set(code);
        self.held_device.set(device);

        if self.trigger.get().is_tap() {
            self.tap_pending.set(true);
            return false;
        }

        self.events.triggered.emit((next_serial(), time_ms));
        true
    }

    /// Handles the release of the trigger; returns true if the event is consumed.
    fn release(&self, code: u32, device: &Wp<dyn IHID>, time_ms: u32) -> bool {
        if !self.held.get() || self.held_code.get() != code || self.held_device.get() != *device {
            return false;
        }

        let tap = self.tap_pending.get();
        self.reset_held();

        if tap {
            self.events.triggered.emit((next_serial(), time_ms));
        }
        self.events.released.emit((next_serial(), time_ms));
        !tap
    }

    /// Handles a key event; returns true if the hotkey consumed it.
    pub(crate) fn on_key(
        &self,
        keycode: u32,
        keyboard: &Sp<dyn IKeyboard>,
        pressed: bool,
        mods: ModifierMask,
        time_ms: u32,
        locked: bool,
    ) -> bool {
        let device: Wp<dyn IHID> = upcast!(keyboard, dyn IHID).downgrade();

        if self.held.get() && self.held_device.get().expired() {
            self.reset_held();
        }

        if !pressed {
            return self.release(keycode, &device, time_ms);
        }

        let trigger = self.trigger.get();
        if locked || !self.bound.get() || self.held.get() || trigger.type_ != TriggerType::Key {
            return false;
        }
        if trigger.mods != mods || !key_produces_keysym(keyboard, keycode, trigger.code) {
            return false;
        }

        self.press(keycode, device, time_ms)
    }

    /// Handles a button event; returns true if the hotkey consumed it.
    pub(crate) fn on_button(
        &self,
        button: u32,
        pointer: &Sp<dyn IHID>,
        pressed: bool,
        mods: ModifierMask,
        time_ms: u32,
        locked: bool,
    ) -> bool {
        let device: Wp<dyn IHID> = pointer.downgrade();

        if self.held.get() && self.held_device.get().expired() {
            self.reset_held();
        }

        if !pressed {
            return self.release(button, &device, time_ms);
        }

        let trigger = self.trigger.get();
        if locked || !self.bound.get() || self.held.get() || trigger.type_ != TriggerType::Button {
            return false;
        }
        if trigger.mods != mods || trigger.code != button {
            return false;
        }

        self.press(button, device, time_ms)
    }

    /// The trigger without the copy, for the manager's checks.
    pub(crate) fn trigger_value(&self) -> Trigger {
        self.trigger.get()
    }
}
