// HyperWM's tests of the input manager (src/managers/input/input_manager.rs),
// the idle inhibitor and the pointer constraint controller
// on simulated devices: hyperwm-backend's test
// environment with libinput on simulated evdev nodes
// (crates/backend/tests/common), an in-process compositor and a client over
// a socketpair. Expected values come from the sources of the input manager,
// the idle inhibitor, the pointer constraint controller, the seat manager
// and the pointer manager, the pointer-focus hold without keyboard focus, the Wayland
// protocols (wayland.xml, pointer-constraints, idle-inhibit, ext-idle-notify),
// libinput's documented event values, the xkbcommon core modifier indices
// and the evdev codes, never from running the code under test.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.

#[path = "embed_support/mod.rs"]
mod embed_support;
mod input_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hypertk_evdev::*;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::devices::i_hid::HidCapabilityType;
use hyperwm_compositor::embed::registration::start_shell;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::input::keys::{
    MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_META, MODIFIER_NONE, MODIFIER_SHIFT,
};
use hyperwm_compositor::managers::input::input_manager::{
    ClickBehaviorMode, G_INPUT_MANAGER, MATRICES,
};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_embed::geometry::Rect;
use hyperwm_embed::input::{InputDisposition, InputEvent};
use hyperwm_embed::scene::{Element, SceneCommit, SceneLayer};
use hyperwm_embed::{ElementId, OutputId};
use hyperwm_test_client::client::ext_idle_notify_v1::{
    CcExtIdleNotificationV1, CcExtIdleNotifierV1, EXT_IDLE_NOTIFIER_V1_INTERFACE,
};
use hyperwm_test_client::client::idle_inhibit_unstable_v1::{
    CcZwpIdleInhibitManagerV1, CcZwpIdleInhibitorV1, ZWP_IDLE_INHIBIT_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::pointer_constraints_unstable_v1::{
    CcZwpConfinedPointerV1, CcZwpLockedPointerV1, CcZwpPointerConstraintsV1,
    ZWP_POINTER_CONSTRAINTS_V1_INTERFACE, ZwpPointerConstraintsV1Lifetime,
};
use hyperwm_utils::math::Vector2D;
use input_support::*;

/// `ZWLR_LAYER_SHELL_V1_LAYER_TOP`.
const LAYER_TOP: u32 = 2;
/// `ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_NONE`.
const KB_NONE: u32 = 0;
/// `ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_ON_DEMAND`.
const KB_ON_DEMAND: u32 = 2;
/// `WL_POINTER_AXIS_VERTICAL_SCROLL`.
const AXIS_VERTICAL: u32 = 0;
/// The xkbcommon core modifiers' indices in every keymap: Shift 0, Lock 1,
/// Control 2, Mod1 3, Mod2 4, Mod3 5, Mod4 6, Mod5 7.
const XKB_SHIFT: u32 = 1 << 0;
const XKB_CTRL: u32 = 1 << 2;
const XKB_ALT: u32 = 1 << 3;
const XKB_LOGO: u32 = 1 << 6;

/// The options of the pointer tests: libinput's unaccelerated motion (the
/// simulated mouse's counts are logical pixels).
fn no_accel() -> Vec<(&'static str, ConfigData)> {
    vec![("input:force_no_accel", ConfigData::Int(1))]
}

fn pointer_focus_is(surf: &Surf) -> bool {
    G_SEAT_MANAGER.pin().state.borrow().pointer_focus == surf.server
}

fn keyboard_focus_is(surf: &Surf) -> bool {
    G_SEAT_MANAGER.pin().state.borrow().keyboard_focus == surf.server
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// ---------------------------------------------------------------------------
// Devices
// ---------------------------------------------------------------------------

#[test]
fn simulated_devices_join_the_input_manager_with_their_names() {
    let f = Fixture::new("im-devices", &[]);
    let _kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("HyperWM Test Keyboard"));
    let _mouse = f.devices.add(&InputDeviceSpec::mouse("HyperWM Test Mouse"));
    let _touch = f
        .devices
        .add(&InputDeviceSpec::touchscreen("HyperWM Test Touch"));

    let im = G_INPUT_MANAGER.pin();
    assert_eq!(im.keyboards.len(), 1);
    assert_eq!(im.pointers.len(), 1);
    assert_eq!(im.touches.len(), 1);
    assert_eq!(im.hids.len(), 3);

    // get_name_for_new_device: device_name_to_internal_string (lower case, spaces to dashes)
    let names: Vec<String> = im
        .hids
        .snapshot()
        .iter()
        .map(|h| h.pin().hid_base().config_name.get())
        .collect();
    assert!(
        names.contains(&"hyperwm-test-keyboard".to_string()),
        "{names:?}"
    );
    assert!(
        names.contains(&"hyperwm-test-mouse".to_string()),
        "{names:?}"
    );
    assert!(
        names.contains(&"hyperwm-test-touch".to_string()),
        "{names:?}"
    );

    assert!(im.any_hid_has_cap(HidCapabilityType::Keyboard));
    assert!(im.any_hid_has_cap(HidCapabilityType::Pointer));
    assert!(im.any_hid_has_cap(HidCapabilityType::Touch));

    // setup_keyboard / setup_mouse hand the devices to the seat
    assert!(G_SEAT_MANAGER.pin().keyboard.borrow().valid());
    assert!(!G_SEAT_MANAGER.pin().mouse.borrow().expired());
}

#[test]
fn devices_of_the_same_name_get_a_number() {
    let f = Fixture::new("im-dupes", &[]);
    let _a = f.devices.add(&InputDeviceSpec::keyboard("Twin Keyboard"));
    // libinput tells the devices apart by their nodes
    let _b = f
        .devices
        .env
        .add_input_device(&InputDeviceSpec::keyboard("Twin Keyboard"));
    assert!(
        wait_for(
            || f.devices.dispatch(),
            || G_INPUT_MANAGER.pin().keyboards.len() == 2
        ),
        "the second keyboard never appeared"
    );

    let names: Vec<String> = G_INPUT_MANAGER
        .pin()
        .keyboards
        .snapshot()
        .iter()
        .map(|k| k.hid_base().config_name.get())
        .collect();
    // make_new_name: "{name}" then "{name}-{dupeno}"
    assert_eq!(
        names,
        vec!["twin-keyboard".to_string(), "twin-keyboard-1".to_string()]
    );
    assert_eq!(
        G_INPUT_MANAGER.pin().get_name_for_new_device(""),
        "unknown-device"
    );
    assert_eq!(
        G_INPUT_MANAGER
            .pin()
            .get_name_for_new_device("Twin Keyboard"),
        "twin-keyboard-2"
    );
}

#[test]
fn a_removed_keyboard_leaves_the_seat_and_the_capabilities() {
    let f = Fixture::new("im-remove", &[]);
    let kb = f.devices.add(&InputDeviceSpec::keyboard("Gone Keyboard"));
    let _mouse = f.devices.add(&InputDeviceSpec::mouse("Kept Mouse"));
    assert!(
        G_INPUT_MANAGER
            .pin()
            .any_hid_has_cap(HidCapabilityType::Keyboard)
    );

    f.devices.env.remove_input_device(&kb);
    assert!(
        wait_for(
            || f.devices.dispatch(),
            || G_INPUT_MANAGER.pin().keyboards.is_empty()
        ),
        "the keyboard was never removed"
    );
    let im = G_INPUT_MANAGER.pin();
    // destroy_keyboard: out of the keyboards list, the seat keyboard unset, the removal from the HIDs updates the capabilities
    assert_eq!(im.hids.len(), 1);
    assert!(!im.any_hid_has_cap(HidCapabilityType::Keyboard));
    assert!(im.any_hid_has_cap(HidCapabilityType::Pointer));
    assert!(!G_SEAT_MANAGER.pin().keyboard.borrow().valid());
}

#[test]
fn the_calibration_matrices_are_the_documented_ones() {
    // the input manager's MATRICES: normal, 90, 180, 270, flipped and its rotations
    assert_eq!(MATRICES[0], [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    assert_eq!(MATRICES[1], [0.0, -1.0, 1.0, 1.0, 0.0, 0.0]);
    assert_eq!(MATRICES[2], [-1.0, 0.0, 1.0, 0.0, -1.0, 1.0]);
    assert_eq!(MATRICES[3], [0.0, 1.0, 0.0, -1.0, 0.0, 1.0]);
    assert_eq!(MATRICES[4], [-1.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
    assert_eq!(MATRICES[5], [0.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
    assert_eq!(MATRICES[6], [1.0, 0.0, 0.0, 0.0, -1.0, 1.0]);
    assert_eq!(MATRICES[7], [0.0, -1.0, 1.0, -1.0, 0.0, 1.0]);
}

// ---------------------------------------------------------------------------
// Pointer
// ---------------------------------------------------------------------------

#[test]
fn mouse_motion_moves_pointer_focus_between_surfaces() {
    let mut f = Fixture::new("im-motion", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("motion mouse"));
    // a bar at the top left and a panel at the top right
    let bar = f.layer(LAYER_TOP, (200, 100), TOP | LEFT, KB_NONE);
    let panel = f.layer(LAYER_TOP, (200, 100), TOP | RIGHT, KB_NONE);
    f.take_log();

    f.move_to(&mouse, 50.0, 40.0);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerEnter {
            surface: bar.surf.id(),
            x: 50.0,
            y: 40.0
        }),
        "{log:?}"
    );
    assert!(pointer_focus_is(&bar.surf));

    // into the panel: leave the bar, enter the panel (1920 - 200 = 1720)
    f.move_to(&mouse, 1750.0, 40.0);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerLeave {
            surface: bar.surf.id()
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerEnter {
            surface: panel.surf.id(),
            x: 30.0,
            y: 40.0
        }),
        "{log:?}"
    );

    // a motion within the panel: wl_pointer.motion in its coordinates
    f.move_to(&mouse, 1760.0, 50.0);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerMotion { x: 40.0, y: 50.0 }),
        "{log:?}"
    );

    // nothing there: the focus is cleared
    f.move_to(&mouse, 1760.0, 600.0);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerLeave {
            surface: panel.surf.id()
        }),
        "{log:?}"
    );
    assert!(!G_SEAT_MANAGER.pin().state.borrow().pointer_focus.valid());
}

