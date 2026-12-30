// HyperWM tests (unit protocols-input): tablet-v2 through in-process clients
// over socketpairs. The seat's announcements of tablets, tools and pads
// with their data (pad groups, rings and strips), the tool's events
// (proximity, axes, tip, buttons, frames), the pad's buttons and mode
// switches, removal of devices, and the lifetime of every object. Backend
// devices are plain objects implementing the backend's tablet interfaces (no
// device node is opened). Expected values come from src/protocols/tablet.rs
// and tablet-v2.xml.

mod protocols_input_support;

use protocols_input_support::*;

use hyperwm_backend::input::input::{
    ITablet, ITabletPad, ITabletTool, TABLET_TOOL_CAPABILITY_PRESSURE, TABLET_TOOL_CAPABILITY_TILT,
    TabletBase, TabletPadBase, TabletPadGroup, TabletToolBase, TabletToolType,
};
use hyperwm_compositor::devices::i_hid::IHID;
use hyperwm_compositor::devices::tablet::{Tablet, TabletPad, TabletTool};
use hyperwm_test_client::client::tablet_v2::{
    CcZwpTabletManagerV2, CcZwpTabletPadGroupV2, CcZwpTabletPadRingV2, CcZwpTabletPadStripV2,
    CcZwpTabletPadV2, CcZwpTabletSeatV2, CcZwpTabletToolV2, CcZwpTabletV2,
};

struct FakeTablet {
    base: TabletBase,
}

impl Object for FakeTablet {}
hyperwm_utils::impl_castable!(FakeTablet: dyn ITablet);

impl ITablet for FakeTablet {
    fn tablet_base(&self) -> &TabletBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "Fake Tablet".to_string()
    }
}

struct FakeTool {
    base: TabletToolBase,
}

impl Object for FakeTool {}
hyperwm_utils::impl_castable!(FakeTool: dyn ITabletTool);

impl ITabletTool for FakeTool {
    fn tablet_tool_base(&self) -> &TabletToolBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "Fake Pen".to_string()
    }
}

struct FakePad {
    base: TabletPadBase,
}

impl Object for FakePad {}
hyperwm_utils::impl_castable!(FakePad: dyn ITabletPad);

impl ITabletPad for FakePad {
    fn tablet_pad_base(&self) -> &TabletPadBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "Fake Pad".to_string()
    }
}

/// The backend devices (kept alive: the protocol's devices hold them
/// weakly) and the compositor's devices.
struct Devices {
    _backend_tablet: Sp<dyn ITablet>,
    _backend_tool: Sp<dyn ITabletTool>,
    _backend_pad: Sp<dyn ITabletPad>,
    tablet: Sp<Tablet>,
    tool: Sp<TabletTool>,
    pad: Sp<TabletPad>,
}

fn devices() -> Devices {
    let t = make_shared(FakeTablet {
        base: TabletBase::default(),
    });
    t.base.usb_vendor_id.set(0x056a);
    t.base.usb_product_id.set(0x0357);
    t.base
        .paths
        .set(vec!["/dev/input/event-fake-tablet".to_owned()]);
    let backend_tablet = upcast!(t, dyn ITablet);

    let tool = make_shared(FakeTool {
        base: TabletToolBase::default(),
    });
    tool.base.type_.set(TabletToolType::Pen);
    tool.base.serial.set(0x0000_0001_0000_0002);
    tool.base.id.set(0x0000_0003_0000_0004);
    tool.base
        .capabilities
        .set(TABLET_TOOL_CAPABILITY_PRESSURE | TABLET_TOOL_CAPABILITY_TILT);
    let backend_tool = upcast!(tool, dyn ITabletTool);

    let pad = make_shared(FakePad {
        base: TabletPadBase::default(),
    });
    pad.base.buttons.set(4);
    pad.base
        .paths
        .set(vec!["/dev/input/event-fake-pad".to_owned()]);
    pad.base.groups.set(vec![make_shared(TabletPadGroup {
        buttons: vec![0, 1, 2],
        strips: vec![0],
        rings: vec![0, 1],
        modes: 3,
    })]);
    let backend_pad = upcast!(pad, dyn ITabletPad);

    Devices {
        tablet: Tablet::create(backend_tablet.clone()),
        tool: TabletTool::create(backend_tool.clone()),
        pad: TabletPad::create(backend_pad.clone()),
        _backend_tablet: backend_tablet,
        _backend_tool: backend_tool,
        _backend_pad: backend_pad,
    }
}

