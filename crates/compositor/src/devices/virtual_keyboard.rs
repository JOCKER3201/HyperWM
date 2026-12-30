// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The client's keymap is reference-counted through the `Rc` of hyperwm-xkb.

use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Client;

use crate::devices::i_hid::{HidBase, HidType, IHID};
use crate::devices::i_keyboard::{
    IKeyboard, KeyboardBase, KeyboardModifiersEvent, i_keyboard_destructor,
    i_keyboard_get_capabilities_base, i_keyboard_get_type_base,
};
use crate::protocols::virtual_keyboard::VirtualKeyboardV1Resource;

/// The listeners of the virtual keyboard.
#[derive(Default)]
struct VirtualKeyboardListeners {
    destroy: ListenerHandle,
    key: ListenerHandle,
    modifiers: ListenerHandle,
    keymap: ListenerHandle,
}

/// A keyboard a client created through
/// virtual-keyboard-unstable-v1.
pub struct VirtualKeyboard {
    hid: HidBase,
    keyboard: KeyboardBase,
    resource: Mut<Wp<VirtualKeyboardV1Resource>>,
    listeners: Mut<VirtualKeyboardListeners>,
}

impl Object for VirtualKeyboard {
    fn destructor(&self) {
        i_keyboard_destructor(self);
    }
}

hyperwm_utils::impl_castable!(VirtualKeyboard: dyn IHID, dyn IKeyboard);

impl IHID for VirtualKeyboard {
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

impl IKeyboard for VirtualKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.keyboard
    }

    /// Whether the device is virtual.
    fn is_virtual(&self) -> bool {
        true
    }

    /// The backend device.
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        Sp::null()
    }

    /// The client the device belongs to, if any.
    fn get_client(&self) -> Option<Client> {
        if self.resource.expired() {
            return None;
        }
        self.resource.pin().client()
    }
}

impl VirtualKeyboard {
    pub fn create(keeb: Sp<VirtualKeyboardV1Resource>) -> Sp<VirtualKeyboard> {
        let p_keeb = make_shared_cyclic(|this| VirtualKeyboard::new(this, keeb));

        p_keeb
            .keyboard
            .self_
            .set(upcast!(p_keeb.downgrade(), dyn IKeyboard));

        p_keeb
    }

    fn new(this: &Wp<VirtualKeyboard>, keeb_: Sp<VirtualKeyboardV1Resource>) -> VirtualKeyboard {
        let s = VirtualKeyboard {
            hid: HidBase::default(),
            keyboard: KeyboardBase::default(),
            resource: Mut::new(keeb_.downgrade()),
            listeners: Mut::new(VirtualKeyboardListeners::default()),
        };

        if keeb_.is_null() {
            return s;
        }

        let mut l = s.listeners.borrow_mut();

        let t = this.clone();
        l.destroy = keeb_.events.destroy.listen(move |_| {
            let this = t.pin();
            this.resource.reset();
            this.hid.events.destroy.emit(());
        });

        let t = this.clone();
        l.key = keeb_.events.key.listen(move |event| {
            let this = t.pin();
            this.update_pressed(
                event.keycode,
                event.state == wayland::WlKeyboardKeyState::PRESSED,
            );
            this.keyboard.keyboard_events.key.emit(*event);
        });

        let t = this.clone();
        l.modifiers = keeb_.events.modifiers.listen(move |event| {
            let this = t.pin();
            this.update_modifiers(event.depressed, event.latched, event.locked, event.group);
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

        let t = this.clone();
        l.keymap = keeb_.events.keymap.listen(move |event| {
            let this = t.pin();
            this.keyboard.xkb_keymap.set(event.keymap.clone());
            this.keyboard.keymap_overridden.set(true);
            this.update_xkb_translation_state(this.keyboard.xkb_keymap.get());
            this.update_keymap_fd();
            this.keyboard.keyboard_events.keymap.emit(event.clone());
        });

        drop(l);

        s.hid.device_name.set(keeb_.name.get());

        let sharestates = crate::config::config_manager::mgr()
            .expect("Config::mgr() is null")
            .get_device_int(
                &s.hid.device_name.get(),
                "share_states",
                "input:virtualkeyboard:share_states",
            );
        s.keyboard.share_states.set(sharestates != 0);
        s.keyboard.share_states_auto.set(sharestates == 2);

        s
    }
}
