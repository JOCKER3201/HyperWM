// Ported from libei 1.6.0 (MIT), the parts of the following that exercise libeis:
//   test/test-ei.c
//   test/test-ei-device.c
//   test/test-ei-seat.c
// See LICENSES/libei-MIT.txt.
//
// PORT: the originals run libei's client against libeis; the client here is the hand-written
// PORT: wire client in `common`. Client-side API checks (ei_* argument validation) are not ported.

mod common;

use common::*;
use hyperwm_eis::ei_proto::{
    ei_button, ei_connection, ei_device, ei_keyboard, ei_pointer, ei_pointer_absolute, ei_scroll,
    ei_text, ei_touchscreen,
};
use hyperwm_eis::{DeviceCapability, EventType, KeymapType};
use std::io::{Read, Seek, SeekFrom, Write};

/// A peck with a resumed device with the given capabilities; the client is `sender`.
struct Rig {
    peck: Peck,
    device: hyperwm_eis::Device,
    dev_id: u64,
    serial: u32,
}

fn rig(sender: bool, caps: &[DeviceCapability]) -> Rig {
    let mut peck = Peck::new(sender);
    let seat = peck.accept_with_default_seat();
    peck.client_bind_all();
    peck.next_eis_event(EventType::SeatBind);
    let device = seat.new_device();
    device.configure_name("test device");
    for c in caps {
        device.configure_capability(*c);
    }
    device.add();
    device.resume();
    peck.settle();
    let dev_id = peck.ei.skip_to("ei_seat", "device").reader().u64();
    let ev = peck.ei.skip_to("ei_device", "resumed");
    let serial = ev.reader().u32();
    peck.ei.drain_events();
    Rig {
        peck,
        device,
        dev_id,
        serial,
    }
}

impl Rig {
    fn start(&mut self, sequence: u32) {
        self.peck
            .ei
            .start_emulating(self.dev_id, self.serial, sequence);
        self.peck.settle();
        self.peck.next_eis_event(EventType::DeviceStartEmulating);
    }

    fn frame(&mut self, time: u64) {
        self.peck.ei.frame(self.dev_id, self.serial, time);
    }

    fn id(&self, interface: &str) -> u64 {
        self.peck.ei.iface_ids[interface]
    }

    /// Settles and returns the next event of the given type, which must be queued first.
    fn expect(&mut self, type_: EventType) -> hyperwm_eis::Event {
        self.peck.next_eis_event(type_)
    }

    fn disconnect_reason(&mut self) -> Option<(u32, String)> {
        self.peck.settle();
        let ev = self
            .peck
            .ei
            .drain_events()
            .into_iter()
            .find(|e| e.name == "disconnected")?;
        let mut r = ev.reader();
        let _serial = r.u32();
        Some((r.u32(), r.str().unwrap_or_default()))
    }
}

#[test]
fn ei_disconnect_after_connect() {
    let mut peck = Peck::new(true);
    let seat = peck.accept_with_default_seat();
    let client = seat.client();
    peck.ei.disconnect();
    peck.settle();
    // The seat is dropped, and the client is gone.
    peck.next_eis_event(EventType::ClientDisconnect);
    client.disconnect();
    peck.assert_no_eis_events();
}

#[test]
fn ei_disconnect_after_bind() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    peck.client_bind_all();
    peck.next_eis_event(EventType::SeatBind);
    peck.ei.disconnect();
    peck.settle();
    let unbind = peck.next_eis_event(EventType::SeatBind);
    assert!(!unbind.seat_has_capability(DeviceCapability::Pointer));
    peck.next_eis_event(EventType::ClientDisconnect);
}

#[test]
fn ei_client_is_sender_and_receiver() {
    let peck = Peck::new(true);
    assert!(
        peck.next_eis_event(EventType::ClientConnect)
            .client()
            .is_sender()
    );
    let peck = Peck::new(false);
    assert!(
        !peck
            .next_eis_event(EventType::ClientConnect)
            .client()
            .is_sender()
    );
}