#[test]
fn buttons_reach_the_surface_under_the_pointer() {
    let mut f = Fixture::new("im-buttons", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("button mouse"));
    let bar = f.layer(LAYER_TOP, (300, 100), TOP | LEFT, KB_NONE);
    f.move_to(&mouse, 100.0, 50.0);
    f.take_log();

    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    assert!(G_INPUT_MANAGER.pin().has_held_buttons());
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    assert!(!G_INPUT_MANAGER.pin().has_held_buttons());
    let log = f.take_log();
    let buttons: Vec<&SeatEvent> = log
        .iter()
        .filter(|e| matches!(e, SeatEvent::PointerButton { .. }))
        .collect();
    assert_eq!(
        buttons,
        vec![
            &SeatEvent::PointerButton {
                button: u32::from(BTN_LEFT),
                pressed: true
            },
            &SeatEvent::PointerButton {
                button: u32::from(BTN_LEFT),
                pressed: false
            },
        ]
    );
    assert!(pointer_focus_is(&bar.surf));
}

#[test]
fn a_release_without_a_press_reaches_no_client() {
    let mut f = Fixture::new("im-stray-release", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("stray mouse"));
    let _bar = f.layer(LAYER_TOP, (300, 100), TOP | LEFT, KB_NONE);
    f.move_to(&mouse, 100.0, 50.0);
    f.take_log();

    // on_mouse_button: a release of a button that is not held goes to the keybind manager only
    let device = G_INPUT_MANAGER.pin().pointers.snapshot()[0].clone();
    let release = hyperwm_compositor::devices::i_pointer::PointerButtonEvent {
        time_ms: 1,
        button: u32::from(BTN_RIGHT),
        state: hyperwm_protocols::wayland::WlPointerButtonState::RELEASED,
        mouse: true,
    };
    G_INPUT_MANAGER.pin().on_mouse_button(release, device);
    let log = f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::PointerButton { .. })),
        "{log:?}"
    );
}

/// Holding the pointer focus without keyboard focus: a
/// press on a thin bar and a drag away from it, with nothing focused: the
/// pointer stays on the bar until the button comes up.
#[test]
fn a_held_button_keeps_the_pointer_on_its_surface_without_keyboard_focus() {
    let mut f = Fixture::new("im-held", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("held mouse"));
    let bar = f.layer(LAYER_TOP, (1920, 30), TOP | LEFT | RIGHT, KB_NONE);
    f.move_to(&mouse, 500.0, 10.0);
    assert!(pointer_focus_is(&bar.surf));
    // nothing has the keyboard focus (an empty workspace; the bar takes none)
    assert!(!focus_state().surface().valid());
    f.take_log();

    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    // drag off the bar, down into the empty desktop
    f.move_to(&mouse, 520.0, 400.0);
    let log = f.take_log();
    assert!(
        !log.contains(&SeatEvent::PointerLeave {
            surface: bar.surf.id()
        }),
        "the held focus left the bar: {log:?}"
    );
    assert!(pointer_focus_is(&bar.surf));
    // the motion reaches the bar in its coordinates, outside it
    assert!(
        log.contains(&SeatEvent::PointerMotion { x: 520.0, y: 400.0 }),
        "{log:?}"
    );

    // the button comes up on the bar
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: u32::from(BTN_LEFT),
            pressed: false
        }),
        "{log:?}"
    );
    // with no button held the next motion finds the surface under the pointer (none)
    f.move_to(&mouse, 520.0, 410.0);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerLeave {
            surface: bar.surf.id()
        }),
        "{log:?}"
    );
}

