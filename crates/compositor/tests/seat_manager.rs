// HyperWM tests of the unit seat-pointer-devices: the seat manager on the
// in-process wl_seat protocol with clients on hyperwm-test-client (serials and
// pointer button serials, keyboard, pointer and touch focus and their events,
// the reset in `send_touch_cancel`, set_cursor, grabs, selections, the active
// keyboard). Expected values come from the seat manager's rules and the
// wayland.xml protocol.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

mod common;
mod seat_pointer_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::devices::i_hid::{HidBase, HidCapabilityType, HidType, IHID};
use hyperwm_compositor::devices::i_keyboard::{
    IKeyboard, KeyboardBase, i_keyboard_get_capabilities_base, i_keyboard_get_type_base,
};
use hyperwm_compositor::devices::i_pointer::{
    IPointer, PointerBase, i_pointer_get_capabilities_base, i_pointer_get_type_base,
};
use hyperwm_compositor::devices::i_touch::{
    ITouch, TouchBase, i_touch_get_capabilities_base, i_touch_get_type_base,
};
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{
    G_SEAT_MANAGER, MAX_SERIAL_STORE_LEN, SeatGrab, SetCursorEvent,
};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::seat::WlSeatResource;
use hyperwm_compositor::protocols::types::data_device::{DataSourceBase, IDataSource};
use hyperwm_protocols::wayland;
use hyperwm_test_client::client::wayland as cw;
use hyperwm_test_client::client::wayland::{
    CcWlCompositor, CcWlKeyboard, CcWlPointer, CcWlSeat, CcWlSubcompositor, CcWlSurface, CcWlTouch,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;

use common::{BoundClient, Fixture, Globals};
use seat_pointer_support::{ConfigGuard, install_config, log};

// ------------------------------------------------------------ devices

#[derive(Default)]
struct TestKeyboard {
    hid: HidBase,
    keyboard: KeyboardBase,
}

impl Object for TestKeyboard {}
hyperwm_utils::impl_castable!(TestKeyboard: dyn IHID, dyn IKeyboard);

impl IHID for TestKeyboard {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }
    fn get_capabilities(&self) -> u32 {
        i_keyboard_get_capabilities_base(self)
    }
    fn get_type(&self) -> HidType {
        i_keyboard_get_type_base(self)
    }
}

impl IKeyboard for TestKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.keyboard
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        Sp::null()
    }
}

#[derive(Default)]
struct TestPointer {
    hid: HidBase,
    pointer: PointerBase,
}

impl Object for TestPointer {}
hyperwm_utils::impl_castable!(TestPointer: dyn IHID, dyn IPointer);

impl IHID for TestPointer {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }
    fn get_capabilities(&self) -> u32 {
        i_pointer_get_capabilities_base(self)
    }
    fn get_type(&self) -> HidType {
        i_pointer_get_type_base(self)
    }
}

impl IPointer for TestPointer {
    fn pointer_base(&self) -> &PointerBase {
        &self.pointer
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IPointer> {
        Sp::null()
    }
}

#[derive(Default)]
struct TestTouch {
    hid: HidBase,
    touch: TouchBase,
}

impl Object for TestTouch {}
hyperwm_utils::impl_castable!(TestTouch: dyn IHID, dyn ITouch);

impl IHID for TestTouch {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }
    fn get_capabilities(&self) -> u32 {
        i_touch_get_capabilities_base(self)
    }
    fn get_type(&self) -> HidType {
        i_touch_get_type_base(self)
    }
}

impl ITouch for TestTouch {
    fn touch_base(&self) -> &TouchBase {
        &self.touch
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::ITouch> {
        Sp::null()
    }
}

/// A data source with no client.
#[derive(Default)]
struct TestSource {
    base: DataSourceBase,
    cancelled: Cell<u32>,
}

impl Object for TestSource {}
hyperwm_utils::impl_castable!(TestSource: dyn IDataSource);

impl IDataSource for TestSource {
    fn data_source_base(&self) -> &DataSourceBase {
        &self.base
    }
    fn mimes(&self) -> Vec<String> {
        vec!["text/plain".to_string()]
    }
    fn send(&self, _mime: &str, _fd: hyperwm_utils::os::file_descriptor::FileDescriptor) {}
    fn accepted(&self, _mime: &str) {}
    fn cancelled(&self) {
        self.cancelled.set(self.cancelled.get() + 1);
    }
    fn has_dnd(&self) -> bool {
        false
    }
    fn dnd_done(&self) -> bool {
        false
    }
    fn error(&self, _code: u32, _msg: &str) {}
}

// ------------------------------------------------------------ fixture

struct World {
    keyboard: Sp<TestKeyboard>,
    pointer: Sp<TestPointer>,
    touch: Sp<TestTouch>,
    // Dropped last: the display outlives everything above.
    _config: ConfigGuard,
    fixture: Fixture,
}

impl World {
    fn new() -> World {
        let config = install_config(&[], &[]);
        let fixture = Fixture::new(Globals {
            seat: true,
            data: true,
            seat_manager: true,
            ..Globals::surface()
        });
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));

