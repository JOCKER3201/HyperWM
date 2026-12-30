// HyperWM's tests of the keybind manager (src/keybinds/manager.rs; the bind,
// input state, match resolver, registry and resolver have their own tests:
// bind.rs, input_state.rs, match_resolver.rs, registry.rs
// and resolver.rs). The events go through `KeybindManager::on_key_event`,
// `on_mouse_event`, `on_axis_event` and the switch events with test devices
// and the test keymap; expected behaviour is read off the manager. The modifiers of the input manager are none unless a
// test makes some depressed on the test keyboard (`Env::set_depressed_mods`,
// which hands them to the input manager as its `on_keyboard_mod` does); the
// matching of modifiers itself is tested in bind.rs.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::actions::config_actions;
use hyperwm_compositor::keybinds::bind::*;
use hyperwm_compositor::keybinds::manager::mgr;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_protocols::wayland;

mod keybinds_support;
use keybinds_support::*;

fn kbase(env: &Env) -> &hyperwm_compositor::devices::i_keyboard::KeyboardBase {
    use hyperwm_compositor::devices::i_keyboard::IKeyboard;
    env.keyboard.keyboard_base()
}

fn plain() -> Answer {
    Answer::default()
}

// consuming, passing and non-consuming binds

#[test]
fn a_bind_fires_on_press_and_consumes_the_key_and_its_release() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());

    assert!(!env.press(KC_K), "the bound key is consumed");
    assert_eq!(entries(&log), ["k"]);
    // the release of a consumed press is consumed and fires nothing
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["k"]);
    assert!(mgr().pin().input_state().borrow().pressed().is_empty());
}

#[test]
fn an_unbound_key_passes_on() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());

    assert!(env.press(KC_A));
    assert!(env.release(KC_A));
    assert!(entries(&log).is_empty());
}

#[test]
fn a_bind_that_passes_the_event_lets_the_key_through() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        0,
        "k",
        &log,
        Answer {
            pass_event: true,
            ..plain()
        },
        ExtraBindArgs::default(),
    );

    assert!(env.press(KC_K));
    assert_eq!(entries(&log), ["k"]);
    assert!(env.release(KC_K));
}

#[test]
fn a_non_consuming_bind_fires_and_the_key_passes_on() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_NON_CONSUMING,
        "k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(env.press(KC_K));
    assert_eq!(entries(&log), ["k"]);
    assert!(env.release(KC_K));
}

#[test]
fn an_auto_consuming_bind_consumes_only_when_it_succeeds() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_AUTO_CONSUMING,
        "k",
        &log,
        Answer {
            success: Some(false),
            ..plain()
        },
        ExtraBindArgs::default(),
    );
    add_bind(
        &["A"],
        BIND_FLAG_AUTO_CONSUMING,
        "a",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(env.press(KC_K), "a failed bind lets the key through");
    assert!(env.release(KC_K));
    assert!(!env.press(KC_A), "a successful one consumes it");
    assert!(!env.release(KC_A));
    assert_eq!(entries(&log), ["k", "a"]);
}

#[test]
fn a_disabled_bind_does_not_fire() {
    let env = Env::new();
    let log = new_log();
    let bind = add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());
    bind.set_enabled(false);

    assert!(env.press(KC_K));
    assert!(env.release(KC_K));
    assert!(entries(&log).is_empty());
}

#[test]
fn a_held_key_does_not_fire_again_when_it_is_pressed_twice() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());

    assert!(!env.press(KC_K));
    // a second press without a release is the duplicate of the first: consumed as it was
    assert!(!env.press(KC_K));
    assert_eq!(entries(&log), ["k"]);
    assert!(!env.release(KC_K));
}

#[test]
fn the_result_of_a_failed_bind_does_not_stop_the_others() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        0,
        "first",
        &log,
        Answer {
            success: Some(false),
            error: "boom".into(),
            ..plain()
        },
        ExtraBindArgs::default(),
    );
    // "K" twice: both binds are hits
    add_bind(&["K"], 0, "second", &log, plain(), ExtraBindArgs::default());

    assert!(!env.press(KC_K));
    assert_eq!(entries(&log), ["first", "second"]);
}

// state of the action while a bind runs

#[test]
fn the_action_state_is_set_while_a_bind_runs_and_restored_after() {
    let env = Env::new();
    let seen = Rc::new(Cell::new((99, 99, 99u32)));
    let s = seen.clone();
    let bind = Bind::make(
        vec!["K".into()],
        0,
        Some(Rc::new(move || {
            let st = config_actions::state();
            s.set((
                st.pass_pressed.get(),
                st.bind_invocation_depth.get(),
                st.last_code.get(),
            ));
            BindResult::default()
        })),
        ExtraBindArgs::default(),
    )
    .unwrap();
    mgr().pin().add_bind(bind);

    env.press(KC_K);
    // pressed, one level deep, the key's code
    assert_eq!(seen.get(), (1, 1, KC_K));
    let st = config_actions::state();
    assert_eq!(st.pass_pressed.get(), -1);
    assert_eq!(st.bind_invocation_depth.get(), 0);
    assert_eq!(st.last_code.get(), KC_K);
    assert_eq!(st.last_mouse_code.get(), 0);
    assert_eq!(st.time_last_ms.get(), 1);
}

