// HyperWM tests (unit protocols-input): the pointer protocols through
// in-process clients over socketpairs. cursor-shape-v1, relative-pointer,
// pointer-gestures, pointer-warp, pointer-constraints and the wlr virtual
// pointer: binds, every request, the events, the protocol errors and the
// lifetime of each object (the implementations in src/protocols give the
// expected values: cursor shape, relative pointer, pointer gestures, pointer
// warp, pointer constraints and virtual pointer).

mod protocols_input_support;

use protocols_input_support::*;

use hyperwm_compositor::devices::i_pointer::{PointerAxisEvent, PointerButtonEvent};
use hyperwm_compositor::protocols::cursor_shape::SetShapeEvent;
use hyperwm_compositor::protocols::virtual_pointer::VirtualPointerV1Resource;
use hyperwm_test_client::client::cursor_shape_v1::{
    CcWpCursorShapeDeviceV1, CcWpCursorShapeManagerV1, WpCursorShapeDeviceV1Shape,
};
use hyperwm_test_client::client::pointer_constraints_unstable_v1::{
    CcZwpConfinedPointerV1, CcZwpLockedPointerV1, CcZwpPointerConstraintsV1,
    ZwpPointerConstraintsV1Lifetime,
};
use hyperwm_test_client::client::pointer_gestures_unstable_v1::{
    CcZwpPointerGestureHoldV1, CcZwpPointerGesturePinchV1, CcZwpPointerGestureSwipeV1,
    CcZwpPointerGesturesV1,
};
use hyperwm_test_client::client::pointer_warp_v1::CcWpPointerWarpV1;
use hyperwm_test_client::client::relative_pointer_unstable_v1::{
    CcZwpRelativePointerManagerV1, CcZwpRelativePointerV1,
};
use hyperwm_test_client::client::wayland::{
    CcWlRegion, WlPointerAxis, WlPointerAxisSource, WlPointerButtonState,
};
use hyperwm_test_client::client::wlr_virtual_pointer_unstable_v1::{
    CcZwlrVirtualPointerManagerV1, CcZwlrVirtualPointerV1,
};

/// A client's wl_seat and wl_pointer with the server's seat resource.
struct SeatPointer {
    seat: Sp<CcWlSeat>,
    pointer: Sp<CcWlPointer>,
    server_seat: Sp<WlSeatResource>,
}

fn seat_pointer(env: &Env, client: &Client) -> SeatPointer {
    let seat = client.seat();
    env.roundtrip(client);
    let pointer = CcWlPointer::new(seat.send_get_pointer().expect("get_pointer"));
    env.roundtrip(client);
    let server_seat = server_seat(client, &seat);
    assert!(server_seat.valid());
    SeatPointer {
        seat,
        pointer,
        server_seat,
    }
}

// ---------------------------------------------------------------------------
// cursor-shape-v1
// ---------------------------------------------------------------------------

fn shape_events() -> (Rc<RefCell<Vec<SetShapeEvent>>>, ListenerHandle) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    let l = PROTO_CURSOR_SHAPE
        .pin()
        .events
        .set_shape
        .listen(move |ev| e.borrow_mut().push(ev.clone()));
    (events, l)
}

#[test]
fn cursor_shape_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("wp_cursor_shape_manager_v1"), Some(2));
}

#[test]
fn cursor_shape_set_shape_emits_the_event_with_its_name() {
    let env = Env::new();
    let client = env.connect();
    let sp = seat_pointer(&env, &client);
    let manager = CcWpCursorShapeManagerV1::new(client.bind(
        &client::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
        2,
    ));
    let device =
        CcWpCursorShapeDeviceV1::new(manager.send_get_pointer(&sp.pointer).expect("get_pointer"));
    env.roundtrip(&client);
    let (events, _l) = shape_events();

    device.send_set_shape(1, WpCursorShapeDeviceV1Shape::POINTER);
    device.send_set_shape(2, WpCursorShapeDeviceV1Shape::ALL_RESIZE);
    device.send_set_shape(3, WpCursorShapeDeviceV1Shape::DEFAULT);
    env.roundtrip(&client);

    let events = events.borrow();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].shape.0, 4);
    assert_eq!(events[0].shape_name, "pointer");
    assert_eq!(events[1].shape.0, 36);
    assert_eq!(events[1].shape_name, "all-resize");
    assert_eq!(events[2].shape_name, "default");
    assert_eq!(events[0].client.as_ref(), Some(&client.tc.server_client));
    drop(sp.seat);
}

#[test]
fn cursor_shape_zero_is_an_invalid_shape() {
    let env = Env::new();
    let client = env.connect();
    let sp = seat_pointer(&env, &client);
    let manager = CcWpCursorShapeManagerV1::new(client.bind(
        &client::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
        2,
    ));
    let proxy = manager.send_get_pointer(&sp.pointer);
    let id = proxy_id(&proxy);
    let device = CcWpCursorShapeDeviceV1::new(proxy.expect("device"));
    let (events, _l) = shape_events();
    device.send_set_shape(1, WpCursorShapeDeviceV1Shape(0));
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, id);
    assert_eq!(code, 1); // WP_CURSOR_SHAPE_DEVICE_V1_ERROR_INVALID_SHAPE
    assert_eq!(message, "The shape is invalid");
    assert!(events.borrow().is_empty());
}