#[derive(Default)]
struct TabletLog {
    name: Vec<String>,
    id: Vec<(u32, u32)>,
    path: Vec<String>,
    done: u32,
    removed: u32,
}

#[derive(Default)]
struct ToolLog {
    type_: Vec<u32>,
    hardware_serial: Vec<(u32, u32)>,
    hardware_id: Vec<(u32, u32)>,
    capabilities: Vec<u32>,
    done: u32,
    removed: u32,
    proximity_in: Vec<(u32, u32, u32)>,
    proximity_out: u32,
    down: Vec<u32>,
    up: u32,
    motion: Vec<(f64, f64)>,
    pressure: Vec<u32>,
    distance: Vec<u32>,
    tilt: Vec<(f64, f64)>,
    rotation: Vec<f64>,
    slider: Vec<i32>,
    wheel: Vec<(f64, i32)>,
    buttons: Vec<(u32, u32, u32)>,
    frames: u32,
}

#[derive(Default)]
struct PadLog {
    paths: Vec<String>,
    buttons_count: Vec<u32>,
    done: u32,
    removed: u32,
    buttons: Vec<(u32, u32, u32)>,
    group_buttons: Vec<Vec<i32>>,
    group_modes: Vec<u32>,
    group_done: u32,
    rings: u32,
    strips: u32,
    mode_switch: Vec<(u32, u32, u32)>,
}

/// A client's tablet seat with every object it announced.
struct Seat {
    manager: Sp<CcZwpTabletManagerV2>,
    seat: Sp<CcZwpTabletSeatV2>,
    tablets: Rc<RefCell<Vec<Sp<CcZwpTabletV2>>>>,
    tools: Rc<RefCell<Vec<Sp<CcZwpTabletToolV2>>>>,
    pads: Rc<RefCell<Vec<Sp<CcZwpTabletPadV2>>>>,
    objects: Rc<RefCell<Vec<Box<dyn std::any::Any>>>>,
    tablet_log: Rc<RefCell<TabletLog>>,
    tool_log: Rc<RefCell<ToolLog>>,
    pad_log: Rc<RefCell<PadLog>>,
}