// release binds and the release follow-up

#[test]
fn a_release_bind_fires_on_release_and_consumes_the_press() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_RELEASE,
        "k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(
        !env.press(KC_K),
        "the press is claimed by the pending release"
    );
    assert!(entries(&log).is_empty());
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["k!"]);
}

#[test]
fn a_bind_asking_for_the_release_is_invoked_again_on_it() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        0,
        "k",
        &log,
        Answer {
            follow_up: Some(BindFollowUp::TriggerRelease),
            ..plain()
        },
        ExtraBindArgs::default(),
    );

    assert!(!env.press(KC_K));
    assert_eq!(entries(&log), ["k"]);
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["k", "k!"]);
}

#[test]
fn request_bind_release_of_the_action_state_asks_for_the_follow_up() {
    let env = Env::new();
    let log = new_log();
    let l = log.clone();
    let bind = Bind::make(
        vec!["K".into()],
        0,
        Some(Rc::new(move || {
            let st = config_actions::state();
            l.borrow_mut()
                .push(("k".into(), st.pass_pressed.get() != 0));
            st.request_bind_release.set(true);
            BindResult::default()
        })),
        ExtraBindArgs::default(),
    )
    .unwrap();
    mgr().pin().add_bind(bind);

    env.press(KC_K);
    env.release(KC_K);
    assert_eq!(entries(&log), ["k", "k!"]);
    // the request is dropped after the outermost bind
    assert!(!config_actions::state().request_bind_release.get());
}

#[test]
fn removing_a_bind_runs_its_pending_release() {
    let env = Env::new();
    let log = new_log();
    let bind = add_bind(
        &["K"],
        0,
        "k",
        &log,
        Answer {
            follow_up: Some(BindFollowUp::TriggerRelease),
            ..plain()
        },
        ExtraBindArgs::default(),
    );

    env.press(KC_K);
    assert_eq!(entries(&log), ["k"]);
    assert!(mgr().pin().remove_bind(&bind));
    assert_eq!(entries(&log), ["k", "k!"]);
    assert!(mgr().pin().registry().empty());
    // nothing is left for the release
    env.release(KC_K);
    assert_eq!(entries(&log), ["k", "k!"]);
    // removing it again finds nothing
    assert!(!mgr().pin().remove_bind(&bind));
}

#[test]
fn clearing_the_binds_runs_the_pending_releases() {
    let env = Env::new();
    let log = new_log();
    for name in ["K", "A"] {
        add_bind(
            &[name],
            0,
            name,
            &log,
            Answer {
                follow_up: Some(BindFollowUp::TriggerRelease),
                ..plain()
            },
            ExtraBindArgs::default(),
        );
    }

    env.press(KC_K);
    env.press(KC_A);
    mgr().pin().clear_binds();
    assert_eq!(entries(&log), ["K", "A", "K!", "A!"]);
    assert!(mgr().pin().registry().empty());
}

#[test]
fn removing_binds_by_display_key_runs_their_pending_releases() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        0,
        "k",
        &log,
        Answer {
            follow_up: Some(BindFollowUp::TriggerRelease),
            ..plain()
        },
        ExtraBindArgs {
            metadata: BindMetadata {
                display_key: "SUPER + K".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    );
    add_bind(&["A"], 0, "a", &log, plain(), ExtraBindArgs::default());

    env.press(KC_K);
    assert_eq!(mgr().pin().remove_binds("super+k"), 1);
    assert_eq!(entries(&log), ["k", "k!"]);
    assert_eq!(mgr().pin().registry().size(), 1);
}

#[test]
fn a_removed_device_loses_its_pending_state() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        0,
        "k",
        &log,
        Answer {
            follow_up: Some(BindFollowUp::TriggerRelease),
            ..plain()
        },
        ExtraBindArgs::default(),
    );

    env.press(KC_K);
    assert_eq!(mgr().pin().input_state().borrow().pressed().len(), 1);
    mgr()
        .pin()
        .on_device_removed(&TestKeyboard::as_hid(&env.keyboard));
    // the release callback ran, the key is forgotten
    assert_eq!(entries(&log), ["k", "k!"]);
    assert!(mgr().pin().input_state().borrow().pressed().is_empty());
    // its release has no press record: nothing fires, the event passes on
    assert!(env.release(KC_K));
    assert_eq!(entries(&log), ["k", "k!"]);
}

