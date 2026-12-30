// Ported from libei 1.6.0 (MIT):
//   test/test-eis.c
// See LICENSES/libei-MIT.txt.
//
// PORT: libei's `eierpecken` harness drives a real libei client; `common` is a minimal hand-written
// PORT: ei wire client instead. A `peck_enable_*_behavior()` call becomes a few lines in the test.
// PORT: `eistest_ref_unref` checks handle identity: `eis_ref`/`eis_unref` are `Clone`/`Drop`.

mod common;

use common::*;
use hyperwm_eis::ei_proto::{ei_device, ei_keyboard, ei_pointer};
use hyperwm_eis::{DeviceCapability, DeviceType, Eis, EventType, LogPriority};
use std::cell::RefCell;
use std::rc::Rc;

/// Creates a sender or receiver peck with the client connected, accepted and the default seat
/// bound with all capabilities; returns the peck, the server seat and the client's seat id.
fn bound_peck(sender: bool, device_ready: bool) -> (Peck, hyperwm_eis::Seat, u64) {
    let mut peck = Peck::with_flags(sender, device_ready);
    let seat = peck.accept_with_default_seat();
    let seat_id = peck.client_bind_all();
    let bind = peck.next_eis_event(EventType::SeatBind);
    assert!(bind.seat_has_capability(DeviceCapability::Pointer));
    (peck, seat, seat_id)
}

/// Reads the id of the device announced by the last `ei_seat.device` event.
fn device_id(peck: &mut Peck) -> u64 {
    let ev = peck.ei.skip_to("ei_seat", "device");
    ev.reader().u64()
}

#[test]
fn eistest_ref_unref() {
    let eis = Eis::new().unwrap();
    let refd = eis.clone();
    assert!(eis == refd);
    drop(eis);
    drop(refd);
}

#[test]
fn eistest_name() {
    // The name is set by the handshake; this is the one hardcoded in `Peck::new()`.
    let peck = Peck::new(true);
    let e = peck.next_eis_event(EventType::ClientConnect);
    assert_eq!(
        e.client().name().as_deref(),
        Some("eierpecken test context")
    );
}

#[test]
fn eistest_name_is_optional() {
    let eis = new_eis();
    eis.setup_backend_fd().unwrap();
    let fd = eis.backend_fd_add_client().unwrap();
    let mut ei = Ei::new(fd);
    ei.handshake(&eis, true, None, &FULL_VERSIONS);
    let mut peck = Peck { eis, ei };
    peck.settle();
    let e = peck.next_eis_event(EventType::ClientConnect);
    assert_eq!(e.client().name(), None);
    assert!(e.client().is_sender());
}

#[test]
fn eistest_client_bind_all_caps() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    let seat = peck.ei.next_event("ei_connection", "seat").reader().u64();
    peck.ei.seat_bind(seat, &ALL_CAPS);
    peck.settle();
    let bind = peck.next_eis_event(EventType::SeatBind);
    assert!(bind.seat_has_capability(DeviceCapability::Pointer));
    assert!(bind.seat_has_capability(DeviceCapability::PointerAbsolute));
    assert!(bind.seat_has_capability(DeviceCapability::Keyboard));
    assert!(bind.seat_has_capability(DeviceCapability::Touch));
}

#[test]
fn eistest_client_bind_some_caps() {
    let mut peck = Peck::new(true);
    let seat = peck.accept_with_default_seat();
    // Before the clients binds to the seat, our seat has all caps
    assert!(seat.has_capability(DeviceCapability::Keyboard));
    assert!(seat.has_capability(DeviceCapability::Pointer));
    assert!(seat.has_capability(DeviceCapability::PointerAbsolute));
    assert!(seat.has_capability(DeviceCapability::Touch));

    let seat_id = peck.ei.next_event("ei_connection", "seat").reader().u64();
    peck.ei.seat_bind(seat_id, &[DeviceCapability::Keyboard]);
    peck.ei.seat_bind(
        seat_id,
        &[DeviceCapability::Keyboard, DeviceCapability::Touch],
    );
    peck.settle();

    let bind_kbd = peck.next_eis_event(EventType::SeatBind);
    assert!(bind_kbd.seat_has_capability(DeviceCapability::Keyboard));
    assert!(!bind_kbd.seat_has_capability(DeviceCapability::Pointer));
    assert!(!bind_kbd.seat_has_capability(DeviceCapability::PointerAbsolute));
    assert!(!bind_kbd.seat_has_capability(DeviceCapability::Touch));
    let bind_touch = peck.next_eis_event(EventType::SeatBind);
    assert!(bind_touch.seat_has_capability(DeviceCapability::Keyboard));
    assert!(!bind_touch.seat_has_capability(DeviceCapability::Pointer));
    assert!(!bind_touch.seat_has_capability(DeviceCapability::PointerAbsolute));
    assert!(bind_touch.seat_has_capability(DeviceCapability::Touch));
}

