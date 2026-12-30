// HyperWM's tests of the hotkeys (src/hotkeys, the hotkey and the manager): the trigger rules, committing a hotkey, the
// conflicts with compositor keybinds, taps, and the key and button events,
// with test devices and the test keymap. Expected behaviour is read off the
// hotkey and manager sources.
//
// The keyboards' modifiers come from the input stack, which is not started
// here, so the triggers that are fired have no modifiers (a function key, a
// modifier key as a tap, an auxiliary button).
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::devices::i_keyboard::KeyboardKeyEvent;
use hyperwm_compositor::devices::i_pointer::PointerButtonEvent;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::hotkeys::hotkey::{DenyReason, Hotkey, Trigger, TriggerType};
use hyperwm_compositor::hotkeys::manager::{mgr, mods_from_protocol, valid_protocol_mods};
use hyperwm_compositor::input::keys::{
    MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_META, MODIFIER_NONE, MODIFIER_SHIFT,
};
use hyperwm_compositor::keybinds::bind::*;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_protocols::wayland;
use hyperwm_utils::memory::Sp;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::{
    XKB_KEY_F1, XKB_KEY_ISO_Level3_Shift, XKB_KEY_KP_Enter, XKB_KEY_Num_Lock, XKB_KEY_Shift_L,
    XKB_KEY_Super_L, XKB_KEY_a, XKB_KEY_dead_acute,
};

mod keybinds_support;
use keybinds_support::*;

const BTN_SIDE: u32 = 275;
const BTN_EXTRA: u32 = 276;
const BTN_FORWARD: u32 = 277;
const BTN_BACK: u32 = 278;
const BTN_TASK: u32 = 279;

fn kbase(env: &Env) -> &hyperwm_compositor::devices::i_keyboard::KeyboardBase {
    use hyperwm_compositor::devices::i_keyboard::IKeyboard;
    env.keyboard.keyboard_base()
}

fn key_trigger(code: u32, mods: hyperwm_compositor::input::keys::ModifierMask) -> Trigger {
    Trigger {
        type_: TriggerType::Key,
        code,
        mods,
    }
}

fn button_trigger(code: u32, mods: hyperwm_compositor::input::keys::ModifierMask) -> Trigger {
    Trigger {
        type_: TriggerType::Button,
        code,
        mods,
    }
}

/// What a hotkey's signals reported.
struct Watch {
    triggered: Rc<RefCell<Vec<(u32, u32)>>>,
    released: Rc<RefCell<Vec<(u32, u32)>>>,
    revoked: Rc<RefCell<Vec<String>>>,
    _listeners: Vec<hyperwm_utils::signal::ListenerHandle>,
}

fn watch(hotkey: &Sp<Hotkey>) -> Watch {
    let triggered = Rc::new(RefCell::new(Vec::new()));
    let released = Rc::new(RefCell::new(Vec::new()));
    let revoked = Rc::new(RefCell::new(Vec::new()));
    let (t, r, v) = (triggered.clone(), released.clone(), revoked.clone());
    let listeners = vec![
        hotkey
            .events
            .triggered
            .listen(move |a| t.borrow_mut().push(*a)),
        hotkey
            .events
            .released
            .listen(move |a| r.borrow_mut().push(*a)),
        hotkey
            .events
            .revoked
            .listen(move |m| v.borrow_mut().push(m.clone())),
    ];
    Watch {
        triggered,
        released,
        revoked,
        _listeners: listeners,
    }
}

fn key_event(code: u32, pressed: bool, time_ms: u32) -> KeyboardKeyEvent {
    KeyboardKeyEvent {
        time_ms,
        keycode: code - 8,
        update_mods: false,
        state: if pressed {
            wayland::WlKeyboardKeyState::PRESSED
        } else {
            wayland::WlKeyboardKeyState::RELEASED
        },
    }
}

fn button_event(button: u32, pressed: bool, time_ms: u32) -> PointerButtonEvent {
    PointerButtonEvent {
        time_ms,
        button,
        state: if pressed {
            wayland::WlPointerButtonState::PRESSED
        } else {
            wayland::WlPointerButtonState::RELEASED
        },
        mouse: true,
    }
}

