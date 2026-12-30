// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The probe's input devices: keyboards, a pointer and touch devices with no
// backend device behind them. They enter the compositor through the input
// manager like real devices (`new_keyboard`, `new_mouse`) and the pointer
// manager (`attach_touch`), so their events take the same paths as events of
// real hardware.

use std::cell::RefCell;

use hyperwm_compositor::devices::i_hid::{HidBase, HidType, IHID};
use hyperwm_compositor::devices::i_keyboard::{
    IKeyboard, KeyboardBase, KeyboardKeyEvent, i_keyboard_destructor,
    i_keyboard_get_capabilities_base, i_keyboard_get_type_base,
};
use hyperwm_compositor::devices::i_pointer::{
    IPointer, PointerBase, i_pointer_get_capabilities_base, i_pointer_get_type_base,
};
use hyperwm_compositor::devices::i_touch::{
    ITouch, TouchBase, i_touch_get_capabilities_base, i_touch_get_type_base,
};
use hyperwm_compositor::helpers::time::time::{millis_steady, steady_now};
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::upcast;

/// The current time in milliseconds of the steady clock, as input events
/// carry it.
pub fn now_ms() -> u32 {
    millis_steady(&steady_now()) as u32
}

/// A keyboard without a backend device. Its keymap comes from the
/// configuration when the input manager sets it up.
pub struct TestKeyboard {
    hid: HidBase,
    kb: KeyboardBase,
    virtual_: bool,
}

impl Object for TestKeyboard {
    fn destructor(&self) {
        i_keyboard_destructor(self);
    }
}

hyperwm_utils::impl_castable!(TestKeyboard: dyn IKeyboard, dyn IHID);

impl IHID for TestKeyboard {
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

impl IKeyboard for TestKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.kb
    }

    fn is_virtual(&self) -> bool {
        self.virtual_
    }

    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        Sp::null()
    }
}

impl TestKeyboard {
    /// A keyboard whose device and configuration name start as
    /// `test-keyboard`; the input manager makes the configuration name
    /// unique (`test-keyboard-1`, `test-keyboard-2`, ...). A virtual keyboard
    /// does not share its key and modifier state with the other keyboards.
    pub fn create(virtual_: bool) -> Sp<dyn IKeyboard> {
        let keyboard = make_shared(TestKeyboard {
            hid: HidBase::default(),
            kb: KeyboardBase::default(),
            virtual_,
        });
        keyboard.hid.device_name.set("test-keyboard".to_string());
        keyboard.hid.config_name.set("test-keyboard".to_string());
        let keyboard: Sp<dyn IKeyboard> = upcast!(keyboard, dyn IKeyboard);
        keyboard.keyboard_base().self_.set(keyboard.downgrade());
        if virtual_ {
            // The sharing is automatic by default, so this turns it off.
            keyboard.set_share_states_auto(false);
        }
        keyboard
    }
}

/// Sends a key of `keyboard` (an evdev keycode) as its backend would: the
/// pressed keys are updated, then the key event is emitted.
pub fn send_key(keyboard: &Sp<dyn IKeyboard>, key: u32, pressed: bool) {
    let event = KeyboardKeyEvent {
        time_ms: now_ms(),
        keycode: key,
        update_mods: false,
        state: if pressed {
            wayland::WlKeyboardKeyState::PRESSED
        } else {
            wayland::WlKeyboardKeyState::RELEASED
        },
    };
    keyboard.update_pressed(event.keycode, pressed);
    keyboard.keyboard_base().keyboard_events.key.emit(event);
}

/// Sets the modifier state of `keyboard` (xkb masks and group); the input
/// manager takes them over through the keyboard's modifiers event.
pub fn set_mods(
    keyboard: &Sp<dyn IKeyboard>,
    depressed: u32,
    latched: u32,
    locked: u32,
    group: u32,
) {
    keyboard.update_modifiers(depressed, latched, locked, group);
}

/// Emits the device's destroy event; the input manager removes it.
pub fn destroy_keyboard(keyboard: &Sp<dyn IKeyboard>) {
    keyboard.hid_base().events.destroy.emit(());
}

/// A pointer without a backend device.
pub struct TestMouse {
    hid: HidBase,
    ptr: PointerBase,
}

impl Object for TestMouse {}