#[test]
fn ei_invalid_object_ids() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    peck.ei.drain_events();
    // A message to an object the server never created
    peck.ei
        .send(0xdead, ei_device::request::RELEASE, Body::new());
    peck.settle();
    let ev = peck.ei.next_event("ei_connection", "invalid_object");
    let mut r = ev.reader();
    let _serial = r.u32();
    assert_eq!(r.u64(), 0xdead);
    peck.ei.assert_no_events();
}

#[test]
fn ei_sync_roundtrip() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    peck.ei.drain_events();
    let cb = peck.ei.sync();
    peck.settle();
    // The sync event is the server's chance to catch up; the reply goes out when it is dropped.
    let sync = peck.next_eis_event(EventType::Sync);
    peck.settle();
    peck.ei.assert_no_events();
    drop(sync);
    let done = peck.ei.next_event("ei_callback", "done");
    assert_eq!(done.object, cb);
    assert_eq!(done.reader().u64(), 0);
}

#[test]
fn ei_sync_with_invalid_id_disconnects() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    peck.ei.drain_events();
    // Object ids chosen by the client must be nonzero and monotonically increasing.
    peck.ei.send(
        peck.ei.connection_id,
        ei_connection::request::SYNC,
        Body::new().u64(0).u32(1),
    );
    peck.settle();
    let ev = peck
        .ei
        .drain_events()
        .into_iter()
        .find(|e| e.name == "disconnected")
        .expect("disconnected");
    let mut r = ev.reader();
    r.u32();
    assert_eq!(r.u32(), ei_connection::DisconnectReason::PROTOCOL.0);
}

type SendFn = Box<dyn Fn(&Ei)>;

#[test]
fn handshake_errors() {
    let cases: Vec<(&str, SendFn, u32)> = vec![
        // finish without the required interface versions
        (
            "missing versions",
            Box::new(|ei: &Ei| {
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::HANDSHAKE_VERSION,
                    Body::new().u32(1),
                );
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::FINISH,
                    Body::new(),
                );
            }),
            ei_connection::DisconnectReason::PROTOCOL.0,
        ),
        // handshake version zero
        (
            "version zero",
            Box::new(|ei: &Ei| {
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::HANDSHAKE_VERSION,
                    Body::new().u32(0),
                )
            }),
            ei_connection::DisconnectReason::VALUE.0,
        ),
        // a version newer than the server's
        (
            "too new",
            Box::new(|ei: &Ei| {
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::HANDSHAKE_VERSION,
                    Body::new().u32(7),
                )
            }),
            ei_connection::DisconnectReason::PROTOCOL.0,
        ),
        // duplicate handshake version
        (
            "duplicate",
            Box::new(|ei: &Ei| {
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::HANDSHAKE_VERSION,
                    Body::new().u32(1),
                );
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::HANDSHAKE_VERSION,
                    Body::new().u32(1),
                );
            }),
            ei_connection::DisconnectReason::PROTOCOL.0,
        ),
        // a request before the handshake version
        (
            "name first",
            Box::new(|ei: &Ei| {
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::NAME,
                    Body::new().str("x"),
                )
            }),
            ei_connection::DisconnectReason::PROTOCOL.0,
        ),
        // an invalid context type
        (
            "bad context type",
            Box::new(|ei: &Ei| {
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::HANDSHAKE_VERSION,
                    Body::new().u32(1),
                );
                ei.send(
                    0,
                    hyperwm_eis::ei_proto::ei_handshake::request::CONTEXT_TYPE,
                    Body::new().u32(77),
                );
            }),
            ei_connection::DisconnectReason::VALUE.0,
        ),
    ];
    for (label, send, reason) in cases {
        let eis = new_eis();
        eis.setup_backend_fd().unwrap();
        let mut ei = Ei::new(eis.backend_fd_add_client().unwrap());
        ei.read_all();
        send(&ei);
        eis.dispatch();
        // Before the connection exists the client is just dropped: the socket closes.
        ei.read_all();
        assert!(
            ei.closed,
            "{label}: the client should have been disconnected, reason {reason}"
        );
        assert!(
            eis.get_event().is_none(),
            "{label}: no events for an unfinished client"
        );
    }
}