// Trigger

#[test]
fn trigger_is_tap_for_modifier_keysyms_only() {
    for sym in [
        XKB_KEY_Shift_L,
        XKB_KEY_Super_L,
        XKB_KEY_ISO_Level3_Shift,
        XKB_KEY_Num_Lock,
    ] {
        assert!(key_trigger(sym, MODIFIER_NONE).is_tap(), "{sym:#x}");
    }
    assert!(!key_trigger(XKB_KEY_a, MODIFIER_NONE).is_tap());
    assert!(!key_trigger(XKB_KEY_F1, MODIFIER_NONE).is_tap());
    // a button is never a tap, whatever its number
    assert!(!button_trigger(XKB_KEY_Shift_L, MODIFIER_NONE).is_tap());
}

#[test]
fn trigger_with_ctrl_alt_or_super_is_always_permitted() {
    for mods in [
        MODIFIER_CTRL,
        MODIFIER_ALT,
        MODIFIER_META,
        MODIFIER_CTRL | MODIFIER_SHIFT,
    ] {
        assert!(key_trigger(XKB_KEY_a, mods).permitted());
        assert!(button_trigger(272, mods).permitted());
    }
}

#[test]
fn trigger_without_such_modifiers_must_not_produce_text() {
    assert!(!key_trigger(XKB_KEY_a, MODIFIER_NONE).permitted());
    // shift alone does not make a letter a shortcut
    assert!(!key_trigger(XKB_KEY_a, MODIFIER_SHIFT).permitted());
    assert!(key_trigger(XKB_KEY_F1, MODIFIER_NONE).permitted());
    assert!(key_trigger(XKB_KEY_F1, MODIFIER_SHIFT).permitted());
    // modifier keys and the keypad (KP_Space to KP_Equal) are permitted
    assert!(key_trigger(XKB_KEY_Shift_L, MODIFIER_NONE).permitted());
    assert!(key_trigger(XKB_KEY_ISO_Level3_Shift, MODIFIER_NONE).permitted());
    assert!(key_trigger(XKB_KEY_KP_Enter, MODIFIER_NONE).permitted());
    // a dead key composes text
    assert!(!key_trigger(XKB_KEY_dead_acute, MODIFIER_NONE).permitted());
}

#[test]
fn button_trigger_without_modifiers_must_be_an_auxiliary_button() {
    for b in [BTN_SIDE, BTN_EXTRA, BTN_FORWARD, BTN_BACK, BTN_TASK] {
        assert!(button_trigger(b, MODIFIER_NONE).permitted(), "{b}");
    }
    assert!(!button_trigger(272, MODIFIER_NONE).permitted());
    assert!(!button_trigger(273, MODIFIER_SHIFT).permitted());
    assert!(!button_trigger(274, MODIFIER_NONE).permitted());
}

#[test]
fn trigger_label_lists_the_modifiers_in_a_fixed_order() {
    assert_eq!(
        key_trigger(
            XKB_KEY_F1,
            MODIFIER_SHIFT | MODIFIER_META | MODIFIER_ALT | MODIFIER_CTRL
        )
        .label(),
        "SUPER+CTRL+ALT+SHIFT+F1"
    );
    assert_eq!(key_trigger(XKB_KEY_F1, MODIFIER_NONE).label(), "F1");
    assert_eq!(key_trigger(XKB_KEY_a, MODIFIER_CTRL).label(), "CTRL+a");
    assert_eq!(
        button_trigger(BTN_SIDE, MODIFIER_META).label(),
        "SUPER+mouse:275"
    );
    assert_eq!(button_trigger(BTN_SIDE, MODIFIER_NONE).label(), "mouse:275");
}

// protocol modifiers

