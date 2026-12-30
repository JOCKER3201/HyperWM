// HyperWM test: the core dispatch tests required by
// docs/API.md, section 10, run over a socketpair with a hand-written client.

mod common;

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;

use common::*;
use hyperwm_utils::memory::{Sp, Wp, make_shared};
use hyperwm_wayland_server::wrapper::WrapperBase;
use hyperwm_wayland_server::{
    Argument, Client, Display, DisplayError, Fixed, Global, IterResult, ProtocolLoggerType,
    RawArgument, Resource,
};

const INVALID_OBJECT: u32 = 0;
const INVALID_METHOD: u32 = 1;

struct Setup {
    display: Display,
    comp: Rc<TestCompositor>,
    global: Global,
}

fn install_surface(comp: &Rc<TestCompositor>, client: &Client, version: u32, id: u32) {
    let surf = WlSurface::new(client, version, id);
    let c = comp.clone();
    surf.set_destroy(move |s| {
        c.log.push("destroy-begin".to_string());
        c.surfaces.erase_if(|o| o.resource.points_to(s));
        c.log
            .push(format!("destroy-end resource={}", s.resource().is_some()));
    });
    surf.set_fail(|s, code| s.error(code, "requested failure"));
    let c = comp.clone();
    surf.set_set_title(move |_, t| c.log.push(format!("title {t}")));
    let c = comp.clone();
    surf.set_put_array(move |_, a, f| c.log.push(format!("array {a:?} {}", f.to_f64())));
    let c = comp.clone();
    surf.set_on_destroy(move |s| {
        c.log
            .push(format!("on_destroy resource={}", s.resource().is_some()))
    });
    comp.surfaces
        .push(make_shared(SurfaceOwner { resource: surf }));
}

fn setup() -> Setup {
    let display = Display::create().unwrap();
    let comp = Rc::new(TestCompositor::default());
    let c = comp.clone();
    let global = Global::create(
        &display,
        &WL_COMPOSITOR_INTERFACE,
        6,
        move |client, version, id| {
            let res = Resource::create(client, &WL_COMPOSITOR_INTERFACE, version, id).unwrap();
            let c = c.clone();
            res.set_dispatcher(move |r, opcode, mut args| {
                if opcode == 0 {
                    let id = args.new_id();
                    install_surface(&c, &r.client().unwrap(), r.version(), id);
                }
            });
        },
    )
    .unwrap();
    Setup {
        display,
        comp,
        global,
    }
}

/// Binds the compositor and creates one surface; returns (registry, compositor, surface).
fn bind_surface(s: &Setup, tc: &mut TestClient, version: u32) -> (u32, u32, u32) {
    let registry = tc.get_registry();
    pump(&s.display);
    let globals = globals(&tc.events(), registry);
    let (name, iface, _) = globals
        .iter()
        .find(|g| g.1 == "wl_compositor")
        .unwrap()
        .clone();
    let compositor = tc.bind(registry, name, &iface, version);
    let surface = tc.new_id();
    tc.send(compositor, 0, &[RawArgument::NewId(surface)]);
    pump(&s.display);
    (registry, compositor, surface)
}

fn expect_error(s: &Setup, tc: &mut TestClient, client: &Client) -> (u32, u32, String) {
    pump(&s.display);
    let events = tc.events();
    let err = events
        .iter()
        .find(|e| e.id == 1 && e.opcode == 0)
        .unwrap_or_else(|| panic!("no error event in {events:?}"))
        .as_error();
    assert!(!client.is_alive(), "an errored client must be destroyed");
    assert!(tc.is_closed());
    err
}