        let keyboard = make_shared(TestKeyboard::default());
        keyboard
            .keyboard
            .self_
            .set(upcast!(keyboard.downgrade(), dyn IKeyboard));
        let pointer = make_shared(TestPointer::default());
        let touch = make_shared(TestTouch::default());
        let im = G_INPUT_MANAGER.pin();
        im.hids.push(upcast!(keyboard.downgrade(), dyn IHID));
        im.hids.push(upcast!(pointer.downgrade(), dyn IHID));
        im.hids.push(upcast!(touch.downgrade(), dyn IHID));
        im.keyboards.push(upcast!(keyboard.clone(), dyn IKeyboard));
        drop(im);
        G_SEAT_MANAGER.pin().update_capabilities(
            HidCapabilityType::Keyboard as u32
                | HidCapabilityType::Pointer as u32
                | HidCapabilityType::Touch as u32,
        );
        G_SEAT_MANAGER
            .pin()
            .set_keyboard(upcast!(keyboard.clone(), dyn IKeyboard));

        World {
            keyboard,
            pointer,
            touch,
            _config: config,
            fixture,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        pointer_manager::mgr().reset();
        G_LAYOUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SEAT_MANAGER.reset();
    }
}

/// A client with a seat, its devices and a surface, logging every event.
struct Client {
    c: BoundClient,
    comp: Sp<CcWlCompositor>,
    seat: Sp<CcWlSeat>,
    // the devices stay bound while the client lives
    _keyboard: Sp<CcWlKeyboard>,
    _pointer: Sp<CcWlPointer>,
    _touch: Sp<CcWlTouch>,
    surf: Sp<CcWlSurface>,
    surf_server: Sp<WlSurfaceResource>,
    events: Rc<RefCell<Vec<String>>>,
    enter_serials: Rc<RefCell<Vec<u32>>>,
}