// repeat and long press

#[test]
fn a_repeat_bind_fires_until_the_key_is_released() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_REPEAT,
        "k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(!env.press(KC_K));
    assert_eq!(log.borrow().len(), 1);
    // the delay of the test keyboard is 30 ms, the rate 100 per second
    assert!(env.pump(|| log.borrow().len() >= 4));
    assert!(log.borrow().iter().all(|(n, pressed)| n == "k" && *pressed));

    assert!(!env.release(KC_K));
    let count = log.borrow().len();
    env.pump_for(60);
    assert_eq!(log.borrow().len(), count, "released: no more repeats");
}

#[test]
fn a_repeat_stops_when_another_key_is_pressed() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_REPEAT,
        "k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    env.press(KC_K);
    assert!(env.pump(|| log.borrow().len() >= 2));
    // any key event cancels the timed binds (a key pressed while a one-key bind is held
    // is a partial match of that bind, so it is claimed)
    assert!(!env.press(KC_X));
    let count = log.borrow().len();
    env.pump_for(60);
    assert_eq!(log.borrow().len(), count);
    env.release(KC_X);
    env.release(KC_K);
}

#[test]
fn a_keyboard_without_repeat_rate_does_not_repeat() {
    let env = Env::new();
    kbase(&env).repeat_rate.set(0);
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_REPEAT,
        "k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    env.press(KC_K);
    env.pump_for(100);
    assert_eq!(log.borrow().len(), 1);
    env.release(KC_K);
}

#[test]
fn a_long_press_bind_fires_after_the_repeat_delay_only_when_held() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_LONG_PRESS,
        "k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // the press itself does not fire and is not consumed
    assert!(env.press(KC_K));
    assert!(entries(&log).is_empty());
    assert!(env.pump(|| !log.borrow().is_empty()));
    assert_eq!(entries(&log), ["k"]);
    env.release(KC_K);

    // released before the delay: nothing fires
    assert!(env.press(KC_K));
    env.release(KC_K);
    env.pump_for(80);
    assert_eq!(entries(&log), ["k"]);
}

// mouse binds

#[test]
fn a_mouse_bind_fires_on_press_and_consumes_the_button() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["mouse:272"],
        BIND_FLAG_MOUSE,
        "left",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(!env.button(BTN_LEFT, true));
    assert_eq!(entries(&log), ["left"]);
    assert!(!env.button(BTN_LEFT, false));
    assert_eq!(entries(&log), ["left"]);
    // another button is not bound
    assert!(env.button(BTN_RIGHT, true));
    assert!(env.button(BTN_RIGHT, false));

    let st = config_actions::state();
    assert_eq!(st.last_mouse_code.get(), BTN_RIGHT);
    assert_eq!(st.last_code.get(), 0);
}

#[test]
fn a_release_mouse_bind_fires_on_the_release() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["mouse:272"],
        BIND_FLAG_MOUSE | BIND_FLAG_RELEASE,
        "left",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(!env.button(BTN_LEFT, true));
    assert!(entries(&log).is_empty());
    assert!(!env.button(BTN_LEFT, false));
    assert_eq!(entries(&log), ["left!"]);
}

#[test]
fn click_binds_fire_without_movement_and_drag_binds_do_not() {
    let env = Env::new();
    let log = new_log();
    for (flag, name) in [(BIND_FLAG_CLICK, "click"), (BIND_FLAG_DRAG, "drag")] {
        add_bind(
            &["mouse:272"],
            BIND_FLAG_MOUSE | BIND_FLAG_RELEASE | flag,
            name,
            &log,
            Answer {
                pass_event: true,
                ..plain()
            },
            ExtraBindArgs::default(),
        );
    }

    env.button(BTN_LEFT, true);
    env.button(BTN_LEFT, false);
    // the pointer did not move past the drag threshold
    assert_eq!(entries(&log), ["click!"]);
}

#[test]
fn a_mouse_bind_does_not_fire_for_a_key_with_the_same_number() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["mouse:272"],
        BIND_FLAG_MOUSE,
        "left",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    assert!(env.press(KC_K));
    assert!(entries(&log).is_empty());
    env.release(KC_K);
}

// axis binds

#[test]
fn scroll_binds_fire_per_direction() {
    let env = Env::new();
    let log = new_log();
    for name in ["mouse_down", "mouse_up", "mouse_left", "mouse_right"] {
        add_bind(
            &[name],
            BIND_FLAG_MOUSE,
            name,
            &log,
            plain(),
            ExtraBindArgs::default(),
        );
    }

    assert!(!env.scroll(wayland::WlPointerAxis::VERTICAL_SCROLL, 1.0));
    assert!(!env.scroll(wayland::WlPointerAxis::VERTICAL_SCROLL, -1.0));
    assert!(!env.scroll(wayland::WlPointerAxis::HORIZONTAL_SCROLL, -1.0));
    assert!(!env.scroll(wayland::WlPointerAxis::HORIZONTAL_SCROLL, 1.0));
    assert_eq!(
        entries(&log),
        ["mouse_down", "mouse_up", "mouse_left", "mouse_right"]
    );
}

