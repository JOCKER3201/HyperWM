// HyperWM's own tests of the keybind manager's dealings with the two
// protocols that take keys from the binds (the keybind manager's
// can_invoke_now and process_event): keyboard-shortcuts-inhibit-v1 (a focused
// surface that inhibits the compositor's shortcuts) and hyperwm-input-capture
// (an input capture session that owns the input while it is active). The
// clients are the generated client bindings over a socketpair to an
// in-process server; expected behaviour is read off the keybind manager.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::keybinds::bind::*;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::data_device::PROTO_DATA;
use hyperwm_compositor::protocols::input_capture::PROTO_INPUT_CAPTURE;
use hyperwm_compositor::protocols::shortcuts_inhibit::PROTO_SHORTCUTS_INHIBIT;
use hyperwm_test_client::client::hyperwm_input_capture_v1::{
    CcHyperwmInputCaptureManagerV1, CcHyperwmInputCaptureV1,
};
use hyperwm_test_client::client::keyboard_shortcuts_inhibit_unstable_v1::CcZwpKeyboardShortcutsInhibitManagerV1;
use hyperwm_test_client::client::wayland::{CcWlDataDevice, CcWlDataSource, CcWlSurface};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;

mod keybinds_support;
use keybinds_support::*;

fn plain() -> Answer {
    Answer::default()
}

/// A client surface and the server's resource of it.
struct Surface {
    client: Sp<CcWlSurface>,
    server: Sp<WlSurfaceResource>,
}

fn surface(env: &Env, client: &Client) -> Surface {
    let compositor = client.compositor();
    let proxy = compositor.send_create_surface().expect("create_surface");
    let id = proxy.id();
    let client_surface = CcWlSurface::new(proxy);
    env.roundtrip(client);
    let server = WlSurfaceResource::from_resource(
        &client
            .tc
            .server_client
            .get_object(id)
            .expect("the server's surface"),
    );
    assert!(server.valid());
    Surface {
        client: client_surface,
        server,
    }
}

// keyboard-shortcuts-inhibit-v1

/// A surface that inhibits shortcuts and has the keyboard focus.
fn inhibiting_focus(env: &Env, client: &Client) -> Surface {
    let surf = surface(env, client);
    let seat = client.seat();
    let manager = CcZwpKeyboardShortcutsInhibitManagerV1::new(client.bind(
        &hyperwm_test_client::client::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
        1,
    ));
    let _inhibitor = manager.send_inhibit_shortcuts(&surf.client, &seat);
    env.roundtrip(client);
    focus_state().raw_surface_focus(surf.server.clone(), WindowSp::null());
    surf
}

#[test]
fn a_focused_inhibitor_takes_the_shortcuts_from_the_binds() {
    let env = Env::with_protocols(&[]);
    let client = env.connect();
    let log = new_log();
    add_bind(&["K"], 0, "plain", &log, plain(), ExtraBindArgs::default());
    add_bind(
        &["A"],
        BIND_FLAG_DONT_INHIBIT,
        "dont-inhibit",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    // without an inhibitor the bind fires
    assert!(!env.press(KC_K));
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["plain"]);

    let _surface = inhibiting_focus(&env, &client);
    assert!(PROTO_SHORTCUTS_INHIBIT.pin().is_inhibited());

    // inhibited: the key goes to the client, the bind stays silent
    assert!(env.press(KC_K));
    assert!(env.release(KC_K));
    assert_eq!(entries(&log), ["plain"]);

    // a bind that says so still fires
    assert!(!env.press(KC_A));
    assert!(!env.release(KC_A));
    assert_eq!(entries(&log), ["plain", "dont-inhibit"]);
}

#[test]
fn binds_grabbing_is_kept_when_the_option_disables_the_inhibition() {
    // binds:disable_keybind_grabbing: the inhibitor is ignored
    let env = Env::with_protocols(&[("binds:disable_keybind_grabbing", ConfigData::Int(1))]);
    let client = env.connect();
    let log = new_log();
    add_bind(&["K"], 0, "plain", &log, plain(), ExtraBindArgs::default());

    let _surface = inhibiting_focus(&env, &client);
    assert!(PROTO_SHORTCUTS_INHIBIT.pin().is_inhibited());

    assert!(!env.press(KC_K));
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["plain"]);
}

#[test]
fn an_inhibitor_without_the_focus_inhibits_nothing() {
    let env = Env::with_protocols(&[]);
    let client = env.connect();
    let log = new_log();
    add_bind(&["K"], 0, "plain", &log, plain(), ExtraBindArgs::default());

    let _surface = inhibiting_focus(&env, &client);
    assert!(env.press(KC_K));
    assert!(env.release(KC_K));
    assert!(entries(&log).is_empty());

    let other = surface(&env, &client);
    focus_state().raw_surface_focus(other.server.clone(), WindowSp::null());
    assert!(!PROTO_SHORTCUTS_INHIBIT.pin().is_inhibited());
    assert!(!env.press(KC_K));
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["plain"]);
}