fn client(w: &World, version: u32) -> Client {
    let f = &w.fixture;
    let c = f.connect();
    let comp = CcWlCompositor::new(c.bind(&cw::WL_COMPOSITOR_INTERFACE, 6));
    let seat = CcWlSeat::new(c.bind(&cw::WL_SEAT_INTERFACE, version));
    f.roundtrip(&c);
    let keyboard = CcWlKeyboard::new(seat.send_get_keyboard().expect("keyboard"));
    let pointer = CcWlPointer::new(seat.send_get_pointer().expect("pointer"));
    let touch = CcWlTouch::new(seat.send_get_touch().expect("touch"));
    let proxy = comp.send_create_surface().expect("surface");
    let id = proxy.id();
    let surf = CcWlSurface::new(proxy);
    f.roundtrip(&c);
    let surf_server =
        WlSurfaceResource::from_resource(&c.server_object(id).expect("server surface"));

    let events = log::<String>();
    let enter_serials = log::<u32>();
    let e = events.clone();
    let es = enter_serials.clone();
    keyboard.set_enter(move |_, serial, _, keys| {
        es.borrow_mut().push(serial);
        let keys: Vec<u32> = keys
            .chunks(4)
            .map(|k| u32::from_ne_bytes([k[0], k[1], k[2], k[3]]))
            .collect();
        e.borrow_mut().push(format!("kb enter {keys:?}"));
    });
    let e = events.clone();
    keyboard.set_leave(move |_, _, _| e.borrow_mut().push("kb leave".into()));
    let e = events.clone();
    keyboard.set_key(move |_, _, time, key, state| {
        e.borrow_mut()
            .push(format!("kb key {time} {key} {}", state.0))
    });
    let e = events.clone();
    keyboard.set_modifiers(move |_, _, d, l, lo, g| {
        e.borrow_mut().push(format!("kb mods {d} {l} {lo} {g}"))
    });
    let e = events.clone();
    keyboard.set_repeat_info(move |_, rate, delay| {
        e.borrow_mut().push(format!("kb repeat {rate} {delay}"))
    });
    let e = events.clone();
    keyboard.set_keymap(move |_, format, _fd, size| {
        e.borrow_mut()
            .push(format!("kb keymap {} {size}", format.0))
    });
    let e = events.clone();
    pointer.set_enter(move |_, _, _, x, y| {
        e.borrow_mut()
            .push(format!("ptr enter {} {}", x.to_f64(), y.to_f64()))
    });
    let e = events.clone();
    pointer.set_leave(move |_, _, _| e.borrow_mut().push("ptr leave".into()));
    let e = events.clone();
    pointer.set_motion(move |_, time, x, y| {
        e.borrow_mut()
            .push(format!("ptr motion {time} {} {}", x.to_f64(), y.to_f64()))
    });
    let e = events.clone();
    pointer.set_button(move |_, _, time, button, state| {
        e.borrow_mut()
            .push(format!("ptr button {time} {button} {}", state.0))
    });
    let e = events.clone();
    pointer.set_axis(move |_, time, axis, value| {
        e.borrow_mut()
            .push(format!("ptr axis {time} {} {}", axis.0, value.to_f64()))
    });
    let e = events.clone();
    pointer.set_axis_source(move |_, source| {
        e.borrow_mut().push(format!("ptr axis_source {}", source.0))
    });
    let e = events.clone();
    pointer.set_axis_stop(move |_, time, axis| {
        e.borrow_mut()
            .push(format!("ptr axis_stop {time} {}", axis.0))
    });
    let e = events.clone();
    pointer.set_axis_discrete(move |_, axis, d| {
        e.borrow_mut()
            .push(format!("ptr axis_discrete {} {d}", axis.0))
    });
    let e = events.clone();
    pointer.set_axis_value120(move |_, axis, v| {
        e.borrow_mut()
            .push(format!("ptr axis_value120 {} {v}", axis.0))
    });
    let e = events.clone();
    pointer.set_axis_relative_direction(move |_, axis, d| {
        e.borrow_mut()
            .push(format!("ptr axis_relative {} {}", axis.0, d.0))
    });
    let e = events.clone();
    pointer.set_frame(move |_| e.borrow_mut().push("ptr frame".into()));
    let e = events.clone();
    touch.set_down(move |_, _, time, _, id, x, y| {
        e.borrow_mut().push(format!(
            "touch down {time} {id} {} {}",
            x.to_f64(),
            y.to_f64()
        ))
    });
    let e = events.clone();
    touch.set_up(move |_, _, time, id| e.borrow_mut().push(format!("touch up {time} {id}")));
    let e = events.clone();
    touch.set_motion(move |_, time, id, x, y| {
        e.borrow_mut().push(format!(
            "touch motion {time} {id} {} {}",
            x.to_f64(),
            y.to_f64()
        ))
    });
    let e = events.clone();
    touch.set_frame(move |_| e.borrow_mut().push("touch frame".into()));
    let e = events.clone();
    touch.set_cancel(move |_| e.borrow_mut().push("touch cancel".into()));
    let e = events.clone();
    touch.set_shape(move |_, id, a, b| {
        e.borrow_mut()
            .push(format!("touch shape {id} {} {}", a.to_f64(), b.to_f64()))
    });
    let e = events.clone();
    touch.set_orientation(move |_, id, a| {
        e.borrow_mut()
            .push(format!("touch orientation {id} {}", a.to_f64()))
    });
    f.roundtrip(&c);
    events.borrow_mut().clear();

    Client {
        c,
        comp,
        seat,
        _keyboard: keyboard,
        _pointer: pointer,
        _touch: touch,
        surf,
        surf_server,
        events,
        enter_serials,
    }
}

impl Client {
    fn sync(&self, w: &World) -> Vec<String> {
        w.fixture.roundtrip(&self.c);
        std::mem::take(&mut *self.events.borrow_mut())
    }

    fn seat_resource(&self) -> Sp<WlSeatResource> {
        WlSeatResource::from_resource(
            self.c
                .server_object(self.seat.proxy().expect("proxy").id())
                .as_ref(),
        )
    }
}

fn seat() -> hyperwm_utils::memory::Pinned<hyperwm_compositor::managers::seat_manager::SeatManager>
{
    G_SEAT_MANAGER.pin()
}

// ------------------------------------------------------------ serials

#[test]
fn seat_manager_serials_are_recorded_per_seat_resource() {
    let w = World::new();
    let a = client(&w, 9);
    let res = a.seat_resource();

    assert_eq!(seat().next_serial(Sp::null(), false), 0);
    assert!(!seat().serial_valid(Sp::null(), 1, true));

    let s1 = seat().next_serial(res.clone(), false);
    let s2 = seat().next_serial(res.clone(), false);
    assert_ne!(s1, s2);
    assert!(seat().serial_valid(res.clone(), s1, false));
    // a valid serial is consumed with erase
    assert!(seat().serial_valid(res.clone(), s1, true));
    assert!(!seat().serial_valid(res.clone(), s1, true));
    assert!(seat().serial_valid(res.clone(), s2, true));

    // the enter serial is remembered forever
    let enter = seat().next_serial(res.clone(), true);
    assert!(seat().serial_valid(res.clone(), enter, true));
    assert!(seat().serial_valid(res.clone(), enter, true));
}