fn tablet_seat(env: &Env, client: &Client, wl_seat: &CcWlSeat) -> Seat {
    let manager = CcZwpTabletManagerV2::new(
        client.bind(&client::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE, 1),
    );
    let seat = CcZwpTabletSeatV2::new(
        manager
            .send_get_tablet_seat(wl_seat)
            .expect("get_tablet_seat"),
    );
    let tablets = Rc::new(RefCell::new(Vec::new()));
    let tools = Rc::new(RefCell::new(Vec::new()));
    let pads = Rc::new(RefCell::new(Vec::new()));
    let objects: Rc<RefCell<Vec<Box<dyn std::any::Any>>>> = Rc::new(RefCell::new(Vec::new()));
    let tablet_log = Rc::new(RefCell::new(TabletLog::default()));
    let tool_log = Rc::new(RefCell::new(ToolLog::default()));
    let pad_log = Rc::new(RefCell::new(PadLog::default()));

    let (ts, l) = (tablets.clone(), tablet_log.clone());
    seat.set_tablet_added(move |_, proxy| {
        let t = CcZwpTabletV2::new(proxy.clone());
        let ll = l.clone();
        t.set_name(move |_, n| ll.borrow_mut().name.push(n.to_owned()));
        let ll = l.clone();
        t.set_id(move |_, v, p| ll.borrow_mut().id.push((v, p)));
        let ll = l.clone();
        t.set_path(move |_, p| ll.borrow_mut().path.push(p.to_owned()));
        let ll = l.clone();
        t.set_done(move |_| ll.borrow_mut().done += 1);
        let ll = l.clone();
        t.set_removed(move |_| ll.borrow_mut().removed += 1);
        ts.borrow_mut().push(t);
    });

    let (ts, l) = (tools.clone(), tool_log.clone());
    seat.set_tool_added(move |_, proxy| {
        let t = CcZwpTabletToolV2::new(proxy.clone());
        let ll = l.clone();
        t.set_type(move |_, ty| ll.borrow_mut().type_.push(ty.0));
        let ll = l.clone();
        t.set_hardware_serial(move |_, hi, lo| ll.borrow_mut().hardware_serial.push((hi, lo)));
        let ll = l.clone();
        t.set_hardware_id_wacom(move |_, hi, lo| ll.borrow_mut().hardware_id.push((hi, lo)));
        let ll = l.clone();
        t.set_capability(move |_, c| ll.borrow_mut().capabilities.push(c.0));
        let ll = l.clone();
        t.set_done(move |_| ll.borrow_mut().done += 1);
        let ll = l.clone();
        t.set_removed(move |_| ll.borrow_mut().removed += 1);
        let ll = l.clone();
        t.set_proximity_in(move |_, serial, tablet, surface| {
            ll.borrow_mut().proximity_in.push((
                serial,
                tablet.map(|p| p.id()).unwrap_or(0),
                surface.map(|p| p.id()).unwrap_or(0),
            ))
        });
        let ll = l.clone();
        t.set_proximity_out(move |_| ll.borrow_mut().proximity_out += 1);
        let ll = l.clone();
        t.set_down(move |_, s| ll.borrow_mut().down.push(s));
        let ll = l.clone();
        t.set_up(move |_| ll.borrow_mut().up += 1);
        let ll = l.clone();
        t.set_motion(move |_, x, y| ll.borrow_mut().motion.push((x.to_f64(), y.to_f64())));
        let ll = l.clone();
        t.set_pressure(move |_, p| ll.borrow_mut().pressure.push(p));
        let ll = l.clone();
        t.set_distance(move |_, d| ll.borrow_mut().distance.push(d));
        let ll = l.clone();
        t.set_tilt(move |_, x, y| ll.borrow_mut().tilt.push((x.to_f64(), y.to_f64())));
        let ll = l.clone();
        t.set_rotation(move |_, r| ll.borrow_mut().rotation.push(r.to_f64()));
        let ll = l.clone();
        t.set_slider(move |_, s| ll.borrow_mut().slider.push(s));
        let ll = l.clone();
        t.set_wheel(move |_, d, c| ll.borrow_mut().wheel.push((d.to_f64(), c)));
        let ll = l.clone();
        t.set_button(move |_, s, b, st| ll.borrow_mut().buttons.push((s, b, st.0)));
        let ll = l.clone();
        t.set_frame(move |_, _| ll.borrow_mut().frames += 1);
        ts.borrow_mut().push(t);
    });

    let (ps, l, objs) = (pads.clone(), pad_log.clone(), objects.clone());
    seat.set_pad_added(move |_, proxy| {
        let p = CcZwpTabletPadV2::new(proxy.clone());
        let ll = l.clone();
        p.set_path(move |_, s| ll.borrow_mut().paths.push(s.to_owned()));
        let ll = l.clone();
        p.set_buttons(move |_, n| ll.borrow_mut().buttons_count.push(n));
        let ll = l.clone();
        p.set_done(move |_| ll.borrow_mut().done += 1);
        let ll = l.clone();
        p.set_removed(move |_| ll.borrow_mut().removed += 1);
        let ll = l.clone();
        p.set_button(move |_, t, b, s| ll.borrow_mut().buttons.push((t, b, s.0)));
        let (ll, oo) = (l.clone(), objs.clone());
        p.set_group(move |_, gp| {
            let g = CcZwpTabletPadGroupV2::new(gp.clone());
            let lg = ll.clone();
            g.set_buttons(move |_, bytes| {
                let v = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| i32::from_ne_bytes(*c))
                    .collect();
                lg.borrow_mut().group_buttons.push(v)
            });
            let lg = ll.clone();
            g.set_modes(move |_, m| lg.borrow_mut().group_modes.push(m));
            let lg = ll.clone();
            g.set_done(move |_| lg.borrow_mut().group_done += 1);
            let lg = ll.clone();
            g.set_mode_switch(move |_, t, s, m| lg.borrow_mut().mode_switch.push((t, s, m)));
            let (lg, o2) = (ll.clone(), oo.clone());
            g.set_ring(move |_, rp| {
                lg.borrow_mut().rings += 1;
                o2.borrow_mut()
                    .push(Box::new(CcZwpTabletPadRingV2::new(rp.clone())));
            });
            let (lg, o2) = (ll.clone(), oo.clone());
            g.set_strip(move |_, sp| {
                lg.borrow_mut().strips += 1;
                o2.borrow_mut()
                    .push(Box::new(CcZwpTabletPadStripV2::new(sp.clone())));
            });
            oo.borrow_mut().push(Box::new(g));
        });
        ps.borrow_mut().push(p);
    });

    env.roundtrip(client);
    Seat {
        manager,
        seat,
        tablets,
        tools,
        pads,
        objects,
        tablet_log,
        tool_log,
        pad_log,
    }
}