#[test]
fn a_scroll_without_a_bind_passes_on() {
    let env = Env::new();
    assert!(env.scroll(wayland::WlPointerAxis::VERTICAL_SCROLL, 1.0));
}

#[test]
fn a_scroll_of_another_source_is_no_wheel_event() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["mouse_down"],
        BIND_FLAG_MOUSE,
        "down",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    let passes = mgr().pin().on_axis_event(
        &hyperwm_compositor::devices::i_pointer::PointerAxisEvent {
            source: wayland::WlPointerAxisSource::FINGER,
            axis: wayland::WlPointerAxis::VERTICAL_SCROLL,
            delta: 1.0,
            ..Default::default()
        },
        env.mouse(),
    );
    assert!(passes);
    assert!(entries(&log).is_empty());
}

#[test]
fn scroll_events_inside_the_delay_are_not_binds() {
    let env = Env::with_options(&[("binds:scroll_event_delay", ConfigData::Int(60_000))]);
    let log = new_log();
    add_bind(
        &["mouse_down"],
        BIND_FLAG_MOUSE,
        "down",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // the timer started with the manager: the delay has not passed
    assert!(env.scroll(wayland::WlPointerAxis::VERTICAL_SCROLL, 1.0));
    assert!(entries(&log).is_empty());
}

// switch binds and HyperDE's patch 0002

#[test]
fn switch_binds_answer_to_their_own_events() {
    let _env = Env::new();
    let log = new_log();
    add_bind(
        &["switch:Lid Switch"],
        0,
        "any",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["switch:on:Lid Switch"],
        0,
        "on",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["switch:off:Lid Switch"],
        0,
        "off",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    let kb = mgr();
    kb.pin().on_switch_event("Lid Switch");
    assert_eq!(entries(&log), ["any"]);
    kb.pin().on_switch_on_event("Lid Switch");
    assert_eq!(entries(&log), ["any", "on"]);
    kb.pin().on_switch_off_event("Lid Switch");
    assert_eq!(entries(&log), ["any", "on", "off"]);
    // another switch fires none
    kb.pin().on_switch_event("Other");
    kb.pin().on_switch_on_event("Other");
    kb.pin().on_switch_off_event("Other");
    assert_eq!(log.borrow().len(), 3);
}

#[test]
fn patch_0002_tablet_mode_switch_fires_the_binds_of_one_name() {
    let _env = Env::new();
    let log = new_log();
    add_bind(
        &["switch:tablet-mode"],
        0,
        "any",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["switch:on:tablet-mode"],
        0,
        "on",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["switch:off:tablet-mode"],
        0,
        "off",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["switch:on:Intel Virtual Switches"],
        0,
        "device",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    mgr().pin().on_tablet_mode_switch(true);
    assert_eq!(entries(&log), ["any", "on"]);
    mgr().pin().on_tablet_mode_switch(false);
    assert_eq!(entries(&log), ["any", "on", "any", "off"]);
}

#[test]
fn patch_0002_the_device_names_binds_are_not_fired_by_the_tablet_mode_call() {
    let _env = Env::new();
    let log = new_log();
    add_bind(
        &["switch:on:Intel Virtual Switches"],
        0,
        "device",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // new_switch's listener fires the device's own name first, then this
    mgr().pin().on_switch_on_event("Intel Virtual Switches");
    mgr().pin().on_tablet_mode_switch(true);
    assert_eq!(entries(&log), ["device"]);
}

#[test]
fn patch_0002_a_tablet_mode_bind_is_a_valid_bind_key() {
    // the keys the patch names are external events of the switch family
    for k in [
        "switch:tablet-mode",
        "switch:on:tablet-mode",
        "switch:off:tablet-mode",
    ] {
        assert!(
            Bind::make(
                vec![k.to_string()],
                0,
                Some(Rc::new(BindResult::default)),
                ExtraBindArgs::default()
            )
            .is_ok()
        );
    }
}

#[test]
fn switch_binds_obey_the_session_lock() {
    let _env = Env::new();
    let log = new_log();
    add_bind(
        &["switch:Lid Switch"],
        0,
        "plain",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["switch:Lid Switch"],
        BIND_FLAG_LOCKED,
        "locked",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    mgr().pin().on_switch_event("Lid Switch");
    assert_eq!(entries(&log), ["locked"]);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
    mgr().pin().on_switch_event("Lid Switch");
    assert_eq!(entries(&log), ["locked", "plain", "locked"]);
}

// submaps

#[test]
fn binds_follow_the_current_submap() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "root", &log, plain(), ExtraBindArgs::default());
    add_bind(&["K"], 0, "resize", &log, plain(), in_submap("resize"));
    add_bind(
        &["A"],
        BIND_FLAG_SUBMAP_UNIVERSAL,
        "everywhere",
        &log,
        plain(),
        in_submap("resize"),
    );

    assert_eq!(mgr().pin().current_submap(), "");
    env.press(KC_K);
    env.release(KC_K);
    assert_eq!(entries(&log), ["root"]);

    assert!(config_actions::set_submap("resize").is_ok());
    assert_eq!(mgr().pin().current_submap(), "resize");
    env.press(KC_K);
    env.release(KC_K);
    env.press(KC_A);
    env.release(KC_A);
    assert_eq!(entries(&log), ["root", "resize", "everywhere"]);

    // a submap nobody registered cannot be entered
    assert!(config_actions::set_submap("nowhere").is_err());
    assert_eq!(mgr().pin().current_submap(), "resize");

    assert!(config_actions::set_submap("reset").is_ok());
    assert_eq!(mgr().pin().current_submap(), "");
    env.press(KC_A);
    env.release(KC_A);
    assert_eq!(
        entries(&log),
        ["root", "resize", "everywhere", "everywhere"]
    );
}

#[test]
fn a_bind_with_a_submap_reset_leaves_the_submap() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        0,
        "leave",
        &log,
        plain(),
        ExtraBindArgs {
            metadata: BindMetadata {
                submap: "resize".into(),
                submap_reset: "reset".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    );
    config_actions::set_submap("resize").unwrap();

    env.press(KC_K);
    assert_eq!(entries(&log), ["leave"]);
    assert_eq!(mgr().pin().current_submap(), "");
    env.release(KC_K);
}

#[test]
fn a_bind_that_changes_the_submap_itself_is_not_reset() {
    let env = Env::new();
    let log = new_log();
    let bind = Bind::make(
        vec!["K".into()],
        0,
        Some(Rc::new(|| {
            config_actions::set_submap("other").unwrap();
            BindResult::default()
        })),
        ExtraBindArgs {
            metadata: BindMetadata {
                submap: "resize".into(),
                submap_reset: "reset".into(),
                ..BindMetadata::default()
            },
            ..ExtraBindArgs::default()
        },
    )
    .unwrap();
    mgr().pin().add_bind(bind);
    add_bind(&["A"], 0, "other", &log, plain(), in_submap("other"));
    config_actions::set_submap("resize").unwrap();

    env.press(KC_K);
    // the submap was changed by the bind: SUBMAP_BEFORE != current_submap, so it stays
    assert_eq!(mgr().pin().current_submap(), "other");
    env.release(KC_K);
}

// the session lock and catch-all binds

#[test]
fn binds_without_the_locked_flag_are_off_while_the_session_is_locked() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "plain", &log, plain(), ExtraBindArgs::default());
    add_bind(
        &["A"],
        BIND_FLAG_LOCKED,
        "locked",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(env.press(KC_K), "not bound while locked: the key passes");
    env.release(KC_K);
    assert!(!env.press(KC_A));
    env.release(KC_A);
    assert_eq!(entries(&log), ["locked"]);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn a_catch_all_bind_fires_when_nothing_else_matched() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());
    add_bind(
        &["catchall"],
        BIND_FLAG_CATCH_ALL,
        "all",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(!env.press(KC_K));
    env.release(KC_K);
    assert_eq!(entries(&log), ["k"]);

    assert!(!env.press(KC_A), "the catch-all consumes");
    env.release(KC_A);
    assert_eq!(entries(&log), ["k", "all"]);
}

// chords

#[test]
fn a_two_key_chord_fires_on_the_second_key() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["A", "B"],
        0,
        "chord",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // the first key is claimed (a partial match), nothing fires yet
    assert!(!env.press(KC_A));
    assert!(entries(&log).is_empty());
    assert!(!env.press(KC_B));
    assert_eq!(entries(&log), ["chord"]);
    assert!(!env.release(KC_B));
    assert!(!env.release(KC_A));
    assert_eq!(entries(&log), ["chord"]);
}

#[test]
fn a_chord_pressed_in_the_wrong_order_does_not_fire() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["A", "B"],
        0,
        "chord",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // B is no prefix of the chord: the key passes on
    assert!(env.press(KC_B));
    // A after it is a prefix: claimed, but nothing completes
    assert!(!env.press(KC_A));
    assert!(entries(&log).is_empty());
    env.release(KC_A);
    env.release(KC_B);
}