// hyperwm-input-capture

/// A session whose barrier is the vertical line x = 100, y = 0..100, enabled;
/// the permission manager allows it (`ecosystem:enforce_permissions` is 0 in
/// these tests).
fn capture_session(
    env: &Env,
    client: &Client,
) -> (
    Sp<CcHyperwmInputCaptureManagerV1>,
    Sp<CcHyperwmInputCaptureV1>,
) {
    let manager = CcHyperwmInputCaptureManagerV1::new(client.bind(
        &hyperwm_test_client::client::hyperwm_input_capture_v1::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
        2,
    ));
    let session =
        CcHyperwmInputCaptureV1::new(manager.send_create_session("session").expect("session"));
    session.send_add_barrier(0, 1, 100, 0, 100, 100);
    session.send_enable();
    env.roundtrip(client);
    (manager, session)
}

/// The pointer crosses the barrier of [`capture_session`].
fn cross_the_barrier() {
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(101.0, 50.0), Vector2D::new(2.0, 0.0));
}

fn capture_options() -> [(&'static str, ConfigData); 2] {
    [
        ("ecosystem:enforce_permissions", ConfigData::Int(0)),
        ("input-capture:enforce_barriers", ConfigData::Int(0)),
    ]
}

#[test]
fn an_active_capture_takes_the_keys_from_the_binds_that_do_not_allow_it() {
    let env = Env::with_protocols(&capture_options());
    let client = env.connect();
    let log = new_log();
    add_bind(&["K"], 0, "plain", &log, plain(), ExtraBindArgs::default());
    add_bind(
        &["A"],
        BIND_FLAG_ALLOW_INPUT_CAPTURE,
        "allowed",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    let _session = capture_session(&env, &client);
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    cross_the_barrier();
    assert!(PROTO_INPUT_CAPTURE.pin().is_captured());

    assert!(env.press(KC_K), "not captured by the bind: passes on");
    assert!(env.release(KC_K));
    assert!(entries(&log).is_empty());

    assert!(!env.press(KC_A));
    assert!(!env.release(KC_A));
    assert_eq!(entries(&log), ["allowed"]);

    PROTO_INPUT_CAPTURE.pin().release();
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    assert!(!env.press(KC_K));
    assert!(!env.release(KC_K));
    assert_eq!(entries(&log), ["allowed", "plain"]);
}

#[test]
fn a_release_bind_of_a_key_pressed_during_the_capture_needs_the_allowance_too() {
    let env = Env::with_protocols(&capture_options());
    let client = env.connect();
    let log = new_log();
    add_bind(
        &["K"],
        BIND_FLAG_RELEASE,
        "on-release",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    let _session = capture_session(&env, &client);
    cross_the_barrier();
    assert!(env.press(KC_K));
    // the capture ends before the release, the press was captured: still no bind
    PROTO_INPUT_CAPTURE.pin().release();
    assert!(env.release(KC_K));
    assert!(entries(&log).is_empty());
}

#[test]
fn a_captured_mouse_button_passes_on_without_binds() {
    let env = Env::with_protocols(&capture_options());
    let client = env.connect();
    let log = new_log();
    add_bind(
        &["mouse:272"],
        0,
        "left",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    let _session = capture_session(&env, &client);
    cross_the_barrier();
    assert!(env.button(BTN_LEFT, true));
    assert!(env.button(BTN_LEFT, false));
    assert!(entries(&log).is_empty());
}

// the data device: Escape ends a drag

#[test]
fn escape_aborts_a_drag_and_still_reaches_the_binds() {
    let env = Env::with_protocols(&[]);
    let client = env.connect();
    let log = new_log();
    add_bind(
        &["Escape"],
        0,
        "esc",
        &log,
        plain(),
        ExtraBindArgs::default(),
    );

    let surf = surface(&env, &client);
    let seat = client.seat();
    let manager = client.data_device_manager();
    let device = CcWlDataDevice::new(manager.send_get_data_device(&seat).expect("data device"));
    let source = CcWlDataSource::new(manager.send_create_data_source().expect("data source"));
    source.send_offer("text/plain");
    let cancelled = Rc::new(Cell::new(false));
    let c = cancelled.clone();
    source.set_cancelled(move |_| c.set(true));
    env.roundtrip(&client);

    device.send_start_drag(Some(&source), &surf.client, None, 0);
    env.roundtrip(&client);
    assert!(PROTO_DATA.pin().dnd_active());

    // another key leaves the drag alone
    assert!(env.press(KC_A));
    assert!(env.release(KC_A));
    assert!(PROTO_DATA.pin().dnd_active());

    // on_key_event aborts the drag and goes on to the binds
    assert!(!env.press(KC_ESC));
    assert!(!env.release(KC_ESC));
    assert!(!PROTO_DATA.pin().dnd_active());
    env.roundtrip(&client);
    assert!(cancelled.get(), "the source is told the drag is over");
    assert_eq!(entries(&log), ["esc"]);
}