/// Dispatches the event loop until the queued frames went out.
fn flush_frames(env: &Env, client: &Client) {
    let _ = env.wait_for(client, 20, || false);
}

#[test]
fn tablet_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("zwp_tablet_manager_v2"), Some(1));
}

#[test]
fn tablet_seat_announces_the_registered_devices_with_their_data() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);

    assert_eq!(s.tablets.borrow().len(), 1);
    assert_eq!(s.tools.borrow().len(), 1);
    assert_eq!(s.pads.borrow().len(), 1);

    let tl = s.tablet_log.borrow();
    assert_eq!(tl.name, vec![d.tablet.hid_base().device_name.get()]);
    assert_eq!(tl.id, vec![(0x056a, 0x0357)]);
    assert_eq!(tl.path, vec!["/dev/input/event-fake-tablet".to_owned()]);
    assert_eq!(tl.done, 1);

    let tool = s.tool_log.borrow();
    assert_eq!(tool.type_, vec![0x140]); // ZWP_TABLET_TOOL_V2_TYPE_PEN
    assert_eq!(tool.hardware_serial, vec![(1, 2)]);
    assert_eq!(tool.hardware_id, vec![(3, 4)]);
    // the capabilities in send_data's order: distance, pressure, rotation,
    // slider, tilt, wheel
    assert_eq!(tool.capabilities, vec![2, 1]); // PRESSURE, TILT
    assert_eq!(tool.done, 1);

    let pad = s.pad_log.borrow();
    assert_eq!(pad.paths, vec!["/dev/input/event-fake-pad".to_owned()]);
    assert_eq!(pad.buttons_count, vec![4]);
    assert_eq!(pad.group_modes, vec![3]);
    assert_eq!(pad.group_buttons, vec![vec![0, 1, 2]]);
    assert_eq!(pad.strips, 1);
    assert_eq!(pad.rings, 2);
    assert_eq!(pad.group_done, 1);
    assert_eq!(pad.done, 1);
    drop((tl, tool, pad));
    drop(s);
    drop(d);
}

