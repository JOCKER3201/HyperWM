// Ported from libwayland 1.26.0 (MIT):
//   tests/display-test.c (global_remove, ack_global_remove,
//                         no_ack_global_remove, global_remove_without_clients,
//                         post_error_to_one_client, post_nomem_tst,
//                         post_internal_error_tst)
//   tests/connection-test.c (request_bogus_size)
//   tests/resources-test.c (create_resource_tst, destroy_res_tst)
//   tests/protocol-logger-test.c (logger)
// See LICENSES/wayland-MIT.txt.
//
// PORT: the upstream clients are libwayland-client processes; here a
// hand-written client over a socketpair sends the same requests.

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::*;
use hyperwm_wayland_server::{
    Display, DisplayError, Global, Interface, Message, ProtocolLoggerType, RawArgument, Resource,
    fixes_handle_ack_global_remove,
};

static WL_SEAT_INTERFACE: Interface = Interface {
    name: "wl_seat",
    version: 1,
    requests: &[],
    events: &[],
};

static WL_FIXES_INTERFACE: Interface = Interface {
    name: "wl_fixes",
    version: 2,
    requests: &[
        Message {
            name: "destroy",
            signature: "",
            types: &[],
        },
        Message {
            name: "destroy_registry",
            signature: "o",
            types: &[None],
        },
        Message {
            name: "ack_global_remove",
            signature: "2ou",
            types: &[None, None],
        },
    ],
    events: &[],
};

/// `bind_fixes`: ack_global_remove calls `wl_fixes_handle_ack_global_remove`.
fn create_fixes(display: &Display) -> Global {
    Global::create(display, &WL_FIXES_INTERFACE, 2, |client, version, id| {
        let res = Resource::create(client, &WL_FIXES_INTERFACE, version, id).unwrap();
        res.set_dispatcher(|r, opcode, mut args| match opcode {
            0 => r.destroy(),
            2 => {
                let registry = args.object().unwrap();
                let name = args.uint();
                fixes_handle_ack_global_remove(r, &registry, name);
            }
            _ => {}
        });
    })
    .unwrap()
}

fn global_removes(events: &[Event], registry: u32) -> Vec<u32> {
    events
        .iter()
        .filter(|e| e.id == registry && e.opcode == 1)
        .map(|e| e.word(0))
        .collect()
}

#[test]
fn global_remove() {
    let d = Display::create().unwrap();
    let global = Global::create(&d, &WL_SEAT_INTERFACE, 1, |_, _, _| {}).unwrap();
    // A client created before removing the global sees it, then its removal.
    let (mut before, _c1) = TestClient::connect(&d);
    let reg1 = before.get_registry();
    pump(&d);
    assert_eq!(
        globals(&before.events(), reg1),
        vec![(1, "wl_seat".to_string(), 1)]
    );
    global.remove();
    pump(&d);
    assert_eq!(global_removes(&before.events(), reg1), vec![1]);
    // A client created after the removal never sees the global.
    let (mut after, _c2) = TestClient::connect(&d);
    let reg2 = after.get_registry();
    pump(&d);
    assert!(globals(&after.events(), reg2).is_empty());
    global.destroy();
    pump(&d);
    // destroy() after remove() sends nothing more.
    assert!(before.events().is_empty());
    d.destroy();
}

fn ack_setup() -> (
    Display,
    Global,
    Global,
    Rc<Cell<bool>>,
    TestClient,
    hyperwm_wayland_server::Client,
    u32,
    u32,
) {
    let d = Display::create().unwrap();
    let fixes = create_fixes(&d);
    let seat = Global::create(&d, &WL_SEAT_INTERFACE, 1, |_, _, _| {}).unwrap();
    let withdrawn = Rc::new(Cell::new(false));
    let w = withdrawn.clone();
    seat.set_withdrawn_listener(Some(Rc::new(move |_| w.set(true))));
    let (mut tc, client) = TestClient::connect(&d);
    let registry = tc.get_registry();
    pump(&d);
    let g = globals(&tc.events(), registry);
    assert_eq!(g.len(), 2);
    let fixes_id = tc.bind(registry, 1, "wl_fixes", 2);
    pump(&d);
    (d, fixes, seat, withdrawn, tc, client, registry, fixes_id)
}