#[test]
fn protocol_modifiers_map_to_the_compositors() {
    assert_eq!(mods_from_protocol(0), MODIFIER_NONE);
    assert_eq!(mods_from_protocol(1), MODIFIER_SHIFT);
    assert_eq!(mods_from_protocol(2), MODIFIER_CTRL);
    assert_eq!(mods_from_protocol(4), MODIFIER_ALT);
    assert_eq!(mods_from_protocol(8), MODIFIER_META);
    assert_eq!(
        mods_from_protocol(15),
        MODIFIER_SHIFT | MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_META
    );
    assert!(valid_protocol_mods(0));
    assert!(valid_protocol_mods(15));
    assert!(!valid_protocol_mods(16));
    assert!(!valid_protocol_mods(0x8000_0001));
}

// committing

#[test]
fn commit_binds_the_lowercase_trigger() {
    let _env = Env::new();
    let hk = mgr().pin().create();
    assert!(!hk.bound());

    let result = hk.commit(
        &key_trigger(sym("F1"), MODIFIER_NONE),
        "app",
        "Open the app",
    );
    assert_eq!(result.denied, None);
    assert!(result.message.is_empty());
    assert!(hk.bound());
    assert_eq!(hk.app_id(), "app");
    assert_eq!(hk.description(), "Open the app");
    assert_eq!(hk.trigger(), key_trigger(XKB_KEY_F1, MODIFIER_NONE));

    // an uppercase keysym is stored lowercase
    let hk2 = mgr().pin().create();
    let result = hk2.commit(&key_trigger(sym("K") - 0x20, MODIFIER_CTRL), "b", "");
    assert_eq!(result.denied, None);
    assert_eq!(hk2.trigger().code, sym("k"));
    // a button is stored as it is
    let hk3 = mgr().pin().create();
    hk3.commit(&button_trigger(BTN_SIDE, MODIFIER_NONE), "c", "");
    assert_eq!(hk3.trigger().code, BTN_SIDE);
}

#[test]
fn commit_denies_a_trigger_that_is_not_permitted() {
    let _env = Env::new();
    let hk = mgr().pin().create();

    let key = hk.commit(&key_trigger(XKB_KEY_a, MODIFIER_NONE), "app", "");
    assert_eq!(key.denied, Some(DenyReason::NotPermitted));
    assert_eq!(
        key.message,
        "an unmodified key trigger must not be a key that produces text"
    );
    assert!(!hk.bound());

    let button = hk.commit(&button_trigger(272, MODIFIER_NONE), "app", "");
    assert_eq!(button.denied, Some(DenyReason::NotPermitted));
    assert_eq!(
        button.message,
        "an unmodified button trigger must be an auxiliary button"
    );
    assert!(!hk.bound());
}

#[test]
fn commit_denies_a_trigger_another_hotkey_holds() {
    let _env = Env::new();
    let first = mgr().pin().create();
    let second = mgr().pin().create();
    let trigger = key_trigger(XKB_KEY_F1, MODIFIER_NONE);

    assert_eq!(first.commit(&trigger, "a", "").denied, None);
    let denied = second.commit(&trigger, "b", "");
    assert_eq!(denied.denied, Some(DenyReason::AlreadyBound));
    assert_eq!(
        denied.message,
        "the trigger is already bound by another hotkey"
    );
    assert!(!second.bound());

    // the same hotkey may commit its own trigger again
    assert_eq!(first.commit(&trigger, "a", "again").denied, None);
    assert_eq!(first.description(), "again");

    // a hotkey that is not bound holds nothing
    let third = mgr().pin().create();
    let other = key_trigger(XKB_KEY_F1, MODIFIER_CTRL);
    assert_eq!(third.commit(&other, "c", "").denied, None);
    drop(first);
    assert_eq!(second.commit(&trigger, "b", "").denied, None);
}

