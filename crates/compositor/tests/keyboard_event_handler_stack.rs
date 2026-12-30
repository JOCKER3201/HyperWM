// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

use std::cell::RefCell;

use hyperwm_compositor::devices::i_hid::{HidBase, HidType, IHID};
use hyperwm_compositor::devices::i_keyboard::{
    IKeyboard, KeyboardBase, KeyboardKeyEvent, i_keyboard_get_capabilities_base,
    i_keyboard_get_type_base,
};
use hyperwm_compositor::managers::seat_manager::{
    IKeyboardEventHandler, KeyboardEventHandlerStack,
};
use hyperwm_protocols::wayland::WlKeyboardKeyState;
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::upcast;

#[derive(Default)]
struct TestKeyboard {
    hid: HidBase,
    keyboard: KeyboardBase,
}

impl Object for TestKeyboard {}
hyperwm_utils::impl_castable!(TestKeyboard: dyn IHID, dyn IKeyboard);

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
        &self.keyboard
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        Sp::null()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Event {
    keycode: u32,
    state: WlKeyboardKeyState,
}

#[derive(Default)]
struct TestKeyboardEventHandler {
    events: RefCell<Vec<Event>>,
}

impl Object for TestKeyboardEventHandler {}
hyperwm_utils::impl_castable!(TestKeyboardEventHandler: dyn IKeyboardEventHandler);

impl IKeyboardEventHandler for TestKeyboardEventHandler {
    fn on_keyboard_key(&self, event: &KeyboardKeyEvent, _keyboard: Sp<dyn IKeyboard>) {
        self.events.borrow_mut().push(Event {
            keycode: event.keycode,
            state: event.state,
        });
    }
}

fn key_event(keycode: u32, state: WlKeyboardKeyState) -> KeyboardKeyEvent {
    KeyboardKeyEvent {
        keycode,
        state,
        ..KeyboardKeyEvent::default()
    }
}

fn keyboard() -> Sp<dyn IKeyboard> {
    upcast!(make_shared(TestKeyboard::default()), dyn IKeyboard)
}

fn handler() -> Sp<TestKeyboardEventHandler> {
    make_shared(TestKeyboardEventHandler::default())
}

fn weak(h: &Sp<TestKeyboardEventHandler>) -> hyperwm_utils::memory::Wp<dyn IKeyboardEventHandler> {
    upcast!(h.downgrade(), dyn IKeyboardEventHandler)
}

const PRESSED: WlKeyboardKeyState = WlKeyboardKeyState::PRESSED;
const RELEASED: WlKeyboardKeyState = WlKeyboardKeyState::RELEASED;

#[test]
fn keyboard_event_handler_stack_routes_new_presses_to_top_handler() {
    let stack = KeyboardEventHandlerStack::default();
    let keyboard = keyboard();
    let first = handler();
    let second = handler();

    stack.push(weak(&first));
    assert!(stack.dispatch(&key_event(10, PRESSED), keyboard.clone(), true));

    stack.push(weak(&second));
    assert!(stack.dispatch(&key_event(11, PRESSED), keyboard.clone(), true));

    assert_eq!(first.events.borrow().len(), 1);
    assert_eq!(first.events.borrow()[0].keycode, 10);
    assert_eq!(second.events.borrow().len(), 1);
    assert_eq!(second.events.borrow()[0].keycode, 11);
}

#[test]
fn keyboard_event_handler_stack_routes_release_to_press_owner() {
    let stack = KeyboardEventHandlerStack::default();
    let keyboard = keyboard();
    let first = handler();
    let second = handler();

    stack.push(weak(&first));
    assert!(stack.dispatch(&key_event(10, PRESSED), keyboard.clone(), true));
    stack.push(weak(&second));

    assert!(stack.dispatch(&key_event(10, RELEASED), keyboard.clone(), false));
    assert_eq!(first.events.borrow().len(), 2);
    assert_eq!(first.events.borrow().last().unwrap().state, RELEASED);
    assert!(second.events.borrow().is_empty());
}

#[test]
fn keyboard_event_handler_stack_removing_top_restores_previous_handler() {
    let stack = KeyboardEventHandlerStack::default();
    let keyboard = keyboard();
    let first = handler();
    let second = handler();

    stack.push(weak(&first));
    stack.push(weak(&second));
    assert!(stack.remove(weak(&second)));
    assert!(stack.dispatch(&key_event(10, PRESSED), keyboard.clone(), true));

    assert_eq!(first.events.borrow().len(), 1);
    assert!(second.events.borrow().is_empty());
}

#[test]
fn keyboard_event_handler_stack_consumes_owned_release_after_handler_expires() {
    let stack = KeyboardEventHandlerStack::default();
    let keyboard = keyboard();
    let mut handler = handler();

    stack.push(weak(&handler));
    assert!(stack.dispatch(&key_event(10, PRESSED), keyboard.clone(), true));
    handler.reset();

    assert!(stack.dispatch(&key_event(10, RELEASED), keyboard.clone(), true));
    assert!(!stack.dispatch(&key_event(11, PRESSED), keyboard.clone(), true));
}

#[test]
fn keyboard_event_handler_stack_drops_ownership_with_keyboard() {
    let stack = KeyboardEventHandlerStack::default();
    let keyboard = keyboard();
    let handler = handler();

    stack.push(weak(&handler));
    assert!(stack.dispatch(&key_event(10, PRESSED), keyboard.clone(), true));
    stack.on_keyboard_removed(keyboard.clone());

    assert!(!stack.dispatch(&key_event(10, RELEASED), keyboard.clone(), true));
    assert_eq!(handler.events.borrow().len(), 1);
}
