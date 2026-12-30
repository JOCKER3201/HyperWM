// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// The manager is created on the first call of `mgr()`, and `reset_mgr` is its teardown.
// The config reload listener finds the manager through `mgr()` when the event fires.
// A hotkey that expired while the manager walks its list is skipped.
// The manager's access to the hotkeys' internals is `pub(crate)`.
// `keybinds::ensure_mgr()` creates the keybind manager on its first call.

use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Wp, make_shared, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::compositor::G_COMPOSITOR;
use crate::devices::i_hid::IHID;
use crate::devices::i_keyboard::{IKeyboard, KeyboardKeyEvent};
use crate::devices::i_pointer::{IPointer, PointerButtonEvent};
use crate::event::event_bus::bus;
use crate::hotkeys::hotkey::{BindResult, DenyReason, Hotkey, Trigger, TriggerType};
use crate::input::keys::{
    MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_META, MODIFIER_NONE, MODIFIER_SHIFT, ModifierMask,
};
use crate::keybinds::bind::PBind;
use crate::keybinds::manager as keybinds;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;

use hyperwm_protocols::wayland;

/// The modifiers a hotkey can be bound with.
const RELEVANT_MODS: ModifierMask =
    ModifierMask(MODIFIER_SHIFT.0 | MODIFIER_CTRL.0 | MODIFIER_ALT.0 | MODIFIER_META.0);

/// The protocol's Shift modifier bit.
const PROTO_MOD_SHIFT: u32 = 1;
/// The protocol's Ctrl modifier bit.
const PROTO_MOD_CTRL: u32 = 2;
/// The protocol's Alt modifier bit.
const PROTO_MOD_ALT: u32 = 4;
/// The protocol's Super modifier bit.
const PROTO_MOD_SUPER: u32 = 8;

/// The label of a keybind: its description, else its handler and argument.
fn keybind_label(bind: &PBind) -> String {
    let metadata = bind.metadata();
    if let Some(description) = &metadata.description
        && !description.is_empty()
    {
        return description.clone();
    }
    if !metadata.argument.is_empty() {
        return format!("{}, {}", metadata.handler, metadata.argument);
    }
    metadata.handler.clone()
}

/// The modifier mask of the protocol's modifier bits.
pub fn mods_from_protocol(mods: u32) -> ModifierMask {
    let mut out = MODIFIER_NONE;
    if mods & PROTO_MOD_SHIFT != 0 {
        out |= MODIFIER_SHIFT;
    }
    if mods & PROTO_MOD_CTRL != 0 {
        out |= MODIFIER_CTRL;
    }
    if mods & PROTO_MOD_ALT != 0 {
        out |= MODIFIER_ALT;
    }
    if mods & PROTO_MOD_SUPER != 0 {
        out |= MODIFIER_META;
    }
    out
}

/// Whether `mods` has only bits the protocol defines.
pub fn valid_protocol_mods(mods: u32) -> bool {
    (mods & !(PROTO_MOD_SHIFT | PROTO_MOD_CTRL | PROTO_MOD_ALT | PROTO_MOD_SUPER)) == 0
}

/// The shared backend of the client-managed global
/// hotkey protocols (vicinae-hotkey-v1, xx-hotkey-v1).
pub struct HotkeyManager {
    /// The hotkeys the manager tracks.
    hotkeys: Mut<Vec<Wp<Hotkey>>>,
    /// The listener of the config reload event.
    reload_listener: Mut<ListenerHandle>,
}

impl Object for HotkeyManager {}
hyperwm_utils::impl_castable!(HotkeyManager);

impl Default for HotkeyManager {
    fn default() -> Self {
        Self::new()
    }
}

impl HotkeyManager {
    /// Creates the manager and listens to config reloads.
    pub fn new() -> Self {
        let reload_listener = bus().events.config.reloaded.listen(|_| {
            if let Some(this) = HOTKEY_MANAGER.try_pin() {
                this.revoke_conflicting();
            }
        });

        HotkeyManager {
            hotkeys: Mut::new(Vec::new()),
            reload_listener: Mut::new(reload_listener),
        }
    }

    /// Creates a hotkey, tracked weakly.
    pub fn create(&self) -> Sp<Hotkey> {
        self.prune();
        let hk = make_shared(Hotkey::default());
        self.hotkeys.push(hk.downgrade());
        hk
    }

    /// Drops the hotkeys that expired.
    fn prune(&self) {
        self.hotkeys.erase_if(|hk| hk.expired());
    }