#[test]
fn registry_lists_globals_and_bind_creates_resource() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let registry = tc.get_registry();
    pump(&s.display);
    let g = globals(&tc.events(), registry);
    assert_eq!(g, vec![(1, "wl_compositor".to_string(), 6)]);
    let compositor = tc.bind(registry, 1, "wl_compositor", 3);
    pump(&s.display);
    let res = client.get_object(compositor).unwrap();
    assert_eq!(res.class(), "wl_compositor");
    assert_eq!(res.version(), 3);
    assert!(res.instance_of(&WL_COMPOSITOR_INTERFACE));
    assert_eq!(s.global.get_name(&client), 1);

    // A global created later is announced to the existing registry.
    let later = Global::create(&s.display, &WL_SURFACE_INTERFACE, 2, |_, _, _| {}).unwrap();
    pump(&s.display);
    assert_eq!(
        globals(&tc.events(), registry),
        vec![(2, "wl_surface".to_string(), 2)]
    );
    later.destroy();
    pump(&s.display);
    let ev = tc.events();
    assert_eq!(ev.len(), 1);
    assert_eq!((ev[0].id, ev[0].opcode, ev[0].word(0)), (registry, 1, 2));
}

#[test]
fn sync_returns_done_with_serial() {
    let s = setup();
    let (mut tc, _client) = TestClient::connect(&s.display);
    s.display.next_serial();
    let serial = s.display.next_serial();
    let cb = tc.sync();
    pump(&s.display);
    let ev = tc.events();
    assert_eq!(ev.len(), 2, "{ev:?}");
    assert_eq!((ev[0].id, ev[0].opcode, ev[0].word(0)), (cb, 0, serial));
    // delete_id for the callback, queued before done is flushed.
    assert_eq!((ev[1].id, ev[1].opcode, ev[1].word(0)), (1, 1, cb));
    // The id is free again.
    let again = cb;
    tc.send(1, 0, &[RawArgument::NewId(again)]);
    pump(&s.display);
    assert_eq!(tc.events()[0].id, again);
}

#[test]
fn request_dispatched_through_wrapper() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    tc.send(surface, 2, &[RawArgument::Str(Some("hello".into()))]);
    tc.send(
        surface,
        7,
        &[
            RawArgument::Array(vec![1, 2, 3]),
            RawArgument::Fixed(Fixed::from_f64(-2.5)),
        ],
    );
    pump(&s.display);
    assert_eq!(
        *s.comp.log.borrow(),
        vec!["title hello", "array [1, 2, 3] -2.5"]
    );
    let res = client.get_object(surface).unwrap();
    let w = WlSurface::from_resource(&res);
    assert!(w.valid());
    assert_eq!(w.version(), 6);
    assert_eq!(w.client(), client);
    // fromResource on a resource of another interface is null.
    assert!(WlSurface::from_resource(&client.get_object(1).unwrap()).is_null());
    // Events go out through the wrapper.
    w.send_enter(&w);
    pump(&s.display);
    let ev = tc.events();
    assert_eq!(
        (ev[0].id, ev[0].opcode, ev[0].word(0)),
        (surface, 0, surface)
    );
}

#[test]
fn protocol_error_from_handler() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    tc.send(surface, 6, &[RawArgument::Uint(7)]);
    let (obj, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!((obj, code, msg.as_str()), (surface, 7, "requested failure"));
    // The disconnect fired on_destroy_called for the surface.
    assert!(
        s.comp
            .log
            .borrow()
            .contains(&"on_destroy resource=false".to_string())
    );
}

#[test]
fn destroy_request_erases_its_own_owner() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    let wrapper: Wp<WlSurface> = s.comp.surfaces.at(0).resource.downgrade();
    tc.send(surface, 0, &[]);
    tc.sync();
    pump(&s.display);
    assert_eq!(
        *s.comp.log.borrow(),
        vec!["destroy-begin", "destroy-end resource=true"],
        "the wrapper must outlive its handler"
    );
    assert!(
        !wrapper.valid(),
        "the wrapper is destroyed after the handler"
    );
    assert!(client.get_object(surface).is_none());
    let ev = tc.events();
    assert!(
        ev.iter()
            .any(|e| e.id == 1 && e.opcode == 1 && e.word(0) == surface),
        "dropping the wrapper sends delete_id: {ev:?}"
    );
    assert!(client.is_alive());
}