/// Patch 0006: the focus is held while the surface it is held on is mapped.
#[test]
fn a_held_button_lets_go_of_an_unmapped_surface() {
    let mut f = Fixture::new("im-held-unmap", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("held unmap mouse"));
    let bar = f.layer(LAYER_TOP, (1920, 30), TOP | LEFT | RIGHT, KB_NONE);
    let lower = f.layer(LAYER_TOP, (400, 400), LEFT, KB_NONE);
    f.move_to(&mouse, 100.0, 10.0);
    assert!(pointer_focus_is(&bar.surf));
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);

    // the bar unmaps (a commit without a buffer)
    bar.surf.texture.set(Some(false));
    bar.surf.surface.send_attach(None, 0, 0);
    bar.surf.surface.send_commit();
    f.roundtrip();
    assert!(!bar.surf.server.mapped.get());

    // the layer's own box: anchored left, vertically centred: (0, 340) to (400, 740)
    f.move_to(&mouse, 100.0, 500.0);
    assert!(
        pointer_focus_is(&lower.surf),
        "the pointer stayed on an unmapped surface"
    );
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
}

#[test]
fn wheel_scrolling_reaches_the_surface_with_its_factor() {
    let mut f = Fixture::new("im-wheel", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("wheel mouse"));
    let _bar = f.layer(LAYER_TOP, (300, 100), TOP | LEFT, KB_NONE);
    f.move_to(&mouse, 100.0, 50.0);
    f.take_log();

    // one detent down: libinput's wheel value 15 (degrees) and value120 120; input:scroll_factor 1
    f.devices.send(
        &mouse,
        &[(EV_REL, REL_WHEEL, -1), (EV_REL, REL_WHEEL_HI_RES, -120)],
    );
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerAxis {
            axis: AXIS_VERTICAL,
            value: 15.0
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerAxisValue120 {
            axis: AXIS_VERTICAL,
            value120: 120
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerFrame),
        "a wheel event is framed at once: {log:?}"
    );

    // a device's scroll_factor (clamped to 0..100) multiplies both
    set_device_config("wheel-mouse", "scroll_factor", DeviceValue::Float(2.0));
    G_INPUT_MANAGER.pin().set_pointer_configs();
    assert_eq!(
        G_INPUT_MANAGER.pin().pointers.snapshot()[0]
            .pointer_base()
            .scroll_factor
            .get(),
        Some(2.0)
    );
    f.devices.send(
        &mouse,
        &[(EV_REL, REL_WHEEL, -1), (EV_REL, REL_WHEEL_HI_RES, -120)],
    );
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerAxis {
            axis: AXIS_VERTICAL,
            value: 30.0
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerAxisValue120 {
            axis: AXIS_VERTICAL,
            value120: 240
        }),
        "{log:?}"
    );
}

#[test]
fn the_kill_click_mode_resets_after_a_click_on_nothing() {
    let f = Fixture::new("im-kill", &no_accel());
    let mouse = f.devices.add(&InputDeviceSpec::mouse("kill mouse"));
    f.move_to(&mouse, 600.0, 600.0);
    let im = G_INPUT_MANAGER.pin();
    im.set_click_mode(ClickBehaviorMode::Kill);
    assert_eq!(im.get_click_mode(), ClickBehaviorMode::Kill);
    drop(im);

    // process_mouse_down_kill: no window under the cursor ("Cannot kill invalid window!"), back to the default mode
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    assert_eq!(
        G_INPUT_MANAGER.pin().get_click_mode(),
        ClickBehaviorMode::Default
    );
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
}

#[test]
fn a_pointer_over_an_on_demand_layer_gives_it_the_keyboard() {
    let mut f = Fixture::new("im-ls-focus", &no_accel());
    f.bind_seat_devices();
    let _kb = f.devices.add(&InputDeviceSpec::keyboard("ls keyboard"));
    let mouse = f.devices.add(&InputDeviceSpec::mouse("ls mouse"));
    let launcher = f.layer(LAYER_TOP, (400, 300), TOP | LEFT, KB_ON_DEMAND);
    let bar = f.layer(LAYER_TOP, (400, 30), TOP | RIGHT, KB_NONE);

    // follow_mouse 1: a layer with keyboard interactivity takes the keyboard focus
    f.move_to(&mouse, 100.0, 100.0);
    assert!(keyboard_focus_is(&launcher.surf));
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::KeyboardEnter {
            surface: launcher.surf.id()
        }),
        "{log:?}"
    );

    // one without keeps nothing from it
    f.move_to(&mouse, 1700.0, 10.0);
    assert!(pointer_focus_is(&bar.surf));
    assert!(keyboard_focus_is(&launcher.surf));
}

// ---------------------------------------------------------------------------
// Keyboard
// ---------------------------------------------------------------------------

