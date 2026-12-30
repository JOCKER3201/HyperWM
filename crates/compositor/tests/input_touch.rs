// HyperWM's tests of src/managers/input/touch.rs and of the touch features
// (long press, bottom swipe) on simulated
// touchscreens: hyperwm-backend's test environment with libinput on
// simulated evdev nodes (crates/backend/tests/common), an in-process
// compositor, hypertk-gestures' recognition with the built-in bindings
// (docs/DESKTOP.md, section 4.6) and a client over a socketpair.
//
// Features covered:
//   touch long-press right click: the right click, the client's
//     touch cancelled, the slop, a second finger, a locked session, a drag;
//   touch long-press cancel dispatcher: `cancellongpress`;
//   touch bottom swipe: the swipe taken from the client and the
//     texts of its `bottomswipe` events;
//   touch long-press native selection: the program that answers a
//     long press itself (a fake `/proc/<pid>/maps` reader is injected; no
//     process is read).
//
// Expected values come from the touch handling, the features' documentation, libinput's
// documented transformation of absolute coordinates
// ((value - minimum) * size / (maximum - minimum + 1)) and wayland.xml, never
// from running the code under test.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.

mod input_support;

use std::rc::Rc;

use hypertk_evdev::*;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::actions::config_actions;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::input::touch::{
    answers_long_press, bottom_swipe_begin_data, bottom_swipe_end_data, bottom_swipe_move_data,
    set_proc_maps_reader,
};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_test_client::client::wayland::{
    CcWlDataDevice, CcWlDataDeviceManager, CcWlDataSource, WL_DATA_DEVICE_MANAGER_INTERFACE,
};
use hyperwm_utils::math::Vector2D;
use input_support::*;

/// `ZWLR_LAYER_SHELL_V1_LAYER_TOP`.
const LAYER_TOP: u32 = 2;
/// `BTN_RIGHT`, the long press's click.
const RIGHT_BUTTON: u32 = BTN_RIGHT as u32;

/// A multi-touch touchscreen with the single-touch spec's ranges: x
/// 0..=999, y 0..=499, ten slots.
fn mt_touchscreen(name: &str) -> InputDeviceSpec {
    let mut spec = InputDeviceSpec::touchscreen(name);
    spec.abs.extend([
        (ABS_MT_SLOT, 0, 9, 0),
        (ABS_MT_POSITION_X, 0, 999, 10),
        (ABS_MT_POSITION_Y, 0, 499, 10),
        (ABS_MT_TRACKING_ID, 0, 65535, 0),
    ]);
    spec
}

