// HyperWM's tests of src/managers/input/eis.rs: the EIS server of the input capture protocol on
// hyperwm-eis, with a receiver client speaking the ei wire protocol over a
// socketpair (hyperwm-eis' test client, crates/eis/tests/common), the
// in-process compositor of the input tests (its monitor gives the pointer's
// region, its simulated keyboard the keymap) and the socket under the test
// target's directory. Expected values come from the EIS server and the ei protocol
// (libei 1.6.0's protocol/ei.xml), never from running the code under test.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.

mod input_support;

#[path = "../../eis/tests/common/mod.rs"]
#[allow(clippy::all)]
mod ei;

use ei::{Body, Ei, FULL_VERSIONS};
use hyperwm_compositor::managers::input::eis::Eis;
use hyperwm_eis::DeviceCapability;
use hyperwm_eis::ei_proto::ei_handshake;
use hyperwm_utils::memory::Up;
use input_support::*;
use std::os::fd::{FromRawFd, OwnedFd};

/// A socket path of the test under its target directory.
fn socket_path(name: &str) -> String {
    format!("{}/{name}.eis", env!("CARGO_TARGET_TMPDIR"))
}

/// The server on its socket and a client from `get_file_descriptor()`.
fn connect(name: &str) -> (Up<Eis>, Ei) {
    let path = socket_path(name);
    let _ = std::fs::remove_file(&path);
    let eis = Eis::create_at(path.clone());
    assert_eq!(eis.socket_path.get(), path);
    assert!(std::path::Path::new(&path).exists(), "no socket at {path}");
    let fd = eis.get_file_descriptor();
    assert!(fd >= 0, "get_file_descriptor: {fd}");
    // SAFETY: the descriptor is the client end the server just made for this test.
    let ei = Ei::new(unsafe { OwnedFd::from_raw_fd(fd) });
    (eis, ei)
}

/// The client side of the handshake (as crates/eis/tests/common's, with the
/// compositor's server dispatching through `poll_events()`); returns what
/// the server sent after the handshake.
fn handshake(eis: &Eis, ei: &mut Ei, sender: bool) -> Vec<ei::Ev> {
    ei.read_all();
    let ev = ei.next_event("ei_handshake", "handshake_version");
    let version = ev.reader().u32();
    ei.send(
        0,
        ei_handshake::request::HANDSHAKE_VERSION,
        Body::new().u32(version),
    );
    ei.send(
        0,
        ei_handshake::request::CONTEXT_TYPE,
        Body::new().u32(if sender {
            ei_handshake::ContextType::SENDER.0
        } else {
            ei_handshake::ContextType::RECEIVER.0
        }),
    );
    ei.send(
        0,
        ei_handshake::request::NAME,
        Body::new().str("input capture client"),
    );
    for (iface, version) in FULL_VERSIONS {
        ei.send(
            0,
            ei_handshake::request::INTERFACE_VERSION,
            Body::new().str(iface).u32(version),
        );
    }
    ei.send(0, ei_handshake::request::FINISH, Body::new());
    settle(eis, ei);
    let mut events = ei.drain_events();
    events.retain(|e| e.interface != "ei_handshake");
    events
}

/// Dispatches both ends until nothing moves.
fn settle(eis: &Eis, ei: &mut Ei) {
    for _ in 0..50 {
        eis.poll_events();
        if !ei.read_all() {
            eis.poll_events();
            if !ei.read_all() {
                return;
            }
        }
    }
    panic!("the ei connection did not settle");
}

/// A connected receiver that bound `caps` on the default seat; the ids of
/// the devices' objects are in `ei.iface_ids`.
fn bound_receiver(name: &str, caps: &[DeviceCapability]) -> (Up<Eis>, Ei, Vec<ei::Ev>) {
    let (eis, mut ei) = connect(name);
    let mut events = handshake(&eis, &mut ei, false);
    assert!(eis.has_client());
    let seat_ev = events
        .iter()
        .find(|e| e.interface == "ei_connection" && e.name == "seat")
        .expect("a seat");
    let seat = seat_ev.reader().u64();
    // the default seat offers pointer, button, scroll and keyboard
    let caps_offered: Vec<String> = events
        .iter()
        .filter(|e| e.interface == "ei_seat" && e.name == "capability")
        .map(|e| {
            let mut r = e.reader();
            let _mask = r.u64();
            r.str().unwrap_or_default()
        })
        .collect();
    for iface in ["ei_pointer", "ei_button", "ei_scroll", "ei_keyboard"] {
        assert!(
            caps_offered.iter().any(|c| c == iface),
            "{iface} missing from {caps_offered:?}"
        );
    }
    events.clear();
    ei.seat_bind(seat, caps);
    settle(&eis, &mut ei);
    events.extend(ei.drain_events());
    (eis, ei, events)
}