/// A keyboard and an on-demand layer that has its focus.
fn keyboard_fixture(
    name: &str,
    overrides: &[(&'static str, ConfigData)],
) -> (Fixture, TestInputDevice, Layer) {
    let mut f = Fixture::new(name, overrides);
    f.bind_seat_devices();
    let kb = f
        .devices
        .add(&InputDeviceSpec::keyboard(&format!("{name} keyboard")));
    let layer = f.layer(LAYER_TOP, (400, 300), TOP | LEFT, KB_ON_DEMAND);
    focus_state().raw_surface_focus(layer.surf.server.clone(), hyperwm_utils::memory::Sp::null());
    assert!(keyboard_focus_is(&layer.surf));
    f.take_log();
    (f, kb, layer)
}

#[test]
fn keys_reach_the_focused_surface_through_the_seat() {
    let (f, kb, _layer) = keyboard_fixture("im-keys", &[]);

    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);
    let log = f.take_log();
    let keys: Vec<&SeatEvent> = log
        .iter()
        .filter(|e| matches!(e, SeatEvent::Key { .. }))
        .collect();
    assert_eq!(
        keys,
        vec![
            &SeatEvent::Key {
                key: u32::from(KEY_A),
                pressed: true
            },
            &SeatEvent::Key {
                key: u32::from(KEY_A),
                pressed: false
            },
        ]
    );
    // the pressed keys follow the seat's pressed keys
    assert!(G_INPUT_MANAGER.pin().get_keys_from_all_kbs().is_empty());
}

#[test]
fn modifiers_reach_the_surface_and_the_shared_mask() {
    let (f, kb, _layer) = keyboard_fixture("im-mods", &[]);

    f.devices.send(&kb, &[(EV_KEY, KEY_LEFTSHIFT, 1)]);
    let log = f.take_log();
    assert!(
        log.iter().any(
            |e| matches!(e, SeatEvent::Modifiers { depressed, .. } if depressed & XKB_SHIFT != 0)
        ),
        "{log:?}"
    );
    assert_eq!(
        G_INPUT_MANAGER.pin().get_mods_from_all_kbs(),
        MODIFIER_SHIFT
    );

    f.devices.send(&kb, &[(EV_KEY, KEY_LEFTSHIFT, 0)]);
    let log = f.take_log();
    assert!(
        log.iter()
            .any(|e| matches!(e, SeatEvent::Modifiers { depressed: 0, .. })),
        "{log:?}"
    );
    assert_eq!(G_INPUT_MANAGER.pin().get_mods_from_all_kbs(), MODIFIER_NONE);
}

#[test]
fn modifier_masks_convert_through_the_keymap() {
    let (_f, _kb, _layer) = keyboard_fixture("im-modmask", &[]);
    let im = G_INPUT_MANAGER.pin();
    let keyboard = im.keyboards.snapshot()[0].clone();

    // xkb_mods_to_modifiers / modifiers_to_xkb_mods with the keymap's core modifier indices
    assert_eq!(
        im.xkb_mods_to_modifiers(keyboard.clone(), XKB_SHIFT | XKB_CTRL),
        MODIFIER_SHIFT | MODIFIER_CTRL
    );
    assert_eq!(
        im.xkb_mods_to_modifiers(keyboard.clone(), XKB_ALT | XKB_LOGO),
        MODIFIER_ALT | MODIFIER_META
    );
    assert_eq!(im.xkb_mods_to_modifiers(keyboard.clone(), 0), MODIFIER_NONE);
    assert_eq!(
        im.modifiers_to_xkb_mods(keyboard.clone(), MODIFIER_SHIFT | MODIFIER_META),
        XKB_SHIFT | XKB_LOGO
    );
    assert_eq!(
        im.modifiers_to_xkb_mods(keyboard, MODIFIER_CTRL | MODIFIER_ALT),
        XKB_CTRL | XKB_ALT
    );
}

#[test]
fn a_key_held_on_two_keyboards_is_sent_once() {
    let (f, kb1, _layer) = keyboard_fixture("im-two-kbs", &[]);
    let kb2 = f.devices.add(&InputDeviceSpec::keyboard("second keyboard"));
    f.take_log();

    f.devices.send(&kb1, &[(EV_KEY, KEY_B, 1)]);
    // already pressed on the seat: no second press
    f.devices.send(&kb2, &[(EV_KEY, KEY_B, 1)]);
    // shareKeyFromAllKBs: still pressed on the second keyboard, so no release
    f.devices.send(&kb1, &[(EV_KEY, KEY_B, 0)]);
    let log = f.take_log();
    let keys: Vec<&SeatEvent> = log
        .iter()
        .filter(|e| matches!(e, SeatEvent::Key { .. }))
        .collect();
    assert_eq!(
        keys,
        vec![&SeatEvent::Key {
            key: u32::from(KEY_B),
            pressed: true
        }]
    );
    assert_eq!(
        G_INPUT_MANAGER.pin().get_keys_from_all_kbs(),
        vec![u32::from(KEY_B)]
    );

    f.devices.send(&kb2, &[(EV_KEY, KEY_B, 0)]);
    let log = f.take_log();
    let keys: Vec<&SeatEvent> = log
        .iter()
        .filter(|e| matches!(e, SeatEvent::Key { .. }))
        .collect();
    assert_eq!(
        keys,
        vec![&SeatEvent::Key {
            key: u32::from(KEY_B),
            pressed: false
        }]
    );
}

#[test]
fn shift_on_one_keyboard_modifies_keys_of_another() {
    let (f, kb1, _layer) = keyboard_fixture("im-shared-mods", &[]);
    let kb2 = f
        .devices
        .add(&InputDeviceSpec::keyboard("letters keyboard"));
    f.take_log();

    f.devices.send(&kb1, &[(EV_KEY, KEY_LEFTSHIFT, 1)]);
    f.devices.send(&kb2, &[(EV_KEY, KEY_C, 1)]);
    // the modifiers sent with the second keyboard's state carry the first one's shift (shareModsFromAllKBs)
    let log = f.take_log();
    let last_mods = log
        .iter()
        .rev()
        .find_map(|e| match e {
            SeatEvent::Modifiers { depressed, .. } => Some(*depressed),
            _ => None,
        })
        .expect("modifiers");
    assert_ne!(last_mods & XKB_SHIFT, 0, "{log:?}");
    assert_eq!(
        G_INPUT_MANAGER.pin().get_mods_from_all_kbs(),
        MODIFIER_SHIFT
    );
}

#[test]
fn a_disabled_keyboard_sends_nothing() {
    let (f, kb, _layer) = keyboard_fixture("im-kb-disabled", &[]);
    set_device_config("im-kb-disabled-keyboard", "enabled", DeviceValue::Int(0));
    G_INPUT_MANAGER.pin().set_keyboard_layout();
    assert!(
        !G_INPUT_MANAGER.pin().keyboards.snapshot()[0]
            .keyboard_base()
            .enabled
            .get()
    );

    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);
    let log = f.take_log();
    assert!(
        !log.iter().any(|e| matches!(e, SeatEvent::Key { .. })),
        "{log:?}"
    );
}

#[test]
fn the_keyboard_configuration_is_applied() {
    let layouts: Rc<RefCell<Vec<String>>> = Rc::default();
    let (_f, _kb, _layer) = keyboard_fixture("im-kb-config", &[]);
    let seen = layouts.clone();
    let _listener = bus()
        .events
        .input
        .keyboard
        .layout
        .listen(move |(_, layout)| seen.borrow_mut().push(layout.clone()));

    set_device_config("im-kb-config-keyboard", "repeat_rate", DeviceValue::Int(40));
    set_device_config(
        "im-kb-config-keyboard",
        "repeat_delay",
        DeviceValue::Int(-5),
    );
    set_device_config("im-kb-config-keyboard", "keybinds", DeviceValue::Int(0));
    G_INPUT_MANAGER.pin().set_keyboard_layout();
    let keyboard = G_INPUT_MANAGER.pin().keyboards.snapshot()[0].clone();
    let base = keyboard.keyboard_base();
    assert_eq!(base.repeat_rate.get(), 40);
    // max(0, REPEATDELAY)
    assert_eq!(base.repeat_delay.get(), 0);
    assert!(!base.allow_binds.get());
    // a changed configuration sets the keymap again and announces the layout (apply_config_to_keyboard, and the keymap
    // event's listener once more)
    let announced = layouts.borrow().len();
    assert!(announced >= 1, "{:?}", layouts.borrow());
    assert!(
        layouts.borrow().iter().all(|l| l == "English (US)"),
        "{:?}",
        layouts.borrow()
    );

    // a negative delay is stored as 0 but compared as given, so it applies again every time
    G_INPUT_MANAGER.pin().set_keyboard_layout();
    assert!(layouts.borrow().len() > announced);

    // nothing changed: "Not applying config to keyboard, it did not change."
    set_device_config(
        "im-kb-config-keyboard",
        "repeat_delay",
        DeviceValue::Int(300),
    );
    G_INPUT_MANAGER.pin().set_keyboard_layout();
    assert_eq!(base.repeat_delay.get(), 300);
    let announced = layouts.borrow().len();
    G_INPUT_MANAGER.pin().set_keyboard_layout();
    assert_eq!(layouts.borrow().len(), announced);
}