#[test]
fn receiver_context_sending_input_is_a_mode_error() {
    let mut rig = rig(false, &[DeviceCapability::Pointer]);
    // A receiver may not send start_emulating
    rig.peck.ei.start_emulating(rig.dev_id, rig.serial, 1);
    let (reason, _) = rig.disconnect_reason().expect("disconnected");
    assert_eq!(reason, ei_connection::DisconnectReason::MODE.0);
}

#[test]
fn pointer_motion_and_frames() {
    let mut rig = rig(
        true,
        &[
            DeviceCapability::Pointer,
            DeviceCapability::Button,
            DeviceCapability::Scroll,
        ],
    );
    rig.start(5);
    let (ptr, btn, scroll) = (
        rig.id("ei_pointer"),
        rig.id("ei_button"),
        rig.id("ei_scroll"),
    );
    rig.peck.ei.send(
        ptr,
        ei_pointer::request::MOTION_RELATIVE,
        Body::new().f32(1.5).f32(-2.5),
    );
    rig.peck.ei.send(
        btn,
        ei_button::request::BUTTON,
        Body::new().u32(0x110).u32(1),
    );
    // The same button state twice is ignored
    rig.peck.ei.send(
        btn,
        ei_button::request::BUTTON,
        Body::new().u32(0x110).u32(1),
    );
    rig.peck.ei.send(
        scroll,
        ei_scroll::request::SCROLL,
        Body::new().f32(0.0).f32(10.0),
    );
    rig.peck.ei.send(
        scroll,
        ei_scroll::request::SCROLL_DISCRETE,
        Body::new().i32(0).i32(120),
    );
    rig.peck.ei.send(
        scroll,
        ei_scroll::request::SCROLL_STOP,
        Body::new().u32(0).u32(1).u32(0),
    );
    rig.peck.ei.send(
        scroll,
        ei_scroll::request::SCROLL_STOP,
        Body::new().u32(1).u32(0).u32(1),
    );
    rig.frame(4242);
    rig.peck.settle();

    // The events are held back until the frame arrives and then carry its timestamp.
    let motion = rig.expect(EventType::PointerMotion);
    assert_eq!(
        (motion.pointer_dx(), motion.pointer_dy(), motion.time()),
        (1.5, -2.5, 4242)
    );
    let button = rig.expect(EventType::ButtonButton);
    assert_eq!(
        (button.button(), button.button_is_press(), button.time()),
        (0x110, true, 4242)
    );
    let scroll_ev = rig.expect(EventType::ScrollDelta);
    assert_eq!((scroll_ev.scroll_dx(), scroll_ev.scroll_dy()), (0.0, 10.0));
    let discrete = rig.expect(EventType::ScrollDiscrete);
    assert_eq!(
        (discrete.scroll_discrete_dx(), discrete.scroll_discrete_dy()),
        (0, 120)
    );
    let stop = rig.expect(EventType::ScrollStop);
    assert_eq!((stop.scroll_stop_x(), stop.scroll_stop_y()), (false, true));
    let cancel = rig.expect(EventType::ScrollCancel);
    assert_eq!(
        (cancel.scroll_stop_x(), cancel.scroll_stop_y()),
        (true, false)
    );
    let frame = rig.expect(EventType::Frame);
    assert_eq!(frame.time(), 4242);
    rig.peck.assert_no_eis_events();
}

#[test]
fn no_empty_frames() {
    let mut rig = rig(true, &[DeviceCapability::Pointer]);
    rig.start(1);
    rig.frame(1);
    rig.frame(2);
    rig.peck.settle();
    rig.peck.assert_no_eis_events();
}

#[test]
fn unframed_events_are_flushed_by_the_next_non_input_event() {
    let mut rig = rig(true, &[DeviceCapability::Pointer]);
    rig.start(1);
    let ptr = rig.id("ei_pointer");
    rig.peck.ei.send(
        ptr,
        ei_pointer::request::MOTION_RELATIVE,
        Body::new().f32(1.0).f32(1.0),
    );
    rig.peck.ei.stop_emulating(rig.dev_id, rig.serial);
    rig.peck.settle();
    rig.expect(EventType::PointerMotion);
    rig.expect(EventType::Frame);
    rig.expect(EventType::DeviceStopEmulating);
}