#[test]
fn eistest_client_bind_invalid_caps_disconnects() {
    let mut peck = Peck::new(true);
    let seat = peck.accept_with_default_seat();
    // The server only offers pointer; binding keyboard is a value error.
    drop(seat);
    let seat_id = peck.ei.next_event("ei_connection", "seat").reader().u64();
    peck.ei.send(
        seat_id,
        hyperwm_eis::ei_proto::ei_seat::request::BIND,
        Body::new().u64(1u64 << 40),
    );
    peck.settle();
    let ev = peck
        .ei
        .drain_events()
        .into_iter()
        .find(|e| e.name == "disconnected")
        .expect("disconnected event");
    let mut r = ev.reader();
    let _last_serial = r.u32();
    assert_eq!(
        r.u32(),
        hyperwm_eis::ei_proto::ei_connection::DisconnectReason::VALUE.0
    );
    assert!(r.str().unwrap().contains("Invalid capabilities"));
}

#[test]
fn eistest_device_resume_pause_twice() {
    let (mut peck, seat, _) = bound_peck(true, false);
    let device = add_pointer(&seat);
    peck.settle();
    peck.ei.drain_events();

    // Resuming multiple times should only trigger one event
    device.resume();
    device.resume(); // noop
    device.resume(); // noop
    peck.settle();
    peck.ei.next_event("ei_device", "resumed");
    peck.ei.assert_no_events();

    // Pausing multiple times should only trigger one event
    device.pause();
    device.pause(); // noop
    device.pause(); // noop
    peck.settle();
    peck.ei.next_event("ei_device", "paused");
    peck.ei.assert_no_events();
}

#[test]
fn eistest_device_ignore_paused_device() {
    let (mut peck, seat, _) = bound_peck(true, false);
    let device = add_pointer(&seat);
    peck.settle();
    let dev_id = device_id(&mut peck);
    peck.ei.drain_events();

    // The device was never resumed: the client emulating anyway is a race, not an error.
    peck.ei.start_emulating(dev_id, 0, 1);
    peck.settle();
    peck.assert_no_eis_events();

    let mut sequence = 100;
    for _ in 0..3 {
        // Device is paused
        peck.assert_no_eis_events();
        device.resume();
        peck.settle();
        // Device is resumed
        let resumed = peck.ei.next_event("ei_device", "resumed");
        let serial = resumed.reader().u32();
        peck.ei.assert_no_events();

        sequence += 1;
        let pointer = peck.ei.iface_ids["ei_pointer"];
        peck.ei.start_emulating(dev_id, serial, sequence);
        peck.ei.send(
            pointer,
            ei_pointer::request::MOTION_RELATIVE,
            Body::new().f32(1.0).f32(1.0),
        );
        peck.ei.frame(dev_id, serial, 1);
        peck.ei.stop_emulating(dev_id, serial);
        peck.settle();

        // Device is resumed
        peck.next_eis_event(EventType::DeviceStartEmulating);
        let rel = peck.next_eis_event(EventType::PointerMotion);
        assert_eq!((rel.pointer_dx(), rel.pointer_dy()), (1.0, 1.0));
        peck.next_eis_event(EventType::Frame);
        peck.next_eis_event(EventType::DeviceStopEmulating);
        peck.assert_no_eis_events();
        device.pause();
        peck.settle();

        // Device is paused
        peck.ei.next_event("ei_device", "paused");
        peck.ei.assert_no_events();
        // A client motion after the pause is ignored by the server
        peck.ei.start_emulating(dev_id, serial, sequence);
        peck.ei.send(
            pointer,
            ei_pointer::request::MOTION_RELATIVE,
            Body::new().f32(1.0).f32(1.0),
        );
        peck.ei.frame(dev_id, serial, 2);
        peck.settle();
        peck.assert_no_eis_events();
        peck.ei.assert_no_events();
    }
}