// ---------------------------------------------------------------------------
// Pointer constraints
// ---------------------------------------------------------------------------

/// A focused on-demand layer under the pointer, and the client's
/// pointer-constraints manager.
fn constraint_fixture(
    name: &str,
) -> (
    Fixture,
    TestInputDevice,
    Layer,
    hyperwm_utils::memory::Sp<CcZwpPointerConstraintsV1>,
) {
    let mut f = Fixture::new(name, &no_accel());
    f.bind_seat_devices();
    let _kb = f
        .devices
        .add(&InputDeviceSpec::keyboard(&format!("{name} keyboard")));
    let mouse = f
        .devices
        .add(&InputDeviceSpec::mouse(&format!("{name} mouse")));
    let layer = f.layer(LAYER_TOP, (400, 300), TOP | LEFT, KB_ON_DEMAND);
    f.move_to(&mouse, 100.0, 100.0);
    assert!(pointer_focus_is(&layer.surf));
    assert!(keyboard_focus_is(&layer.surf));
    let constraints =
        CcZwpPointerConstraintsV1::new(f.bind(&ZWP_POINTER_CONSTRAINTS_V1_INTERFACE, 1));
    f.roundtrip();
    (f, mouse, layer, constraints)
}

#[test]
fn a_locked_pointer_holds_the_cursor_until_released() {
    let (f, mouse, layer, constraints) = constraint_fixture("im-lock");
    let locked_events = Rc::new(Cell::new(0));
    let unlocked_events = Rc::new(Cell::new(0));
    let lock = CcZwpLockedPointerV1::new(
        constraints
            .send_lock_pointer(
                &layer.surf.surface,
                f.pointer.as_ref().expect("pointer"),
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("lock_pointer"),
    );
    let l = locked_events.clone();
    lock.set_locked(move |_| l.set(l.get() + 1));
    let u = unlocked_events.clone();
    lock.set_unlocked(move |_| u.set(u.get() + 1));
    f.roundtrip();
    // the pointer focus changing refreshes the controller; a new constraint on the focused surface activates
    G_INPUT_MANAGER.pin().pointer_constraints().refresh(true);
    f.roundtrip();
    assert_eq!(locked_events.get(), 1);
    assert!(G_INPUT_MANAGER.pin().is_constrained());
    assert!(G_INPUT_MANAGER.pin().is_locked());

    // a locked pointer stays where it was when the lock activated
    f.devices
        .send(&mouse, &[(EV_REL, REL_X, 200), (EV_REL, REL_Y, 50)]);
    assert_eq!(
        G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
        Vector2D::new(100.0, 100.0)
    );
    assert!(pointer_focus_is(&layer.surf));

    // unconstrain_mouse releases it until the next focus change
    G_INPUT_MANAGER.pin().unconstrain_mouse();
    f.roundtrip();
    assert_eq!(unlocked_events.get(), 1);
    assert!(!G_INPUT_MANAGER.pin().is_constrained());
    f.devices.send(&mouse, &[(EV_REL, REL_X, 50)]);
    assert_eq!(
        G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
        Vector2D::new(150.0, 100.0)
    );
    drop(lock);
}

#[test]
fn a_confined_pointer_stays_in_its_surface() {
    let (f, mouse, layer, constraints) = constraint_fixture("im-confine");
    let confine = CcZwpConfinedPointerV1::new(
        constraints
            .send_confine_pointer(
                &layer.surf.surface,
                f.pointer.as_ref().expect("pointer"),
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("confine_pointer"),
    );
    let confined = Rc::new(Cell::new(false));
    let c = confined.clone();
    confine.set_confined(move |_| c.set(true));
    f.roundtrip();
    G_INPUT_MANAGER.pin().pointer_constraints().refresh(true);
    f.roundtrip();
    assert!(confined.get());
    assert!(G_INPUT_MANAGER.pin().is_constrained());
    assert!(!G_INPUT_MANAGER.pin().is_locked());
    f.take_log();

    // out past the surface's right edge (400): the closest point of its region (Region::closest_point)
    f.devices.send(&mouse, &[(EV_REL, REL_X, 900)]);
    let pos = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
    assert!(pos.x <= 400.0 && pos.x >= 399.0, "{pos:?}");
    assert_eq!(pos.y, 100.0);
    assert!(pointer_focus_is(&layer.surf));
    let log = f.take_log();
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::PointerMotion { x, y } if *x >= 399.0 && *x <= 400.0 && *y == 100.0)),
        "{log:?}"
    );
    drop(confine);
}