#[test]
fn seat_manager_serial_store_keeps_the_last_hundred() {
    let w = World::new();
    let a = client(&w, 9);
    let res = a.seat_resource();

    let first = seat().next_serial(res.clone(), false);
    let mut last = first;
    for _ in 0..MAX_SERIAL_STORE_LEN {
        last = seat().next_serial(res.clone(), false);
    }
    assert!(!seat().serial_valid(res.clone(), first, false));
    assert!(seat().serial_valid(res.clone(), last, false));
}

#[test]
fn seat_manager_pointer_button_serials_follow_the_surface_tree() {
    let w = World::new();
    let a = client(&w, 9);
    let res = a.seat_resource();
    let f = &w.fixture;

    // a subsurface of the client's surface
    let sub = CcWlSubcompositor::new(a.c.bind(&cw::WL_SUBCOMPOSITOR_INTERFACE, 1));
    let child_proxy = a.comp.send_create_surface().expect("surface");
    let child_id = child_proxy.id();
    let child = CcWlSurface::new(child_proxy);
    let _subsurface = sub
        .send_get_subsurface(&child, &a.surf)
        .expect("subsurface");
    let other = a.comp.send_create_surface().expect("surface");
    let other_id = other.id();
    f.roundtrip(&a.c);
    let child_server =
        WlSurfaceResource::from_resource(&a.c.server_object(child_id).expect("child"));
    let other_server =
        WlSurfaceResource::from_resource(&a.c.server_object(other_id).expect("other"));

    // serial 0, a null surface or a null seat resource are never recorded
    seat().record_pointer_button_serial(res.clone(), 0, child_server.clone(), 272);
    assert!(!seat().pointer_button_serial_valid(res.clone(), 0, a.surf_server.clone(), true));

    seat().record_pointer_button_serial(res.clone(), 41, child_server.clone(), 272);
    // the parent's tree holds the child
    assert!(seat().pointer_button_serial_valid(res.clone(), 41, a.surf_server.clone(), false));
    // an unrelated surface does not; the lookup still erases the serial
    assert!(!seat().pointer_button_serial_valid(res.clone(), 41, other_server.clone(), true));
    assert!(!seat().pointer_button_serial_valid(res.clone(), 41, a.surf_server.clone(), true));

    // clearing removes the button's serials in the tree only
    seat().record_pointer_button_serial(res.clone(), 42, child_server.clone(), 272);
    seat().record_pointer_button_serial(res.clone(), 43, child_server.clone(), 273);
    seat().record_pointer_button_serial(res.clone(), 44, other_server.clone(), 272);
    seat().clear_pointer_button_serials(res.clone(), a.surf_server.clone(), 272);
    assert!(!seat().pointer_button_serial_valid(res.clone(), 42, a.surf_server.clone(), false));
    assert!(seat().pointer_button_serial_valid(res.clone(), 43, a.surf_server.clone(), false));
    assert!(seat().pointer_button_serial_valid(res.clone(), 44, other_server.clone(), false));
}

#[test]
fn seat_manager_destroyed_seat_resource_loses_its_container() {
    let w = World::new();
    let a = client(&w, 9);
    let res = a.seat_resource();
    let serial = seat().next_serial(res.clone(), false);
    assert!(serial != 0);

    a.seat.send_release();
    w.fixture.roundtrip(&a.c);
    // the container went with the resource: the seat resource can no
    // longer be looked up by the seat protocol
    assert!(
        seat()
            .seat_resource_for_client(&a.c.tc.server_client)
            .is_null()
    );
}

// ------------------------------------------------------------ keyboard

#[test]
fn seat_manager_set_keyboard_sends_repeat_info_and_marks_the_keyboard_active() {
    let w = World::new();
    let a = client(&w, 9);
    w.keyboard.keyboard.repeat_rate.set(33);
    w.keyboard.keyboard.repeat_delay.set(444);

    // a different keyboard, then back: the active flag moves
    let other = make_shared(TestKeyboard::default());
    seat().set_keyboard(upcast!(other.clone(), dyn IKeyboard));
    assert!(other.keyboard.active.get());
    assert!(!w.keyboard.keyboard.active.get());
    seat().set_keyboard(upcast!(w.keyboard.clone(), dyn IKeyboard));
    assert!(w.keyboard.keyboard.active.get());
    assert!(!other.keyboard.active.get());

    let events = a.sync(&w);
    assert!(
        events.contains(&"kb repeat 33 444".to_string()),
        "{events:?}"
    );
}

