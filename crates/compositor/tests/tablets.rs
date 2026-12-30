// HyperWM tests of src/managers/input/tablets.rs: tablets, tools and pads registered with the input
// manager and the tablet protocol, proximity, axes, tip and buttons, the
// disabled tablet's paths, the event bus's cancel, the tool's focus on the
// surface under the pointer, the pad's attach, and removal. The backend
// devices are plain objects implementing the backend's tablet interfaces (no
// device node is opened).
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

mod gestures_support;
mod protocols_input_support;

use protocols_input_support::*;

use hyperwm_backend::input::input::{
    ITablet, ITabletPad, ITabletTool, TabletBase, TabletPadBase, TabletToolBase,
    TabletToolType as BackendTabletToolType,
};
use hyperwm_compositor::devices::i_hid::IHID;
use hyperwm_compositor::devices::tablet::{
    Tablet, TabletAxisEvent, TabletButtonEvent, TabletProximityEvent, TabletTipEvent, TabletTool,
    tablet_tool_axes,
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

/// Drops the input manager's tablet devices before the environment goes
/// (the input manager is reset before the protocols; a tablet's
/// destructor unregisters it from the tablet protocol).
struct Devices;

impl Drop for Devices {
    fn drop(&mut self) {
        if let Some(im) = G_INPUT_MANAGER.try_pin() {
            im.tablet_pads.clear();
            im.tablet_tools.clear();
            im.tablets.clear();
        }
    }
}

fn fake_tool(type_: BackendTabletToolType) -> Sp<dyn ITabletTool> {
    let t = make_shared(FakeTool {
        base: TabletToolBase::default(),
    });
    t.base.type_.set(type_);
    upcast!(t, dyn ITabletTool)
}

/// A tablet registered with the input manager, and a pen.
fn tablet_and_pen() -> (Sp<Tablet>, Sp<dyn ITabletTool>) {
    let backend_tablet: Sp<dyn ITablet> = upcast!(
        make_shared(FakeTablet {
            base: TabletBase::default(),
        }),
        dyn ITablet
    );
    std::mem::forget(backend_tablet.clone()); // the backend owns its device
    let im = G_INPUT_MANAGER.pin();
    im.new_tablet(backend_tablet);
    let tablet = im.tablets.snapshot().last().cloned().unwrap();
    (tablet, fake_tool(BackendTabletToolType::Pen))
}

fn proximity(tablet: &Sp<Tablet>, tool: &Sp<dyn ITabletTool>, in_: bool) {
    G_INPUT_MANAGER
        .pin()
        .on_tablet_proximity(TabletProximityEvent {
            tool: tool.clone(),
            tablet: tablet.clone(),
            in_,
            ..Default::default()
        });
}

fn tool_of(tool: &Sp<dyn ITabletTool>) -> Sp<TabletTool> {
    G_INPUT_MANAGER
        .pin()
        .ensure_tablet_tool_present(tool.clone())
}

#[test]
fn a_new_tablet_is_registered_with_a_name() {
    let _env = Env::new();
    let _devices = Devices;
    let (tablet, _) = tablet_and_pen();
    let im = G_INPUT_MANAGER.pin();
    assert_eq!(im.tablets.len(), 1);
    assert!(im.hids.any(|h| *h == upcast!(tablet.downgrade(), dyn IHID)));
    assert_eq!(tablet.hid_base().config_name.get(), "fake-tablet");
    assert!(tablet.self_.get() == tablet);
}

#[test]
fn a_tool_is_created_once_per_backend_tool() {
    let _env = Env::new();
    let _devices = Devices;
    let (_tablet, pen) = tablet_and_pen();
    let a = tool_of(&pen);
    let b = tool_of(&pen);
    assert!(a == b);
    let im = G_INPUT_MANAGER.pin();
    assert_eq!(im.tablet_tools.len(), 1);
    assert_eq!(a.hid_base().config_name.get(), "fake-pen");
    drop(im);
    let eraser = fake_tool(BackendTabletToolType::Eraser);
    let c = tool_of(&eraser);
    assert!(c != a);
    assert_eq!(G_INPUT_MANAGER.pin().tablet_tools.len(), 2);
}

#[test]
fn proximity_marks_the_tool_active() {
    let _env = Env::new();
    let _devices = Devices;
    let (tablet, pen) = tablet_and_pen();
    proximity(&tablet, &pen, true);
    let tool = tool_of(&pen);
    assert!(tool.active.get());
    assert!(G_INPUT_MANAGER.pin().last_input_tablet.get());
    // nothing under the pointer: no surface
    assert!(!tool.get_surface().valid());
    proximity(&tablet, &pen, false);
    assert!(!tool.active.get());
    assert!(!G_INPUT_MANAGER.pin().last_input_tablet.get());
}

#[test]
fn axes_update_the_tool() {
    let _env = Env::new();
    let _devices = Devices;
    let (tablet, pen) = tablet_and_pen();
    let im = G_INPUT_MANAGER.pin();
    im.on_tablet_axis(TabletAxisEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        updated_axes: tablet_tool_axes::HID_TABLET_TOOL_AXIS_X
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_TILT_X
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_PRESSURE,
        axis: Vector2D::new(0.25, 0.75),
        tilt: Vector2D::new(12.0, 30.0),
        pressure: 0.5,
        ..Default::default()
    });
    let tool = tool_of(&pen);
    assert!(tool.active.get(), "x/y make the tool active");
    assert_eq!(tool.absolute_pos.get(), Vector2D::new(0.25, 0.75));
    // only tilt x was updated
    assert_eq!(tool.tilt.get(), Vector2D::new(12.0, 0.0));
    assert!(!im.last_input_touch.get());

    // only y: x keeps its value (the missing axis is NaN)
    im.on_tablet_axis(TabletAxisEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        updated_axes: tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_TILT_Y,
        axis: Vector2D::new(0.9, 0.1),
        tilt: Vector2D::new(-5.0, -7.0),
        ..Default::default()
    });
    assert_eq!(tool.absolute_pos.get(), Vector2D::new(0.25, 0.1));
    assert_eq!(tool.tilt.get(), Vector2D::new(12.0, -7.0));
}