#[test]
fn commit_denies_a_trigger_a_compositor_keybind_reserves() {
    let _env = Env::new();
    let log = new_log();
    add_bind(
        &["CTRL", "K"],
        0,
        "k",
        &log,
        Answer::default(),
        ExtraBindArgs {
            metadata: BindMetadata {
                handler: "exec".into(),
                argument: "terminal".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    );
    add_bind(
        &["CTRL", "A"],
        0,
        "a",
        &log,
        Answer::default(),
        ExtraBindArgs {
            metadata: BindMetadata {
                handler: "killactive".into(),
                description: Some("Close the window".into()),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    );
    add_bind(
        &["CTRL", "D"],
        0,
        "d",
        &log,
        Answer::default(),
        ExtraBindArgs {
            metadata: BindMetadata {
                handler: "togglefloating".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    );

    let hk = mgr().pin().create();
    for (key, label) in [
        ("k", "exec, terminal"),
        ("a", "Close the window"),
        ("d", "togglefloating"),
    ] {
        let denied = hk.commit(&key_trigger(sym(key), MODIFIER_CTRL), "app", "");
        assert_eq!(denied.denied, Some(DenyReason::AlreadyBound), "{key}");
        assert_eq!(
            denied.message,
            format!("the trigger is reserved by a compositor keybind ({label})")
        );
    }
    assert!(!hk.bound());

    // other modifiers, and buttons, do not collide with it
    assert_eq!(
        hk.commit(&key_trigger(sym("k"), MODIFIER_ALT), "app", "")
            .denied,
        None
    );
    let button = mgr().pin().create();
    assert_eq!(
        button
            .commit(&button_trigger(BTN_SIDE, MODIFIER_CTRL), "app", "")
            .denied,
        None
    );
}

#[test]
fn a_config_reload_revokes_a_hotkey_a_new_keybind_reserves() {
    let _env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    assert_eq!(
        hk.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "app", "")
            .denied,
        None
    );
    assert!(hk.bound());

    // a reload that leaves no conflict keeps it
    bus().events.config.reloaded.emit(());
    assert!(hk.bound());
    assert!(w.revoked.borrow().is_empty());

    let log = new_log();
    add_bind(
        &["F1"],
        0,
        "f1",
        &log,
        Answer::default(),
        ExtraBindArgs {
            metadata: BindMetadata {
                handler: "exec".into(),
                argument: "menu".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    );
    bus().events.config.reloaded.emit(());
    assert!(!hk.bound());
    assert_eq!(
        *w.revoked.borrow(),
        ["the trigger is now reserved by a compositor keybind (exec, menu)"]
    );
    // a revoked hotkey is not revoked twice
    bus().events.config.reloaded.emit(());
    assert_eq!(w.revoked.borrow().len(), 1);
    assert!(mgr().pin().bound().is_empty());
}

#[test]
fn bound_lists_the_bound_hotkeys_and_forgets_dropped_ones() {
    let _env = Env::new();
    let a = mgr().pin().create();
    let b = mgr().pin().create();
    let c = mgr().pin().create();
    a.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "a", "");
    b.commit(&button_trigger(BTN_SIDE, MODIFIER_NONE), "b", "");
    let _ = &c;

    let bound = mgr().pin().bound();
    assert_eq!(bound.len(), 2);
    assert!(bound[0] == a);
    assert!(bound[1] == b);

    drop(bound);
    drop(a);
    let bound = mgr().pin().bound();
    assert_eq!(bound.len(), 1);
    assert!(bound[0] == b);
}

// key events

#[test]
fn a_hotkey_triggers_on_press_and_releases_on_release() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    hk.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "app", "");

    // a key that is not the trigger
    assert!(!mgr().pin().on_key(&key_event(KC_K, true, 5), env.kb()));
    assert!(!mgr().pin().on_key(&key_event(KC_K, false, 6), env.kb()));
    assert!(w.triggered.borrow().is_empty());

    assert!(mgr().pin().on_key(&key_event(KC_F1, true, 10), env.kb()));
    assert_eq!(w.triggered.borrow().len(), 1);
    let (serial, time) = w.triggered.borrow()[0];
    assert_ne!(serial, 0);
    assert_eq!(time, 10);
    assert!(w.released.borrow().is_empty());
    // pressed again while held: not another trigger
    assert!(!mgr().pin().on_key(&key_event(KC_F1, true, 11), env.kb()));
    assert_eq!(w.triggered.borrow().len(), 1);

    assert!(mgr().pin().on_key(&key_event(KC_F1, false, 20), env.kb()));
    assert_eq!(w.released.borrow().len(), 1);
    let (rserial, rtime) = w.released.borrow()[0];
    assert!(rserial > serial);
    assert_eq!(rtime, 20);
    // released again: nothing was held
    assert!(!mgr().pin().on_key(&key_event(KC_F1, false, 21), env.kb()));
    assert_eq!(w.released.borrow().len(), 1);
}

#[test]
fn a_hotkey_that_is_not_bound_does_not_trigger() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);

    assert!(!mgr().pin().on_key(&key_event(KC_F1, true, 10), env.kb()));
    assert!(w.triggered.borrow().is_empty());
}

#[test]
fn a_tap_hotkey_triggers_on_the_release_of_a_lone_modifier() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    assert_eq!(
        hk.commit(&key_trigger(XKB_KEY_Super_L, MODIFIER_NONE), "app", "")
            .denied,
        None
    );

    // the press is not consumed and triggers nothing yet
    assert!(!mgr().pin().on_key(&key_event(KC_LWIN, true, 10), env.kb()));
    assert!(w.triggered.borrow().is_empty());

    // the release triggers and releases; the release itself passes on
    assert!(!mgr().pin().on_key(&key_event(KC_LWIN, false, 30), env.kb()));
    assert_eq!(w.triggered.borrow().len(), 1);
    assert_eq!(w.triggered.borrow()[0].1, 30);
    assert_eq!(w.released.borrow().len(), 1);
    assert!(w.triggered.borrow()[0].0 < w.released.borrow()[0].0);
}

#[test]
fn another_key_cancels_a_pending_tap() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    hk.commit(&key_trigger(XKB_KEY_Super_L, MODIFIER_NONE), "app", "");

    mgr().pin().on_key(&key_event(KC_LWIN, true, 10), env.kb());
    // Super + K: the tap is no more
    mgr().pin().on_key(&key_event(KC_K, true, 11), env.kb());
    mgr().pin().on_key(&key_event(KC_K, false, 12), env.kb());
    mgr().pin().on_key(&key_event(KC_LWIN, false, 13), env.kb());
    assert!(w.triggered.borrow().is_empty());
    assert!(w.released.borrow().is_empty());
}