#[test]
fn cursor_shape_past_the_last_name_is_an_invalid_shape() {
    let env = Env::new();
    let client = env.connect();
    let sp = seat_pointer(&env, &client);
    let manager = CcWpCursorShapeManagerV1::new(client.bind(
        &client::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
        2,
    ));
    let device =
        CcWpCursorShapeDeviceV1::new(manager.send_get_pointer(&sp.pointer).expect("device"));
    device.send_set_shape(1, WpCursorShapeDeviceV1Shape(37));
    let (_, code, _) = env.expect_error(&client);
    assert_eq!(code, 1);
}

#[test]
fn cursor_shape_destroy_requests_free_the_objects() {
    let env = Env::new();
    let client = env.connect();
    let sp = seat_pointer(&env, &client);
    let manager_proxy = client.bind(
        &client::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
        2,
    );
    let manager_id = manager_proxy.id();
    let manager = CcWpCursorShapeManagerV1::new(manager_proxy);
    let proxy = manager.send_get_pointer(&sp.pointer);
    let device_id = proxy_id(&proxy);
    let device = CcWpCursorShapeDeviceV1::new(proxy.expect("device"));
    env.roundtrip(&client);
    assert!(client.server_object(device_id).is_some());
    assert!(client.server_object(manager_id).is_some());

    device.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(device_id).is_none());

    manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(manager_id).is_none());
}

// ---------------------------------------------------------------------------
// relative-pointer
// ---------------------------------------------------------------------------

type Motions = Rc<RefCell<Vec<(u32, u32, f64, f64, f64, f64)>>>;

fn relative_pointer(
    env: &Env,
    client: &Client,
    sp: &SeatPointer,
) -> (
    Sp<CcZwpRelativePointerManagerV1>,
    Sp<CcZwpRelativePointerV1>,
    Motions,
) {
    let manager = CcZwpRelativePointerManagerV1::new(client.bind(
        &client::relative_pointer_unstable_v1::ZWP_RELATIVE_POINTER_MANAGER_V1_INTERFACE,
        1,
    ));
    let rp = CcZwpRelativePointerV1::new(
        manager
            .send_get_relative_pointer(&sp.pointer)
            .expect("get_relative_pointer"),
    );
    let motions: Motions = Rc::new(RefCell::new(Vec::new()));
    let m = motions.clone();
    rp.set_relative_motion(move |_, hi, lo, dx, dy, dxu, dyu| {
        m.borrow_mut()
            .push((hi, lo, dx.to_f64(), dy.to_f64(), dxu.to_f64(), dyu.to_f64()))
    });
    env.roundtrip(client);
    (manager, rp, motions)
}

#[test]
fn relative_pointer_motion_reaches_the_focused_client_only() {
    let env = Env::new();
    let a = env.connect();
    let b = env.connect();
    let compositor = a.compositor();
    let surf = create_surface(&env, &a, &compositor);
    let spa = seat_pointer(&env, &a);
    let spb = seat_pointer(&env, &b);
    let (_ma, _rpa, motions_a) = relative_pointer(&env, &a, &spa);
    let (_mb, _rpb, motions_b) = relative_pointer(&env, &b, &spb);

    // nothing has the pointer focus: nothing is sent
    PROTO_RELATIVE_POINTER.pin().send_relative_motion(
        5,
        Vector2D::new(1.0, 2.0),
        Vector2D::new(3.0, 4.0),
    );
    env.roundtrip(&a);
    assert!(motions_a.borrow().is_empty());

    set_pointer_focus(&surf.server, &spa.server_seat);
    let time: u64 = (7u64 << 32) | 0x1234;
    PROTO_RELATIVE_POINTER.pin().send_relative_motion(
        time,
        Vector2D::new(1.5, -2.25),
        Vector2D::new(3.0, 4.5),
    );
    env.roundtrip(&a);
    env.roundtrip(&b);
    assert_eq!(*motions_a.borrow(), vec![(7, 0x1234, 1.5, -2.25, 3.0, 4.5)]);
    assert!(motions_b.borrow().is_empty());
    clear_pointer_focus();
}

#[test]
fn relative_pointer_destroy_requests_free_the_objects() {
    let env = Env::new();
    let client = env.connect();
    let sp = seat_pointer(&env, &client);
    let (manager, rp, _) = relative_pointer(&env, &client, &sp);
    let rp_id = rp.proxy().expect("rp").id();
    let manager_id = manager.proxy().expect("manager").id();
    rp.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(rp_id).is_none());
    manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(manager_id).is_none());
}