#[test]
fn a_prefix_bind_waits_for_the_longer_chord_and_fires_on_release_alone() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["Q"], 0, "short", &log, plain(), ExtraBindArgs::default());
    add_bind(
        &["Q", "K"],
        0,
        "long",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // the short bind could still be extended, so it is deferred
    assert!(!env.press(KC_Q));
    assert!(entries(&log).is_empty());
    // released alone: the deferred bind fires now
    assert!(!env.release(KC_Q));
    assert_eq!(entries(&log), ["short"]);
}

#[test]
fn the_longer_chord_suppresses_its_prefix_bind() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["Q"], 0, "short", &log, plain(), ExtraBindArgs::default());
    add_bind(
        &["Q", "K"],
        0,
        "long",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(!env.press(KC_Q));
    assert!(!env.press(KC_K));
    assert_eq!(entries(&log), ["long"]);
    assert!(!env.release(KC_K));
    assert!(!env.release(KC_Q));
    // the prefix never fires
    assert_eq!(entries(&log), ["long"]);
}

#[test]
fn a_long_press_prefix_fires_only_after_the_delay() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["Q"],
        BIND_FLAG_LONG_PRESS,
        "short",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["Q", "K"],
        0,
        "long",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // released at once: deferred, but not held long enough
    env.press(KC_Q);
    env.release(KC_Q);
    assert!(entries(&log).is_empty());

    // released after the keyboard's repeat delay (30 ms): it fires with the release
    env.press(KC_Q);
    assert!(!env.key_at(&env.kb(), KC_Q, false, 100));
    assert_eq!(entries(&log), ["short"]);
}