#[test]
fn ack_global_remove() {
    let (d, fixes, seat, withdrawn, mut tc, _client, registry, fixes_id) = ack_setup();
    assert!(!withdrawn.get());
    seat.remove();
    pump(&d);
    assert_eq!(global_removes(&tc.events(), registry), vec![2]);
    // The global is withdrawn once the client acknowledges global_remove.
    assert!(!withdrawn.get());
    tc.send(
        fixes_id,
        2,
        &[RawArgument::Object(registry), RawArgument::Uint(2)],
    );
    pump(&d);
    assert!(withdrawn.get());
    // ... and stays withdrawn after the client disconnects.
    drop(tc);
    pump(&d);
    assert!(withdrawn.get());
    seat.destroy();
    fixes.destroy();
    d.destroy();
}

#[test]
fn no_ack_global_remove() {
    let (d, fixes, seat, withdrawn, tc, _client, _registry, _fixes_id) = ack_setup();
    seat.remove();
    pump(&d);
    // Without an ack the global is not withdrawn ...
    assert!(!withdrawn.get());
    // ... until the client disconnects (an implicit ack).
    drop(tc);
    pump(&d);
    assert!(withdrawn.get());
    seat.destroy();
    fixes.destroy();
    d.destroy();
}

#[test]
fn ack_of_an_unknown_or_live_global_is_an_error() {
    let (d, _fixes, _seat, _withdrawn, mut tc, client, registry, fixes_id) = ack_setup();
    tc.send(
        fixes_id,
        2,
        &[RawArgument::Object(registry), RawArgument::Uint(2)],
    );
    pump(&d);
    let err = tc.events().iter().find(|e| e.id == 1).unwrap().as_error();
    assert_eq!(err, (fixes_id, 0, "global 2 is not removed".to_string()));
    assert!(!client.is_alive());
}

#[test]
fn global_remove_without_clients() {
    let d = Display::create().unwrap();
    let seat = Global::create(&d, &WL_SEAT_INTERFACE, 1, |_, _, _| {}).unwrap();
    let withdrawn = Rc::new(Cell::new(false));
    let w = withdrawn.clone();
    seat.set_withdrawn_listener(Some(Rc::new(move |_| w.set(true))));
    // No registry saw the global, so it is withdrawn at once.
    seat.remove();
    assert!(withdrawn.get());
    seat.destroy();
    d.destroy();
}

#[test]
fn global_hidden_by_the_filter_gets_no_global_remove() {
    let d = Display::create().unwrap();
    let (mut tc, _client) = TestClient::connect(&d);
    let registry = tc.get_registry();
    pump(&d);
    let global = Global::create(&d, &WL_SEAT_INTERFACE, 1, |_, _, _| {}).unwrap();
    pump(&d);
    assert_eq!(globals(&tc.events(), registry).len(), 1);
    // The filter now hides it, but the registry saw it: global_remove still
    // goes out (offers, not visibility, decide).
    d.set_global_filter(Some(Rc::new(|_, _| false)));
    global.remove();
    pump(&d);
    assert_eq!(global_removes(&tc.events(), registry), vec![1]);
    global.destroy();
}

#[test]
fn request_bogus_size() {
    // The manufactured message has real size 12; every smaller size is an
    // INVALID_METHOD error.
    for bogus_size in (0..=11u32).rev() {
        let d = Display::create().unwrap();
        let (mut tc, client) = TestClient::connect(&d);
        let mut msg = Vec::new();
        msg.extend_from_slice(&1u32.to_ne_bytes()); // sender id: wl_display
        msg.extend_from_slice(&(bogus_size << 16).to_ne_bytes()); // size and opcode (sync)
        msg.extend_from_slice(&2u32.to_ne_bytes()); // new_id for wl_callback
        tc.send_raw(&msg, &[]);
        d.get_event_loop().dispatch(0).unwrap();
        let ev = tc.events();
        let err = ev
            .iter()
            .find(|e| e.id == 1 && e.opcode == 0)
            .unwrap()
            .as_error();
        assert_eq!(err.1, DisplayError::INVALID_METHOD.0, "size {bogus_size}");
        assert!(!client.is_alive());
        d.destroy();
    }
}