#[test]
fn seat_manager_keyboard_focus_enters_with_keys_and_merged_modifiers() {
    let w = World::new();
    let a = client(&w, 9);
    w.keyboard.keyboard.modifiers_state.set(
        hyperwm_compositor::devices::i_keyboard::KeyboardModifiersState {
            depressed: 1,
            latched: 2,
            locked: 16,
            group: 1,
        },
    );
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    let _l = seat()
        .events
        .keyboard_focus_change
        .listen(move |_| ch.set(ch.get() + 1));

    seat().set_keyboard_focus(a.surf_server.clone());
    assert!(seat().state.borrow().keyboard_focus == a.surf_server);
    assert!(seat().state.borrow().keyboard_focus_resource == a.seat_resource());
    assert_eq!(changes.get(), 1);
    // focusing the same surface again changes nothing
    seat().set_keyboard_focus(a.surf_server.clone());
    assert_eq!(changes.get(), 1);

    let events = a.sync(&w);
    assert_eq!(events, vec!["kb enter []", "kb mods 1 2 16 1"]);
    // the enter's serial is one of the seat resource's serials
    let enter_serial = *a.enter_serials.borrow().last().expect("an enter serial");
    assert!(seat().serial_valid(a.seat_resource(), enter_serial, false));

    seat().send_keyboard_key(10, 30, 1);
    seat().send_keyboard_mods(4, 0, 0, 0);
    assert_eq!(a.sync(&w), vec!["kb key 10 30 1", "kb mods 4 0 0 0"]);

    // leaving: depressed 0, the active keyboard's other modifiers, then leave
    seat().set_keyboard_focus(Sp::null());
    assert_eq!(a.sync(&w), vec!["kb mods 0 2 16 1", "kb leave"]);
    assert_eq!(changes.get(), 2);
    assert!(
        seat()
            .state
            .borrow()
            .keyboard_focus_resource
            .lock()
            .is_null()
    );
}

#[test]
fn seat_manager_keyboard_focus_follows_surface_destruction() {
    let w = World::new();
    let a = client(&w, 9);
    seat().set_keyboard_focus(a.surf_server.clone());
    a.sync(&w);

    a.surf.send_destroy();
    w.fixture.roundtrip(&a.c);
    assert!(seat().state.borrow().keyboard_focus.lock().is_null());
}

#[test]
fn seat_manager_keyboard_focus_needs_a_keyboard_capability() {
    let w = World::new();
    let a = client(&w, 9);
    G_INPUT_MANAGER.pin().hids.clear();

    seat().set_keyboard_focus(a.surf_server.clone());
    assert!(seat().state.borrow().keyboard_focus.lock().is_null());
    assert!(a.sync(&w).is_empty());
}

#[test]
fn seat_manager_keys_go_only_to_the_focused_client() {
    let w = World::new();
    let a = client(&w, 9);
    let b = client(&w, 9);
    seat().set_keyboard_focus(a.surf_server.clone());
    a.sync(&w);
    b.sync(&w);

    seat().send_keyboard_key(1, 2, 0);
    assert_eq!(a.sync(&w), vec!["kb key 1 2 0"]);
    assert!(b.sync(&w).is_empty());
}

// ------------------------------------------------------------ pointer

#[test]
fn seat_manager_pointer_focus_enter_motion_button_and_leave() {
    let w = World::new();
    let a = client(&w, 9);
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    let _l = seat()
        .events
        .pointer_focus_change
        .listen(move |_| ch.set(ch.get() + 1));

    seat().set_pointer_focus(a.surf_server.clone(), &Vector2D::new(10.0, 20.0));
    assert_eq!(changes.get(), 1);
    assert!(seat().state.borrow().pointer_focus == a.surf_server);
    assert!(seat().state.borrow().dnd_pointer_focus == a.surf_server);
    assert_eq!(a.sync(&w), vec!["ptr enter 10 20", "ptr frame"]);

    seat().send_pointer_motion(5, Vector2D::new(11.5, 21.0));
    seat().send_pointer_button(6, 272, 1);
    seat().send_pointer_frame();
    assert_eq!(
        a.sync(&w),
        vec!["ptr motion 5 11.5 21", "ptr button 6 272 1", "ptr frame"]
    );

    seat().set_pointer_focus(Sp::null(), &Vector2D::default());
    let events = a.sync(&w);
    // wl_pointer's send_leave releases the buttons still held (no dnd), then leaves
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(
        events[0].starts_with("ptr button ") && events[0].ends_with(" 272 0"),
        "{events:?}"
    );
    assert_eq!(events[1..], ["ptr leave", "ptr frame"]);
    assert_eq!(changes.get(), 2);
}