/// A finger of a single-touch screen.
fn st_down(f: &Fixture, dev: &TestInputDevice, x: i32, y: i32) {
    f.devices.send(
        dev,
        &[
            (EV_ABS, ABS_X, x),
            (EV_ABS, ABS_Y, y),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
}

fn st_move(f: &Fixture, dev: &TestInputDevice, x: i32, y: i32) {
    f.devices
        .send(dev, &[(EV_ABS, ABS_X, x), (EV_ABS, ABS_Y, y)]);
}

fn st_up(f: &Fixture, dev: &TestInputDevice) {
    f.devices.send(dev, &[(EV_KEY, BTN_TOUCH, 0)]);
}

/// The options with the long press on (its shortest time, 100 ms).
fn long_press() -> Vec<(&'static str, ConfigData)> {
    vec![
        (
            "input:touchdevice:long_press_right_click",
            ConfigData::Int(1),
        ),
        ("input:touchdevice:long_press_time", ConfigData::Int(100)),
    ]
}

/// A touch fixture: the client's seat devices, a 600x300 layer at the top
/// left and a touchscreen of `spec`.
fn touch_fixture(
    name: &str,
    overrides: &[(&'static str, ConfigData)],
    spec: InputDeviceSpec,
) -> (Fixture, TestInputDevice, Layer) {
    let mut f = Fixture::new(name, overrides);
    f.bind_seat_devices();
    let layer = f.layer(LAYER_TOP, (600, 300), TOP | LEFT, 0);
    // a convertible's touchpad: the seat has a pointer, which the long press's click needs (set_pointer_focus refuses
    // a seat without one)
    let _pointer = f
        .devices
        .add(&InputDeviceSpec::mouse(&format!("{name} pointer")));
    let touch = f.devices.add(&spec);
    assert!(
        f.monitor.active_workspace.get().valid(),
        "the monitor has no workspace to touch"
    );
    f.take_log();
    (f, touch, layer)
}

fn touch_downs(log: &[SeatEvent]) -> Vec<&SeatEvent> {
    log.iter()
        .filter(|e| matches!(e, SeatEvent::TouchDown { .. }))
        .collect()
}

fn right_clicks(log: &[SeatEvent]) -> Vec<bool> {
    log.iter()
        .filter_map(|e| match e {
            SeatEvent::PointerButton { button, pressed } if *button == RIGHT_BUTTON => {
                Some(*pressed)
            }
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Touch handling
// ---------------------------------------------------------------------------

#[test]
fn a_touch_reaches_the_surface_under_the_finger() {
    let (f, touch, layer) =
        touch_fixture("tc-basic", &[], InputDeviceSpec::touchscreen("basic touch"));

    // (100, 50) of 1000 x 500: 0.1 of the monitor, (192, 108)
    st_down(&f, &touch, 100, 50);
    let log = f.take_log();
    let downs = touch_downs(&log);
    assert_eq!(downs.len(), 1, "{log:?}");
    let SeatEvent::TouchDown { surface, id, x, y } = downs[0].clone() else {
        unreachable!()
    };
    assert_eq!(surface, layer.surf.id());
    assert_eq!((x, y), (192.0, 108.0));
    assert!(G_INPUT_MANAGER.pin().last_input_touch.get());
    assert_eq!(
        G_INPUT_MANAGER.pin().touch_data.borrow().last_touch_pos,
        Vector2D::new(192.0, 108.0)
    );

    // a motion in the surface's coordinates (touchSurfaceOrigin)
    st_move(&f, &touch, 150, 100);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::TouchMotion {
            id,
            x: 288.0,
            y: 216.0
        }),
        "{log:?}"
    );

    st_up(&f, &touch);
    let log = f.take_log();
    assert!(log.contains(&SeatEvent::TouchUp { id }), "{log:?}");
}

#[test]
fn a_touch_on_nothing_reaches_no_client() {
    let (f, touch, _layer) = touch_fixture(
        "tc-nothing",
        &[],
        InputDeviceSpec::touchscreen("nothing touch"),
    );

    // (800, 400): (1536, 864), outside the layer
    st_down(&f, &touch, 800, 400);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(touch_downs(&log).is_empty(), "{log:?}");
    assert!(
        !log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn a_touch_refocuses_the_surface_under_the_finger() {
    let (f, touch, layer) = touch_fixture(
        "tc-refocus",
        &[],
        InputDeviceSpec::touchscreen("refocus touch"),
    );

    st_down(&f, &touch, 100, 50);
    // refocus(TOUCH_COORDS): the found surface is the one the touch goes to
    let data = G_INPUT_MANAGER.pin();
    let touch_data = data.touch_data.borrow();
    assert!(touch_data.touch_focus_surface.lock() == layer.surf.server);
    assert!(touch_data.touch_focus_ls.lock() == layer.view());
    assert!(touch_data.touch_focus_window.expired());
    assert_eq!(touch_data.touch_surface_origin, Vector2D::new(0.0, 0.0));
    drop(touch_data);
    drop(data);
    st_up(&f, &touch);
}

// ---------------------------------------------------------------------------
// Touch long-press right click
// ---------------------------------------------------------------------------

#[test]
fn a_resting_finger_right_clicks_where_it_rests() {
    let (f, touch, layer) = touch_fixture(
        "tc-long-press",
        &long_press(),
        InputDeviceSpec::touchscreen("long press touch"),
    );

    st_down(&f, &touch, 100, 50);
    f.run_for(300);
    let log = f.take_log();
    assert_eq!(touch_downs(&log).len(), 1, "{log:?}");
    // the client's touch sequence is cancelled, the pointer goes where the finger rests, and a right button press
    // and release follow
    let cancel = log
        .iter()
        .position(|e| *e == SeatEvent::TouchCancel)
        .expect("touch cancel");
    let enter = log
        .iter()
        .position(|e| {
            *e == SeatEvent::PointerEnter {
                surface: layer.surf.id(),
                x: 192.0,
                y: 108.0,
            }
        })
        .unwrap_or_else(|| panic!("no pointer enter at the finger: {log:?}"));
    assert!(cancel < enter, "{log:?}");
    assert_eq!(right_clicks(&log), vec![true, false], "{log:?}");
    assert_eq!(
        G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
        Vector2D::new(192.0, 108.0)
    );
    // the seat's touch focus is gone with the cancel (SeatManager::send_touch_cancel's reset)
    assert!(!G_SEAT_MANAGER.pin().state.borrow().touch_focus.valid());

    // the rest of the finger goes nowhere
    st_move(&f, &touch, 102, 50);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::TouchUp { .. } | SeatEvent::TouchMotion { .. })),
        "{log:?}"
    );
}

#[test]
fn the_long_press_is_off_by_default() {
    let (f, touch, _layer) = touch_fixture(
        "tc-long-press-off",
        &[],
        InputDeviceSpec::touchscreen("long press off touch"),
    );
    st_down(&f, &touch, 100, 50);
    f.run_for(700);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn a_finger_that_moves_past_the_slop_does_not_right_click() {
    let (f, touch, _layer) = touch_fixture(
        "tc-slop",
        &long_press(),
        InputDeviceSpec::touchscreen("slop touch"),
    );

    st_down(&f, &touch, 100, 50);
    // 110 of 1000: 211.2, 19.2 pixels from where it went down (LONG_PRESS_SLOP 10)
    st_move(&f, &touch, 110, 50);
    f.run_for(300);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    assert!(
        log.iter()
            .any(|e| matches!(e, SeatEvent::TouchMotion { .. })),
        "{log:?}"
    );
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn a_finger_within_the_slop_still_right_clicks() {
    let (f, touch, _layer) = touch_fixture(
        "tc-in-slop",
        &long_press(),
        InputDeviceSpec::touchscreen("in slop touch"),
    );

    st_down(&f, &touch, 100, 50);
    // 103 of 1000: 197.76, 5.76 pixels away
    st_move(&f, &touch, 103, 50);
    f.run_for(300);
    let log = f.take_log();
    assert_eq!(right_clicks(&log), vec![true, false], "{log:?}");
    st_up(&f, &touch);
}

#[test]
fn a_second_finger_makes_it_no_long_press() {
    let (f, touch, _layer) = touch_fixture(
        "tc-two-fingers",
        &long_press(),
        mt_touchscreen("two finger touch"),
    );

    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_MT_SLOT, 0),
            (EV_ABS, ABS_MT_TRACKING_ID, 1),
            (EV_ABS, ABS_MT_POSITION_X, 100),
            (EV_ABS, ABS_MT_POSITION_Y, 50),
            (EV_KEY, BTN_TOUCH, 1),
            (EV_ABS, ABS_X, 100),
            (EV_ABS, ABS_Y, 50),
        ],
    );
    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_MT_SLOT, 1),
            (EV_ABS, ABS_MT_TRACKING_ID, 2),
            (EV_ABS, ABS_MT_POSITION_X, 200),
            (EV_ABS, ABS_MT_POSITION_Y, 50),
        ],
    );
    f.run_for(300);
    let log = f.take_log();
    assert_eq!(touch_downs(&log).len(), 2, "{log:?}");
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");

    f.devices.send(
        &touch,
        &[(EV_ABS, ABS_MT_SLOT, 1), (EV_ABS, ABS_MT_TRACKING_ID, -1)],
    );
    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_MT_SLOT, 0),
            (EV_ABS, ABS_MT_TRACKING_ID, -1),
            (EV_KEY, BTN_TOUCH, 0),
        ],
    );
}

