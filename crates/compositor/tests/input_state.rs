// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The TEST cases keep their names (`KeybindsInputState.Name` is
// `keybinds_input_state_name`); the tests after them are HyperWM's own.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use std::rc::Rc;

use hyperwm_compositor::devices::i_hid::IHID;
use hyperwm_compositor::input::keys::{MODIFIER_META, MODIFIER_NONE};
use hyperwm_compositor::keybinds::bind::{Bind, BindResult, ExtraBindArgs};
use hyperwm_compositor::keybinds::input_state::{InputState, PressedInput};
use hyperwm_compositor::keybinds::key::ResolvedKey;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::{XKB_KEY_a, XKB_KEY_b, XKB_KEY_k};

mod keybinds_support;
use keybinds_support::TestHid;

fn hid() -> Sp<TestHid> {
    TestHid::new("test")
}

fn dev(h: &Sp<TestHid>) -> Sp<dyn IHID> {
    TestHid::as_hid(h)
}

fn key(sym: u32, code: u32) -> ResolvedKey {
    ResolvedKey {
        sym,
        code,
        ..ResolvedKey::default()
    }
}

/// `{.key = key, .device = device}`.
fn pressed(key: &ResolvedKey, device: &Sp<dyn IHID>) -> PressedInput {
    PressedInput {
        key: key.clone(),
        device: device.downgrade(),
        ..PressedInput::default()
    }
}

#[test]
fn keybinds_input_state_tracks_same_key_per_device() {
    let mut state = InputState::default();
    let first = hid();
    let second = hid();
    let (first_d, second_d) = (dev(&first), dev(&second));
    let k = key(XKB_KEY_k, 45);

    assert!(state.press(pressed(&k, &first_d)));
    assert!(state.press(pressed(&k, &second_d)));
    assert_eq!(state.pressed().len(), 2);
    assert_eq!(state.held_keys().len(), 1);

    let released = state.release(&k, &first_d);
    let released = released.expect("released");
    assert!(released.device.lock() == first_d);
    assert_eq!(state.pressed().len(), 1);
    assert_eq!(state.held_keys().len(), 1);
    assert!(state.is_keycode_down(45));

    assert!(state.release(&k, &second_d).is_some());
    assert!(state.held_keys().is_empty());
}

#[test]
fn keybinds_input_state_ignores_duplicate_press() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);
    let k = key(XKB_KEY_k, 45);

    assert!(state.press(pressed(&k, &d)));
    assert!(!state.press(pressed(&k, &d)));
    assert_eq!(state.pressed().len(), 1);
}

#[test]
fn keybinds_input_state_held_keys_retain_press_order_across_devices() {
    let mut state = InputState::default();
    let first = hid();
    let second = hid();
    let (first_d, second_d) = (dev(&first), dev(&second));
    let a = key(XKB_KEY_a, 38);
    let b = key(XKB_KEY_b, 56);

    assert!(state.press(pressed(&a, &first_d)));
    assert!(state.press(pressed(&b, &second_d)));
    assert!(state.press(pressed(&a, &second_d)));
    assert_eq!(state.held_keys().len(), 2);
    assert_eq!(state.held_keys()[0].code, a.code);
    assert_eq!(state.held_keys()[1].code, b.code);

    assert!(state.release(&a, &first_d).is_some());
    assert_eq!(state.held_keys().len(), 2);
    assert_eq!(state.held_keys()[0].code, b.code);
    assert_eq!(state.held_keys()[1].code, a.code);

    assert!(state.release(&b, &second_d).is_some());
    assert!(state.press(pressed(&b, &first_d)));
    assert_eq!(state.held_keys().len(), 2);
    assert_eq!(state.held_keys()[0].code, a.code);
    assert_eq!(state.held_keys()[1].code, b.code);
}

#[test]
fn keybinds_input_state_does_not_retain_device() {
    let mut state = InputState::default();
    let device = hid();
    let k = key(XKB_KEY_k, 45);
    let weak = dev(&device).downgrade();

    assert!(state.press(pressed(&k, &dev(&device))));
    drop(device);

    assert!(weak.expired());
    assert!(state.pressed()[0].device.expired());
}