// ---------------------------------------------------------------------------
// pointer-gestures
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Gesture {
    Begin(&'static str, u32, u32, u32),
    Update(&'static str, u32, Vec<f64>),
    End(&'static str, u32, u32, i32),
}

struct Gestures {
    _manager: Sp<CcZwpPointerGesturesV1>,
    swipe: Sp<CcZwpPointerGestureSwipeV1>,
    pinch: Sp<CcZwpPointerGesturePinchV1>,
    hold: Sp<CcZwpPointerGestureHoldV1>,
    log: Rc<RefCell<Vec<Gesture>>>,
}

fn gestures(env: &Env, client: &Client, sp: &SeatPointer) -> Gestures {
    let manager = CcZwpPointerGesturesV1::new(client.bind(
        &client::pointer_gestures_unstable_v1::ZWP_POINTER_GESTURES_V1_INTERFACE,
        3,
    ));
    let swipe = CcZwpPointerGestureSwipeV1::new(
        manager.send_get_swipe_gesture(&sp.pointer).expect("swipe"),
    );
    let pinch = CcZwpPointerGesturePinchV1::new(
        manager.send_get_pinch_gesture(&sp.pointer).expect("pinch"),
    );
    let hold =
        CcZwpPointerGestureHoldV1::new(manager.send_get_hold_gesture(&sp.pointer).expect("hold"));
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    swipe.set_begin(move |_, serial, time, surface, fingers| {
        l.borrow_mut().push(Gesture::Begin(
            "swipe",
            serial,
            time,
            surface.map(|s| s.id()).unwrap_or(0) * 1000 + fingers,
        ))
    });
    let l = log.clone();
    swipe.set_update(move |_, time, dx, dy| {
        l.borrow_mut().push(Gesture::Update(
            "swipe",
            time,
            vec![dx.to_f64(), dy.to_f64()],
        ))
    });
    let l = log.clone();
    swipe.set_end(move |_, serial, time, cancelled| {
        l.borrow_mut()
            .push(Gesture::End("swipe", serial, time, cancelled))
    });
    let l = log.clone();
    pinch.set_begin(move |_, serial, time, surface, fingers| {
        l.borrow_mut().push(Gesture::Begin(
            "pinch",
            serial,
            time,
            surface.map(|s| s.id()).unwrap_or(0) * 1000 + fingers,
        ))
    });
    let l = log.clone();
    pinch.set_update(move |_, time, dx, dy, scale, rotation| {
        l.borrow_mut().push(Gesture::Update(
            "pinch",
            time,
            vec![dx.to_f64(), dy.to_f64(), scale.to_f64(), rotation.to_f64()],
        ))
    });
    let l = log.clone();
    pinch.set_end(move |_, serial, time, cancelled| {
        l.borrow_mut()
            .push(Gesture::End("pinch", serial, time, cancelled))
    });
    let l = log.clone();
    hold.set_begin(move |_, serial, time, surface, fingers| {
        l.borrow_mut().push(Gesture::Begin(
            "hold",
            serial,
            time,
            surface.map(|s| s.id()).unwrap_or(0) * 1000 + fingers,
        ))
    });
    let l = log.clone();
    hold.set_end(move |_, serial, time, cancelled| {
        l.borrow_mut()
            .push(Gesture::End("hold", serial, time, cancelled))
    });
    env.roundtrip(client);
    Gestures {
        _manager: manager,
        swipe,
        pinch,
        hold,
        log,
    }
}

#[test]
fn pointer_gestures_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("zwp_pointer_gestures_v1"), Some(3));
}

#[test]
fn pointer_gestures_reach_the_focused_client() {
    let env = Env::new();
    let a = env.connect();
    let b = env.connect();
    let compositor = a.compositor();
    let surf = create_surface(&env, &a, &compositor);
    let surface_id = surf.surface.proxy().expect("surface").id();
    let spa = seat_pointer(&env, &a);
    let spb = seat_pointer(&env, &b);
    let ga = gestures(&env, &a, &spa);
    let gb = gestures(&env, &b, &spb);

    // without a pointer focus nothing is sent
    PROTO_POINTER_GESTURES.pin().swipe_begin(1, 3);
    env.roundtrip(&a);
    assert!(ga.log.borrow().is_empty());

    set_pointer_focus(&surf.server, &spa.server_seat);
    let p = PROTO_POINTER_GESTURES.pin();
    p.swipe_begin(10, 3);
    p.swipe_update(11, Vector2D::new(1.5, -2.0));
    p.swipe_end(12, false);
    p.pinch_begin(20, 2);
    p.pinch_update(21, Vector2D::new(0.5, 0.25), 1.5, 90.0);
    p.pinch_end(22, true);
    p.hold_begin(30, 4);
    p.hold_end(31, true);
    drop(p);
    env.roundtrip(&a);
    env.roundtrip(&b);

    let log = ga.log.borrow().clone();
    assert_eq!(log.len(), 8);
    let serial = |g: &Gesture| match g {
        Gesture::Begin(_, s, _, _) | Gesture::End(_, s, _, _) => *s,
        Gesture::Update(..) => 0,
    };
    assert_eq!(
        log[0],
        Gesture::Begin("swipe", serial(&log[0]), 10, surface_id * 1000 + 3)
    );
    assert_eq!(log[1], Gesture::Update("swipe", 11, vec![1.5, -2.0]));
    assert_eq!(log[2], Gesture::End("swipe", serial(&log[2]), 12, 0));
    assert_eq!(
        log[3],
        Gesture::Begin("pinch", serial(&log[3]), 20, surface_id * 1000 + 2)
    );
    assert_eq!(
        log[4],
        Gesture::Update("pinch", 21, vec![0.5, 0.25, 1.5, 90.0])
    );
    assert_eq!(log[5], Gesture::End("pinch", serial(&log[5]), 22, 1));
    assert_eq!(
        log[6],
        Gesture::Begin("hold", serial(&log[6]), 30, surface_id * 1000 + 4)
    );
    assert_eq!(log[7], Gesture::End("hold", serial(&log[7]), 31, 1));
    // every begin and end takes a new serial
    assert!(serial(&log[2]) > serial(&log[0]));
    assert!(serial(&log[3]) > serial(&log[2]));
    assert!(gb.log.borrow().is_empty());
    clear_pointer_focus();
    drop((ga.swipe, ga.pinch, ga.hold));
}

#[test]
fn pointer_gestures_destroy_and_release_free_the_objects() {
    let env = Env::new();
    let client = env.connect();
    let sp = seat_pointer(&env, &client);
    let g = gestures(&env, &client, &sp);
    let ids: Vec<u32> = [
        g.swipe.proxy().expect("swipe").id(),
        g.pinch.proxy().expect("pinch").id(),
        g.hold.proxy().expect("hold").id(),
    ]
    .to_vec();
    let manager_id = g._manager.proxy().expect("manager").id();
    g.swipe.send_destroy();
    g.pinch.send_destroy();
    g.hold.send_destroy();
    env.roundtrip(&client);
    for id in ids {
        assert!(client.server_object(id).is_none());
    }
    g._manager.send_release();
    env.roundtrip(&client);
    assert!(client.server_object(manager_id).is_none());
}

// ---------------------------------------------------------------------------
// pointer-warp
// ---------------------------------------------------------------------------

#[test]
fn pointer_warp_global_and_destroy() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("wp_pointer_warp_v1"), Some(1));
    let proxy = client.bind(&client::pointer_warp_v1::WP_POINTER_WARP_V1_INTERFACE, 1);
    let id = proxy.id();
    let warp = CcWpPointerWarpV1::new(proxy);
    env.roundtrip(&client);
    assert!(client.server_object(id).is_some());
    warp.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
}