#[test]
fn a_locked_session_gets_no_right_click() {
    let (f, touch, _layer) = touch_fixture(
        "tc-locked",
        &long_press(),
        InputDeviceSpec::touchscreen("locked touch"),
    );

    st_down(&f, &touch, 100, 50);
    assert_eq!(touch_downs(&f.take_log()).len(), 1);
    // the session locks while the finger rests
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    f.run_for(300);
    let log = f.take_log();
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    st_up(&f, &touch);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn a_drag_and_drop_gets_no_right_click() {
    let (f, touch, layer) = touch_fixture(
        "tc-drag",
        &long_press(),
        InputDeviceSpec::touchscreen("drag touch"),
    );
    let manager = CcWlDataDeviceManager::new(f.bind(&WL_DATA_DEVICE_MANAGER_INTERFACE, 3));
    let source = CcWlDataSource::new(manager.send_create_data_source().expect("data source"));
    source.send_offer("text/plain");
    let device = CcWlDataDevice::new(manager.send_get_data_device(&f.seat).expect("data device"));
    f.roundtrip();

    st_down(&f, &touch, 100, 50);
    // the finger starts a drag from the layer
    device.send_start_drag(Some(&source), &layer.surf.surface, None, 1);
    f.roundtrip();
    assert!(
        hyperwm_compositor::protocols::core::data_device::PROTO_DATA
            .pin()
            .dnd_active()
    );
    f.run_for(300);
    let log = f.take_log();
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    st_up(&f, &touch);
}

// ---------------------------------------------------------------------------
// Touch long-press cancel dispatcher
// ---------------------------------------------------------------------------

#[test]
fn cancellongpress_leaves_the_touch_with_the_client() {
    let (f, touch, _layer) = touch_fixture(
        "tc-cancel",
        &long_press(),
        InputDeviceSpec::touchscreen("cancel touch"),
    );

    st_down(&f, &touch, 100, 50);
    // the client asks for its touch (hyperctl dispatch cancellongpress)
    assert!(config_actions::cancel_touch_long_press().is_ok());
    f.run_for(300);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );

    // with no long press waiting it does nothing
    assert!(config_actions::cancel_touch_long_press().is_ok());
}