hyperwm_utils::impl_castable!(TestMouse: dyn IPointer, dyn IHID);

impl IHID for TestMouse {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        i_pointer_get_capabilities_base(self)
    }

    fn get_type(&self) -> HidType {
        i_pointer_get_type_base(self)
    }
}

impl IPointer for TestMouse {
    fn pointer_base(&self) -> &PointerBase {
        &self.ptr
    }

    fn is_virtual(&self) -> bool {
        false
    }

    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IPointer> {
        Sp::null()
    }
}

impl TestMouse {
    /// A pointer named `test-mouse` (`test-mouse-1` once set up).
    pub fn create() -> Sp<dyn IPointer> {
        let mouse = make_shared(TestMouse {
            hid: HidBase::default(),
            ptr: PointerBase::default(),
        });
        mouse.hid.device_name.set("test-mouse".to_string());
        mouse.hid.config_name.set("test-mouse".to_string());
        let mouse: Sp<dyn IPointer> = upcast!(mouse, dyn IPointer);
        mouse.pointer_base().self_.set(mouse.downgrade());
        mouse
    }
}

/// A virtual touch device bound to an output.
pub struct TestTouch {
    hid: HidBase,
    touch: TouchBase,
}

impl Object for TestTouch {}

hyperwm_utils::impl_castable!(TestTouch: dyn ITouch, dyn IHID);

impl IHID for TestTouch {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        i_touch_get_capabilities_base(self)
    }

    fn get_type(&self) -> HidType {
        i_touch_get_type_base(self)
    }
}

impl ITouch for TestTouch {
    fn touch_base(&self) -> &TouchBase {
        &self.touch
    }

    fn is_virtual(&self) -> bool {
        true
    }

    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::ITouch> {
        Sp::null()
    }
}

impl TestTouch {
    /// A touch device named `name`, bound to the output `output`.
    pub fn create(name: &str, output: &str) -> Sp<dyn ITouch> {
        let touch = make_shared(TestTouch {
            hid: HidBase::default(),
            touch: TouchBase::default(),
        });
        touch.hid.device_name.set(name.to_string());
        touch.hid.config_name.set(name.to_string());
        touch.touch.bound_output.set(output.to_string());
        let touch: Sp<dyn ITouch> = upcast!(touch, dyn ITouch);
        touch.touch_base().self_.set(touch.downgrade());
        touch
    }
}

/// The probe's permanent devices.
pub struct Devices {
    pub mouse: Sp<dyn IPointer>,
    pub keyboard: Sp<dyn IKeyboard>,
    pub keyboard2: Sp<dyn IKeyboard>,
}

thread_local! {
    static DEVICES: RefCell<Option<Devices>> = const { RefCell::new(None) };
}

/// Creates the pointer `test-mouse-1` and the keyboards `test-keyboard-1`
/// and `test-keyboard-2` and hands them to the input manager, once.
pub fn create_devices() -> bool {
    if DEVICES.with(|d| d.borrow().is_some()) {
        return true;
    }
    let Some(input) = G_INPUT_MANAGER.try_pin() else {
        return false;
    };

    let mouse = TestMouse::create();
    input.new_mouse(mouse.clone());

    let keyboard = TestKeyboard::create(false);
    input.new_keyboard(keyboard.clone());

    let keyboard2 = TestKeyboard::create(false);
    input.new_keyboard(keyboard2.clone());
    // The seat advertises the new capabilities, as after a backend device.
    input.update_capabilities();

    DEVICES.with(|d| {
        *d.borrow_mut() = Some(Devices {
            mouse,
            keyboard,
            keyboard2,
        })
    });
    true
}

/// Runs `f` with the devices; an error when they do not exist yet.
pub fn with_devices<R>(f: impl FnOnce(&Devices) -> R) -> Result<R, String> {
    DEVICES.with(|d| match d.borrow().as_ref() {
        Some(devices) => Ok(f(devices)),
        None => Err("the probe's input devices do not exist yet".to_string()),
    })
}

/// The configuration names the input manager gave the devices.
pub fn device_names() -> Vec<String> {
    with_devices(|d| {
        vec![
            d.mouse.hid_base().config_name.get(),
            d.keyboard.hid_base().config_name.get(),
            d.keyboard2.hid_base().config_name.get(),
        ]
    })
    .unwrap_or_default()
}