#[test]
fn dropping_the_wrapper_destroys_the_resource() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    let res = client.get_object(surface).unwrap();
    s.comp.surfaces.clear();
    assert!(!res.is_alive());
    assert!(res.client().is_none());
    // On a destroyed resource everything is ignored.
    res.post_event(1, vec![RawArgument::Uint(1)]);
    res.destroy();
    tc.sync();
    pump(&s.display);
    let ev = tc.events();
    assert_eq!(
        ev.iter()
            .filter(|e| e.id == 1 && e.opcode == 1 && e.word(0) == surface)
            .count(),
        1
    );
    // The on_destroy handler is not called for a server-side destruction.
    assert!(
        !s.comp
            .log
            .borrow()
            .iter()
            .any(|l| l.starts_with("on_destroy"))
    );
}

#[test]
fn client_disconnect_fires_on_destroy_called() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, _surface) = bind_surface(&s, &mut tc, 6);
    let owner = s.comp.surfaces.at(0);
    let order = Rc::new(RefCell::new(Vec::new()));
    let o = order.clone();
    let _l1 = client
        .events()
        .destroy
        .listen(move |_| o.borrow_mut().push("destroy"));
    let o = order.clone();
    let _l2 = client
        .events()
        .destroy_late
        .listen(move |_| o.borrow_mut().push("destroy_late"));
    drop(tc);
    pump(&s.display);
    assert!(!client.is_alive());
    assert!(owner.resource.resource().is_none());
    assert_eq!(*s.comp.log.borrow(), vec!["on_destroy resource=false"]);
    assert_eq!(*order.borrow(), vec!["destroy", "destroy_late"]);
    assert!(s.display.get_client_list().is_empty());
    // Dropping the wrapper afterwards must not touch the dead resource.
    drop(owner);
    s.comp.surfaces.clear();
}

#[test]
fn invalid_object() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    tc.send(55, 0, &[]);
    let (obj, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!(
        (obj, code, msg.as_str()),
        (1, INVALID_OBJECT, "invalid object 55")
    );
}

#[test]
fn invalid_opcode() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    tc.send(1, 7, &[]);
    let (_, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!(
        (code, msg.as_str()),
        (INVALID_METHOD, "invalid method 7, object wl_display#1")
    );
}

#[test]
fn request_since_above_version() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 4);
    tc.send(surface, 4, &[RawArgument::Int(1), RawArgument::Int(2)]);
    let (_, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
    assert_eq!(
        msg,
        format!("invalid version for wl_surface#{surface}.offset (4, need at least 5)")
    );
}

#[test]
fn null_for_non_nullable_string() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    tc.send(surface, 2, &[RawArgument::Str(None)]);
    let (_, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
    assert_eq!(
        msg,
        format!("invalid arguments for wl_surface#{surface}.set_title")
    );
}

#[test]
fn string_without_nul_terminator() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&surface.to_ne_bytes());
    bytes.extend_from_slice(&((16u32 << 16) | 2).to_ne_bytes());
    bytes.extend_from_slice(&4u32.to_ne_bytes());
    bytes.extend_from_slice(b"abcd");
    tc.send_raw(&bytes, &[]);
    let (_, code, _) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
}

#[test]
fn object_of_wrong_interface() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, compositor, surface) = bind_surface(&s, &mut tc, 6);
    tc.send(surface, 1, &[RawArgument::Object(compositor)]);
    let (_, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
    assert_eq!(
        msg,
        format!("invalid arguments for wl_surface#{surface}.set_parent")
    );
}

#[test]
fn unknown_object_argument() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    tc.send(surface, 1, &[RawArgument::Object(77)]);
    let (_, code, _) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
}