#[test]
fn a_suspended_constraint_lets_the_pointer_go() {
    let (f, mouse, layer, constraints) = constraint_fixture("im-suspend");
    let lock = CcZwpLockedPointerV1::new(
        constraints
            .send_lock_pointer(
                &layer.surf.surface,
                f.pointer.as_ref().expect("pointer"),
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("lock_pointer"),
    );
    f.roundtrip();
    G_INPUT_MANAGER.pin().pointer_constraints().refresh(true);
    assert!(G_INPUT_MANAGER.pin().is_locked());
    {
        let _guard = G_INPUT_MANAGER.pin().pointer_constraints().suspend();
        // while suspended nothing is enforced
        assert!(!G_INPUT_MANAGER.pin().is_constrained());
        assert!(
            G_INPUT_MANAGER
                .pin()
                .pointer_constraints()
                .blocks_absolute_motion()
        );
    }
    // resumed: rearmed and enforced again
    assert!(G_INPUT_MANAGER.pin().is_locked());
    let _ = mouse;
    drop(lock);
}

// ---------------------------------------------------------------------------
// Idle inhibitors
// ---------------------------------------------------------------------------

#[test]
fn an_inhibitor_on_a_mapped_surface_keeps_the_seat_from_idling() {
    let mut f = Fixture::new("im-idle", &[]);
    f.bind_seat_devices();
    let layer = f.layer(LAYER_TOP, (400, 300), TOP | LEFT, KB_NONE);
    let notifier = CcExtIdleNotifierV1::new(f.bind(&EXT_IDLE_NOTIFIER_V1_INTERFACE, 2));
    let inhibit_mgr =
        CcZwpIdleInhibitManagerV1::new(f.bind(&ZWP_IDLE_INHIBIT_MANAGER_V1_INTERFACE, 1));
    f.roundtrip();

    let inhibitor = CcZwpIdleInhibitorV1::new(
        inhibit_mgr
            .send_create_inhibitor(&layer.surf.surface)
            .expect("create_inhibitor"),
    );
    f.roundtrip();

    // an idle notification that obeys inhibitors (get_idle_notification): no idled while inhibited
    let idled = Rc::new(Cell::new(0));
    let notification = CcExtIdleNotificationV1::new(
        notifier
            .send_get_idle_notification(60, &f.seat)
            .expect("get_idle_notification"),
    );
    let i = idled.clone();
    notification.set_idled(move |_| i.set(i.get() + 1));
    f.run_for(250);
    assert_eq!(idled.get(), 0, "idled although an inhibitor is active");

    // the inhibitor goes away: recheck_idle_inhibitor_status lifts the inhibition and the timeout runs
    inhibitor.send_destroy();
    f.roundtrip();
    f.run_for(400);
    assert_eq!(idled.get(), 1, "never idled after the inhibitor left");
}

#[test]
fn an_inhibitor_on_an_unmapped_surface_does_not_inhibit() {
    let mut f = Fixture::new("im-idle-unmapped", &[]);
    f.bind_seat_devices();
    let layer = f.layer(LAYER_TOP, (400, 300), TOP | LEFT, KB_NONE);
    let notifier = CcExtIdleNotifierV1::new(f.bind(&EXT_IDLE_NOTIFIER_V1_INTERFACE, 2));
    let inhibit_mgr =
        CcZwpIdleInhibitManagerV1::new(f.bind(&ZWP_IDLE_INHIBIT_MANAGER_V1_INTERFACE, 1));
    f.roundtrip();

    // the layer unmaps: its view is not mapped, so its inhibitor does not count
    layer.surf.texture.set(Some(false));
    layer.surf.surface.send_attach(None, 0, 0);
    layer.surf.surface.send_commit();
    f.roundtrip();
    let _inhibitor = CcZwpIdleInhibitorV1::new(
        inhibit_mgr
            .send_create_inhibitor(&layer.surf.surface)
            .expect("create_inhibitor"),
    );
    f.roundtrip();

    let idled = Rc::new(Cell::new(0));
    let notification = CcExtIdleNotificationV1::new(
        notifier
            .send_get_idle_notification(60, &f.seat)
            .expect("get_idle_notification"),
    );
    let i = idled.clone();
    notification.set_idled(move |_| i.set(i.get() + 1));
    f.run_for(400);
    assert_eq!(idled.get(), 1);
}

// ---------------------------------------------------------------------------
// Input offered to the embedded shell, shell elements as focus targets
// ---------------------------------------------------------------------------

/// A test shell answering `answer`; its log.
fn shell(answer: impl Fn(&InputEvent) -> InputDisposition + 'static) -> SharedLog {
    let log = new_log();
    let hooks = Hooks {
        on_input: Some(Box::new(move |_, _, event| answer(event))),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());
    log
}

#[test]
fn a_shell_element_takes_the_pointer_from_clients() {
    let mut f = Fixture::new("im-shell-pointer", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("shell mouse"));
    let bar = f.layer(LAYER_TOP, (1920, 100), TOP | LEFT | RIGHT, KB_NONE);
    f.move_to(&mouse, 300.0, 50.0);
    assert!(pointer_focus_is(&bar.surf));

    let log = shell(|_| InputDisposition::Pass);
    let host = log.borrow().host();
    // a panel element over the left part of the bar (a panel lies over top layers)
    host.commit_scene(SceneCommit::new(
        OutputId(f.monitor.id.get()),
        vec![Element::new(
            ElementId(7),
            SceneLayer::Panel,
            rect(0.0, 0.0, 500.0, 60.0),
        )],
    ))
    .expect("committed");
    f.take_log();

    f.move_to(&mouse, 310.0, 40.0);
    let events = f.take_log();
    assert!(
        events.contains(&SeatEvent::PointerLeave {
            surface: bar.surf.id()
        }),
        "{events:?}"
    );
    assert!(!G_SEAT_MANAGER.pin().state.borrow().pointer_focus.valid());
    // the shell was offered the motion with libinput's deltas (as relative-pointer gets them): the unaccelerated one
    // is the device's counts, the accelerated one points the same way
    let offered = log.borrow().inputs_of(0);
    assert!(
        offered.iter().any(|e| matches!(
            e,
            InputEvent::PointerMotion { position, delta, unaccelerated, device: Some(_), .. }
                if position.x == 310.0 && position.y == 40.0 && unaccelerated.x == 10.0 && unaccelerated.y == -10.0
                    && delta.x > 0.0 && delta.y < 0.0
        )),
        "{offered:?}"
    );

    // off the element the bar has the pointer again
    f.move_to(&mouse, 800.0, 40.0);
    assert!(pointer_focus_is(&bar.surf));
}

#[test]
fn input_the_shell_keeps_reaches_no_client() {
    let mut f = Fixture::new("im-shell-consume", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("consumed mouse"));
    let _bar = f.layer(LAYER_TOP, (300, 100), TOP | LEFT, KB_NONE);
    f.move_to(&mouse, 100.0, 50.0);
    let _log = shell(|e| match e {
        InputEvent::PointerButton { .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    f.take_log();

    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let log = f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::PointerButton { .. })),
        "{log:?}"
    );
    // a consumed press holds nothing (the event never reached on_mouse_button's bookkeeping)
    assert!(!G_INPUT_MANAGER.pin().has_held_buttons());
}

#[test]
fn while_a_shell_element_has_the_keyboard_no_client_gets_it() {
    let mut f = Fixture::new("im-shell-kb", &no_accel());
    f.bind_seat_devices();
    let _kb = f.devices.add(&InputDeviceSpec::keyboard("shell keyboard"));
    let mouse = f.devices.add(&InputDeviceSpec::mouse("shell kb mouse"));
    let launcher = f.layer(LAYER_TOP, (400, 300), TOP | LEFT, KB_ON_DEMAND);
    let log = shell(|_| InputDisposition::Pass);
    let host = log.borrow().host();
    host.commit_scene(SceneCommit::new(
        OutputId(f.monitor.id.get()),
        vec![Element::new(
            ElementId(3),
            SceneLayer::Panel,
            rect(1500.0, 0.0, 400.0, 60.0),
        )],
    ))
    .expect("committed");
    host.set_keyboard_focus(Some(ElementId(3))).expect("focus");

    f.move_to(&mouse, 100.0, 100.0);
    assert!(pointer_focus_is(&launcher.surf));
    assert!(
        !G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.valid(),
        "a client took the keyboard from the shell"
    );

    // the shell gives it back: the pointer's next refocus gives the layer the keyboard
    host.set_keyboard_focus(None).expect("unfocus");
    f.move_to(&mouse, 120.0, 100.0);
    assert!(keyboard_focus_is(&launcher.surf));
}

#[test]
fn modifiers_are_offered_to_the_shell() {
    let (f, kb, _layer) = keyboard_fixture("im-shell-mods", &[]);
    let log = shell(|_| InputDisposition::Pass);

    f.devices.send(&kb, &[(EV_KEY, KEY_LEFTCTRL, 1)]);
    let offered = log.borrow().inputs_of(0);
    assert!(
        offered
            .iter()
            .any(|e| matches!(e, InputEvent::Modifiers(m) if m.depressed & XKB_CTRL != 0)),
        "{offered:?}"
    );
    // and the key itself through the bus
    assert!(offered.iter().any(
        |e| matches!(e, InputEvent::Key { keycode, .. } if *keycode == u32::from(KEY_LEFTCTRL))
    ));
}

#[test]
fn switches_are_offered_to_the_shell() {
    let f = Fixture::new("im-shell-switch", &[]);
    let log = shell(|_| InputDisposition::Pass);
    let sw = f.devices.add(&InputDeviceSpec::lid_switch("test lid"));
    assert_eq!(G_INPUT_MANAGER.pin().switches.len(), 1);

    f.devices.send(&sw, &[(EV_SW, SW_LID, 1)]);
    let offered = log.borrow().inputs_of(0);
    assert!(
        offered.iter().any(|e| matches!(
            e,
            InputEvent::Switch {
                kind: hyperwm_embed::input::SwitchKind::Lid,
                on: true
            }
        )),
        "{offered:?}"
    );

    // a removed switch leaves the switches list (destroy_switch)
    f.devices.env.remove_input_device(&sw);
    assert!(
        wait_for(
            || f.devices.dispatch(),
            || G_INPUT_MANAGER.pin().switches.is_empty()
        ),
        "the switch was never removed"
    );
}

// ---------------------------------------------------------------------------
// Windows: focus follows the mouse, click to focus
// ---------------------------------------------------------------------------

fn window_fixture(
    name: &str,
    overrides: &[(&'static str, ConfigData)],
) -> (Fixture, TestInputDevice) {
    let mut f = Fixture::new(name, &[no_accel(), overrides.to_vec()].concat());
    f.bind_seat_devices();
    let _kb = f
        .devices
        .add(&InputDeviceSpec::keyboard(&format!("{name} keyboard")));
    let mouse = f
        .devices
        .add(&InputDeviceSpec::mouse(&format!("{name} mouse")));
    (f, mouse)
}

#[test]
fn the_keyboard_focus_follows_the_mouse_between_windows() {
    let (f, mouse) = window_fixture("im-ffm", &[]);
    let (a, a_surf) = f.window(
        "app.a",
        hyperwm_utils::math::CBox::new(0.0, 0.0, 960.0, 1080.0),
    );
    let (b, b_surf) = f.window(
        "app.b",
        hyperwm_utils::math::CBox::new(960.0, 0.0, 960.0, 1080.0),
    );
    f.take_log();

    // input:follow_mouse 1: the window under the pointer gets the keyboard
    f.move_to(&mouse, 300.0, 300.0);
    f.move_to(&mouse, 310.0, 300.0);
    assert!(focus_state().window() == a);
    assert!(keyboard_focus_is(&a_surf));
    assert!(pointer_focus_is(&a_surf));

    f.move_to(&mouse, 1300.0, 300.0);
    f.move_to(&mouse, 1310.0, 300.0);
    assert!(focus_state().window() == b);
    assert!(keyboard_focus_is(&b_surf));
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::KeyboardLeave {
            surface: a_surf.id()
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::KeyboardEnter {
            surface: b_surf.id()
        }),
        "{log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerEnter {
            surface: b_surf.id(),
            x: 340.0,
            y: 300.0
        }),
        "{log:?}"
    );
}