#[test]
fn tip_and_buttons_are_tracked() {
    let _env = Env::new();
    let _devices = Devices;
    let (tablet, pen) = tablet_and_pen();
    let im = G_INPUT_MANAGER.pin();
    im.on_tablet_tip(TabletTipEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        in_: true,
        ..Default::default()
    });
    let tool = tool_of(&pen);
    assert!(tool.is_down.get());
    im.on_tablet_button(TabletButtonEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        button: 0x14b,
        down: true,
        ..Default::default()
    });
    im.on_tablet_button(TabletButtonEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        button: 0x14c,
        down: true,
        ..Default::default()
    });
    assert_eq!(tool.buttons_down.get(), vec![0x14b, 0x14c]);
    im.on_tablet_button(TabletButtonEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        button: 0x14b,
        down: false,
        ..Default::default()
    });
    assert_eq!(tool.buttons_down.get(), vec![0x14c]);
    im.on_tablet_tip(TabletTipEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        in_: false,
        ..Default::default()
    });
    assert!(!tool.is_down.get());
}

#[test]
fn a_disabled_tablet_only_releases_what_is_held() {
    let _env = Env::new();
    let _devices = Devices;
    let (tablet, pen) = tablet_and_pen();
    let im = G_INPUT_MANAGER.pin();
    // held while enabled
    proximity(&tablet, &pen, true);
    im.on_tablet_tip(TabletTipEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        in_: true,
        ..Default::default()
    });
    im.on_tablet_button(TabletButtonEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        button: 1,
        down: true,
        ..Default::default()
    });
    tablet.enabled.set(false);
    let tool = tool_of(&pen);

    // presses and axes are ignored
    im.on_tablet_button(TabletButtonEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        button: 2,
        down: true,
        ..Default::default()
    });
    im.on_tablet_axis(TabletAxisEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        updated_axes: tablet_tool_axes::HID_TABLET_TOOL_AXIS_X,
        axis: Vector2D::new(0.5, 0.5),
        ..Default::default()
    });
    assert_eq!(tool.buttons_down.get(), vec![1]);
    assert_eq!(tool.absolute_pos.get(), Vector2D::new(0.0, 0.0));

    // releases still go through
    im.on_tablet_button(TabletButtonEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        button: 1,
        down: false,
        ..Default::default()
    });
    assert!(tool.buttons_down.get().is_empty());
    im.on_tablet_tip(TabletTipEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        in_: false,
        ..Default::default()
    });
    assert!(!tool.is_down.get());
    tool.buttons_down.push(3);
    drop(im);
    proximity(&tablet, &pen, false);
    assert!(!tool.active.get());
    assert!(tool.buttons_down.get().is_empty());
    assert!(!G_INPUT_MANAGER.pin().last_input_tablet.get());
}

#[test]
fn a_cancelled_bus_event_does_nothing() {
    let _env = Env::new();
    let _devices = Devices;
    let (tablet, pen) = tablet_and_pen();
    let _l = bus()
        .events
        .input
        .tablet
        .proximity
        .listen_mut(|(_, info)| info.cancelled = true);
    proximity(&tablet, &pen, true);
    // the tool exists only once something reached it; it is not active
    let tool = tool_of(&pen);
    assert!(!tool.active.get());
}

