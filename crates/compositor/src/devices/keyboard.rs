// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::devices::i_hid::{HidBase, HidType, IHID};
use crate::devices::i_keyboard::{
    IKeyboard, KeyboardBase, KeyboardKeyEvent, KeyboardModifiersEvent, i_keyboard_destructor,
    i_keyboard_get_capabilities_base, i_keyboard_get_type_base,
};

/// The listeners of the keyboard.
#[derive(Default)]
struct KeyboardListeners {
    destroy: ListenerHandle,
    key: ListenerHandle,
    modifiers: ListenerHandle,
}

/// A keyboard of the backend.
pub struct Keyboard {
    hid: HidBase,
    keyboard: KeyboardBase,
    backend_keyboard: Mut<Wp<dyn hyperwm_backend::input::input::IKeyboard>>,
    listeners: Mut<KeyboardListeners>,
}

impl Object for Keyboard {
    fn destructor(&self) {
        i_keyboard_destructor(self);
    }
}

hyperwm_utils::impl_castable!(Keyboard: dyn IHID, dyn IKeyboard);

impl IHID for Keyboard {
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

impl IKeyboard for Keyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.keyboard
    }

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool {
        false
    }

    /// The backend device.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        self.backend_keyboard.lock()
    }
}

impl Keyboard {
    pub fn create(keeb: Sp<dyn hyperwm_backend::input::input::IKeyboard>) -> Sp<Keyboard> {
        let p_keeb = make_shared_cyclic(|this| Keyboard::new(this, keeb));

        p_keeb
            .keyboard
            .self_
            .set(upcast!(p_keeb.downgrade(), dyn IKeyboard));

        p_keeb
    }

    fn new(
        this: &Wp<Keyboard>,
        keeb: Sp<dyn hyperwm_backend::input::input::IKeyboard>,
    ) -> Keyboard {
        let s = Keyboard {
            hid: HidBase::default(),
            keyboard: KeyboardBase::default(),
            backend_keyboard: Mut::new(keeb.downgrade()),
            listeners: Mut::new(KeyboardListeners::default()),
        };

        if keeb.is_null() {
            return s;
        }

        let t = this.clone();
        s.listeners.borrow_mut().destroy = keeb.keyboard_base().events.destroy.listen(move |_| {
            let this = t.pin();
            this.backend_keyboard.reset();
            this.hid.events.destroy.emit(());
        });

        let t = this.clone();
        s.listeners.borrow_mut().key = keeb.keyboard_base().events.key.listen(move |event| {
            let this = t.pin();
            let updated = this.update_pressed(event.key, event.pressed);

            this.keyboard.keyboard_events.key.emit(KeyboardKeyEvent {
                time_ms: event.time_ms,
                keycode: event.key,
                update_mods: false,
                state: if event.pressed {
                    wayland::WlKeyboardKeyState::PRESSED
                } else {
                    wayland::WlKeyboardKeyState::RELEASED
                },
            });

            if updated {
                this.update_xkb_state_with_key(event.key + 8, event.pressed);
            }
        });

        let t = this.clone();
        s.listeners.borrow_mut().modifiers =
            keeb.keyboard_base().events.modifiers.listen(move |_| {
                let this = t.pin();
                this.update_modifiers_state();

                let state = this.keyboard.modifiers_state.get();
                this.keyboard
                    .keyboard_events
                    .modifiers
                    .emit(KeyboardModifiersEvent {
                        depressed: state.depressed,
                        latched: state.latched,
                        locked: state.locked,
                        group: state.group,
                    });
            });

        s.hid.device_name.set(keeb.get_name());

        s
    }
}