#[test]
fn a_button_or_scroll_cancels_a_pending_tap() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    hk.commit(&key_trigger(XKB_KEY_Super_L, MODIFIER_NONE), "app", "");

    mgr().pin().on_key(&key_event(KC_LWIN, true, 10), env.kb());
    mgr()
        .pin()
        .on_button(&button_event(272, true, 11), env.mouse());
    mgr()
        .pin()
        .on_button(&button_event(272, false, 12), env.mouse());
    mgr().pin().on_key(&key_event(KC_LWIN, false, 13), env.kb());
    assert!(w.triggered.borrow().is_empty());

    mgr().pin().on_key(&key_event(KC_LWIN, true, 20), env.kb());
    mgr().pin().on_axis();
    mgr().pin().on_key(&key_event(KC_LWIN, false, 21), env.kb());
    assert!(w.triggered.borrow().is_empty());

    // untouched, the tap works
    mgr().pin().on_key(&key_event(KC_LWIN, true, 30), env.kb());
    mgr().pin().on_key(&key_event(KC_LWIN, false, 31), env.kb());
    assert_eq!(w.triggered.borrow().len(), 1);
}

#[test]
fn a_locked_session_or_an_inactive_one_triggers_no_hotkey() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    hk.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "app", "");

    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(!mgr().pin().on_key(&key_event(KC_F1, true, 10), env.kb()));
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    assert!(w.triggered.borrow().is_empty());

    G_COMPOSITOR.pin().session_active.set(false);
    assert!(!mgr().pin().on_key(&key_event(KC_F1, true, 11), env.kb()));
    assert!(
        !mgr()
            .pin()
            .on_button(&button_event(BTN_SIDE, true, 11), env.mouse())
    );
    G_COMPOSITOR.pin().session_active.set(true);
    assert!(w.triggered.borrow().is_empty());

    // a keyboard that does not take binds
    kbase(&env).allow_binds.set(false);
    assert!(!mgr().pin().on_key(&key_event(KC_F1, true, 12), env.kb()));
    assert!(w.triggered.borrow().is_empty());
}