#[test]
fn nullable_object_accepts_null() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    tc.send(surface, 1, &[RawArgument::Object(0)]);
    tc.send(surface, 1, &[RawArgument::Object(surface)]);
    pump(&s.display);
    assert!(client.is_alive());
}

#[test]
fn new_id_with_a_gap() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    tc.send(1, 1, &[RawArgument::NewId(10)]);
    let (_, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!(
        (code, msg.as_str()),
        (
            INVALID_METHOD,
            "invalid arguments for wl_display#1.get_registry"
        )
    );
}

#[test]
fn new_id_in_server_range() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    tc.send(1, 0, &[RawArgument::NewId(0xff00_0001)]);
    let (_, code, _) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
}

#[test]
fn new_id_already_in_use() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let registry = tc.get_registry();
    tc.send(1, 1, &[RawArgument::NewId(registry)]);
    let (_, code, _) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
}

#[test]
fn null_new_id() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    tc.send(1, 0, &[RawArgument::NewId(0)]);
    let (_, code, _) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
}

#[test]
fn message_too_short() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    // get_registry without its argument.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&1u32.to_ne_bytes());
    bytes.extend_from_slice(&((8u32 << 16) | 1).to_ne_bytes());
    tc.send_raw(&bytes, &[]);
    let (_, code, _) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
}

#[test]
fn header_size_below_minimum() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&1u32.to_ne_bytes());
    bytes.extend_from_slice(&((4u32 << 16) | 1).to_ne_bytes());
    tc.send_raw(&bytes, &[]);
    let (_, code, _) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
}

#[test]
fn missing_fd() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    tc.send(surface, 5, &[]);
    let (_, code, msg) = expect_error(&s, &mut tc, &client);
    assert_eq!(code, INVALID_METHOD);
    assert_eq!(
        msg,
        format!("invalid arguments for wl_surface#{surface}.pass_fd")
    );
}

#[test]
fn fd_request_and_event() {
    use std::os::fd::AsRawFd;
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    let w = WlSurface::from_resource(&client.get_object(surface).unwrap());
    let got: Rc<RefCell<Option<OwnedFd>>> = Rc::new(RefCell::new(None));
    let g = got.clone();
    w.set_pass_fd(move |_, fd| {
        g.replace(Some(fd));
    });
    let (mut pipe_r, pipe_w) = std::os::unix::net::UnixStream::pair().unwrap();
    tc.send(surface, 5, &[RawArgument::Fd(pipe_w.as_raw_fd())]);
    drop(pipe_w);
    pump(&s.display);
    let fd = got.borrow_mut().take().expect("handler got the fd");
    let mut writer = std::os::unix::net::UnixStream::from(fd);
    writer.write_all(b"ok").unwrap();
    let mut buf = [0u8; 2];
    pipe_r.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"ok");

    // Event direction: the core dups the fd and sends it with SCM_RIGHTS.
    w.send_give_fd(writer.as_fd());
    drop(writer);
    pump(&s.display);
    let ev = tc.events();
    assert_eq!((ev[0].id, ev[0].opcode, ev[0].body.len()), (surface, 2, 0));
    let fd = tc.fds.pop_front().expect("fd arrived");
    let mut writer = std::os::unix::net::UnixStream::from(fd);
    writer.write_all(b"hi").unwrap();
    pipe_r.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"hi");
}

#[test]
fn bind_errors() {
    let cases: [(u32, &str, u32, &str); 4] = [
        (
            9,
            "wl_compositor",
            1,
            "global wl_compositor (9) is unavailable",
        ),
        (
            1,
            "wl_seat",
            1,
            "invalid interface for global 1: expected wl_compositor, got wl_seat",
        ),
        (
            1,
            "wl_compositor",
            0,
            "invalid version for global wl_compositor (1): 0 is not a valid version",
        ),
        (
            1,
            "wl_compositor",
            7,
            "invalid version for global wl_compositor (1): expected at most 6, got 7",
        ),
    ];
    for (name, iface, version, expected) in cases {
        let s = setup();
        let (mut tc, client) = TestClient::connect(&s.display);
        let registry = tc.get_registry();
        tc.bind(registry, name, iface, version);
        pump(&s.display);
        let events = tc.events();
        let err = events
            .iter()
            .find(|e| e.id == 1 && e.opcode == 0)
            .unwrap()
            .as_error();
        assert_eq!(
            (err.0, err.1, err.2.as_str()),
            (registry, INVALID_OBJECT, expected)
        );
        assert!(!client.is_alive());
    }
}