#[test]
fn seat_manager_pointer_focus_moves_between_clients() {
    let w = World::new();
    let a = client(&w, 9);
    let b = client(&w, 9);

    seat().set_pointer_focus(a.surf_server.clone(), &Vector2D::new(1.0, 1.0));
    a.sync(&w);
    seat().set_pointer_focus(b.surf_server.clone(), &Vector2D::new(2.0, 3.0));
    // the old client gets its leave and a frame for it
    assert_eq!(a.sync(&w), vec!["ptr leave", "ptr frame"]);
    assert_eq!(b.sync(&w), vec!["ptr enter 2 3", "ptr frame"]);
}

#[test]
fn seat_manager_wheel_axis_uses_value120_from_version_8_and_discrete_before() {
    let w = World::new();
    let new = client(&w, 9);
    let old = client(&w, 7);

    for c in [&new, &old] {
        seat().set_pointer_focus(c.surf_server.clone(), &Vector2D::default());
        c.sync(&w);
        seat().send_pointer_axis(
            7,
            wayland::WlPointerAxis::VERTICAL_SCROLL,
            15.0,
            1,
            120,
            wayland::WlPointerAxisSource::WHEEL,
            wayland::WlPointerAxisRelativeDirection::INVERTED,
        );
    }
    // version 9: axis, source, relative direction, value120; then the leave when the focus moved on
    assert_eq!(
        new.sync(&w),
        vec![
            "ptr axis 7 0 15",
            "ptr axis_source 0",
            "ptr axis_relative 0 1",
            "ptr axis_value120 0 120",
            "ptr leave",
            "ptr frame",
        ]
    );
    let events = old.sync(&w);
    // version 7: axis, source, no relative direction (version 9), discrete
    assert_eq!(
        events,
        vec![
            "ptr axis 7 0 15",
            "ptr axis_source 0",
            "ptr axis_discrete 0 1"
        ]
    );
}

#[test]
fn seat_manager_wheel_axis_on_version_9() {
    let w = World::new();
    let a = client(&w, 9);
    seat().set_pointer_focus(a.surf_server.clone(), &Vector2D::default());
    a.sync(&w);

    seat().send_pointer_axis(
        7,
        wayland::WlPointerAxis::VERTICAL_SCROLL,
        15.0,
        1,
        120,
        wayland::WlPointerAxisSource::WHEEL,
        wayland::WlPointerAxisRelativeDirection::INVERTED,
    );
    assert_eq!(
        a.sync(&w),
        vec![
            "ptr axis 7 0 15",
            "ptr axis_source 0",
            "ptr axis_relative 0 1",
            "ptr axis_value120 0 120",
        ]
    );

    // a finger source with a zero value stops the axis
    seat().send_pointer_axis(
        8,
        wayland::WlPointerAxis::HORIZONTAL_SCROLL,
        0.0,
        0,
        0,
        wayland::WlPointerAxisSource::FINGER,
        wayland::WlPointerAxisRelativeDirection::IDENTICAL,
    );
    assert_eq!(
        a.sync(&w),
        vec![
            "ptr axis 8 1 0",
            "ptr axis_source 1",
            "ptr axis_relative 1 0",
            "ptr axis_stop 8 1",
        ]
    );
}

#[test]
fn seat_manager_set_cursor_is_accepted_only_from_the_pointer_focus() {
    let w = World::new();
    let a = client(&w, 9);
    let b = client(&w, 9);
    let cursors = log::<Vector2D>();
    let cl = cursors.clone();
    let _l = seat()
        .events
        .set_cursor
        .listen(move |e: &SetCursorEvent| cl.borrow_mut().push(e.hotspot));

    // nothing focused: rejected
    seat().on_set_cursor(a.seat_resource(), 1, Sp::null(), &Vector2D::new(1.0, 2.0));
    assert!(cursors.borrow().is_empty());

    seat().set_pointer_focus(a.surf_server.clone(), &Vector2D::default());
    seat().on_set_cursor(b.seat_resource(), 1, Sp::null(), &Vector2D::new(3.0, 4.0));
    assert!(cursors.borrow().is_empty());
    seat().on_set_cursor(a.seat_resource(), 1, Sp::null(), &Vector2D::new(5.0, 6.0));
    assert_eq!(*cursors.borrow(), vec![Vector2D::new(5.0, 6.0)]);
}