const POINTER_CAPS: [DeviceCapability; 3] = [
    DeviceCapability::Pointer,
    DeviceCapability::Button,
    DeviceCapability::Scroll,
];

#[test]
fn a_receiver_gets_the_default_seat_and_its_devices() {
    let f = Fixture::new("eis-devices", &[]);
    let _kb = f.devices.add(&InputDeviceSpec::keyboard("eis keyboard"));
    let caps = [POINTER_CAPS.as_slice(), &[DeviceCapability::Keyboard]].concat();
    let (eis, _ei, events) = bound_receiver("eis-devices", &caps);
    assert_eq!(eis.has_devices(), (true, true));

    // "captured relative pointer" and "captured keyboard"
    let names: Vec<String> = events
        .iter()
        .filter(|e| e.interface == "ei_device" && e.name == "name")
        .map(|e| e.reader().str().unwrap_or_default())
        .collect();
    assert!(
        names.contains(&"captured relative pointer".to_string()),
        "{names:?}"
    );
    assert!(
        names.contains(&"captured keyboard".to_string()),
        "{names:?}"
    );

    // the pointer's region per monitor: the monitor's position, size and scale
    let regions: Vec<(u32, u32, u32, u32, f32)> = events
        .iter()
        .filter(|e| e.interface == "ei_device" && e.name == "region")
        .map(|e| {
            let mut r = e.reader();
            (r.u32(), r.u32(), r.u32(), r.u32(), r.f32())
        })
        .collect();
    assert_eq!(regions, vec![(0, 0, 1920, 1080, 1.0)]);

    // the seat keyboard's keymap: its size is the keymap string's length plus the terminating zero
    let keymaps: Vec<(u32, u32)> = events
        .iter()
        .filter(|e| e.interface == "ei_keyboard" && e.name == "keymap")
        .map(|e| {
            let mut r = e.reader();
            (r.u32(), r.u32())
        })
        .collect();
    let keyboard = hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER
        .pin()
        .keyboard
        .borrow()
        .lock();
    let expected_size = keyboard.keyboard_base().xkb_keymap_string.borrow().len() as u32 + 1;
    // EIS_KEYMAP_TYPE_XKB = 1
    assert_eq!(keymaps, vec![(1, expected_size)]);

    // both devices are resumed
    assert_eq!(
        events
            .iter()
            .filter(|e| e.interface == "ei_device" && e.name == "resumed")
            .count(),
        2
    );
}

#[test]
fn a_seat_bound_without_scroll_gets_no_pointer() {
    let _f = Fixture::new("eis-partial", &[]);
    let (eis, _ei, _events) = bound_receiver(
        "eis-partial",
        &[DeviceCapability::Pointer, DeviceCapability::Button],
    );
    // ensure_pointer needs pointer, button and scroll; no keyboard was bound
    assert_eq!(eis.has_devices(), (false, false));
}

#[test]
fn captured_input_is_sent_to_the_receiver() {
    let _f = Fixture::new("eis-send", &[]);
    let caps = [POINTER_CAPS.as_slice(), &[DeviceCapability::Keyboard]].concat();
    let (eis, mut ei, _events) = bound_receiver("eis-send", &caps);

    eis.start_emulating(7);
    eis.send_motion(3.0, -4.0);
    eis.send_button(0x110, true);
    eis.send_scroll_delta(0.0, 15.0);
    eis.send_scroll_discrete(0, 120);
    eis.send_scroll_stop(false, true);
    eis.send_pointer_frame();
    eis.send_key(30, true);
    eis.send_modifiers(1, 0, 2, 0);
    eis.stop_emulating();
    settle(&eis, &mut ei);
    let events = ei.drain_events();
    let named = |iface: &str, name: &str| -> Vec<ei::Ev> {
        events
            .iter()
            .filter(|e| e.interface == iface && e.name == name)
            .cloned()
            .collect()
    };

    // start_emulating(sequence) on both devices
    let starts = named("ei_device", "start_emulating");
    assert_eq!(starts.len(), 2);
    for s in &starts {
        let mut r = s.reader();
        let _serial = r.u32();
        assert_eq!(r.u32(), 7);
    }
    let motion = named("ei_pointer", "motion_relative");
    assert_eq!(motion.len(), 1);
    let mut r = motion[0].reader();
    assert_eq!((r.f32(), r.f32()), (3.0, -4.0));
    let button = named("ei_button", "button");
    let mut r = button[0].reader();
    // EI_BUTTON_BUTTON_STATE_PRESS = 1
    assert_eq!((r.u32(), r.u32()), (0x110, 1));
    let scroll = named("ei_scroll", "scroll");
    let mut r = scroll[0].reader();
    assert_eq!((r.f32(), r.f32()), (0.0, 15.0));
    let discrete = named("ei_scroll", "scroll_discrete");
    let mut r = discrete[0].reader();
    assert_eq!((r.i32(), r.i32()), (0, 120));
    let stop = named("ei_scroll", "scroll_stop");
    let mut r = stop[0].reader();
    // x, y, is_cancel
    assert_eq!((r.u32(), r.u32(), r.u32()), (0, 1, 0));
    let key = named("ei_keyboard", "key");
    let mut r = key[0].reader();
    // EI_KEYBOARD_KEY_STATE_PRESS = 1
    assert_eq!((r.u32(), r.u32()), (30, 1));
    let mods = named("ei_keyboard", "modifiers");
    let mut r = mods[0].reader();
    let _serial = r.u32();
    assert_eq!((r.u32(), r.u32(), r.u32(), r.u32()), (1, 2, 0, 0));
    // send_pointer_frame and the key's frame; libeis frames only input events, so the modifiers' frame sends nothing
    assert_eq!(named("ei_device", "frame").len(), 2);
    assert_eq!(named("ei_device", "stop_emulating").len(), 2);
}