#[test]
fn a_release_chord_arms_on_the_full_press_and_fires_on_the_last_release() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["A", "B"],
        BIND_FLAG_RELEASE,
        "chord",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(!env.press(KC_A));
    assert!(!env.press(KC_B));
    assert!(entries(&log).is_empty());
    env.release(KC_B);
    assert_eq!(entries(&log), ["chord!"]);
    env.release(KC_A);
    assert_eq!(entries(&log), ["chord!"]);
}

// devices and shadowing

#[test]
fn binds_can_be_limited_to_devices() {
    let env = Env::new();
    let log = new_log();
    let second = TestKeyboard::new("second-keyboard");
    let second_kb = TestKeyboard::as_keyboard(&second);
    let devices = |names: &[&str]| ExtraBindArgs {
        devices: names.iter().map(|n| n.to_string()).collect(),
        ..ExtraBindArgs::default()
    };
    add_bind(
        &["K"],
        BIND_FLAG_DEVICE_INCLUSIVE,
        "only-second",
        &log,
        plain(),
        devices(&["second-keyboard"]),
    );
    add_bind(
        &["A"],
        0,
        "not-second",
        &log,
        plain(),
        devices(&["second-keyboard"]),
    );

    assert!(env.press(KC_K), "not the listed device");
    env.release(KC_K);
    assert!(!env.key(&second_kb, KC_K, true));
    env.key(&second_kb, KC_K, false);
    assert!(!env.press(KC_A));
    env.release(KC_A);
    assert!(
        env.key(&second_kb, KC_A, true),
        "the listed device is excluded"
    );
    env.key(&second_kb, KC_A, false);
    assert_eq!(entries(&log), ["only-second", "not-second"]);
}

#[test]
fn a_held_key_of_another_device_shadows_the_bind() {
    let env = Env::new();
    let log = new_log();
    let second = TestKeyboard::new("second-keyboard");
    let second_kb = TestKeyboard::as_keyboard(&second);
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());

    // the first keyboard holds K
    assert!(!env.press(KC_K));
    // the same key on the second one fires once ...
    assert!(!env.key(&second_kb, KC_K, true));
    assert_eq!(entries(&log), ["k", "k"]);
    env.key(&second_kb, KC_K, false);
    // ... then the held K shadows the bind: it does not fire and the key passes
    assert!(env.key(&second_kb, KC_K, true));
    assert_eq!(entries(&log), ["k", "k"]);
    env.key(&second_kb, KC_K, false);

    // released everywhere: the bind is free again
    assert!(!env.release(KC_K));
    assert!(!env.press(KC_K));
    assert_eq!(entries(&log), ["k", "k", "k"]);
    env.release(KC_K);
}

#[test]
fn transparent_binds_are_never_shadowed() {
    let env = Env::new();
    let log = new_log();
    let second = TestKeyboard::new("second-keyboard");
    let second_kb = TestKeyboard::as_keyboard(&second);
    add_bind(
        &["K"],
        BIND_FLAG_TRANSPARENT,
        "k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    env.press(KC_K);
    env.key(&second_kb, KC_K, true);
    env.key(&second_kb, KC_K, false);
    env.key(&second_kb, KC_K, true);
    assert_eq!(entries(&log), ["k", "k", "k"]);
}

#[test]
fn shadow_binds_can_be_called_without_exclusions() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());
    env.press(KC_K);
    mgr()
        .pin()
        .shadow_binds(None, &hyperwm_utils::memory::Sp::null());
    // the held K now shadows its bind
    let second = TestKeyboard::new("second-keyboard");
    assert!(env.key(&TestKeyboard::as_keyboard(&second), KC_K, true));
    assert_eq!(entries(&log), ["k"]);
}