#[test]
fn pointer_absolute_respects_regions() {
    let mut peck = Peck::new(true);
    let seat = peck.accept_with_default_seat();
    peck.client_bind_all();
    peck.next_eis_event(EventType::SeatBind);
    let device = seat.new_device();
    device.configure_capability(DeviceCapability::PointerAbsolute);
    for x in [0, 1000] {
        let r = device.new_region().unwrap();
        r.set_offset(x, 0);
        r.set_size(100, 100);
        r.set_mapping_id(&format!("region-{x}"));
        r.add();
    }
    device.add();
    device.resume();
    peck.settle();
    let dev_id = peck.ei.skip_to("ei_seat", "device").reader().u64();
    let events = peck.ei.drain_events();
    let regions: Vec<_> = events.iter().filter(|e| e.name == "region").collect();
    assert_eq!(regions.len(), 2);
    let ids: Vec<_> = events
        .iter()
        .filter(|e| e.name == "region_mapping_id")
        .map(|e| e.reader().str().unwrap())
        .collect();
    assert_eq!(ids, ["region-0", "region-1000"]);
    let abs = peck.ei.iface_ids["ei_pointer_absolute"];
    let serial = events
        .iter()
        .find(|e| e.name == "resumed")
        .unwrap()
        .reader()
        .u32();
    peck.ei.start_emulating(dev_id, serial, 1);
    peck.ei.send(
        abs,
        ei_pointer_absolute::request::MOTION_ABSOLUTE,
        Body::new().f32(50.0).f32(50.0),
    );
    peck.ei.send(
        abs,
        ei_pointer_absolute::request::MOTION_ABSOLUTE,
        Body::new().f32(500.0).f32(50.0),
    );
    peck.ei.send(
        abs,
        ei_pointer_absolute::request::MOTION_ABSOLUTE,
        Body::new().f32(1050.0).f32(99.0),
    );
    peck.ei.frame(dev_id, serial, 7);
    peck.settle();
    peck.next_eis_event(EventType::DeviceStartEmulating);
    let a = peck.next_eis_event(EventType::PointerMotionAbsolute);
    assert_eq!(
        (a.pointer_absolute_x(), a.pointer_absolute_y()),
        (50.0, 50.0)
    );
    let b = peck.next_eis_event(EventType::PointerMotionAbsolute);
    assert_eq!(
        (b.pointer_absolute_x(), b.pointer_absolute_y()),
        (1050.0, 99.0)
    );
    peck.next_eis_event(EventType::Frame);
    peck.assert_no_eis_events();
}