#[test]
fn tablet_devices_registered_later_reach_existing_seats() {
    let env = Env::new();
    let client = env.connect();
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    assert!(s.tablets.borrow().is_empty());
    let d = devices();
    env.roundtrip(&client);
    assert_eq!(s.tablets.borrow().len(), 1);
    assert_eq!(s.tools.borrow().len(), 1);
    assert_eq!(s.pads.borrow().len(), 1);
    drop(d);
}

#[test]
fn tablet_tool_events_follow_proximity() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    let proto = PROTO_TABLET.pin();

    // events without proximity reach nobody
    proto.motion(d.tool.clone(), Vector2D::new(1.0, 2.0));
    proto.pressure(d.tool.clone(), 0.5);
    drop(proto);
    flush_frames(&env, &client);
    assert!(s.tool_log.borrow().motion.is_empty());
    assert_eq!(s.tool_log.borrow().frames, 0);

    let proto = PROTO_TABLET.pin();
    proto.proximity_in(d.tool.clone(), d.tablet.clone(), surf.server.clone());
    // a second proximity in on the same surface sends nothing new
    proto.proximity_in(d.tool.clone(), d.tablet.clone(), surf.server.clone());
    proto.motion(d.tool.clone(), Vector2D::new(10.5, 20.25));
    proto.pressure(d.tool.clone(), 0.5);
    proto.pressure(d.tool.clone(), 2.0); // clamped
    proto.distance(d.tool.clone(), -1.0); // clamped
    proto.tilt(d.tool.clone(), Vector2D::new(15.0, -30.0));
    proto.rotation(d.tool.clone(), 90.0);
    proto.slider(d.tool.clone(), -0.5);
    proto.wheel(d.tool.clone(), 15.0);
    proto.down(d.tool.clone());
    proto.button_tool(d.tool.clone(), 331, 1); // BTN_STYLUS pressed
    proto.button_tool(d.tool.clone(), 331, 0);
    proto.up(d.tool.clone());
    drop(proto);
    flush_frames(&env, &client);
    {
        let t = s.tool_log.borrow();
        let tablet_id = s.tablets.borrow()[0].proxy().expect("tablet").id();
        let surface_id = surf.surface.proxy().expect("surface").id();
        // proximityIn starts with proximityOut(tool), which also forgets the
        // last surface: the second call leaves (with its frame) and enters
        // again
        assert_eq!(t.proximity_out, 1);
        assert_eq!(t.proximity_in.len(), 2);
        assert_eq!(
            (t.proximity_in[1].1, t.proximity_in[1].2),
            (tablet_id, surface_id)
        );
        assert_eq!(t.motion, vec![(10.5, 20.25)]);
        assert_eq!(t.pressure, vec![32767, 65535]);
        assert_eq!(t.distance, vec![0]);
        assert_eq!(t.tilt, vec![(15.0, -30.0)]);
        assert_eq!(t.rotation, vec![90.0]);
        assert_eq!(t.slider, vec![-32767]);
        assert_eq!(t.wheel, vec![(15.0, 0)]);
        assert_eq!(t.down.len(), 1);
        assert_eq!(t.buttons.len(), 2);
        assert_eq!((t.buttons[0].1, t.buttons[0].2), (331, 1));
        assert_eq!((t.buttons[1].1, t.buttons[1].2), (331, 0));
        assert_eq!(t.up, 1);
        // the proximity out's own frame, then all the rest in one frame
        assert_eq!(t.frames, 2);
    }

    // proximity out sends its frame at once
    PROTO_TABLET.pin().proximity_out(d.tool.clone());
    env.roundtrip(&client);
    {
        let t = s.tool_log.borrow();
        assert_eq!(t.proximity_out, 2);
        assert_eq!(t.frames, 3);
    }
    // and events no longer reach it
    PROTO_TABLET
        .pin()
        .motion(d.tool.clone(), Vector2D::new(1.0, 1.0));
    flush_frames(&env, &client);
    assert_eq!(s.tool_log.borrow().motion.len(), 1);
    drop(d);
}