#[test]
fn eistest_regions() {
    let (mut peck, seat, _) = bound_peck(true, false);
    let ptr = seat.new_device();
    ptr.configure_capability(DeviceCapability::PointerAbsolute);
    ptr.configure_capability(DeviceCapability::Button);
    ptr.configure_capability(DeviceCapability::Scroll);
    ptr.configure_name("region device");
    let region = ptr.new_region().unwrap();
    region.set_size(100, 200);
    region.set_offset(300, 400);
    region.set_physical_scale(5.6);
    region.add();
    ptr.add();
    ptr.resume();
    peck.settle();

    let dev_id = device_id(&mut peck);
    let name = peck.ei.next_event("ei_device", "name");
    assert_eq!(name.reader().str().as_deref(), Some("region device"));
    peck.ei.next_event("ei_device", "device_type");
    let region_ev = peck.ei.next_event("ei_device", "region");
    let mut r = region_ev.reader();
    assert_eq!((r.u32(), r.u32(), r.u32(), r.u32()), (300, 400, 100, 200));
    assert!((r.f32() - 5.6).abs() < 1e-5);
    peck.ei.drain_events();

    let serial = 1;
    peck.ei.start_emulating(dev_id, serial, 1);
    peck.settle();
    // PORT: the device was resumed before the client announced anything; the client may emulate.
    let start = peck.next_eis_event(EventType::DeviceStartEmulating);
    let device = start.device().unwrap();
    let r = device.region(0).unwrap();
    assert_eq!(r.width(), 100);
    assert_eq!(r.height(), 200);
    assert_eq!(r.x(), 300);
    assert_eq!(r.y(), 400);
    assert_eq!(r.physical_scale(), 5.6);
    assert!(device.region(1).is_none());
    assert!(device.region_at(350.0, 450.0).is_some());
    assert!(device.region_at(10.0, 10.0).is_none());
    assert_eq!(device.device_type(), DeviceType::Virtual);
}

#[test]
fn eistest_multiple_emulating() {
    let (mut peck, seat, _) = bound_peck(false, false);
    let device = add_pointer(&seat);
    device.resume();
    peck.settle();
    peck.settle();

    device.start_emulating(1);
    device.start_emulating(2); // quietly filtered
    device.start_emulating(3); // quietly filtered
    device.stop_emulating();
    device.stop_emulating(); // quietly filtered
    device.stop_emulating(); // quietly filtered
    peck.settle();

    peck.ei.skip_to("ei_seat", "device");
    let events = peck.ei.drain_events();
    let names: Vec<&str> = events.iter().map(|e| e.name).collect();
    let resumed = names
        .iter()
        .position(|n| *n == "resumed")
        .expect("resumed event");
    assert_eq!(
        &names[resumed..],
        ["resumed", "start_emulating", "stop_emulating"]
    );
    let mut r = events[resumed + 1].reader();
    let _serial = r.u32();
    assert_eq!(r.u32(), 1);
}

#[test]
fn eistest_device_start_emulating_sequence() {
    let (mut peck, seat, _) = bound_peck(true, false);
    let device = add_pointer(&seat);
    device.resume();
    peck.settle();
    let dev_id = device_id(&mut peck);
    peck.ei.drain_events();

    let mut state = 0x2545_f491u32;
    for _ in 0..10 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let sequence = state;
        peck.ei.start_emulating(dev_id, 1, sequence);
        peck.ei.stop_emulating(dev_id, 1);
        peck.settle();
        let start = peck.next_eis_event(EventType::DeviceStartEmulating);
        assert_eq!(start.emulating_sequence(), sequence);
        peck.next_eis_event(EventType::DeviceStopEmulating);
        peck.assert_no_eis_events();
    }
}