#[test]
fn a_hotkey_held_over_a_lock_is_released_by_its_key() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    hk.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "app", "");

    assert!(mgr().pin().on_key(&key_event(KC_F1, true, 10), env.kb()));
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    // the release of a key that triggered goes through even locked
    assert!(mgr().pin().on_key(&key_event(KC_F1, false, 11), env.kb()));
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    assert_eq!(w.released.borrow().len(), 1);
}

#[test]
fn recommitting_another_trigger_forgets_the_held_key() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    hk.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "app", "");
    assert!(mgr().pin().on_key(&key_event(KC_F1, true, 10), env.kb()));

    hk.commit(&button_trigger(BTN_SIDE, MODIFIER_NONE), "app", "");
    // the key that was held no longer counts
    assert!(!mgr().pin().on_key(&key_event(KC_F1, false, 11), env.kb()));
    assert!(w.released.borrow().is_empty());
}

#[test]
fn the_keyboard_of_a_held_hotkey_going_away_resets_it() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    hk.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "app", "");

    let second = TestKeyboard::new("second");
    let second_kb = TestKeyboard::as_keyboard(&second);
    assert!(
        mgr()
            .pin()
            .on_key(&key_event(KC_F1, true, 10), second_kb.clone())
    );
    drop(second_kb);
    drop(second);

    // held by a keyboard that is gone: the hotkey is free again
    assert!(mgr().pin().on_key(&key_event(KC_F1, true, 20), env.kb()));
    assert_eq!(w.triggered.borrow().len(), 2);
}

// button events

#[test]
fn a_button_hotkey_triggers_on_press_and_releases_on_release() {
    let env = Env::new();
    let hk = mgr().pin().create();
    let w = watch(&hk);
    assert_eq!(
        hk.commit(&button_trigger(BTN_SIDE, MODIFIER_NONE), "app", "")
            .denied,
        None
    );

    assert!(
        !mgr()
            .pin()
            .on_button(&button_event(272, true, 1), env.mouse())
    );
    assert!(
        !mgr()
            .pin()
            .on_button(&button_event(272, false, 2), env.mouse())
    );
    assert!(w.triggered.borrow().is_empty());

    assert!(
        mgr()
            .pin()
            .on_button(&button_event(BTN_SIDE, true, 10), env.mouse())
    );
    assert_eq!(w.triggered.borrow().len(), 1);
    assert!(
        mgr()
            .pin()
            .on_button(&button_event(BTN_SIDE, false, 20), env.mouse())
    );
    assert_eq!(w.released.borrow().len(), 1);
    assert_eq!(w.released.borrow()[0].1, 20);
}

#[test]
fn a_key_hotkey_ignores_buttons_and_the_other_way_round() {
    let env = Env::new();
    let key = mgr().pin().create();
    let button = mgr().pin().create();
    let kw = watch(&key);
    let bw = watch(&button);
    key.commit(&key_trigger(XKB_KEY_F1, MODIFIER_NONE), "k", "");
    button.commit(&button_trigger(BTN_SIDE, MODIFIER_NONE), "b", "");

    mgr()
        .pin()
        .on_button(&button_event(BTN_SIDE, true, 1), env.mouse());
    mgr()
        .pin()
        .on_button(&button_event(BTN_SIDE, false, 2), env.mouse());
    assert_eq!(bw.triggered.borrow().len(), 1);
    assert!(kw.triggered.borrow().is_empty());

    mgr().pin().on_key(&key_event(KC_F1, true, 3), env.kb());
    mgr().pin().on_key(&key_event(KC_F1, false, 4), env.kb());
    assert_eq!(kw.triggered.borrow().len(), 1);
    assert_eq!(bw.triggered.borrow().len(), 1);
}