#[test]
fn pointer_warp_ignores_a_surface_without_the_pointer_focus() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let sp = seat_pointer(&env, &client);
    let warp = CcWpPointerWarpV1::new(
        client.bind(&client::pointer_warp_v1::WP_POINTER_WARP_V1_INTERFACE, 1),
    );
    let before = pointer_manager::mgr().pin().position();
    warp.send_warp_pointer(
        &surf.surface,
        &sp.pointer,
        Fixed::from_f64(5.0),
        Fixed::from_f64(5.0),
        0,
    );
    env.roundtrip(&client);
    assert_eq!(pointer_manager::mgr().pin().position(), before);
}

#[test]
fn pointer_warp_moves_the_pointer_inside_a_layer_surface() {
    // the warp is observed through the log line right before
    // the pointer manager's `warp_to` (the pointer manager clamps to its monitor
    // layout, which needs the monitor arrangement of the outputs unit)
    let logger = hyperwm_compositor::debug::log::logger::logger();
    logger.utils_logger().set_enable_rolling(true);
    let warped = |logger: &Sp<hyperwm_compositor::debug::log::logger::Logger>| {
        logger.rolling().matches("warped pointer to").count()
    };

    let env = Env::with(Protocols { layer_shell: true });
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let compositor = client.compositor();
    let layer = mapped_layer(&env, &client, &compositor, (200, 100));
    let ls = layer.view();
    assert!(ls.valid());
    let sp = seat_pointer(&env, &client);
    set_pointer_focus(&layer.surf.server, &sp.server_seat);
    let serial = G_SEAT_MANAGER
        .pin()
        .next_serial(sp.server_seat.clone(), false);
    let warp = CcWpPointerWarpV1::new(
        client.bind(&client::pointer_warp_v1::WP_POINTER_WARP_V1_INTERFACE, 1),
    );
    let base = warped(&logger);

    // outside the surface (more than the 1px margin): nothing happens
    warp.send_warp_pointer(
        &layer.surf.surface,
        &sp.pointer,
        Fixed::from_f64(500.0),
        Fixed::from_f64(5.0),
        serial,
    );
    env.roundtrip(&client);
    assert_eq!(warped(&logger), base);

    // a serial the seat never handed out: nothing happens
    warp.send_warp_pointer(
        &layer.surf.surface,
        &sp.pointer,
        Fixed::from_f64(10.0),
        Fixed::from_f64(20.0),
        serial.wrapping_add(1000),
    );
    env.roundtrip(&client);
    assert_eq!(warped(&logger), base);

    // inside the 1px margin, with a valid serial: the pointer is warped to
    // the surface position in global coordinates
    let surfbox = ls.logical_box().expect("layer box");
    warp.send_warp_pointer(
        &layer.surf.surface,
        &sp.pointer,
        Fixed::from_f64(-1.0),
        Fixed::from_f64(20.0),
        serial,
    );
    env.roundtrip(&client);
    assert_eq!(warped(&logger), base + 1);
    let expected = format!(
        "warped pointer to {}",
        Vector2D::new(surfbox.x - 1.0, surfbox.y + 20.0)
    );
    assert!(logger.rolling().contains(&expected), "{}", logger.rolling());

    // the focus moved away: nothing happens
    clear_pointer_focus();
    warp.send_warp_pointer(
        &layer.surf.surface,
        &sp.pointer,
        Fixed::from_f64(10.0),
        Fixed::from_f64(20.0),
        serial,
    );
    env.roundtrip(&client);
    assert_eq!(warped(&logger), base + 1);
}

// ---------------------------------------------------------------------------
// pointer-constraints
// ---------------------------------------------------------------------------

#[test]
fn pointer_constraints_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("zwp_pointer_constraints_v1"), Some(1));
}

#[test]
fn pointer_constraints_a_surface_without_a_view_registers_nothing() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let sp = seat_pointer(&env, &client);
    let constraints = CcZwpPointerConstraintsV1::new(client.bind(
        &client::pointer_constraints_unstable_v1::ZWP_POINTER_CONSTRAINTS_V1_INTERFACE,
        1,
    ));
    let locked = CcZwpLockedPointerV1::new(
        constraints
            .send_lock_pointer(
                &surf.surface,
                &sp.pointer,
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("lock_pointer"),
    );
    env.roundtrip(&client);
    // "New constraint has no WlSurface owner??"
    assert!(G_INPUT_MANAGER.pin().constraints.is_empty());
    // a second constraint on the same surface is not an error without an owner
    let confined = CcZwpConfinedPointerV1::new(
        constraints
            .send_confine_pointer(
                &surf.surface,
                &sp.pointer,
                None,
                ZwpPointerConstraintsV1Lifetime::ONESHOT,
            )
            .expect("confine_pointer"),
    );
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    drop((locked, confined));
}