#[test]
fn tablet_proximity_in_on_another_surface_leaves_the_first() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let compositor = client.compositor();
    let a = create_surface(&env, &client, &compositor);
    let b = create_surface(&env, &client, &compositor);
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    PROTO_TABLET
        .pin()
        .proximity_in(d.tool.clone(), d.tablet.clone(), a.server.clone());
    PROTO_TABLET
        .pin()
        .proximity_in(d.tool.clone(), d.tablet.clone(), b.server.clone());
    flush_frames(&env, &client);
    let t = s.tool_log.borrow();
    assert_eq!(t.proximity_in.len(), 2);
    assert_eq!(t.proximity_out, 1);
    assert_eq!(t.proximity_in[1].2, b.surface.proxy().expect("b").id());
    drop(t);
    drop(d);
}

#[test]
fn tablet_proximity_needs_the_surfaces_client_to_have_a_seat() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let other = env.connect();
    let compositor = other.compositor();
    let surf = create_surface(&env, &other, &compositor);
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    // the surface belongs to a client without a tablet seat
    PROTO_TABLET
        .pin()
        .proximity_in(d.tool.clone(), d.tablet.clone(), surf.server.clone());
    flush_frames(&env, &client);
    assert!(s.tool_log.borrow().proximity_in.is_empty());
    drop(d);
}

#[test]
fn tablet_pad_buttons_and_mode_switch() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    PROTO_TABLET.pin().button_pad(d.pad.clone(), 2, 1234, 1);
    // the pad resource's group list is never filled (create_group
    // adds to the protocol's list only), so mode() logs and sends nothing
    PROTO_TABLET.pin().mode(d.pad.clone(), 0, 1, 1235);
    // rings and strips are stubs
    PROTO_TABLET.pin().ring(d.pad.clone(), 0, 0.5, true, 1);
    PROTO_TABLET.pin().strip(d.pad.clone(), 0, 0.5, true, 1);
    env.roundtrip(&client);
    let p = s.pad_log.borrow();
    assert_eq!(p.buttons, vec![(1234, 2, 1)]);
    assert!(p.mode_switch.is_empty());
    drop(p);
    drop(d);
}

#[test]
fn tablet_unregistering_devices_sends_removed() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    let proto = PROTO_TABLET.pin();
    proto.unregister_device_tablet(d.tablet.clone());
    proto.unregister_device_tool(d.tool.clone());
    proto.unregister_device_pad(d.pad.clone());
    drop(proto);
    env.roundtrip(&client);
    assert_eq!(s.tablet_log.borrow().removed, 1);
    assert_eq!(s.tool_log.borrow().removed, 1);
    assert_eq!(s.pad_log.borrow().removed, 1);

    // a new seat no longer learns of them
    let s2 = tablet_seat(&env, &client, &wl_seat);
    assert!(s2.tablets.borrow().is_empty());
    assert!(s2.tools.borrow().is_empty());
    assert!(s2.pads.borrow().is_empty());

    // the devices' destruction rechecks: the removed resources are inert,
    // nothing is sent twice
    drop(d);
    env.roundtrip(&client);
    assert_eq!(s.tablet_log.borrow().removed, 1);
    assert_eq!(s.tool_log.borrow().removed, 1);
    assert_eq!(s.pad_log.borrow().removed, 1);
}