#[test]
fn global_filter_hides_globals() {
    let s = setup();
    let hidden = Global::create(&s.display, &WL_SURFACE_INTERFACE, 1, |_, _, _| {}).unwrap();
    let h = hidden.clone();
    s.display
        .set_global_filter(Some(Rc::new(move |_, g| *g != h)));
    let (mut tc, client) = TestClient::connect(&s.display);
    let registry = tc.get_registry();
    pump(&s.display);
    assert_eq!(globals(&tc.events(), registry).len(), 1);
    assert_eq!(hidden.get_name(&client), 0);
    // Binding a filtered global fails like an unknown one.
    tc.bind(registry, 2, "wl_surface", 1);
    pump(&s.display);
    let err = tc.events()[0].as_error();
    assert_eq!(err.2, "global wl_surface (2) is unavailable");
}

#[test]
fn removed_global_is_not_listed_but_still_bindable() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    s.global.remove();
    let registry = tc.get_registry();
    pump(&s.display);
    assert!(globals(&tc.events(), registry).is_empty());
    let id = tc.bind(registry, 1, "wl_compositor", 1);
    pump(&s.display);
    assert!(client.get_object(id).is_some());
}

#[test]
#[should_panic(expected = "called twice")]
fn global_remove_twice_panics() {
    let s = setup();
    s.global.remove();
    s.global.remove();
}

#[test]
fn event_since_above_version_is_dropped() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 5);
    let w = WlSurface::from_resource(&client.get_object(surface).unwrap());
    w.send_since6(1);
    tc.sync();
    pump(&s.display);
    assert!(tc.events().iter().all(|e| e.id != surface));
    assert!(client.is_alive());
}

#[test]
fn protocol_logger_sees_requests_and_events() {
    let s = setup();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sn = seen.clone();
    let logger = s.display.add_protocol_logger(move |ty, m| {
        let arg = match m.arguments.first() {
            Some(Argument::Uint(v)) | Some(Argument::NewId(v)) => *v,
            _ => 0,
        };
        sn.borrow_mut()
            .push((ty, m.resource.class(), m.message.name, arg));
    });
    let (mut tc, _client) = TestClient::connect(&s.display);
    let cb = tc.sync();
    pump(&s.display);
    assert_eq!(
        *seen.borrow(),
        vec![
            (ProtocolLoggerType::Request, "wl_display", "sync", cb),
            (ProtocolLoggerType::Event, "wl_callback", "done", 0),
            (ProtocolLoggerType::Event, "wl_display", "delete_id", cb),
        ]
    );
    logger.destroy();
    tc.sync();
    pump(&s.display);
    assert_eq!(seen.borrow().len(), 3);
}

#[test]
fn post_error_is_sent_once_and_truncated() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let res = client.get_object(1).unwrap();
    let long = "x".repeat(300);
    res.post_error(DisplayError::IMPLEMENTATION, &long);
    client.post_implementation_error("second");
    // Events after the error are dropped.
    res.post_event(1, vec![RawArgument::Uint(5)]);
    s.display.flush_clients();
    let ev = tc.events();
    assert_eq!(ev.len(), 1);
    let (obj, code, msg) = ev[0].as_error();
    assert_eq!((obj, code, msg.len()), (1, 3, 127));
    // The errored client is destroyed at its next dispatch.
    tc.sync();
    pump(&s.display);
    assert!(!client.is_alive());
}