#[test]
fn pointer_constraints_lock_on_a_layer_surface() {
    let env = Env::with(Protocols { layer_shell: true });
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let compositor = client.compositor();
    let layer = mapped_layer(&env, &client, &compositor, (200, 100));
    let sp = seat_pointer(&env, &client);
    let constraints = CcZwpPointerConstraintsV1::new(client.bind(
        &client::pointer_constraints_unstable_v1::ZWP_POINTER_CONSTRAINTS_V1_INTERFACE,
        1,
    ));
    let region = CcWlRegion::new(compositor.send_create_region().expect("region"));
    region.send_add(10, 10, 50, 40);
    let locked_events = counter();
    let proxy = constraints.send_lock_pointer(
        &layer.surf.surface,
        &sp.pointer,
        Some(&region),
        ZwpPointerConstraintsV1Lifetime::PERSISTENT,
    );
    let locked_id = proxy_id(&proxy);
    let locked = CcZwpLockedPointerV1::new(proxy.expect("locked"));
    let le = locked_events.clone();
    locked.set_locked(move |_| le.set(le.get() + 1));
    env.roundtrip(&client);

    let ims = G_INPUT_MANAGER.pin().constraints.snapshot();
    assert_eq!(ims.len(), 1);
    let constraint = ims[0].lock();
    assert!(constraint.valid());
    assert!(constraint.is_locked());
    assert!(constraint.good());
    let owner = constraint.owner();
    assert!(owner.valid());
    assert!(owner.constraint() == constraint);
    assert_eq!(
        constraint.region.get().get_extents(),
        CBox::new(10.0, 10.0, 50.0, 40.0)
    );

    // the cursor position hint is stored relative to the surface
    locked.send_set_cursor_position_hint(Fixed::from_f64(12.5), Fixed::from_f64(7.0));
    env.roundtrip(&client);
    assert!(constraint.hint_set.get());
    assert_eq!(constraint.position_hint.get(), Vector2D::new(12.5, 7.0));
    let surfbox = layer
        .surf
        .server
        .desktop_surface
        .pin()
        .get_surface_box_global()
        .expect("box");
    assert_eq!(
        constraint.logic_position_hint(),
        Vector2D::new(surfbox.x + 12.5, surfbox.y + 7.0)
    );
    let logic = constraint.logic_constraint_region();
    assert_eq!(
        logic.get_extents(),
        CBox::new(surfbox.x + 10.0, surfbox.y + 10.0, 50.0, 40.0)
    );

    // a second constraint on the surface is a protocol error
    let second = constraints.send_confine_pointer(
        &layer.surf.surface,
        &sp.pointer,
        None,
        ZwpPointerConstraintsV1Lifetime::PERSISTENT,
    );
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, constraints.proxy().expect("constraints").id());
    assert_eq!(code, 1); // ZWP_POINTER_CONSTRAINTS_V1_ERROR_ALREADY_CONSTRAINED
    assert_eq!(message, "Surface already confined");
    drop((second, locked, locked_id));
}

#[test]
fn pointer_constraints_destroy_removes_the_constraint() {
    let env = Env::with(Protocols { layer_shell: true });
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let compositor = client.compositor();
    let layer = mapped_layer(&env, &client, &compositor, (200, 100));
    let sp = seat_pointer(&env, &client);
    let constraints = CcZwpPointerConstraintsV1::new(client.bind(
        &client::pointer_constraints_unstable_v1::ZWP_POINTER_CONSTRAINTS_V1_INTERFACE,
        1,
    ));
    let proxy = constraints.send_confine_pointer(
        &layer.surf.surface,
        &sp.pointer,
        None,
        ZwpPointerConstraintsV1Lifetime::ONESHOT,
    );
    let id = proxy_id(&proxy);
    let confined = CcZwpConfinedPointerV1::new(proxy.expect("confined"));
    env.roundtrip(&client);
    let constraint = G_INPUT_MANAGER.pin().constraints.at(0).lock();
    assert!(!constraint.is_locked());
    // without a region, the logic region is the surface's box
    let surfbox = layer
        .surf
        .server
        .desktop_surface
        .pin()
        .get_surface_box_global()
        .expect("box");
    assert_eq!(constraint.logic_constraint_region().get_extents(), surfbox);
    drop(constraint);

    confined.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(G_INPUT_MANAGER.pin().constraints.is_empty());
    assert!(!layer.surf.server.desktop_surface.pin().constraint().valid());

    // the surface is free again
    let again = CcZwpConfinedPointerV1::new(
        constraints
            .send_confine_pointer(
                &layer.surf.surface,
                &sp.pointer,
                None,
                ZwpPointerConstraintsV1Lifetime::PERSISTENT,
            )
            .expect("confine again"),
    );
    env.roundtrip(&client);
    assert_eq!(G_INPUT_MANAGER.pin().constraints.len(), 1);
    drop(again);
}

// ---------------------------------------------------------------------------
// wlr virtual pointer
// ---------------------------------------------------------------------------

#[derive(Default)]
struct VpLog {
    moves: Vec<(u32, Vector2D, Vector2D)>,
    warps: Vec<(u32, Vector2D)>,
    buttons: Vec<PointerButtonEvent>,
    axes: Vec<PointerAxisEvent>,
    frames: u32,
    destroys: u32,
}