#[test]
fn reset_devices_are_made_again_only_if_they_exist() {
    let _f = Fixture::new("eis-reset", &[]);
    let (eis, mut ei, _events) = bound_receiver("eis-reset", &POINTER_CAPS);
    assert_eq!(eis.has_devices(), (true, false));

    // reset_pointer: the pointer is removed and made again (a new device)
    eis.reset_pointer();
    settle(&eis, &mut ei);
    let events = ei.drain_events();
    assert!(
        events
            .iter()
            .any(|e| e.interface == "ei_device" && e.name == "destroyed"),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| e.interface == "ei_seat" && e.name == "device"),
        "{events:?}"
    );
    assert_eq!(eis.has_devices(), (true, false));

    // reset_keyboard: no keyboard, none is made
    eis.reset_keyboard();
    assert_eq!(eis.has_devices(), (true, false));
}

#[test]
fn a_sender_and_a_second_receiver_are_turned_away() {
    let _f = Fixture::new("eis-turned-away", &[]);
    let (eis, mut sender) = connect("eis-sender");
    let events = handshake(&eis, &mut sender, true);
    // "Unexpected sender client ... connected to input capture session"
    assert!(!eis.has_client());
    assert!(
        events.iter().any(|e| e.name == "disconnected"),
        "{events:?}"
    );

    let fd = eis.get_file_descriptor();
    assert!(fd >= 0);
    // SAFETY: the client end the server just made.
    let mut first = Ei::new(unsafe { OwnedFd::from_raw_fd(fd) });
    let _ = handshake(&eis, &mut first, false);
    assert!(eis.has_client());

    let fd = eis.get_file_descriptor();
    // SAFETY: as above.
    let mut second = Ei::new(unsafe { OwnedFd::from_raw_fd(fd) });
    let events = handshake(&eis, &mut second, false);
    // "Unexpected additional client ... connected to input capture session"
    assert!(
        events.iter().any(|e| e.name == "disconnected"),
        "{events:?}"
    );
    // libeis reports the turned-away client's disconnect (EIS_EVENT_CLIENT_DISCONNECT), and on_event
    // clears the session's client on any client's disconnect
    assert!(!eis.has_client());
    drop(first);
}

#[test]
fn a_leaving_receiver_takes_its_seat_and_devices() {
    let _f = Fixture::new("eis-leave", &[]);
    let caps = [POINTER_CAPS.as_slice(), &[DeviceCapability::Keyboard]].concat();
    let (eis, mut ei, _events) = bound_receiver("eis-leave", &caps);
    assert_eq!(eis.has_devices(), (true, true));

    ei.disconnect();
    settle(&eis, &mut ei);
    assert!(!eis.has_client());
    assert_eq!(eis.has_devices(), (false, false));
}

#[test]
fn without_a_socket_there_is_no_server() {
    // an empty path: "[EIS] Socket path is empty"
    let eis = Eis::create_at(String::new());
    assert_eq!(eis.get_file_descriptor(), -1);
    assert_eq!(eis.poll_events(), 0);
    // sending without devices does nothing
    eis.send_motion(1.0, 1.0);
    eis.send_key(30, true);
    eis.start_emulating(1);
    eis.stop_emulating();
    assert!(!eis.has_client());
}
