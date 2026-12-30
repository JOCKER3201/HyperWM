// HyperWM tests of the unit seat-pointer-devices: the virtual keyboard and the
// virtual pointer on the resources of in-process
// virtual-keyboard-unstable-v1 and wlr-virtual-pointer-unstable-v1 clients
// over socketpairs: names, the share_states setting, the client, the
// keymap override, keys and modifiers, every forwarded pointer event with
// the device filled in, and the resource's destruction. Expected values
// come from the virtual devices' and the keyboard base's rules.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

mod common;
mod seat_pointer_support;

use std::cell::RefCell;
use std::os::fd::AsFd;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::devices::i_hid::IHID;
use hyperwm_compositor::devices::i_keyboard::{
    IKeyboard, KeyboardKeyEvent, KeyboardModifiersEvent,
};
use hyperwm_compositor::devices::i_pointer::IPointer;
use hyperwm_compositor::devices::virtual_keyboard::VirtualKeyboard;
use hyperwm_compositor::devices::virtual_pointer::VirtualPointer;
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::protocols::virtual_keyboard::{
    PROTO_VIRTUAL_KEYBOARD, VirtualKeyboardProtocol, VirtualKeyboardV1Resource,
};
use hyperwm_compositor::protocols::virtual_pointer::{
    PROTO_VIRTUAL_POINTER, VirtualPointerProtocol, VirtualPointerV1Resource,
};
use hyperwm_protocols as server;
use hyperwm_test_client::Fixed;
use hyperwm_test_client::client;
use hyperwm_test_client::client::virtual_keyboard_unstable_v1::{
    CcZwpVirtualKeyboardManagerV1, CcZwpVirtualKeyboardV1,
};
use hyperwm_test_client::client::wayland::{
    CcWlSeat, WlPointerAxis, WlPointerAxisSource, WlPointerButtonState,
};
use hyperwm_test_client::client::wlr_virtual_pointer_unstable_v1::{
    CcZwlrVirtualPointerManagerV1, CcZwlrVirtualPointerV1,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, make_unique, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use seat_pointer_support::{ConfigGuard, install_config};

/// A self-contained XKB keymap (no include files): two keys, one type.
const KEYMAP: &str = "xkb_keymap {\n\
    xkb_keycodes \"test\" { minimum = 8; maximum = 255; <AE01> = 10; <LFSH> = 50; };\n\
    xkb_types \"test\" { type \"ONE_LEVEL\" { modifiers = none; level_name[Level1] = \"Any\"; }; };\n\
    xkb_compat \"test\" { };\n\
    xkb_symbols \"test\" { key <AE01> { [ 1 ] }; key <LFSH> { [ Shift_L ] }; };\n\
};\n";

/// The display, the core globals and both virtual device protocols
/// (zwp_virtual_keyboard_manager_v1 1,
/// zwlr_virtual_pointer_manager_v1 2).
struct World {
    fixture: common::Fixture,
    _config: ConfigGuard,
}

impl World {
    fn new(device: &[(&str, &str, i64)]) -> World {
        // a fixed keyboard name: not named after the test process
        let config = install_config(&[("misc:name_vk_after_proc", ConfigData::Int(0))], device);
        let fixture = common::Fixture::new(common::Globals::all());
        // updating the keyboard LEDs asks the input manager about virtual keyboards
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        PROTO_VIRTUAL_KEYBOARD.set(make_unique_cyclic(|this| {
            VirtualKeyboardProtocol::new(
                this,
                &server::virtual_keyboard_unstable_v1::ZWP_VIRTUAL_KEYBOARD_MANAGER_V1_INTERFACE,
                1,
                "VirtualKeyboard",
            )
        }));
        PROTO_VIRTUAL_POINTER.set(make_unique_cyclic(|this| {
            VirtualPointerProtocol::new(
                this,
                &server::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
                2,
                "VirtualPointer",
            )
        }));
        World {
            fixture,
            _config: config,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
        PROTO_VIRTUAL_POINTER.reset();
        PROTO_VIRTUAL_KEYBOARD.reset();
        G_INPUT_MANAGER.reset();
    }
}

/// A memfd holding `text` with a trailing NUL, as clients send keymaps.
fn keymap_fd(text: &str) -> (std::os::fd::OwnedFd, u32) {
    let fd = rustix::fs::memfd_create("keymap", rustix::fs::MemfdFlags::CLOEXEC).expect("memfd");
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    rustix::io::write(&fd, &bytes).expect("write keymap");
    (fd, bytes.len() as u32)
}

struct Vk {
    _manager: Sp<CcZwpVirtualKeyboardManagerV1>,
    _seat: Sp<CcWlSeat>,
    vk: Sp<CcZwpVirtualKeyboardV1>,
    server: Sp<VirtualKeyboardV1Resource>,
}

fn virtual_keyboard(w: &World, c: &common::BoundClient) -> Vk {
    let seat = CcWlSeat::new(c.bind(&client::wayland::WL_SEAT_INTERFACE, 9));
    let created: Rc<RefCell<Option<Sp<VirtualKeyboardV1Resource>>>> = Rc::new(RefCell::new(None));
    let cr = created.clone();
    let _new = PROTO_VIRTUAL_KEYBOARD
        .pin()
        .events
        .new_keyboard
        .listen(move |k| *cr.borrow_mut() = Some(k.clone()));
    let manager = CcZwpVirtualKeyboardManagerV1::new(c.bind(
        &client::virtual_keyboard_unstable_v1::ZWP_VIRTUAL_KEYBOARD_MANAGER_V1_INTERFACE,
        1,
    ));
    let vk = CcZwpVirtualKeyboardV1::new(
        manager
            .send_create_virtual_keyboard(&seat)
            .expect("create_virtual_keyboard"),
    );
    w.fixture.roundtrip(c);
    let server = created.borrow().clone().expect("new_keyboard emitted");
    Vk {
        _manager: manager,
        _seat: seat,
        vk,
        server,
    }
}

fn send_keymap(vk: &CcZwpVirtualKeyboardV1, text: &str) {
    let (fd, len) = keymap_fd(text);
    vk.send_keymap(1, fd.as_fd(), len); // WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1
}

// ------------------------------------------------------------ keyboard

#[test]
fn virtual_keyboard_takes_its_name_client_and_share_states_from_the_resource() {
    let w = World::new(&[]);
    let c = w.fixture.connect();
    let vk = virtual_keyboard(&w, &c);
    let device = VirtualKeyboard::create(vk.server.clone());

    assert!(device.is_virtual());
    assert!(device.backend_device().is_null());
    assert_eq!(
        device.hid_base().device_name.get(),
        "hyperwm-virtual-keyboard"
    );
    assert_eq!(device.get_client().as_ref(), Some(&c.tc.server_client));
    // input:virtualkeyboard:share_states defaults to 2: shared, and auto
    // (set_share_states_auto changes it)
    assert!(device.share_states());
    device.set_share_states_auto(false);
    assert!(!device.share_states());
    // the self pointer is set by create
    assert!(device.keyboard_base().self_.lock().valid());
}

#[test]
fn virtual_keyboard_share_states_follows_its_device_setting() {
    let w = World::new(&[("hyperwm-virtual-keyboard", "share_states", 0)]);
    let c = w.fixture.connect();
    let vk = virtual_keyboard(&w, &c);
    let device = VirtualKeyboard::create(vk.server.clone());
    // 0: not shared, not auto
    assert!(!device.share_states());
    device.set_share_states_auto(true);
    assert!(!device.share_states());

    let w2 = {
        drop(device);
        drop(vk);
        drop(c);
        drop(w);
        World::new(&[("hyperwm-virtual-keyboard", "share_states", 1)])
    };
    let c = w2.fixture.connect();
    let vk = virtual_keyboard(&w2, &c);
    let device = VirtualKeyboard::create(vk.server.clone());
    // 1: shared, not auto
    assert!(device.share_states());
    device.set_share_states_auto(false);
    assert!(device.share_states());
}

#[test]
fn virtual_keyboard_keymap_overrides_the_configured_one() {
    let w = World::new(&[]);
    let c = w.fixture.connect();
    let vk = virtual_keyboard(&w, &c);
    let device = VirtualKeyboard::create(vk.server.clone());
    let keymaps = Rc::new(RefCell::new(0));
    let k = keymaps.clone();
    let _l = device
        .keyboard_base()
        .keyboard_events
        .keymap
        .listen(move |e| {
            assert!(e.keymap.is_some());
            *k.borrow_mut() += 1;
        });

    send_keymap(&vk.vk, KEYMAP);
    w.fixture.roundtrip(&c);

    let base = device.keyboard_base();
    assert_eq!(*keymaps.borrow(), 1);
    assert!(base.keymap_overridden.get());
    assert!(base.xkb_keymap.get().is_some());
    assert!(base.xkb_state.get().is_some());
    // update_keymap_fd: the keymap text and its descriptor
    assert!(base.xkb_keymap_string.get().contains("xkb_keymap"));
    assert!(base.xkb_keymap_fd.borrow().is_valid());
}

#[test]
fn virtual_keyboard_keys_and_modifiers_update_its_state() {
    let w = World::new(&[]);
    let c = w.fixture.connect();
    let vk = virtual_keyboard(&w, &c);
    let device = VirtualKeyboard::create(vk.server.clone());
    let keys: Rc<RefCell<Vec<KeyboardKeyEvent>>> = Rc::default();
    let mods: Rc<RefCell<Vec<KeyboardModifiersEvent>>> = Rc::default();
    let k = keys.clone();
    let m = mods.clone();
    let _lk = device
        .keyboard_base()
        .keyboard_events
        .key
        .listen(move |e| k.borrow_mut().push(*e));
    let _lm = device
        .keyboard_base()
        .keyboard_events
        .modifiers
        .listen(move |e| m.borrow_mut().push(*e));

    send_keymap(&vk.vk, KEYMAP);
    vk.vk.send_key(5, 2, 1); // pressed
    w.fixture.roundtrip(&c);
    assert!(device.get_pressed(2));
    assert_eq!(keys.borrow().len(), 1);
    assert_eq!((keys.borrow()[0].time_ms, keys.borrow()[0].keycode), (5, 2));

    vk.vk.send_key(6, 2, 0); // released
    w.fixture.roundtrip(&c);
    assert!(!device.get_pressed(2));
    assert_eq!(keys.borrow().len(), 2);

    // shift depressed: the emitted event carries the keyboard's state
    vk.vk.send_modifiers(1, 0, 0, 0);
    w.fixture.roundtrip(&c);
    assert_eq!(device.keyboard_base().modifiers_state.get().depressed, 1);
    let last = *mods.borrow().last().expect("a modifiers event");
    assert_eq!(
        (last.depressed, last.latched, last.locked, last.group),
        (1, 0, 0, 0)
    );
}

#[test]
fn virtual_keyboard_resource_destruction_destroys_the_device() {
    let w = World::new(&[]);
    let c = w.fixture.connect();
    let vk = virtual_keyboard(&w, &c);
    let device = VirtualKeyboard::create(vk.server.clone());
    let destroys = Rc::new(RefCell::new(0));
    let d = destroys.clone();
    let _l = device
        .hid_base()
        .events
        .destroy
        .listen(move |_| *d.borrow_mut() += 1);

    vk.vk.send_destroy();
    w.fixture.roundtrip(&c);
    let server = vk.server;
    drop(server);
    assert!(*destroys.borrow() >= 1);
    assert!(device.get_client().is_none());
}

// ------------------------------------------------------------ pointer

struct Vp {
    _manager: Sp<CcZwlrVirtualPointerManagerV1>,
    vp: Sp<CcZwlrVirtualPointerV1>,
    server: Sp<VirtualPointerV1Resource>,
}

fn virtual_pointer(w: &World, c: &common::BoundClient) -> Vp {
    let created: Rc<RefCell<Option<Sp<VirtualPointerV1Resource>>>> = Rc::new(RefCell::new(None));
    let cr = created.clone();
    let _new = PROTO_VIRTUAL_POINTER
        .pin()
        .events
        .new_pointer
        .listen(move |p| *cr.borrow_mut() = Some(p.clone()));
    let manager = CcZwlrVirtualPointerManagerV1::new(c.bind(
        &client::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
        2,
    ));
    let vp = CcZwlrVirtualPointerV1::new(manager.send_create_virtual_pointer(None).expect("vp"));
    w.fixture.roundtrip(c);
    let server = created.borrow().clone().expect("new_pointer emitted");
    Vp {
        _manager: manager,
        vp,
        server,
    }
}

#[derive(Default)]
struct PointerLog {
    motion_devices: Vec<bool>,
    motions: Vec<(u32, Vector2D)>,
    absolute_devices: Vec<bool>,
    absolutes: Vec<(u32, Vector2D)>,
    buttons: Vec<(u32, u32, u32)>,
    axes: Vec<(u32, u32, f64)>,
    frames: u32,
    destroys: u32,
}

fn listen_pointer(device: &Sp<VirtualPointer>) -> (Rc<RefCell<PointerLog>>, Vec<ListenerHandle>) {
    let log: Rc<RefCell<PointerLog>> = Rc::default();
    let events = &device.pointer_base().pointer_events;
    let me: Sp<dyn IPointer> = upcast!(device.clone(), dyn IPointer);
    let me_hid: Sp<dyn IHID> = upcast!(device.clone(), dyn IHID);
    let mut ls = Vec::new();
    let (l, d) = (log.clone(), me.clone());
    ls.push(events.motion.listen(move |e| {
        let mut l = l.borrow_mut();
        l.motion_devices.push(e.device == d);
        l.motions.push((e.time_ms, e.delta));
    }));
    let (l, d) = (log.clone(), me_hid.clone());
    ls.push(events.motion_absolute.listen(move |e| {
        let mut l = l.borrow_mut();
        l.absolute_devices.push(e.device == d);
        l.absolutes.push((e.time_ms, e.absolute));
    }));
    let l = log.clone();
    ls.push(events.button.listen(move |e| {
        l.borrow_mut()
            .buttons
            .push((e.time_ms, e.button, e.state.0));
    }));
    let l = log.clone();
    ls.push(events.axis.listen(move |e| {
        l.borrow_mut().axes.push((e.time_ms, e.axis.0, e.delta));
    }));
    let l = log.clone();
    ls.push(events.frame.listen(move |_| l.borrow_mut().frames += 1));
    let l = log.clone();
    ls.push(
        device
            .hid_base()
            .events
            .destroy
            .listen(move |_| l.borrow_mut().destroys += 1),
    );
    (log, ls)
}

#[test]
fn virtual_pointer_takes_its_name_and_bound_output_from_the_resource() {
    let w = World::new(&[]);
    let c = w.fixture.connect();
    let vp = virtual_pointer(&w, &c);
    let device = VirtualPointer::create(vp.server.clone());

    assert!(device.is_virtual());
    assert!(device.backend_device().is_null());
    assert_eq!(device.hid_base().device_name.get(), vp.server.name.get());
    // created without an output
    assert_eq!(device.pointer_base().bound_output.get(), "");
    assert!(device.pointer_base().self_.lock().valid());
}

#[test]
fn virtual_pointer_forwards_its_events_with_itself_as_the_device() {
    let w = World::new(&[]);
    let c = w.fixture.connect();
    let vp = virtual_pointer(&w, &c);
    let device = VirtualPointer::create(vp.server.clone());
    let (log, _ls) = listen_pointer(&device);

    vp.vp
        .send_motion(10, Fixed::from_f64(1.5), Fixed::from_f64(-3.0));
    vp.vp.send_motion_absolute(11, 50, 25, 100, 200);
    vp.vp.send_button(12, 0x110, WlPointerButtonState::PRESSED);
    vp.vp.send_axis_source(WlPointerAxisSource::WHEEL);
    vp.vp
        .send_axis(13, WlPointerAxis::VERTICAL_SCROLL, Fixed::from_f64(5.0));
    vp.vp.send_frame();
    w.fixture.roundtrip(&c);

    let log = log.borrow();
    assert_eq!(log.motions, vec![(10, Vector2D::new(1.5, -3.0))]);
    assert_eq!(log.motion_devices, vec![true]);
    assert_eq!(log.absolutes, vec![(11, Vector2D::new(0.5, 0.125))]);
    assert_eq!(log.absolute_devices, vec![true]);
    assert_eq!(log.buttons, vec![(12, 0x110, 1)]);
    assert_eq!(log.axes, vec![(13, 0, 5.0)]);
    assert_eq!(log.frames, 1);
}

#[test]
fn virtual_pointer_resource_destruction_destroys_the_device() {
    let w = World::new(&[]);
    let c = w.fixture.connect();
    let vp = virtual_pointer(&w, &c);
    let device = VirtualPointer::create(vp.server.clone());
    let (log, _ls) = listen_pointer(&device);

    vp.vp.send_destroy();
    w.fixture.roundtrip(&c);
    let server = vp.server;
    drop(server);
    assert!(log.borrow().destroys >= 1);
}