fn new_pointer_log() -> (
    Rc<RefCell<Option<Sp<VirtualPointerV1Resource>>>>,
    ListenerHandle,
) {
    let created = Rc::new(RefCell::new(None));
    let c = created.clone();
    let l = PROTO_VIRTUAL_POINTER
        .pin()
        .events
        .new_pointer
        .listen(move |p| *c.borrow_mut() = Some(p.clone()));
    (created, l)
}

fn listen_vp(p: &Sp<VirtualPointerV1Resource>) -> (Rc<RefCell<VpLog>>, Vec<ListenerHandle>) {
    let log = Rc::new(RefCell::new(VpLog::default()));
    let mut ls = Vec::new();
    let l = log.clone();
    ls.push(
        p.events
            .move_
            .listen(move |e| l.borrow_mut().moves.push((e.time_ms, e.delta, e.unaccel))),
    );
    let l = log.clone();
    ls.push(
        p.events
            .warp
            .listen(move |e| l.borrow_mut().warps.push((e.time_ms, e.absolute))),
    );
    let l = log.clone();
    ls.push(
        p.events
            .button
            .listen(move |e| l.borrow_mut().buttons.push(*e)),
    );
    let l = log.clone();
    ls.push(p.events.axis.listen(move |e| l.borrow_mut().axes.push(*e)));
    let l = log.clone();
    ls.push(p.events.frame.listen(move |_| l.borrow_mut().frames += 1));
    let l = log.clone();
    ls.push(
        p.events
            .destroy
            .listen(move |_| l.borrow_mut().destroys += 1),
    );
    (log, ls)
}

#[test]
fn virtual_pointer_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("zwlr_virtual_pointer_manager_v1"),
        Some(2)
    );
}

#[test]
fn virtual_pointer_events() {
    let env = Env::new();
    let client = env.connect();
    let manager = CcZwlrVirtualPointerManagerV1::new(client.bind(
        &client::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
        2,
    ));
    let (created, _l) = new_pointer_log();
    let vp = CcZwlrVirtualPointerV1::new(manager.send_create_virtual_pointer(None).expect("vp"));
    env.roundtrip(&client);
    let server = created.borrow_mut().take().expect("new pointer");
    assert!(server.good());
    assert!(!server.bound_output.get().valid());
    assert_eq!(server.client().as_ref(), Some(&client.tc.server_client));
    let (log, _ls) = listen_vp(&server);

    vp.send_motion(10, Fixed::from_f64(1.5), Fixed::from_f64(-3.0));
    vp.send_motion_absolute(11, 50, 25, 100, 200);
    // a zero extent is ignored
    vp.send_motion_absolute(12, 50, 25, 0, 200);
    vp.send_button(13, 0x110, WlPointerButtonState::PRESSED);
    env.roundtrip(&client);
    {
        let log = log.borrow();
        assert_eq!(
            log.moves,
            vec![(10, Vector2D::new(1.5, -3.0), Vector2D::new(1.5, -3.0))]
        );
        assert_eq!(log.warps, vec![(11, Vector2D::new(0.5, 0.125))]);
        assert_eq!(log.buttons.len(), 1);
        assert_eq!(log.buttons[0].time_ms, 13);
        assert_eq!(log.buttons[0].button, 0x110);
        assert_eq!(log.buttons[0].state.0, 1);
    }

    // axis events wait for the frame
    vp.send_axis_source(WlPointerAxisSource::FINGER);
    vp.send_axis(20, WlPointerAxis::VERTICAL_SCROLL, Fixed::from_f64(5.0));
    vp.send_axis_discrete(
        21,
        WlPointerAxis::HORIZONTAL_SCROLL,
        Fixed::from_f64(-2.5),
        -1,
    );
    env.roundtrip(&client);
    assert!(log.borrow().axes.is_empty());
    vp.send_frame();
    env.roundtrip(&client);
    {
        let log = log.borrow();
        assert_eq!(log.axes.len(), 2);
        assert_eq!(log.axes[0].time_ms, 20);
        assert_eq!(log.axes[0].axis.0, 0);
        assert_eq!(log.axes[0].delta, 5.0);
        assert_eq!(log.axes[0].delta_discrete, 0);
        assert_eq!(log.axes[1].time_ms, 21);
        assert_eq!(log.axes[1].axis.0, 1);
        assert_eq!(log.axes[1].delta, -2.5);
        assert_eq!(log.axes[1].delta_discrete, -120);
        assert_eq!(log.frames, 1);
    }

    // a stop resets the axis value; the source sticks to the last axis
    vp.send_axis_stop(30, WlPointerAxis::HORIZONTAL_SCROLL);
    vp.send_axis_source(WlPointerAxisSource::CONTINUOUS);
    vp.send_frame();
    vp.send_frame();
    env.roundtrip(&client);
    {
        let log = log.borrow();
        assert_eq!(log.axes.len(), 3);
        assert_eq!(log.axes[2].time_ms, 30);
        assert_eq!(log.axes[2].axis.0, 1);
        assert_eq!(log.axes[2].delta, 0.0);
        assert_eq!(log.axes[2].delta_discrete, 0);
        assert_eq!(log.axes[2].source.0, WlPointerAxisSource::CONTINUOUS.0);
        assert_eq!(log.frames, 3);
    }

    // destroy: the handler and the destructor both emit destroy
    vp.send_destroy();
    env.roundtrip(&client);
    drop(server);
    assert_eq!(log.borrow().destroys, 2);
}