#[test]
fn the_cancellongpress_dispatcher_runs_the_action() {
    let (f, touch, _layer) = touch_fixture(
        "tc-cancel-dsp",
        &long_press(),
        InputDeviceSpec::touchscreen("cancel dsp touch"),
    );

    st_down(&f, &touch, 100, 50);
    assert_eq!(
        hyperwm_config::dispatchers::parse("cancellongpress", ""),
        Ok(hyperwm_config::dispatchers::Dispatch::CancelLongPress)
    );
    let result =
        hyperwm_compositor::config::dispatchers::builtins::run_builtin("cancellongpress", "");
    assert!(result.success, "{}", result.error);
    f.run_for(300);
    let log = f.take_log();
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    st_up(&f, &touch);
}

// ---------------------------------------------------------------------------
// Touch long-press native selection
// ---------------------------------------------------------------------------

/// `/proc/<pid>/maps` of a program built on Chromium, its resources replaced
/// on disk by an update.
const CHROMIUM_MAPS: &str = "\
5581b6c00000-5581b6e00000 r--p 00000000 00:1f 1234 /opt/browser/browser
7f3a10000000-7f3a10100000 r--p 00000000 00:1f 5678 /opt/browser/chrome_100_percent.pak (deleted)
7f3a20000000-7f3a20021000 rw-p 00000000 00:00 0 [heap]
";

const GECKO_MAPS: &str = "\
7f0000000000-7f0000100000 r-xp 00000000 00:1f 42 /usr/lib/firefox/libxul.so
";

const PLAIN_MAPS: &str = "\
7f0000000000-7f0000100000 r-xp 00000000 00:1f 42 /usr/lib/libgtk-4.so.1
7f0000200000-7f0000300000 r--p 00000000 00:1f 43 /usr/share/fonts/notchrome_100_percent.pak
7f0000400000-7f0000401000 rw-p 00000000 00:00 0 [stack]
";

#[test]
fn chromium_and_gecko_programs_answer_long_presses() {
    let maps: Rc<dyn Fn(i32) -> Option<String>> = Rc::new(|pid| match pid {
        11 => Some(CHROMIUM_MAPS.to_string()),
        12 => Some(GECKO_MAPS.to_string()),
        13 => Some(PLAIN_MAPS.to_string()),
        _ => None,
    });
    set_proc_maps_reader(Some(maps));
    assert!(answers_long_press(11));
    assert!(answers_long_press(12));
    // a file whose name only ends like the engine's, and other programs
    assert!(!answers_long_press(13));
    // no such process
    assert!(!answers_long_press(14));
    // pid <= 0 (no client): never read
    assert!(!answers_long_press(0));
    assert!(!answers_long_press(-1));
    set_proc_maps_reader(None);
}