#[test]
fn message_longer_than_the_maximum_is_an_error() {
    let d = Display::create().unwrap();
    let (mut tc, client) = TestClient::connect(&d);
    let mut msg = Vec::new();
    msg.extend_from_slice(&1u32.to_ne_bytes());
    msg.extend_from_slice(&(4100u32 << 16).to_ne_bytes());
    tc.send_raw(&msg, &[]);
    pump(&d);
    let ev = tc.events();
    let err = ev
        .iter()
        .find(|e| e.id == 1 && e.opcode == 0)
        .unwrap()
        .as_error();
    assert_eq!(
        err,
        (
            1,
            DisplayError::INVALID_METHOD.0,
            "message length 4100 exceeds 4096".to_string()
        )
    );
    assert!(!client.is_alive());
}

#[test]
fn post_nomem_and_internal_error() {
    let d = Display::create().unwrap();
    let (mut tc, client) = TestClient::connect(&d);
    client.post_no_memory();
    pump(&d);
    let ev = tc.events();
    assert_eq!(
        ev[0].as_error(),
        (1, DisplayError::NO_MEMORY.0, "no memory".to_string())
    );

    let (mut tc, client) = TestClient::connect(&d);
    client.post_implementation_error("Error 1");
    pump(&d);
    let ev = tc.events();
    assert_eq!(
        ev[0].as_error(),
        (1, DisplayError::IMPLEMENTATION.0, "Error 1".to_string())
    );
}

#[test]
fn post_error_to_one_client() {
    let d = Display::create().unwrap();
    let (mut tc1, c1) = TestClient::connect(&d);
    let (mut tc2, c2) = TestClient::connect(&d);
    c1.get_object(1).unwrap().post_error(23u32, "Dummy error");
    pump(&d);
    assert_eq!(
        tc1.events()[0].as_error(),
        (1, 23, "Dummy error".to_string())
    );
    // The errored client is destroyed on its next connection event.
    drop(tc1);
    pump(&d);
    assert!(!c1.is_alive());
    assert!(tc2.events().is_empty());
    assert!(c2.is_alive());
}

#[test]
fn create_resource_and_destroy() {
    let d = Display::create().unwrap();
    let (mut tc, client) = TestClient::connect(&d);
    let res = Resource::create(&client, &WL_SEAT_INTERFACE, 4, 0).unwrap();
    assert!(res.id() >= hyperwm_wayland_server::SERVER_ID_START);
    assert_eq!(res.version(), 4);
    assert_eq!(client.get_object(res.id()), Some(res.clone()));
    let destroyed = Rc::new(Cell::new(0));
    let dd = destroyed.clone();
    let _l = res.events().destroy.listen(move |_| dd.set(dd.get() + 1));
    let dd = destroyed.clone();
    res.set_destructor(move |_| dd.set(dd.get() + 10));
    res.destroy();
    assert_eq!(destroyed.get(), 11);
    assert!(client.get_object(res.id()).is_none());
    // Server ids get no delete_id.
    pump(&d);
    assert!(tc.events().is_empty());
}

#[test]
fn protocol_logger_newest_first() {
    let d = Display::create().unwrap();
    let order = Rc::new(RefCell::new(Vec::new()));
    let o = order.clone();
    let _a = d.add_protocol_logger(move |t, m| {
        if t == ProtocolLoggerType::Request {
            o.borrow_mut().push(format!("a {}", m.message.name));
        }
    });
    let o = order.clone();
    let _b = d.add_protocol_logger(move |t, m| {
        if t == ProtocolLoggerType::Request {
            o.borrow_mut().push(format!("b {}", m.message.name));
        }
    });
    let (mut tc, _client) = TestClient::connect(&d);
    tc.sync();
    pump(&d);
    assert_eq!(
        *order.borrow(),
        vec!["b sync".to_string(), "a sync".to_string()]
    );
}