#[test]
fn with_follow_mouse_off_a_click_moves_the_focus() {
    let (f, mouse) = window_fixture(
        "im-click-focus",
        &[("input:follow_mouse", ConfigData::Int(0))],
    );
    let (a, a_surf) = f.window(
        "app.a",
        hyperwm_utils::math::CBox::new(0.0, 0.0, 960.0, 1080.0),
    );
    let (b, b_surf) = f.window(
        "app.b",
        hyperwm_utils::math::CBox::new(960.0, 0.0, 960.0, 1080.0),
    );
    focus_state().raw_window_focus(
        a.clone(),
        hyperwm_compositor::desktop::state::focus_state::FOCUS_REASON_CLICK,
    );
    assert!(keyboard_focus_is(&a_surf));

    // moving over b keeps the keyboard on a (follow_mouse 0)
    f.move_to(&mouse, 1300.0, 300.0);
    f.move_to(&mouse, 1310.0, 300.0);
    assert!(focus_state().window() == a);
    f.take_log();

    // process_mouse_down_normal: a press on another window refocuses
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    assert!(focus_state().window() == b);
    assert!(keyboard_focus_is(&b_surf));
    let log = f.take_log();
    // input:swallow_focus_click 0: the click reaches the window
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: u32::from(BTN_LEFT),
            pressed: true
        }),
        "{log:?}"
    );
}

#[test]
fn a_focusing_click_can_be_swallowed() {
    let (f, mouse) = window_fixture(
        "im-swallow",
        &[
            ("input:follow_mouse", ConfigData::Int(0)),
            ("input:swallow_focus_click", ConfigData::Bool(true)),
        ],
    );
    let (a, _a_surf) = f.window(
        "app.a",
        hyperwm_utils::math::CBox::new(0.0, 0.0, 960.0, 1080.0),
    );
    let (b, _b_surf) = f.window(
        "app.b",
        hyperwm_utils::math::CBox::new(960.0, 0.0, 960.0, 1080.0),
    );
    focus_state().raw_window_focus(
        a,
        hyperwm_compositor::desktop::state::focus_state::FOCUS_REASON_CLICK,
    );
    f.move_to(&mouse, 1300.0, 300.0);
    f.take_log();

    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    assert!(focus_state().window() == b);
    // swallowed focus buttons: neither the press nor its release reach the window
    let log = f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::PointerButton { .. })),
        "{log:?}"
    );

    // the next click is the window's
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let log = f.take_log();
    assert_eq!(
        log.iter()
            .filter(|e| matches!(e, SeatEvent::PointerButton { .. }))
            .count(),
        2,
        "{log:?}"
    );
}