#[test]
fn keybinds_input_state_preserves_different_symbols_for_same_code() {
    let mut state = InputState::default();
    let first = hid();
    let second = hid();

    assert!(state.press(pressed(&key(XKB_KEY_k, 45), &dev(&first))));
    assert!(state.press(pressed(&key(XKB_KEY_a, 45), &dev(&second))));
    assert_eq!(state.held_keys().len(), 2);
}

#[test]
fn keybinds_input_state_preserves_press_metadata() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);
    let k = key(XKB_KEY_k, 45);

    state.press(PressedInput {
        key: k.clone(),
        modifiers_at_press: MODIFIER_META,
        forwarded: false,
        submap_at_press: "resize".into(),
        position_at_press: Vector2D::new(10.0, 20.0),
        device: d.downgrade(),
        ..PressedInput::default()
    });

    let released = state.release(&k, &d).expect("released");
    assert_eq!(released.modifiers_at_press, MODIFIER_META);
    assert!(!released.forwarded);
    assert_eq!(released.submap_at_press, "resize");
    assert_eq!(released.position_at_press, Vector2D::new(10.0, 20.0));
}

#[test]
fn keybinds_input_state_clears_one_device() {
    let mut state = InputState::default();
    let first = hid();
    let second = hid();

    state.press(pressed(&key(XKB_KEY_k, 45), &dev(&first)));
    state.press(pressed(&key(XKB_KEY_a, 38), &dev(&second)));
    state.clear_device(&dev(&first));

    assert!(!state.is_keycode_down(45));
    assert!(state.is_keycode_down(38));
    assert_eq!(state.held_keys().len(), 1);
}

#[test]
fn keybinds_input_state_takes_release_callbacks_with_original_action_context() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);
    let k = key(XKB_KEY_k, 45);
    let made = Bind::make(
        vec!["K".into()],
        0,
        Some(Rc::new(BindResult::default)),
        ExtraBindArgs::default(),
    )
    .unwrap();
    let bind = make_shared(made);

    state.press(PressedInput {
        key: k.clone(),
        action_code: 45,
        action_time_ms: 123,
        device: d.downgrade(),
        ..PressedInput::default()
    });
    state
        .find_mut(&k, &d)
        .unwrap()
        .release_callbacks
        .push(bind.downgrade());

    let releases = state.take_release_callbacks(&k, &d);
    assert_eq!(releases.len(), 1);
    assert!(releases[0].bind == bind);
    assert_eq!(releases[0].action_code, 45);
    assert_eq!(releases[0].action_time_ms, 123);
    assert!(state.find(&k, &d).unwrap().release_callbacks.is_empty());
}

// HyperWM's own tests

fn make_bind(name: &str) -> Sp<Bind> {
    make_shared(
        Bind::make(
            vec![name.into()],
            0,
            Some(Rc::new(BindResult::default)),
            ExtraBindArgs::default(),
        )
        .unwrap(),
    )
}

#[test]
fn input_state_press_needs_a_live_device() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);
    let weak = d.downgrade();
    drop(d);
    drop(device);
    assert!(weak.expired());

    let mut input = PressedInput {
        key: key(XKB_KEY_k, 45),
        ..PressedInput::default()
    };
    input.device = weak;
    assert!(!state.press(input));
    // no device at all
    assert!(!state.press(PressedInput {
        key: key(XKB_KEY_k, 45),
        ..PressedInput::default()
    }));
    assert!(state.pressed().is_empty());
}

#[test]
fn input_state_forwarded_defaults_to_true_and_can_be_set() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);
    let k = key(XKB_KEY_k, 45);

    assert!(state.press(pressed(&k, &d)));
    assert!(state.find(&k, &d).unwrap().forwarded);
    assert!(state.set_forwarded(&k, &d, false));
    assert!(!state.find(&k, &d).unwrap().forwarded);
    // an input that is not pressed
    assert!(!state.set_forwarded(&key(XKB_KEY_a, 38), &d, false));
    // a null device finds nothing
    assert!(state.find(&k, &Sp::null()).is_none());
    assert!(!state.set_forwarded(&k, &Sp::null(), true));
}