// the session and the keyboard

#[test]
fn while_the_session_is_inactive_nothing_is_a_bind() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["K"],
        0,
        "k",
        &log,
        Answer {
            follow_up: Some(BindFollowUp::TriggerRelease),
            ..plain()
        },
        ExtraBindArgs::default(),
    );

    env.press(KC_K);
    assert_eq!(entries(&log), ["k"]);

    G_COMPOSITOR.pin().session_active.set(false);
    // the pending release runs, the state is dropped, the key passes
    assert!(env.press(KC_A));
    assert_eq!(entries(&log), ["k", "k!"]);
    assert!(mgr().pin().input_state().borrow().pressed().is_empty());
    assert!(env.press(KC_K));
    assert_eq!(entries(&log), ["k", "k!"]);

    G_COMPOSITOR.pin().session_active.set(true);
}

#[test]
fn a_keyboard_that_does_not_allow_binds_passes_every_key() {
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());
    kbase(&env).allow_binds.set(false);

    assert!(env.press(KC_K));
    assert!(env.release(KC_K));
    assert!(entries(&log).is_empty());
}

#[test]
fn binds_resolve_symbols_by_the_translation_state_or_the_keyboards() {
    // the keysym comes from the keyboard's symbol state when it resolves by symbol
    let env = Env::new();
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());
    kbase(&env).resolve_binds_by_sym.set(true);

    assert!(!env.press(KC_K));
    env.release(KC_K);
    assert_eq!(entries(&log), ["k"]);
}

#[test]
fn the_translation_state_comes_from_the_configured_keymap_file() {
    let env = Env::new();
    assert!(
        !mgr()
            .pin()
            .find_conflicting_bind(sym("k"), Default::default())
            .valid()
    );
    let log = new_log();
    let bind = add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());
    // before the first key the state does not exist: keycodes of binds cannot resolve
    let by_code = add_bind(
        &["code:24"],
        0,
        "q",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    assert!(
        mgr()
            .pin()
            .find_conflicting_bind(sym("k"), Default::default())
            == bind
    );
    assert!(
        !mgr()
            .pin()
            .find_conflicting_bind(sym("q"), Default::default())
            .valid()
    );

    // the first key event builds the state
    env.press(KC_A);
    env.release(KC_A);
    assert!(
        mgr()
            .pin()
            .find_conflicting_bind(sym("q"), Default::default())
            == by_code
    );

    // updating it again rebuilds from the same file
    mgr().pin().update_xkb_translation_state();
    assert!(
        mgr()
            .pin()
            .find_conflicting_bind(sym("q"), Default::default())
            == by_code
    );
}

#[test]
fn the_first_matching_conflict_wins_and_modifiers_must_match() {
    let _env = Env::new();
    let log = new_log();
    let super_k = add_bind(
        &["SUPER", "K"],
        0,
        "super-k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    use hyperwm_compositor::input::keys::{MODIFIER_META, MODIFIER_NONE};
    assert!(mgr().pin().find_conflicting_bind(sym("k"), MODIFIER_META) == super_k);
    assert!(
        !mgr()
            .pin()
            .find_conflicting_bind(sym("k"), MODIFIER_NONE)
            .valid()
    );
}

#[test]
fn the_manager_is_created_once_and_reset_with_the_registry() {
    let _env = Env::new();
    assert!(mgr().valid());
    let log = new_log();
    add_bind(&["K"], 0, "k", &log, plain(), ExtraBindArgs::default());
    assert_eq!(mgr().pin().registry().size(), 1);
    mgr().reset();
    assert!(!mgr().valid());
}

#[test]
fn an_invalid_keymap_queues_an_error_overlay_message() {
    let garbage = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("keybinds-garbage-{}.xkb", std::process::id()));
    std::fs::write(&garbage, "this is not a keymap").unwrap();
    let env = Env::with_options(&[
        (
            "input:kb_file",
            ConfigData::String(garbage.to_string_lossy().into_owned()),
        ),
        ("input:kb_rules", ConfigData::String("myrules".into())),
        ("input:kb_model", ConfigData::String("mymodel".into())),
        ("input:kb_variant", ConfigData::String("myvariant".into())),
        ("input:kb_options", ConfigData::String("myoptions".into())),
        ("input:kb_layout", ConfigData::String("mylayout".into())),
    ]);

    mgr().pin().update_xkb_translation_state();
    assert_eq!(
        hyperwm_compositor::error_overlay::overlay::overlay()
            .pin()
            .queued(),
        "[Runtime Error] Invalid keyboard layout passed. ( rules: myrules, model: mymodel, variant: myvariant, options: myoptions, layout: mylayout )"
    );
    drop(env);
    let _ = std::fs::remove_file(&garbage);
}