#[test]
fn eistest_socket_overflow() {
    let (mut peck, seat, _) = bound_peck(false, false);
    let device = add_pointer(&seat);
    device.resume();
    peck.settle();
    peck.settle();
    peck.ei.auto_pong = true;
    // The client end: read nothing until the server has filled the socket.
    device.start_emulating(1);
    for i in 0..500u64 {
        device.pointer_motion(-10.0, -10.0);
        device.frame(i);
    }
    device.stop_emulating();
    peck.settle();

    let events = peck.ei.drain_events();
    let start = events
        .iter()
        .position(|e| e.name == "start_emulating")
        .expect("start_emulating");
    let rest = &events[start + 1..];
    assert_eq!(
        rest.len(),
        1001,
        "500 motions, 500 frames and the stop event"
    );
    let mut last_serial = 0;
    for (i, pair) in rest[..1000].chunks(2).enumerate() {
        assert_eq!(
            (pair[0].interface, pair[0].name),
            ("ei_pointer", "motion_relative")
        );
        let mut r = pair[0].reader();
        assert_eq!((r.f32(), r.f32()), (-10.0, -10.0));
        assert_eq!((pair[1].interface, pair[1].name), ("ei_device", "frame"));
        let mut r = pair[1].reader();
        let serial = r.u32();
        assert!(serial > last_serial);
        last_serial = serial;
        assert_eq!(r.u64(), i as u64);
    }
    assert_eq!(rest[1000].name, "stop_emulating");
}

#[test]
fn test_device_ready() {
    let (mut peck, seat, _) = bound_peck(true, true);
    let device = add_pointer(&seat);
    peck.settle();
    // ei_device v3: nothing happens until the client says it is ready.
    peck.assert_no_eis_events();
    let dev_id = device_id(&mut peck);
    peck.ei.send(dev_id, ei_device::request::READY, Body::new());
    peck.settle();
    let ready = peck.next_eis_event(EventType::DeviceReady);
    assert!(ready.device().unwrap() == device);
    device.resume();
    peck.settle();
    peck.ei.skip_to("ei_device", "resumed");
}

#[test]
fn test_device_ready_for_old_clients() {
    // A client that only supports ei_device v2 still gets DEVICE_READY, from the server itself.
    let eis = new_eis();
    eis.set_flag(hyperwm_eis::EisFlag::DeviceReady).unwrap();
    eis.setup_backend_fd().unwrap();
    let fd = eis.backend_fd_add_client().unwrap();
    let mut ei = Ei::new(fd);
    let versions: Vec<(&str, u32)> = FULL_VERSIONS
        .iter()
        .map(|(n, v)| (*n, if *n == "ei_device" { 2 } else { *v }))
        .collect();
    ei.handshake(&eis, true, Some("old"), &versions);
    let mut peck = Peck { eis, ei };
    peck.settle();
    let seat = peck.accept_with_default_seat();
    peck.client_bind_all();
    peck.next_eis_event(EventType::SeatBind);
    let device = add_pointer(&seat);
    peck.settle();
    let ready = peck.next_eis_event(EventType::DeviceReady);
    assert!(ready.device().unwrap() == device);
    device.resume();
    peck.settle();
    peck.ei.drain_events();
}

#[test]
fn test_eis_ping() {
    let (mut peck, seat, _) = bound_peck(true, false);
    peck.eis.log_set_priority(LogPriority::Error);
    while peck.eis.get_event().is_some() {}
    let client = seat.client();

    // A ping without our own ref
    let userdata: Rc<i32> = Rc::new(123);
    {
        let ping = client.new_ping();
        ping.set_user_data(Some(userdata.clone()));
        ping.ping();
    }
    peck.settle();
    let e = peck.next_eis_event(EventType::Pong);
    let pong = e.pong_ping().unwrap();
    let data = pong.user_data().unwrap();
    assert_eq!(*data.downcast_ref::<i32>().unwrap(), 123);
    drop((e, pong, data));
    peck.settle();

    // A ping with our own ref
    let ping = client.new_ping();
    ping.set_user_data(Some(userdata.clone()));
    ping.ping();
    peck.settle();
    let e = peck.next_eis_event(EventType::Pong);
    let pong = e.pong_ping().unwrap();
    assert!(pong == ping);
    assert_eq!(pong.id(), ping.id());
    drop((e, pong, ping));

    // Send two pings, one we keep the ref to, one floating, then disconnect immediately
    let ping = client.new_ping();
    ping.ping();
    {
        let floating = client.new_ping();
        floating.ping();
    }
    client.disconnect();
    peck.settle();
    while let Some(e) = peck.eis.peek_event() {
        if e.event_type() == EventType::Pong {
            break;
        }
        let _ = peck.eis.get_event();
    }
    let e1 = peck.next_eis_event(EventType::Pong);
    assert!(e1.pong_ping().unwrap() == ping);
    let e2 = peck.next_eis_event(EventType::Pong);
    assert!(e2.pong_ping().unwrap() != ping);
}