#[test]
fn keyboard_keymap_and_keys() {
    let mut peck = Peck::new(true);
    let seat = peck.accept_with_default_seat();
    peck.client_bind_all();
    peck.next_eis_event(EventType::SeatBind);

    let keymap_text = b"xkb_keymap { };\n\0";
    let mut file = std::fs::File::from(
        rustix::fs::memfd_create("keymap", rustix::fs::MemfdFlags::CLOEXEC).unwrap(),
    );
    file.write_all(keymap_text).unwrap();

    let device = seat.new_device();
    device.configure_capability(DeviceCapability::Keyboard);
    // Invalid keymaps are refused
    assert!(device.new_keymap(KeymapType::Xkb, &file, 0).is_none());
    let keymap = device
        .new_keymap(KeymapType::Xkb, &file, keymap_text.len())
        .unwrap();
    assert_eq!(keymap.size(), keymap_text.len());
    assert!(device.keyboard_keymap().is_none());
    keymap.add();
    assert!(device.keyboard_keymap().is_some());
    device.add();
    device.resume();
    peck.settle();

    let dev_id = peck.ei.skip_to("ei_seat", "device").reader().u64();
    let km_ev = peck.ei.skip_to("ei_keyboard", "keymap");
    let mut r = km_ev.reader();
    assert_eq!(r.u32(), 1);
    assert_eq!(r.u32() as usize, keymap_text.len());
    let fd = peck.ei.take_fd();
    let mut received = std::fs::File::from(fd);
    received.seek(SeekFrom::Start(0)).unwrap();
    let mut s = Vec::new();
    received.read_to_end(&mut s).unwrap();
    assert_eq!(s, keymap_text);
    let events = peck.ei.drain_events();
    let serial = events
        .iter()
        .find(|e| e.name == "resumed")
        .unwrap()
        .reader()
        .u32();

    // Keys: pressing twice is filtered, key codes above KEY_MAX are a protocol error.
    let kbd = peck.ei.iface_ids["ei_keyboard"];
    peck.ei.start_emulating(dev_id, serial, 1);
    peck.ei
        .send(kbd, ei_keyboard::request::KEY, Body::new().u32(30).u32(1));
    peck.ei
        .send(kbd, ei_keyboard::request::KEY, Body::new().u32(30).u32(1));
    peck.ei
        .send(kbd, ei_keyboard::request::KEY, Body::new().u32(30).u32(0));
    peck.ei.frame(dev_id, serial, 11);
    peck.settle();
    peck.next_eis_event(EventType::DeviceStartEmulating);
    let press = peck.next_eis_event(EventType::KeyboardKey);
    assert_eq!(
        (
            press.keyboard_key(),
            press.keyboard_key_is_press(),
            press.time()
        ),
        (30, true, 11)
    );
    let release = peck.next_eis_event(EventType::KeyboardKey);
    assert_eq!(
        (release.keyboard_key(), release.keyboard_key_is_press()),
        (30, false)
    );
    peck.next_eis_event(EventType::Frame);
    peck.assert_no_eis_events();

    peck.ei.send(
        kbd,
        ei_keyboard::request::KEY,
        Body::new().u32(0x300).u32(1),
    );
    peck.settle();
    let ev = peck
        .ei
        .drain_events()
        .into_iter()
        .find(|e| e.name == "disconnected")
        .expect("disconnected");
    let mut r = ev.reader();
    r.u32();
    assert_eq!(r.u32(), ei_connection::DisconnectReason::PROTOCOL.0);
}

#[test]
fn keyboard_modifiers_are_sent_in_wire_order() {
    let mut rig = rig(true, &[DeviceCapability::Keyboard]);
    rig.device.keyboard_send_xkb_modifiers(1, 2, 3, 4);
    rig.peck.settle();
    let ev = rig.peck.ei.next_event("ei_keyboard", "modifiers");
    let mut r = ev.reader();
    let _serial = r.u32();
    assert_eq!((r.u32(), r.u32(), r.u32(), r.u32()), (1, 3, 2, 4));
}

#[test]
fn touch_down_motion_up_and_cancel() {
    let mut rig = rig(true, &[DeviceCapability::Touch]);
    rig.start(1);
    let ts = rig.id("ei_touchscreen");
    rig.peck.ei.send(
        ts,
        ei_touchscreen::request::DOWN,
        Body::new().u32(1).f32(10.0).f32(20.0),
    );
    // A duplicated touch id is a protocol error, tested below on its own connection.
    rig.peck.ei.send(
        ts,
        ei_touchscreen::request::MOTION,
        Body::new().u32(1).f32(11.0).f32(21.0),
    );
    // Motion for an unknown touch is ignored
    rig.peck.ei.send(
        ts,
        ei_touchscreen::request::MOTION,
        Body::new().u32(9).f32(11.0).f32(21.0),
    );
    rig.peck.ei.send(
        ts,
        ei_touchscreen::request::DOWN,
        Body::new().u32(2).f32(30.0).f32(40.0),
    );
    rig.peck
        .ei
        .send(ts, ei_touchscreen::request::UP, Body::new().u32(1));
    rig.peck
        .ei
        .send(ts, ei_touchscreen::request::CANCEL, Body::new().u32(2));
    // Up for an unknown touch while emulating is a state error only when not emulating: ignored here
    rig.frame(5);
    rig.peck.settle();

    let down = rig.expect(EventType::TouchDown);
    assert_eq!(
        (down.touch_id(), down.touch_x(), down.touch_y()),
        (1, 10.0, 20.0)
    );
    let motion = rig.expect(EventType::TouchMotion);
    assert_eq!(
        (motion.touch_id(), motion.touch_x(), motion.touch_y()),
        (1, 11.0, 21.0)
    );
    let down2 = rig.expect(EventType::TouchDown);
    assert_eq!(down2.touch_id(), 2);
    let up = rig.expect(EventType::TouchUp);
    assert_eq!((up.touch_id(), up.touch_is_cancel()), (1, false));
    let cancel = rig.expect(EventType::TouchUp);
    assert_eq!((cancel.touch_id(), cancel.touch_is_cancel()), (2, true));
    rig.expect(EventType::Frame);

    rig.peck.ei.send(
        ts,
        ei_touchscreen::request::DOWN,
        Body::new().u32(7).f32(1.0).f32(1.0),
    );
    rig.peck.ei.send(
        ts,
        ei_touchscreen::request::DOWN,
        Body::new().u32(7).f32(1.0).f32(1.0),
    );
    let (reason, why) = rig
        .disconnect_reason()
        .expect("duplicate touch id disconnects");
    assert_eq!(reason, ei_connection::DisconnectReason::PROTOCOL.0);
    assert!(why.contains("duplicated touch ID"), "{why}");
}