#[test]
fn virtual_pointer_invalid_axis_is_an_error() {
    for which in 0..3 {
        let env = Env::new();
        let client = env.connect();
        let manager = CcZwlrVirtualPointerManagerV1::new(client.bind(
            &client::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
            2,
        ));
        let proxy = manager.send_create_virtual_pointer(None);
        let id = proxy_id(&proxy);
        let vp = CcZwlrVirtualPointerV1::new(proxy.expect("vp"));
        match which {
            0 => vp.send_axis(1, WlPointerAxis(2), Fixed::from_f64(1.0)),
            1 => vp.send_axis_stop(1, WlPointerAxis(2)),
            _ => vp.send_axis_discrete(1, WlPointerAxis(5), Fixed::from_f64(1.0), 1),
        }
        let (object, code, message) = env.expect_error(&client);
        assert_eq!(object, id);
        assert_eq!(code, 0); // ZWLR_VIRTUAL_POINTER_V1_ERROR_INVALID_AXIS
        assert_eq!(message, "Invalid axis");
    }
}

#[test]
fn virtual_pointer_disconnect_destroys_it() {
    let env = Env::new();
    let client = env.connect();
    let manager = CcZwlrVirtualPointerManagerV1::new(client.bind(
        &client::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
        2,
    ));
    let (created, _l) = new_pointer_log();
    let _vp = CcZwlrVirtualPointerV1::new(manager.send_create_virtual_pointer(None).expect("vp"));
    env.roundtrip(&client);
    let server = created.borrow_mut().take().expect("new pointer");
    let (log, _ls) = listen_vp(&server);
    let weak = server.downgrade();
    drop(server);
    client.tc.server_client.destroy();
    assert_eq!(log.borrow().destroys, 2);
    assert!(!weak.valid());
}

// ---------------------------------------------------------------------------
// pointer-constraints: regions, activation and the surface's end
// ---------------------------------------------------------------------------

struct Constraint {
    _constraints: Sp<CcZwpPointerConstraintsV1>,
    locked: Option<Sp<CcZwpLockedPointerV1>>,
    confined: Option<Sp<CcZwpConfinedPointerV1>>,
    events: Rc<RefCell<Vec<&'static str>>>,
}

fn constraint_on(
    env: &Env,
    client: &Client,
    sp: &SeatPointer,
    surf: &Surf,
    locked: bool,
    lifetime: ZwpPointerConstraintsV1Lifetime,
) -> Constraint {
    let constraints = CcZwpPointerConstraintsV1::new(client.bind(
        &client::pointer_constraints_unstable_v1::ZWP_POINTER_CONSTRAINTS_V1_INTERFACE,
        1,
    ));
    let events = Rc::new(RefCell::new(Vec::new()));
    let (mut l, mut c) = (None, None);
    if locked {
        let p = CcZwpLockedPointerV1::new(
            constraints
                .send_lock_pointer(&surf.surface, &sp.pointer, None, lifetime)
                .expect("lock_pointer"),
        );
        let e = events.clone();
        p.set_locked(move |_| e.borrow_mut().push("locked"));
        let e = events.clone();
        p.set_unlocked(move |_| e.borrow_mut().push("unlocked"));
        l = Some(p);
    } else {
        let p = CcZwpConfinedPointerV1::new(
            constraints
                .send_confine_pointer(&surf.surface, &sp.pointer, None, lifetime)
                .expect("confine_pointer"),
        );
        let e = events.clone();
        p.set_confined(move |_| e.borrow_mut().push("confined"));
        let e = events.clone();
        p.set_unconfined(move |_| e.borrow_mut().push("unconfined"));
        c = Some(p);
    }
    env.roundtrip(client);
    Constraint {
        _constraints: constraints,
        locked: l,
        confined: c,
        events,
    }
}

#[test]
fn pointer_constraints_set_region_moves_the_hint_into_it() {
    let env = Env::with(Protocols { layer_shell: true });
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let compositor = client.compositor();
    let layer = mapped_layer(&env, &client, &compositor, (200, 100));
    let sp = seat_pointer(&env, &client);
    let c = constraint_on(
        &env,
        &client,
        &sp,
        &layer.surf,
        true,
        ZwpPointerConstraintsV1Lifetime::PERSISTENT,
    );
    let locked = c.locked.as_ref().expect("locked");
    let constraint = G_INPUT_MANAGER.pin().constraints.at(0).lock();
    assert!(constraint.region.get().empty());

    locked.send_set_cursor_position_hint(Fixed::from_f64(5.0), Fixed::from_f64(5.0));
    let region = CcWlRegion::new(compositor.send_create_region().expect("region"));
    region.send_add(20, 20, 10, 10);
    locked.send_set_region(Some(&region));
    env.roundtrip(&client);
    assert_eq!(
        constraint.region.get().get_extents(),
        CBox::new(20.0, 20.0, 10.0, 10.0)
    );
    // the hint moved to the region's closest point
    assert_eq!(constraint.position_hint.get(), Vector2D::new(20.0, 20.0));

    // a null region clears it
    locked.send_set_region(None);
    env.roundtrip(&client);
    assert!(constraint.region.get().empty());
}