#[test]
fn test_eis_ping_delayed_pong() {
    let mut peck = Peck::new(true);
    let seat = peck.accept_with_default_seat();
    let client = seat.client();
    peck.client_bind_all();
    peck.next_eis_event(EventType::SeatBind);
    let keyboard = add_keyboard(&seat);
    keyboard.resume();
    peck.settle();
    let dev_id = device_id(&mut peck);
    let kbd_id = {
        let mut id = 0;
        for ev in peck.ei.drain_events() {
            if ev.name == "interface" {
                let mut r = ev.reader();
                let object = r.u64();
                if r.str().as_deref() == Some("ei_keyboard") {
                    id = object;
                }
            }
        }
        id
    };
    assert_ne!(kbd_id, 0);
    peck.ei.start_emulating(dev_id, 1, 1);
    peck.settle();
    peck.next_eis_event(EventType::DeviceStartEmulating);

    peck.ei.auto_pong = false;
    let ping1 = client.new_ping();
    let ping2 = client.new_ping();
    let (id1, id2) = (ping1.id(), ping2.id());
    ping1.ping();
    keyboard.keyboard_send_xkb_modifiers(0x1, 0x2, 0x3, 0x4);
    ping2.ping();
    peck.settle();

    // check events arrive in the right order, without processing them
    let p1 = peck.ei.next_event("ei_connection", "ping");
    let mods = peck.ei.next_event("ei_keyboard", "modifiers");
    let mut r = mods.reader();
    let _serial = r.u32();
    // The wire order is depressed, locked, latched, group.
    assert_eq!((r.u32(), r.u32(), r.u32(), r.u32()), (1, 3, 2, 4));
    let p2 = peck.ei.next_event("ei_connection", "ping");
    let pingpong1 = p1.reader().u64();
    let pingpong2 = p2.reader().u64();

    peck.ei.send(
        pingpong1,
        hyperwm_eis::ei_proto::ei_pingpong::request::DONE,
        Body::new().u64(0),
    );
    // Send the key as if it was processed between the two pings.
    peck.ei.send(
        kbd_id,
        ei_keyboard::request::KEY,
        Body::new().u32(123).u32(1),
    );
    peck.ei.frame(dev_id, 1, 99);
    peck.ei.send(
        pingpong2,
        hyperwm_eis::ei_proto::ei_pingpong::request::DONE,
        Body::new().u64(0),
    );
    peck.settle();

    let pong1 = peck.next_eis_event(EventType::Pong);
    let key = peck.next_eis_event(EventType::KeyboardKey);
    assert_eq!(
        (key.keyboard_key(), key.keyboard_key_is_press()),
        (123, true)
    );
    let frame = peck.next_eis_event(EventType::Frame);
    assert_eq!(frame.time(), 99);
    let pong2 = peck.next_eis_event(EventType::Pong);
    assert_eq!(pong1.pong_ping().unwrap().id(), id1);
    assert_eq!(pong2.pong_ping().unwrap().id(), id2);
}

#[test]
fn test_eis_ping_after_disconnect() {
    let (mut peck, seat, _) = bound_peck(true, false);
    let device = add_pointer(&seat);
    device.resume();
    peck.settle();
    peck.settle();
    while peck.eis.get_event().is_some() {}
    let client = seat.client();

    // Forcibly close the pipe
    peck.ei.close_socket();
    let ping = client.new_ping();
    ping.ping();
    peck.settle();

    peck.next_eis_event(EventType::Pong);
    peck.next_eis_event(EventType::SeatBind);
    peck.next_eis_event(EventType::ClientDisconnect);
}

#[test]
fn eistest_ignore_epipe() {
    let (mut peck, seat, _) = bound_peck(true, false);
    let device = add_pointer(&seat);
    device.resume();
    peck.settle();
    peck.settle();

    // Forcibly close the pipe
    peck.ei.close_socket();

    let log: Rc<RefCell<Vec<(LogPriority, String)>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    peck.eis.log_set_handler(Some(Rc::new(move |p, m| {
        sink.borrow_mut().push((p, m.to_owned()))
    })));
    peck.eis.log_set_priority(LogPriority::Debug);
    // Do something that tries to send a message to the client, doesn't matter what
    device.pause();
    let log = log.borrow();
    assert!(
        !log.iter()
            .any(|(p, m)| *p == LogPriority::Warning && m.contains("Broken pipe"))
    );
    assert!(
        log.iter()
            .any(|(p, m)| *p == LogPriority::Debug && m.contains("Broken pipe"))
    );
    let _ = seat;
}