#[test]
fn text_requests() {
    let mut peck = Peck::new(true);
    let e = peck.next_eis_event(EventType::ClientConnect);
    let client = e.client();
    client.connect();
    let seat = client.new_seat("text seat");
    seat.configure_capability(DeviceCapability::Text);
    seat.add();
    peck.settle();
    let seat_id = peck.ei.next_event("ei_connection", "seat").reader().u64();
    let names = peck.ei.drain_events();
    assert_eq!(names.iter().filter(|e| e.name == "capability").count(), 1);
    peck.ei.seat_bind(seat_id, &[DeviceCapability::Text]);
    peck.settle();
    peck.next_eis_event(EventType::SeatBind);
    let device = seat.new_device();
    device.configure_capability(DeviceCapability::Text);
    device.add();
    device.resume();
    peck.settle();
    let dev_id = peck.ei.skip_to("ei_seat", "device").reader().u64();
    let serial = peck.ei.skip_to("ei_device", "resumed").reader().u32();
    let text = peck.ei.iface_ids["ei_text"];
    peck.ei.start_emulating(dev_id, serial, 1);
    peck.ei
        .send(text, ei_text::request::KEYSYM, Body::new().u32(0x61).u32(1));
    peck.ei
        .send(text, ei_text::request::UTF8, Body::new().str("h\u{e9}llo"));
    peck.ei.frame(dev_id, serial, 3);
    peck.settle();
    peck.next_eis_event(EventType::DeviceStartEmulating);
    let keysym = peck.next_eis_event(EventType::TextKeysym);
    assert_eq!(
        (keysym.text_keysym(), keysym.text_keysym_is_press()),
        (0x61, true)
    );
    let utf8 = peck.next_eis_event(EventType::TextUtf8);
    assert_eq!(utf8.text_utf8().as_deref(), Some("h\u{e9}llo"));
    peck.next_eis_event(EventType::Frame);

    // The server can send text-capable devices' events too: an empty utf8 string is invalid.
    peck.ei
        .send(text, ei_text::request::UTF8, Body::new().str(""));
    peck.settle();
    assert!(
        peck.ei
            .drain_events()
            .iter()
            .any(|e| e.name == "disconnected")
    );
    let _ = ei_device::NAME;
}

#[test]
fn protocol_violations_disconnect() {
    // A zero-length message header
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    peck.ei.drain_events();
    let mut msg = Vec::new();
    msg.extend_from_slice(&peck.ei.connection_id.to_ne_bytes());
    msg.extend_from_slice(&4u32.to_ne_bytes());
    msg.extend_from_slice(&0u32.to_ne_bytes());
    peck.ei.send_raw(&msg, &[]);
    peck.settle();
    let ev = peck
        .ei
        .drain_events()
        .into_iter()
        .find(|e| e.name == "disconnected")
        .expect("disconnected");
    let mut r = ev.reader();
    r.u32();
    assert_eq!(r.u32(), ei_connection::DisconnectReason::PROTOCOL.0);
    assert!(r.str().unwrap().contains("invalid message length"));

    // An opcode the interface does not have
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    peck.ei.drain_events();
    peck.ei.send(peck.ei.connection_id, 99, Body::new());
    peck.settle();
    let ev = peck
        .ei
        .drain_events()
        .into_iter()
        .find(|e| e.name == "disconnected")
        .expect("disconnected");
    let mut r = ev.reader();
    r.u32();
    assert_eq!(r.u32(), ei_connection::DisconnectReason::PROTOCOL.0);
}