#[test]
fn resource_created_signal_and_for_each_resource() {
    let s = setup();
    let created = Rc::new(Cell::new(0));
    let (mut tc, client) = TestClient::connect(&s.display);
    let c = created.clone();
    let _l = client
        .events()
        .resource_created
        .listen(move |r: &Resource| {
            assert!(r.is_alive());
            c.set(c.get() + 1)
        });
    let (_, compositor, surface) = bind_surface(&s, &mut tc, 6);
    assert_eq!(created.get(), 3); // registry, compositor, surface
    let mut ids = Vec::new();
    client.for_each_resource(|r| {
        ids.push(r.id());
        IterResult::Continue
    });
    assert_eq!(ids, vec![1, 2, compositor, surface]);
    let mut first = Vec::new();
    client.for_each_resource(|r| {
        first.push(r.id());
        IterResult::Stop
    });
    assert_eq!(first, vec![1]);
}

#[test]
fn server_created_resources_use_the_server_range() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let r1 = Resource::create(&client, &WL_SURFACE_INTERFACE, 1, 0).unwrap();
    let r2 = Resource::create(&client, &WL_SURFACE_INTERFACE, 1, 0).unwrap();
    assert_eq!(r1.id(), 0xff00_0000);
    assert_eq!(r2.id(), 0xff00_0001);
    r1.destroy();
    // Server ids get no delete_id and are reused.
    let r3 = Resource::create(&client, &WL_SURFACE_INTERFACE, 1, 0).unwrap();
    assert_eq!(r3.id(), 0xff00_0000);
    tc.sync();
    pump(&s.display);
    assert!(
        tc.events()
            .iter()
            .all(|e| !(e.id == 1 && e.opcode == 1 && e.word(0) >= 0xff00_0000))
    );
}

#[test]
fn resource_destroy_signal_runs_while_alive() {
    let s = setup();
    let (_tc, client) = TestClient::connect(&s.display);
    let r = Resource::create(&client, &WL_SURFACE_INTERFACE, 1, 0).unwrap();
    let seen = Rc::new(Cell::new(false));
    let sn = seen.clone();
    let _l = r.events().destroy.listen(move |r: &Resource| {
        assert!(r.is_alive());
        assert!(r.client().is_some());
        // Re-entrant destroy is ignored.
        r.destroy();
        sn.set(true);
    });
    r.set_user_data(Some(Box::new(42u32)));
    assert_eq!(r.user_data::<u32>(), Some(42));
    assert_eq!(r.user_data::<i64>(), None);
    r.destroy();
    assert!(seen.get());
    assert!(!r.is_alive());
    assert_eq!(r.user_data::<u32>(), None);
}

#[test]
fn handler_destroying_its_client_is_safe() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    let w = WlSurface::from_resource(&client.get_object(surface).unwrap());
    w.set_set_title(|s, _| s.client().destroy());
    drop(w);
    tc.send(surface, 2, &[RawArgument::Str(Some("x".into()))]);
    tc.send(surface, 2, &[RawArgument::Str(Some("y".into()))]);
    pump(&s.display);
    assert!(!client.is_alive());
    assert!(tc.is_closed());
}

#[test]
fn wrapper_data_chain() {
    let s = setup();
    let (mut tc, client) = TestClient::connect(&s.display);
    let (_, _, surface) = bind_surface(&s, &mut tc, 6);
    let owner = s.comp.surfaces.at(0);
    owner.resource.set_data(owner.downgrade());
    let res = client.get_object(surface).unwrap();
    let back: Wp<SurfaceOwner> = WlSurface::from_resource(&res)
        .data::<Wp<SurfaceOwner>>()
        .unwrap();
    assert!(back == owner);
    let none: Option<Sp<SurfaceOwner>> = WlSurface::from_resource(&res).data();
    assert!(none.is_none());
    assert_eq!(WrapperBase::<WlSurface>::object_id(None::<&WlSurface>), 0);
}