#[test]
fn seat_manager_resend_enter_events_reenters_both_focuses() {
    let w = World::new();
    let a = client(&w, 9);
    seat().set_keyboard_focus(a.surf_server.clone());
    seat().set_pointer_focus(a.surf_server.clone(), &Vector2D::new(4.0, 4.0));
    seat().send_pointer_motion(1, Vector2D::new(7.0, 8.0));
    a.sync(&w);

    seat().resend_enter_events();
    let events = a.sync(&w);
    assert!(events.contains(&"kb leave".to_string()), "{events:?}");
    assert!(events.contains(&"ptr leave".to_string()), "{events:?}");
    assert!(events.contains(&"kb enter []".to_string()), "{events:?}");
    // the pointer re-enters at the last motion's position
    assert!(events.contains(&"ptr enter 7 8".to_string()), "{events:?}");
}

// ------------------------------------------------------------ touch

#[test]
fn seat_manager_touch_down_motion_up_and_focus_changes() {
    let w = World::new();
    let a = client(&w, 9);
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    let _l = seat()
        .events
        .touch_focus_change
        .listen(move |_| ch.set(ch.get() + 1));

    seat().send_touch_down(a.surf_server.clone(), 1, 0, Vector2D::new(5.0, 6.0));
    seat().send_touch_down(a.surf_server.clone(), 2, 1, Vector2D::new(7.0, 8.0));
    // only the first lock changes the focus
    assert_eq!(changes.get(), 1);
    seat().send_touch_motion(3, 0, Vector2D::new(9.0, 10.0));
    seat().send_touch_shape(0, Vector2D::new(2.0, 3.0));
    seat().send_touch_orientation(0, 45.0);
    seat().send_touch_frame();
    seat().send_touch_up(4, 1);
    assert_eq!(changes.get(), 1);
    seat().send_touch_up(5, 0);
    assert_eq!(changes.get(), 2);
    // no locks left: a further up is dropped
    seat().send_touch_up(6, 0);

    assert_eq!(
        a.sync(&w),
        vec![
            "touch down 1 0 5 6",
            "touch down 2 1 7 8",
            "touch motion 3 0 9 10",
            "touch shape 0 2 3",
            "touch orientation 0 45",
            "touch frame",
            "touch up 4 1",
            "touch up 5 0",
        ]
    );
}

#[test]
fn seat_manager_touch_surface_destroy_sends_the_up() {
    let w = World::new();
    let a = client(&w, 9);
    seat().send_touch_down(a.surf_server.clone(), 100, 3, Vector2D::default());
    a.sync(&w);

    // the surface's destroy: an up 10 ms after the down, once from the
    // wl_touch resource's own listener and once from the seat manager's
    // (both are registered)
    a.surf_server.events.destroy.emit(());
    assert_eq!(a.sync(&w), vec!["touch up 110 3", "touch up 110 3"]);
}

#[test]
fn seat_manager_touch_cancel_resets_the_touch_focus() {
    let w = World::new();
    let a = client(&w, 9);
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    let _l = seat()
        .events
        .touch_focus_change
        .listen(move |_| ch.set(ch.get() + 1));

    seat().send_touch_down(a.surf_server.clone(), 1, 0, Vector2D::default());
    seat().send_touch_down(a.surf_server.clone(), 2, 1, Vector2D::default());
    assert_eq!(changes.get(), 1);
    a.sync(&w);

    seat().send_touch_cancel();
    assert_eq!(a.sync(&w), vec!["touch cancel"]);
    // The focus, its resource and the count are reset and the change is announced
    assert!(seat().state.borrow().touch_focus.lock().is_null());
    assert!(seat().state.borrow().touch_focus_resource.lock().is_null());
    assert_eq!(changes.get(), 2);

    // the seat sends no up afterwards, not even for a destroyed surface; only
    // the wl_touch resource's own destroy listener (which its cancel keeps) still sends one for its last down
    seat().send_touch_up(3, 0);
    a.surf_server.events.destroy.emit(());
    assert_eq!(a.sync(&w), vec!["touch up 12 1"]);

    // a new touch starts from a zero count: its down announces the focus again
    let b = client(&w, 9);
    seat().send_touch_down(b.surf_server.clone(), 4, 0, Vector2D::default());
    assert_eq!(changes.get(), 3);
    seat().send_touch_up(5, 0);
    assert_eq!(changes.get(), 4);
    assert_eq!(b.sync(&w), vec!["touch down 4 0 0 0", "touch up 5 0"]);
}

#[test]
fn seat_manager_touch_cancel_without_focus_does_nothing() {
    let w = World::new();
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    let _l = seat()
        .events
        .touch_focus_change
        .listen(move |_| ch.set(ch.get() + 1));

    seat().send_touch_cancel();
    assert_eq!(changes.get(), 0);
    drop(w);
}

// ------------------------------------------------------------ grabs