#[test]
fn messages_split_over_several_reads_are_reassembled() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    peck.ei.drain_events();
    let id = peck.ei.new_id();
    let mut msg = Vec::new();
    let body = Body::new().u64(id).u32(1);
    msg.extend_from_slice(&peck.ei.connection_id.to_ne_bytes());
    msg.extend_from_slice(&((16 + body.data.len()) as u32).to_ne_bytes());
    msg.extend_from_slice(&ei_connection::request::SYNC.to_ne_bytes());
    msg.extend_from_slice(&body.data);
    for chunk in msg.chunks(5) {
        peck.ei.send_raw(chunk, &[]);
        peck.eis.dispatch();
    }
    peck.settle();
    drop(peck.next_eis_event(EventType::Sync));
}

#[test]
fn seat_release_removes_the_seat() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    let seat = peck.ei.next_event("ei_connection", "seat").reader().u64();
    peck.ei.send(
        seat,
        hyperwm_eis::ei_proto::ei_seat::request::RELEASE,
        Body::new(),
    );
    peck.settle();
    let ev = peck.ei.skip_to("ei_seat", "destroyed");
    assert_eq!(ev.object, seat);
}

#[test]
fn device_release_is_reported_as_closed() {
    let mut rig = rig(true, &[DeviceCapability::Pointer]);
    rig.peck
        .ei
        .send(rig.dev_id, ei_device::request::RELEASE, Body::new());
    rig.peck.settle();
    let closed = rig.expect(EventType::DeviceClosed);
    assert!(closed.device().unwrap() == rig.device);
    rig.device.remove();
    rig.peck.settle();
    let ev = rig.peck.ei.skip_to("ei_device", "destroyed");
    assert_eq!(ev.object, rig.dev_id);
}

#[test]
fn seat_request_device() {
    let mut peck = Peck::new(true);
    peck.accept_with_default_seat();
    let seat = peck.ei.next_event("ei_connection", "seat").reader().u64();
    peck.ei.send(
        seat,
        hyperwm_eis::ei_proto::ei_seat::request::REQUEST_DEVICE,
        Body::new().u64(1u64 << hyperwm_eis::ei_proto::ei_keyboard::INDEX),
    );
    peck.settle();
    let req = peck.next_eis_event(EventType::SeatDeviceRequested);
    assert!(req.seat_has_capability(DeviceCapability::Keyboard));
    assert!(!req.seat_has_capability(DeviceCapability::Pointer));
    // A request with no capabilities is invalid
    peck.ei.send(
        seat,
        hyperwm_eis::ei_proto::ei_seat::request::REQUEST_DEVICE,
        Body::new().u64(0),
    );
    peck.settle();
    assert!(
        peck.ei
            .drain_events()
            .iter()
            .any(|e| e.name == "disconnected")
    );
}

#[test]
fn physical_devices_report_dimensions() {
    let mut peck = Peck::new(true);
    let seat = peck.accept_with_default_seat();
    peck.client_bind_all();
    peck.next_eis_event(EventType::SeatBind);
    let device = seat.new_device();
    device.configure_type(hyperwm_eis::DeviceType::Physical);
    device.configure_size(300, 200);
    device.configure_capability(DeviceCapability::Pointer);
    assert!(device.new_region().is_none());
    device.add();
    peck.settle();
    let dims = peck.ei.skip_to("ei_device", "dimensions");
    let mut r = dims.reader();
    assert_eq!((r.u32(), r.u32()), (300, 200));
    assert_eq!(device.width(), 300);
    assert_eq!(device.height(), 200);
    assert_eq!(device.name(), "unnamed device");
}