    /// Checks `trigger` for `self_`: whether it is permitted and does not clash with a keybind or another hotkey.
    pub(crate) fn check(&self, self_: &Hotkey, trigger: &Trigger) -> BindResult {
        if !trigger.permitted() {
            let message = if trigger.type_ == TriggerType::Button {
                "an unmodified button trigger must be an auxiliary button"
            } else {
                "an unmodified key trigger must not be a key that produces text"
            };
            return BindResult {
                denied: Some(DenyReason::NotPermitted),
                message: message.to_string(),
            };
        }

        for other in self.hotkeys.snapshot() {
            let hk = other.lock();
            if !hk.valid() || std::ptr::eq(&*hk, self_) || !hk.bound.get() {
                continue;
            }
            if hk.trigger_value() == *trigger {
                return BindResult {
                    denied: Some(DenyReason::AlreadyBound),
                    message: "the trigger is already bound by another hotkey".to_string(),
                };
            }
        }

        if trigger.type_ == TriggerType::Key {
            let conflict = keybinds::ensure_mgr()
                .pin()
                .find_conflicting_bind(trigger.code, trigger.mods);
            if conflict.valid() {
                return BindResult {
                    denied: Some(DenyReason::AlreadyBound),
                    message: format!(
                        "the trigger is reserved by a compositor keybind ({})",
                        keybind_label(&conflict)
                    ),
                };
            }
        }

        BindResult::default()
    }

    /// Revokes the hotkeys whose trigger a compositor keybind now reserves.
    fn revoke_conflicting(&self) {
        self.prune();

        for weak in self.hotkeys.snapshot() {
            let hk = weak.lock();
            if !hk.valid() || !hk.bound.get() || hk.trigger_value().type_ != TriggerType::Key {
                continue;
            }

            let trigger = hk.trigger_value();
            let conflict = keybinds::ensure_mgr()
                .pin()
                .find_conflicting_bind(trigger.code, trigger.mods);
            if !conflict.valid() {
                continue;
            }

            hk.revoke(&format!(
                "the trigger is now reserved by a compositor keybind ({})",
                keybind_label(&conflict)
            ));
        }
    }

    /// Cancels the pending taps, except the one of `except_code` on `except_device`.
    fn cancel_taps(&self, except_code: u32, except_device: &Wp<dyn IHID>) {
        for weak in self.hotkeys.snapshot() {
            if let Some(hk) = weak.try_pin() {
                hk.cancel_tap(except_code, except_device);
            }
        }
    }

    /// Handles a key event: true if a bound hotkey consumed it.
    pub fn on_key(&self, event: &KeyboardKeyEvent, keyboard: Sp<dyn IKeyboard>) -> bool {
        if !G_COMPOSITOR.pin().session_active.get() || !keyboard.keyboard_base().allow_binds.get() {
            return false;
        }

        self.prune();

        let keycode = event.keycode + 8;
        let pressed = event.state == wayland::WlKeyboardKeyState::PRESSED;
        let mods = G_INPUT_MANAGER.pin().get_mods_from_all_kbs() & RELEVANT_MODS;
        let locked = G_SESSION_LOCK_MANAGER.pin().is_session_locked();
        let device: Wp<dyn IHID> = upcast!(keyboard, dyn IHID).downgrade();
        let mut consumed = false;

        self.cancel_taps(if locked { 0 } else { keycode }, &device);

        for weak in self.hotkeys.snapshot() {
            let hk = weak.lock();
            if !hk.valid() {
                continue;
            }
            if hk.on_key(keycode, &keyboard, pressed, mods, event.time_ms, locked) {
                consumed = true;
            }
        }

        consumed
    }

    /// Handles a button event: true if a bound hotkey consumed it.
    pub fn on_button(&self, event: &PointerButtonEvent, pointer: Sp<dyn IPointer>) -> bool {
        if !G_COMPOSITOR.pin().session_active.get() {
            return false;
        }

        self.prune();

        let pressed = event.state == wayland::WlPointerButtonState::PRESSED;
        let mods = G_INPUT_MANAGER.pin().get_mods_from_all_kbs() & RELEVANT_MODS;
        let locked = G_SESSION_LOCK_MANAGER.pin().is_session_locked();
        let device: Sp<dyn IHID> = upcast!(pointer, dyn IHID);
        let mut consumed = false;

        self.cancel_taps(0, &Wp::default());

        for weak in self.hotkeys.snapshot() {
            let hk = weak.lock();
            if !hk.valid() {
                continue;
            }
            if hk.on_button(event.button, &device, pressed, mods, event.time_ms, locked) {
                consumed = true;
            }
        }

        consumed
    }

    /// Handles an axis event, which cancels the pending taps.
    pub fn on_axis(&self) {
        self.cancel_taps(0, &Wp::default());
    }

    /// The bound hotkeys.
    pub fn bound(&self) -> Vec<Sp<Hotkey>> {
        self.prune();

        let mut out = Vec::new();
        for weak in self.hotkeys.snapshot() {
            let hk = weak.lock();
            if hk.valid() && hk.bound.get() {
                out.push(hk);
            }
        }
        out
    }

    /// The listener of the config reload event, kept alive with the manager.
    pub fn reload_listener(&self) -> ListenerHandle {
        self.reload_listener.get()
    }
}

global!(static HOTKEY_MANAGER: HotkeyManager);

/// The hotkey manager: created at its first call.
pub fn mgr() -> &'static Global<HotkeyManager> {
    if !HOTKEY_MANAGER.valid() {
        HOTKEY_MANAGER.set(make_unique(HotkeyManager::new()));
    }
    &HOTKEY_MANAGER
}

/// Tears down the hotkey manager.
pub fn reset_mgr() {
    HOTKEY_MANAGER.reset();
}