// modifiers, the compositor's own keys and the shell's event

/// Mod4 of an xkb modifier mask (the test keymap's `Super_L` modifier).
const XKB_MOD4: u32 = 1 << 6;
/// Shift of an xkb modifier mask.
const XKB_SHIFT: u32 = 1 << 0;

#[test]
fn a_bind_with_modifiers_fires_only_while_exactly_they_are_held() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["SUPER", "K"],
        0,
        "super-k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );
    add_bind(
        &["SUPER", "SHIFT", "K"],
        0,
        "super-shift-k",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // no modifier: the key passes on, nothing fires
    assert!(env.press(KC_K));
    assert!(env.release(KC_K));
    assert!(entries(&log).is_empty());

    env.set_depressed_mods(XKB_MOD4);
    assert!(!env.press(KC_K));
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["super-k"]);

    env.set_depressed_mods(XKB_MOD4 | XKB_SHIFT);
    assert!(!env.press(KC_K));
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["super-k", "super-shift-k"]);

    // a modifier that is held but not bound breaks the match
    env.set_depressed_mods(XKB_SHIFT);
    assert!(env.press(KC_K));
    assert!(env.release(KC_K));
    assert_eq!(entries(&log).len(), 2);
}

#[test]
fn a_release_bind_with_modifiers_uses_the_modifiers_held_at_the_press() {
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["SUPER", "K"],
        BIND_FLAG_RELEASE,
        "on-release",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    env.set_depressed_mods(XKB_MOD4);
    assert!(!env.press(KC_K));
    assert!(entries(&log).is_empty());
    // the modifier is let go before the key
    env.set_depressed_mods(0);
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["on-release!"]);
}

#[test]
fn the_vt_switch_keys_never_reach_the_binds_or_the_client() {
    // handle_internal_keybinds: XF86Switch_VT_n belongs to the compositor; with no
    // session behind the backend there is nothing to switch, but the key is taken
    let env = Env::new();
    let log = new_log();
    add_bind(
        &["XF86Switch_VT_1"],
        0,
        "vt",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    assert!(!env.press(KC_VT1));
    assert!(!env.release(KC_VT1));
    assert!(entries(&log).is_empty());
    assert!(mgr().pin().input_state().borrow().pressed().is_empty());
}

#[test]
fn escape_ends_the_kill_click_mode_before_any_bind_sees_it() {
    use hyperwm_compositor::managers::input::input_manager::{ClickBehaviorMode, G_INPUT_MANAGER};

    let env = Env::new();
    let log = new_log();
    add_bind(
        &["Escape"],
        0,
        "esc",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // outside of the kill mode a bound Escape is an ordinary bind
    assert!(!env.press(KC_ESC));
    assert!(!env.release(KC_ESC));
    assert_eq!(entries(&log), ["esc"]);

    G_INPUT_MANAGER
        .pin()
        .set_click_mode(ClickBehaviorMode::Kill);
    assert!(!env.press(KC_ESC));
    assert_eq!(entries(&log), ["esc"], "the bind does not fire");
    assert_eq!(
        G_INPUT_MANAGER.pin().get_click_mode(),
        ClickBehaviorMode::Default
    );
    env.release(KC_ESC);
}

#[test]
fn a_press_that_fires_a_bind_is_announced_to_the_shell() {
    use hyperwm_compositor::event::event_bus::bus;

    let env = Env::new();
    let log = new_log();
    let args = ExtraBindArgs {
        metadata: BindMetadata {
            display_key: "K".into(),
            handler: "exec".into(),
            argument: "term".into(),
            ..BindMetadata::default()
        },
        ..ExtraBindArgs::default()
    };
    add_bind(
        &["K"],
        0,
        "k",
        &log,
        Answer {
            follow_up: Some(BindFollowUp::TriggerRelease),
            ..plain()
        },
        args,
    );

    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let s = seen.clone();
    let _listener = bus()
        .events
        .keybinds
        .triggered
        .listen(move |metadata| s.borrow_mut().push(metadata.clone()));

    env.press(KC_K);
    {
        let seen = seen.borrow();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].display_key, "K");
        assert_eq!(seen[0].handler, "exec");
        assert_eq!(seen[0].argument, "term");
    }

    // the release callback is the bind's release, not a press: nothing more is announced
    env.release(KC_K);
    assert_eq!(entries(&log), ["k", "k!"]);
    assert_eq!(seen.borrow().len(), 1);
}