#[test]
fn pointer_constraints_confined_set_region() {
    let env = Env::with(Protocols { layer_shell: true });
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let compositor = client.compositor();
    let layer = mapped_layer(&env, &client, &compositor, (200, 100));
    let sp = seat_pointer(&env, &client);
    let c = constraint_on(
        &env,
        &client,
        &sp,
        &layer.surf,
        false,
        ZwpPointerConstraintsV1Lifetime::PERSISTENT,
    );
    let confined = c.confined.as_ref().expect("confined");
    let region = CcWlRegion::new(compositor.send_create_region().expect("region"));
    region.send_add(0, 0, 50, 50);
    confined.send_set_region(Some(&region));
    env.roundtrip(&client);
    let constraint = G_INPUT_MANAGER.pin().constraints.at(0).lock();
    assert_eq!(
        constraint.region.get().get_extents(),
        CBox::new(0.0, 0.0, 50.0, 50.0)
    );
    let surfbox = layer
        .surf
        .server
        .desktop_surface
        .pin()
        .get_surface_box_global()
        .expect("box");
    assert_eq!(
        constraint.logic_constraint_region().get_extents(),
        CBox::new(surfbox.x, surfbox.y, 50.0, 50.0)
    );
}

fn activation_events_and_lifetime(
    locked: bool,
    lifetime: ZwpPointerConstraintsV1Lifetime,
    on: &'static str,
    off: &'static str,
) {
    let env = Env::with(Protocols { layer_shell: true });
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let compositor = client.compositor();
    let layer = mapped_layer(&env, &client, &compositor, (200, 100));
    let sp = seat_pointer(&env, &client);
    let c = constraint_on(&env, &client, &sp, &layer.surf, locked, lifetime);
    let constraint = G_INPUT_MANAGER.pin().constraints.at(0).lock();
    // without the pointer focus the constraint is not active
    assert!(!constraint.is_active());
    let before = c.events.borrow().len();

    constraint.activate();
    constraint.activate(); // already active
    assert!(constraint.is_active());
    constraint.deactivate();
    constraint.deactivate(); // already inactive
    assert!(!constraint.is_active());
    env.roundtrip(&client);
    assert_eq!(c.events.borrow()[before..], [on, off]);

    let still_registered = !G_INPUT_MANAGER.pin().constraints.is_empty();
    if lifetime == ZwpPointerConstraintsV1Lifetime::ONESHOT {
        // exhausted: removed from the input manager, and it never activates
        // again
        assert!(!still_registered);
        constraint.activate();
        assert!(!constraint.is_active());
    } else {
        assert!(still_registered);
        constraint.activate();
        assert!(constraint.is_active());
    }
}

#[test]
fn pointer_constraints_persistent_lock_activates_again() {
    activation_events_and_lifetime(
        true,
        ZwpPointerConstraintsV1Lifetime::PERSISTENT,
        "locked",
        "unlocked",
    );
}

#[test]
fn pointer_constraints_oneshot_lock_is_exhausted() {
    activation_events_and_lifetime(
        true,
        ZwpPointerConstraintsV1Lifetime::ONESHOT,
        "locked",
        "unlocked",
    );
}

#[test]
fn pointer_constraints_persistent_confinement_activates_again() {
    activation_events_and_lifetime(
        false,
        ZwpPointerConstraintsV1Lifetime::PERSISTENT,
        "confined",
        "unconfined",
    );
}

#[test]
fn pointer_constraints_oneshot_confinement_is_exhausted() {
    activation_events_and_lifetime(
        false,
        ZwpPointerConstraintsV1Lifetime::ONESHOT,
        "confined",
        "unconfined",
    );
}

#[test]
fn pointer_constraints_surface_destruction_drops_the_owner() {
    let env = Env::with(Protocols { layer_shell: true });
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let compositor = client.compositor();
    let layer = mapped_layer(&env, &client, &compositor, (200, 100));
    let sp = seat_pointer(&env, &client);
    let c = constraint_on(
        &env,
        &client,
        &sp,
        &layer.surf,
        true,
        ZwpPointerConstraintsV1Lifetime::PERSISTENT,
    );
    let constraint = G_INPUT_MANAGER.pin().constraints.at(0).lock();
    constraint.activate();
    env.roundtrip(&client);

    let Layer {
        layer_surface,
        surf,
        server,
        configures,
        _texture,
    } = layer;
    drop((server, configures, _texture));
    layer_surface.send_destroy();
    surf.surface.send_destroy();
    env.roundtrip(&client);
    assert!(!constraint.owner().valid());
    assert!(!constraint.is_active());
    assert!(G_INPUT_MANAGER.pin().constraints.is_empty());
    // the client was told
    assert_eq!(c.events.borrow().last(), Some(&"unlocked"));
    // a position hint without a surface is ignored
    c.locked
        .as_ref()
        .expect("locked")
        .send_set_cursor_position_hint(Fixed::from_f64(1.0), Fixed::from_f64(1.0));
    env.roundtrip(&client);
    assert_eq!(constraint.logic_position_hint(), Vector2D::new(0.0, 0.0));
}

#[test]
fn virtual_pointer_with_a_null_output_is_unbound() {
    let env = Env::new();
    let client = env.connect();
    let (created, _l) = new_pointer_log();
    let manager = CcZwlrVirtualPointerManagerV1::new(client.bind(
        &client::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
        2,
    ));
    let vp = CcZwlrVirtualPointerV1::new(
        manager
            .send_create_virtual_pointer_with_output(None, None)
            .expect("vp"),
    );
    env.roundtrip(&client);
    let server = created.borrow().clone().expect("new_pointer");
    assert!(server.bound_output.get().expired());
    assert!(server.good());

    let mid = manager.proxy().expect("manager").id();
    manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(mid).is_none());
    // the pointer outlives its manager
    assert!(server.good());
    drop(vp);
}