#[test]
fn input_state_events_are_identified_by_name() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);

    let button = ResolvedKey {
        event: Some("mouse:272".into()),
        ..ResolvedKey::default()
    };
    let other_button = ResolvedKey {
        event: Some("mouse:273".into()),
        ..ResolvedKey::default()
    };
    assert!(state.press(pressed(&button, &d)));
    assert!(!state.press(pressed(&button, &d)));
    assert!(state.press(pressed(&other_button, &d)));
    assert!(state.is_event_down("mouse:272"));
    assert!(state.is_event_down("mouse:273"));
    assert!(!state.is_event_down("mouse:274"));
    // an event's key carries the code 0 (is_keycode_down compares the codes only)
    assert!(state.is_keycode_down(0));
    assert_eq!(state.held_keys().len(), 2);

    assert!(state.release(&button, &d).is_some());
    assert!(!state.is_event_down("mouse:272"));
    assert!(state.release(&button, &d).is_none());
}

#[test]
fn input_state_keysym_and_keycode_queries() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);

    assert!(!state.is_keysym_down(XKB_KEY_k));
    state.press(pressed(&key(XKB_KEY_k, 45), &d));
    assert!(state.is_keysym_down(XKB_KEY_k));
    assert!(!state.is_keysym_down(XKB_KEY_a));
    assert!(state.is_keycode_down(45));
    assert!(!state.is_keycode_down(38));
}

#[test]
fn input_state_clear_forgets_everything() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);
    state.press(pressed(&key(XKB_KEY_k, 45), &d));
    state.press(pressed(&key(XKB_KEY_a, 38), &d));
    state.clear();
    assert!(state.pressed().is_empty());
    assert!(state.held_keys().is_empty());
}

#[test]
fn input_state_release_callbacks_by_bind_device_and_all() {
    let mut state = InputState::default();
    let first = hid();
    let second = hid();
    let (first_d, second_d) = (dev(&first), dev(&second));
    let k = key(XKB_KEY_k, 45);
    let a = key(XKB_KEY_a, 38);
    let bind_one = make_bind("K");
    let bind_two = make_bind("A");

    state.press(PressedInput {
        key: k.clone(),
        action_mouse_code: 7,
        device: first_d.downgrade(),
        ..PressedInput::default()
    });
    state.press(pressed(&a, &second_d));
    for (input_key, device, bind) in [
        (&k, &first_d, &bind_one),
        (&k, &first_d, &bind_two),
        (&a, &second_d, &bind_two),
    ] {
        state
            .find_mut(input_key, device)
            .unwrap()
            .release_callbacks
            .push(bind.downgrade());
    }

    // by bind: only that bind, from every input
    let taken = state.take_release_callbacks_for_bind(&bind_two);
    assert_eq!(taken.len(), 2);
    assert!(taken.iter().all(|r| r.bind == bind_two));
    assert_eq!(state.find(&k, &first_d).unwrap().release_callbacks.len(), 1);
    assert!(
        state
            .find(&a, &second_d)
            .unwrap()
            .release_callbacks
            .is_empty()
    );

    // by device
    let taken = state.take_release_callbacks_for_device(&first_d);
    assert_eq!(taken.len(), 1);
    assert!(taken[0].bind == bind_one);
    assert_eq!(taken[0].action_mouse_code, 7);
    assert!(
        state
            .take_release_callbacks_for_device(&Sp::null())
            .is_empty()
    );

    // all
    state
        .find_mut(&a, &second_d)
        .unwrap()
        .release_callbacks
        .push(bind_one.downgrade());
    assert_eq!(state.take_all_release_callbacks().len(), 1);
    assert!(state.take_all_release_callbacks().is_empty());
    // a null device takes nothing
    assert!(state.take_release_callbacks(&k, &Sp::null()).is_empty());
}

#[test]
fn input_state_expired_release_callbacks_are_dropped() {
    let mut state = InputState::default();
    let device = hid();
    let d = dev(&device);
    let k = key(XKB_KEY_k, 45);
    state.press(pressed(&k, &d));

    let bind = make_bind("K");
    state
        .find_mut(&k, &d)
        .unwrap()
        .release_callbacks
        .push(bind.downgrade());
    drop(bind);

    assert!(state.take_release_callbacks(&k, &d).is_empty());
    assert!(state.find(&k, &d).unwrap().release_callbacks.is_empty());
}

#[test]
fn input_state_defaults() {
    let input = PressedInput::default();
    assert!(input.forwarded);
    assert!(!input.captured_at_press);
    assert_eq!(input.modifiers_at_press, MODIFIER_NONE);
    assert!(input.submap_at_press.is_empty());
}