#[test]
fn the_tool_focuses_the_surface_under_the_pointer() {
    let d = gestures_support::Desk::new();
    PROTO_TABLET.set(make_unique_cyclic(|this| {
        TabletV2Protocol::new(
            this,
            &server::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE,
            1,
            "TabletV2",
        )
    }));
    let _devices = Devices;
    let w = d.window("drawing", CBox::new(0.0, 0.0, 400.0, 300.0));
    let surface = w.wl_surface().resource();
    assert!(surface.valid());
    let (tablet, pen) = tablet_and_pen();
    proximity(&tablet, &pen, true);
    G_INPUT_MANAGER.pin().on_tablet_tip(TabletTipEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        in_: true,
        ..Default::default()
    });
    let tool = tool_of(&pen);
    // nothing under the cursor so far
    assert!(!tool.get_surface().valid());

    // the window gets the pointer focus; a motion of the pen (down, so no simulated mouse movement) focuses it
    G_SEAT_MANAGER.pin().state.borrow_mut().pointer_focus = surface.downgrade();
    G_INPUT_MANAGER.pin().on_tablet_axis(TabletAxisEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        updated_axes: tablet_tool_axes::HID_TABLET_TOOL_AXIS_X
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y,
        axis: Vector2D::new(0.1, 0.1),
        ..Default::default()
    });
    assert!(tool.get_surface() == surface);

    // away from the surface: unfocused
    clear_pointer_focus();
    G_INPUT_MANAGER.pin().on_tablet_axis(TabletAxisEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        updated_axes: tablet_tool_axes::HID_TABLET_TOOL_AXIS_X
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y,
        axis: Vector2D::new(0.5, 0.5),
        ..Default::default()
    });
    assert!(!tool.get_surface().valid());
    // the devices recheck the protocol's registered devices when they go away
    drop(tool);
    drop(tablet);
    drop(pen);
    drop(_devices);
    PROTO_TABLET.reset();
}

#[test]
fn the_session_lock_takes_the_tool_from_the_client() {
    // HyperWM (docs/DESKTOP.md, section 4.9): while locked no input reaches
    // clients but the lock screen, also from a pen that was down on a window
    // as the session locked.
    let d = gestures_support::Desk::new();
    PROTO_TABLET.set(make_unique_cyclic(|this| {
        TabletV2Protocol::new(
            this,
            &server::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE,
            1,
            "TabletV2",
        )
    }));
    let _devices = Devices;
    let w = d.window("drawing", CBox::new(0.0, 0.0, 400.0, 300.0));
    let surface = w.wl_surface().resource();
    let (tablet, pen) = tablet_and_pen();
    proximity(&tablet, &pen, true);
    G_INPUT_MANAGER.pin().on_tablet_tip(TabletTipEvent {
        tool: pen.clone(),
        tablet: tablet.clone(),
        in_: true,
        ..Default::default()
    });
    let stroke = |x: f64| {
        G_INPUT_MANAGER.pin().on_tablet_axis(TabletAxisEvent {
            tool: pen.clone(),
            tablet: tablet.clone(),
            updated_axes: tablet_tool_axes::HID_TABLET_TOOL_AXIS_X
                | tablet_tool_axes::HID_TABLET_TOOL_AXIS_Y,
            axis: Vector2D::new(x, 0.1),
            ..Default::default()
        });
    };
    // The pen draws on the window under the pointer.
    G_SEAT_MANAGER.pin().state.borrow_mut().pointer_focus = surface.downgrade();
    stroke(0.1);
    let tool = tool_of(&pen);
    assert!(tool.get_surface() == surface);
    assert!(tool.is_down.get());

    // The session locks with the pen down: the tool leaves the window, and
    // the pointer with it, so the rest of the stroke reaches it no more.
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(!tool.get_surface().valid());
    assert!(!G_SEAT_MANAGER.pin().state.borrow().pointer_focus.valid());
    stroke(0.12);
    stroke(0.14);
    assert!(!tool.get_surface().valid());

    assert!(G_SESSION_LOCK_MANAGER.pin().shell_unlock());
    drop(tool);
    drop(tablet);
    drop(pen);
    drop(_devices);
    PROTO_TABLET.reset();
    drop(w);
    drop(d);
}

#[test]
fn pads_are_registered_and_follow_their_tool() {
    let _env = Env::new();
    let _devices = Devices;
    let (_tablet, pen) = tablet_and_pen();
    let backend_pad: Sp<dyn ITabletPad> = upcast!(
        make_shared(FakePad {
            base: TabletPadBase::default(),
        }),
        dyn ITabletPad
    );
    std::mem::forget(backend_pad.clone());
    let im = G_INPUT_MANAGER.pin();
    im.new_tablet_pad(backend_pad);
    assert_eq!(im.tablet_pads.len(), 1);
    let pad = im.tablet_pads.snapshot()[0].clone();
    assert_eq!(pad.hid_base().config_name.get(), "fake-pad");
    drop(im);
    let tool = tool_of(&pen);
    pad.pad_events.attach.emit(tool.clone());
    assert!(pad.parent.get() == tool);
}

#[test]
fn a_destroyed_tablet_leaves_the_input_manager() {
    let _env = Env::new();
    let _devices = Devices;
    let (tablet, pen) = tablet_and_pen();
    let tool = tool_of(&pen);
    tablet.hid_base().events.destroy.emit(());
    tool.hid_base().events.destroy.emit(());
    let im = G_INPUT_MANAGER.pin();
    assert_eq!(im.tablets.len(), 0);
    assert_eq!(im.tablet_tools.len(), 0);
}