#[test]
fn tablet_destroyed_devices_are_removed_and_a_current_tool_leaves() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    PROTO_TABLET
        .pin()
        .proximity_in(d.tool.clone(), d.tablet.clone(), surf.server.clone());
    flush_frames(&env, &client);
    assert_eq!(s.tool_log.borrow().frames, 1);

    // the compositor's devices go (recheck_registered_devices from their
    // destructors)
    let Devices {
        tablet,
        tool,
        pad,
        _backend_tablet,
        _backend_tool,
        _backend_pad,
    } = d;
    drop((tablet, tool, pad));
    env.roundtrip(&client);
    let t = s.tool_log.borrow();
    assert_eq!(t.proximity_out, 1);
    assert_eq!(t.frames, 2);
    assert_eq!(t.removed, 1);
    assert_eq!(s.tablet_log.borrow().removed, 1);
    assert_eq!(s.pad_log.borrow().removed, 1);
}

#[test]
fn tablet_destroy_requests_free_the_objects() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    let ids: Vec<u32> = vec![
        s.tablets.borrow()[0].proxy().expect("tablet").id(),
        s.tools.borrow()[0].proxy().expect("tool").id(),
        s.pads.borrow()[0].proxy().expect("pad").id(),
    ];
    for id in &ids {
        assert!(client.server_object(*id).is_some());
    }
    s.tablets.borrow()[0].send_destroy();
    s.tools.borrow()[0].send_destroy();
    s.pads.borrow()[0].send_destroy();
    env.roundtrip(&client);
    for id in &ids {
        assert!(client.server_object(*id).is_none());
    }
    // events for the destroyed tool reach nobody
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    PROTO_TABLET
        .pin()
        .proximity_in(d.tool.clone(), d.tablet.clone(), surf.server.clone());
    flush_frames(&env, &client);
    assert!(s.tool_log.borrow().proximity_in.is_empty());

    let seat_id = s.seat.proxy().expect("seat").id();
    s.seat.send_destroy();
    let manager_id = s.manager.proxy().expect("manager").id();
    s.manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(seat_id).is_none());
    assert!(client.server_object(manager_id).is_none());
    drop(s.objects);
    drop(d);
}

#[test]
fn tablet_tool_set_cursor_needs_the_pointer_focus() {
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let compositor = client.compositor();
    let cursor = create_surface(&env, &client, &compositor);
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    env.roundtrip(&client);
    // without the pointer focus the request is ignored
    s.tools.borrow()[0].send_set_cursor(1, Some(&cursor.surface), 2, 3);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    // with the client's pointer focus it reaches the input manager
    let focused = create_surface(&env, &client, &compositor);
    let server_seat = server_seat(&client, &wl_seat);
    set_pointer_focus(&focused.server, &server_seat);
    s.tools.borrow()[0].send_set_cursor(2, None, 0, 0);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    clear_pointer_focus();
    drop(d);
}

#[test]
fn tablet_tool_gets_a_cursor_shape_device() {
    use hyperwm_compositor::protocols::cursor_shape::SetShapeEvent;
    use hyperwm_test_client::client::cursor_shape_v1::{
        CcWpCursorShapeDeviceV1, CcWpCursorShapeManagerV1, WpCursorShapeDeviceV1Shape,
    };
    let env = Env::new();
    let d = devices();
    let client = env.connect();
    let wl_seat = client.seat();
    let s = tablet_seat(&env, &client, &wl_seat);
    let events: Rc<RefCell<Vec<SetShapeEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    let _l = PROTO_CURSOR_SHAPE
        .pin()
        .events
        .set_shape
        .listen(move |ev| e.borrow_mut().push(ev.clone()));
    let manager = CcWpCursorShapeManagerV1::new(client.bind(
        &client::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
        2,
    ));
    let tool = s.tools.borrow()[0].clone();
    let device = CcWpCursorShapeDeviceV1::new(
        manager
            .send_get_tablet_tool_v2(&tool)
            .expect("get_tablet_tool_v2"),
    );
    device.send_set_shape(1, WpCursorShapeDeviceV1Shape::TEXT);
    env.roundtrip(&client);
    let events = events.borrow();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].shape_name, "text");
    assert_eq!(events[0].client.as_ref(), Some(&client.tc.server_client));
    drop(d);
}