#[test]
fn seat_manager_grab_focuses_its_first_surface_and_refocuses_on_removal() {
    let w = World::new();
    let a = client(&w, 9);
    let b = client(&w, 9);

    let grab = make_shared(SeatGrab::default());
    grab.keyboard.set(true);
    grab.pointer.set(true);
    grab.add(a.surf_server.clone());
    grab.add(b.surf_server.clone());
    assert!(grab.accepts(a.surf_server.clone()));

    seat().set_grab(grab.clone());
    assert!(seat().seat_grab.get() == grab);
    // the surfaces have no desktop surface: none is under the pointer, so the first is focused
    assert!(seat().state.borrow().keyboard_focus == a.surf_server);
    assert!(seat().state.borrow().pointer_focus == a.surf_server);

    // removing the focused surface refocuses the grab
    grab.remove(a.surf_server.clone());
    assert!(!grab.accepts(a.surf_server.clone()));
    assert!(seat().state.borrow().keyboard_focus == b.surf_server);
    assert!(seat().state.borrow().pointer_focus == b.surf_server);
}

#[test]
fn seat_manager_ending_a_grab_runs_its_callback() {
    let w = World::new();
    let a = client(&w, 9);

    let ended = Rc::new(Cell::new(0));
    let e = ended.clone();
    let grab = make_shared(SeatGrab::default());
    grab.keyboard.set(true);
    grab.add(a.surf_server.clone());
    grab.set_callback(move || e.set(e.get() + 1));

    seat().set_grab(grab.clone());
    seat().set_grab(Sp::null());
    assert!(seat().seat_grab.get().is_null());
    assert_eq!(ended.get(), 1);

    // replacing a grab ends the old one
    let ended2 = Rc::new(Cell::new(0));
    let e2 = ended2.clone();
    let grab2 = make_shared(SeatGrab::default());
    grab2.set_callback(move || e2.set(e2.get() + 1));
    seat().set_grab(grab.clone());
    seat().set_grab(grab2.clone());
    assert_eq!(ended.get(), 2);
    assert!(seat().seat_grab.get() == grab2);
    assert_eq!(ended2.get(), 0);
}

// ------------------------------------------------------------ selections

#[test]
fn seat_manager_selection_replaces_cancels_and_clears_on_destroy() {
    let w = World::new();
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    let _l = seat()
        .events
        .set_selection
        .listen(move |_| ch.set(ch.get() + 1));

    let first = make_shared(TestSource::default());
    seat().set_current_selection(upcast!(first.clone(), dyn IDataSource));
    assert!(seat().selection.borrow().current_selection == first);
    assert_eq!(changes.get(), 1);

    // the same source again is refused
    seat().set_current_selection(upcast!(first.clone(), dyn IDataSource));
    assert_eq!(changes.get(), 1);

    let second = make_shared(TestSource::default());
    seat().set_current_selection(upcast!(second.clone(), dyn IDataSource));
    assert_eq!(first.cancelled.get(), 1);
    assert_eq!(changes.get(), 2);

    // the source's destroy clears the selection
    second.base.events.destroy.emit(());
    assert!(seat().selection.borrow().current_selection.lock().is_null());
    assert_eq!(changes.get(), 3);
    drop(w);
}

#[test]
fn seat_manager_primary_selection_replaces_cancels_and_clears_on_destroy() {
    let w = World::new();
    let changes = Rc::new(Cell::new(0));
    let ch = changes.clone();
    let _l = seat()
        .events
        .set_primary_selection
        .listen(move |_| ch.set(ch.get() + 1));

    let first = make_shared(TestSource::default());
    seat().set_current_primary_selection(upcast!(first.clone(), dyn IDataSource));
    assert!(seat().selection.borrow().current_primary_selection == first);
    let second = make_shared(TestSource::default());
    seat().set_current_primary_selection(upcast!(second.clone(), dyn IDataSource));
    assert_eq!(first.cancelled.get(), 1);
    second.base.events.destroy.emit(());
    assert!(
        seat()
            .selection
            .borrow()
            .current_primary_selection
            .lock()
            .is_null()
    );
    assert_eq!(changes.get(), 3);
    drop(w);
}

#[test]
fn seat_manager_set_mouse_and_capabilities() {
    let w = World::new();
    let a = client(&w, 9);
    let caps = log::<u32>();
    let c = caps.clone();
    a.seat
        .set_capabilities(move |_, cap| c.borrow_mut().push(cap.0));

    seat().set_mouse(upcast!(w.pointer.clone(), dyn IPointer));
    assert!(seat().mouse.get() == w.pointer);

    seat().update_capabilities(HidCapabilityType::Pointer as u32);
    w.fixture.roundtrip(&a.c);
    // wl_seat's capability bits: pointer 1, keyboard 2, touch 4
    assert_eq!(*caps.borrow(), vec![1]);
    let _ = &w.touch;
}