#[test]
fn a_touch_on_a_window_reaches_its_surface() {
    let (f, _mouse) = window_fixture("im-touch-window", &[]);
    let (w, w_surf) = f.window(
        "app.t",
        hyperwm_utils::math::CBox::new(960.0, 0.0, 960.0, 1080.0),
    );
    let touch = f.devices.add(&InputDeviceSpec::touchscreen("window touch"));
    f.take_log();

    // (700, 250) of 1000 x 500: (1344, 540), (384, 540) in the window
    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_X, 700),
            (EV_ABS, ABS_Y, 250),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
    let log = f.take_log();
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchDown { surface, x, y, .. } if *surface == w_surf.id() && *x == 384.0 && *y == 540.0)),
        "{log:?}"
    );
    assert!(
        G_INPUT_MANAGER
            .pin()
            .touch_data
            .borrow()
            .touch_focus_window
            .lock()
            == w
    );
    // refocus(TOUCH_COORDS) focused the touched window
    assert!(focus_state().window() == w);
    f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
}

// ---------------------------------------------------------------------------
// Switches
// ---------------------------------------------------------------------------

#[test]
fn a_tablet_mode_switch_drives_the_tablet_mode() {
    use hyperwm_compositor::managers::tablet_mode_manager::{
        G_TABLET_MODE_MANAGER, TabletModeManager,
    };
    let f = Fixture::new("im-tablet-switch", &[]);
    G_TABLET_MODE_MANAGER.set(TabletModeManager::create());

    let sw = f
        .devices
        .add(&InputDeviceSpec::tablet_mode_switch("convertible switch"));
    // new_switch: a switch that can be a tablet mode switch is present
    assert!(G_TABLET_MODE_MANAGER.pin().state().has_switch);

    f.devices.send(&sw, &[(EV_SW, SW_TABLET_MODE, 1)]);
    let state = G_TABLET_MODE_MANAGER.pin().state();
    assert!(state.switch_on);
    // desktop:tablet_mode auto: active with the switch on
    assert!(state.active);

    f.devices.send(&sw, &[(EV_SW, SW_TABLET_MODE, 0)]);
    assert!(!G_TABLET_MODE_MANAGER.pin().state().switch_on);

    f.devices.env.remove_input_device(&sw);
    assert!(wait_for(
        || f.devices.dispatch(),
        || G_INPUT_MANAGER.pin().switches.is_empty()
    ));
    assert!(!G_TABLET_MODE_MANAGER.pin().state().has_switch);
    G_TABLET_MODE_MANAGER.reset();
}

// ---------------------------------------------------------------------------
// Idle inhibition by window rules (is_window_inhibiting)
// ---------------------------------------------------------------------------

#[test]
fn idle_inhibit_rules_follow_their_mode() {
    use hyperwm_compositor::desktop::rule::window_rule::window_rule_applicator::{
        IDLEINHIBIT_ALWAYS, IDLEINHIBIT_FOCUS, IDLEINHIBIT_FULLSCREEN, IDLEINHIBIT_NONE,
    };
    use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;
    let (f, _mouse) = window_fixture("im-idle-rules", &[]);
    let (a, _a_surf) = f.window(
        "app.a",
        hyperwm_utils::math::CBox::new(0.0, 0.0, 960.0, 1080.0),
    );
    let (b, _b_surf) = f.window(
        "app.b",
        hyperwm_utils::math::CBox::new(960.0, 0.0, 960.0, 1080.0),
    );
    let set_mode = |w: &hyperwm_compositor::desktop::desktop_types::WindowSp, mode: u8| {
        w.rule_applicator
            .idle_inhibit_mode()
            .borrow_mut()
            .set(i32::from(mode), OverridePriority::WindowRule);
    };
    let im = G_INPUT_MANAGER.pin();

    set_mode(&a, IDLEINHIBIT_NONE);
    assert!(!im.is_window_inhibiting(&a, true));
    set_mode(&a, IDLEINHIBIT_ALWAYS);
    assert!(im.is_window_inhibiting(&a, true));

    // "focus": only while the window is active
    set_mode(&b, IDLEINHIBIT_FOCUS);
    focus_state().raw_window_focus(
        a.clone(),
        hyperwm_compositor::desktop::state::focus_state::FOCUS_REASON_CLICK,
    );
    assert!(!im.is_window_inhibiting(&b, true));
    focus_state().raw_window_focus(
        b.clone(),
        hyperwm_compositor::desktop::state::focus_state::FOCUS_REASON_CLICK,
    );
    assert!(im.is_window_inhibiting(&b, true));

    // "fullscreen": only fullscreen on a visible workspace (b is not)
    set_mode(&b, IDLEINHIBIT_FULLSCREEN);
    assert!(!im.is_window_inhibiting(&b, true));
    // only_rules false looks at the clients' inhibitors too; b has none
    assert!(!im.is_window_inhibiting(&b, false));
}

#[test]
fn a_touch_on_a_shell_element_reaches_no_client() {
    let mut f = Fixture::new("im-shell-touch", &[]);
    f.bind_seat_devices();
    let bar = f.layer(LAYER_TOP, (1920, 100), TOP | LEFT | RIGHT, KB_NONE);
    let touch = f.devices.add(&InputDeviceSpec::touchscreen("shell touch"));
    let log = shell(|_| InputDisposition::Pass);
    let host = log.borrow().host();
    host.commit_scene(SceneCommit::new(
        OutputId(f.monitor.id.get()),
        vec![Element::new(
            ElementId(5),
            SceneLayer::Panel,
            rect(0.0, 0.0, 500.0, 100.0),
        )],
    ))
    .expect("committed");
    f.take_log();

    // (100, 20) of 1000 x 500: (192, 43.2), on the element over the bar
    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_X, 100),
            (EV_ABS, ABS_Y, 20),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
    f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
    let events = f.take_log();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, SeatEvent::TouchDown { .. })),
        "{events:?}"
    );
    // the shell was offered the touch in global coordinates
    let offered = log.borrow().inputs_of(0);
    assert!(
        offered
            .iter()
            .any(|e| matches!(e, InputEvent::TouchDown { position, .. } if position.x == 192.0)),
        "{offered:?}"
    );

    // (600, 20): (1152, 43.2), the bar beside the element
    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_X, 600),
            (EV_ABS, ABS_Y, 20),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
    let events = f.take_log();
    assert!(
        events.iter().any(
            |e| matches!(e, SeatEvent::TouchDown { surface, .. } if *surface == bar.surf.id())
        ),
        "{events:?}"
    );
    f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
}