#[test]
fn a_program_that_selects_text_natively_keeps_its_touch() {
    let (f, touch, _layer) = touch_fixture(
        "tc-native",
        &long_press(),
        InputDeviceSpec::touchscreen("native touch"),
    );
    // the client is this process (its socket's credentials): it maps Chromium's resources
    let me = std::process::id() as i32;
    set_proc_maps_reader(Some(Rc::new(move |pid| {
        (pid == me).then(|| CHROMIUM_MAPS.to_string())
    })));

    st_down(&f, &touch, 100, 50);
    f.run_for(300);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn without_native_selection_every_program_gets_the_right_click() {
    let overrides = [
        long_press(),
        vec![(
            "input:touchdevice:long_press_native_selection",
            ConfigData::Int(0),
        )],
    ]
    .concat();
    let (f, touch, _layer) = touch_fixture(
        "tc-native-off",
        &overrides,
        InputDeviceSpec::touchscreen("native off touch"),
    );
    let me = std::process::id() as i32;
    set_proc_maps_reader(Some(Rc::new(move |pid| {
        (pid == me).then(|| GECKO_MAPS.to_string())
    })));

    st_down(&f, &touch, 100, 50);
    f.run_for(300);
    let log = f.take_log();
    assert!(log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert_eq!(right_clicks(&log), vec![true, false], "{log:?}");
    st_up(&f, &touch);
}

// ---------------------------------------------------------------------------
// Touch bottom swipe
// ---------------------------------------------------------------------------

#[test]
fn the_bottomswipe_event_texts_are_the_patchs() {
    // begin,MONITOR,TIME,X,Y with {:.0f}; move and end with {:.1f}; cancel alone
    assert_eq!(
        bottom_swipe_begin_data("eDP-1", 1234, Vector2D::new(960.4, 1077.6)),
        "begin,eDP-1,1234,960,1078"
    );
    assert_eq!(
        bottom_swipe_move_data(1250, Vector2D::new(-3.04, -41.25)),
        "move,1250,-3.0,-41.2"
    );
    assert_eq!(
        bottom_swipe_end_data(1300, Vector2D::new(0.0, -200.0), false),
        "end,1300,0.0,-200.0"
    );
    assert_eq!(
        bottom_swipe_end_data(1300, Vector2D::new(0.0, -200.0), true),
        "cancel"
    );
}

/// A full-width layer at the bottom, where the bottom edge swipe starts.
fn bottom_fixture(
    name: &str,
    overrides: &[(&'static str, ConfigData)],
) -> (Fixture, TestInputDevice, Layer) {
    let mut f = Fixture::new(name, overrides);
    f.bind_seat_devices();
    let layer = f.layer(LAYER_TOP, (1920, 200), BOTTOM | LEFT | RIGHT, 0);
    let _pointer = f
        .devices
        .add(&InputDeviceSpec::mouse(&format!("{name} pointer")));
    let touch = f
        .devices
        .add(&InputDeviceSpec::touchscreen(&format!("{name} touch")));
    f.take_log();
    (f, touch, layer)
}

#[test]
fn a_swipe_from_the_bottom_edge_is_taken_from_the_client() {
    let (f, touch, layer) = bottom_fixture(
        "tc-bottom",
        &[("gestures:bottom_swipe_touch", ConfigData::Int(1))],
    );

    // 499 of 500: 1077.84, within bottom_swipe_touch_zone (32) of the bottom edge
    st_down(&f, &touch, 500, 499);
    let log = f.take_log();
    let downs = touch_downs(&log);
    assert_eq!(
        downs.len(),
        1,
        "a tap there still reaches the client: {log:?}"
    );
    assert!(
        matches!(downs[0], SeatEvent::TouchDown { surface, .. } if *surface == layer.surf.id())
    );

    // up past the slop (8): 480 of 500 is 1036.8
    st_move(&f, &touch, 500, 480);
    let log = f.take_log();
    assert!(log.contains(&SeatEvent::TouchCancel), "{log:?}");

    // the rest of the finger goes nowhere
    st_move(&f, &touch, 500, 300);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::TouchUp { .. } | SeatEvent::TouchMotion { .. })),
        "{log:?}"
    );
}

#[test]
fn a_tap_at_the_bottom_edge_stays_with_the_client() {
    let (f, touch, _layer) = bottom_fixture(
        "tc-bottom-tap",
        &[("gestures:bottom_swipe_touch", ConfigData::Int(1))],
    );
    st_down(&f, &touch, 500, 499);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn a_finger_moving_down_into_the_edge_stays_with_the_client() {
    let (f, touch, _layer) = bottom_fixture(
        "tc-bottom-down",
        &[("gestures:bottom_swipe_touch", ConfigData::Int(1))],
    );
    // 490 of 500 is 1058.4, then down to 1077.84: down into the edge is no swipe from it
    st_down(&f, &touch, 500, 490);
    st_move(&f, &touch, 500, 499);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn the_bottom_swipe_is_off_by_default() {
    let (f, touch, _layer) = bottom_fixture("tc-bottom-off", &[]);
    st_down(&f, &touch, 500, 499);
    st_move(&f, &touch, 500, 400);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

#[test]
fn a_finger_in_the_bottom_zone_never_right_clicks() {
    let overrides = [
        long_press(),
        vec![("gestures:bottom_swipe_touch", ConfigData::Int(1))],
    ]
    .concat();
    let (f, touch, _layer) = bottom_fixture("tc-bottom-rest", &overrides);
    st_down(&f, &touch, 500, 499);
    f.run_for(300);
    st_up(&f, &touch);
    let log = f.take_log();
    assert!(right_clicks(&log).is_empty(), "{log:?}");
    assert!(!log.contains(&SeatEvent::TouchCancel), "{log:?}");
}

// ---------------------------------------------------------------------------
// set_touch_device_configs: the calibration matrix, from the option or the
// turned panel (docs/DESKTOP.md, section 4.10)
// ---------------------------------------------------------------------------

/// A full-screen layer and a touchscreen.
fn full_screen_fixture(
    name: &str,
    overrides: &[(&'static str, ConfigData)],
) -> (Fixture, TestInputDevice, Layer) {
    let mut f = Fixture::new(name, overrides);
    f.bind_seat_devices();
    let layer = f.layer(LAYER_TOP, (1920, 1080), TOP | LEFT, 0);
    let touch = f
        .devices
        .add(&InputDeviceSpec::touchscreen(&format!("{name} touch")));
    f.take_log();
    (f, touch, layer)
}

fn first_down(log: &[SeatEvent]) -> (f64, f64) {
    match touch_downs(log).first() {
        Some(SeatEvent::TouchDown { x, y, .. }) => (*x, *y),
        _ => panic!("no touch down: {log:?}"),
    }
}

#[test]
fn the_touchdevice_transform_rotates_the_touches() {
    // MATRICES[2], 180 degrees: x' = 1 - x, y' = 1 - y; (0.1, 0.1) becomes (0.9, 0.9), (1728, 972)
    let (f, touch, _layer) = full_screen_fixture(
        "tc-transform",
        &[("input:touchdevice:transform", ConfigData::Int(2))],
    );
    st_down(&f, &touch, 100, 50);
    assert_eq!(first_down(&f.take_log()), (1728.0, 972.0));
    st_up(&f, &touch);
}

#[test]
fn touches_follow_the_panel_the_rotation_turned() {
    use hyperwm_compositor::managers::rotation_manager::{
        G_ROTATION_MANAGER, Orientation, RotationManager, SensorBus, SensorEvent,
    };
    let overrides = [
        ("desktop:auto_rotate", ConfigData::Int(2)),
        ("desktop:rotate_output", ConfigData::String("TEST-1".into())),
    ];
    let (f, touch, _layer) = full_screen_fixture("tc-rotation", &overrides);
    st_down(&f, &touch, 100, 50);
    assert_eq!(first_down(&f.take_log()), (192.0, 108.0));
    st_up(&f, &touch);

    // the accelerometer reports the panel left side up: the rotation manager turns TEST-1 to transform 1 (its sensor
    // thread finds no bus under the test's directory; the orientation is handed over directly)
    let no_bus = format!(
        "unix:path={}/tc-rotation-no-bus",
        env!("CARGO_TARGET_TMPDIR")
    );
    G_ROTATION_MANAGER.set(RotationManager::create_with_bus(SensorBus::Address(no_bus)));
    G_ROTATION_MANAGER
        .pin()
        .on_sensor_event(SensorEvent::Available(Orientation::from_name("left-up")));
    assert_eq!(G_ROTATION_MANAGER.pin().applied_transform(), Some(1));

    // MATRICES[1], 90 degrees: x' = 1 - y, y' = x; (0.1, 0.1) becomes (0.9, 0.1), (1728, 108)
    st_down(&f, &touch, 100, 50);
    assert_eq!(first_down(&f.take_log()), (1728.0, 108.0));
    st_up(&f, &touch);
    G_ROTATION_MANAGER.reset();
}
