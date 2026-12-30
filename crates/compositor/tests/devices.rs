// HyperWM tests of the unit seat-pointer-devices:
// the input devices of src/devices (the keyboard with its keymaps, LEDs,
// modifiers and keymap descriptors, the mouse, the touch device, the tablet,
// the tablet pad and the tablet tool) on fake backend devices. Expected values
// come from the devices' sources, the backend's flag values and the xkb data of
// hyperwm-xkb's tests (symbols/us: "English (US)", compat/lednum).
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

mod common;
mod seat_pointer_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_backend::input::input as backend_input;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::devices::i_hid::{HidCapabilityType, HidType, IHID};
use hyperwm_compositor::devices::i_keyboard::{IKeyboard, KeyboardModifiersEvent, StringRuleNames};
use hyperwm_compositor::devices::i_pointer::IPointer;
use hyperwm_compositor::devices::i_touch::ITouch;
use hyperwm_compositor::devices::keyboard::Keyboard;
use hyperwm_compositor::devices::mouse::Mouse;
use hyperwm_compositor::devices::tablet::{
    Tablet, TabletPad, TabletTool, tablet_tool_axes, tablet_tool_capabilities,
};
use hyperwm_compositor::devices::touch_device::TouchDevice;
use hyperwm_compositor::input::keys::{MODIFIER_NONE, MODIFIER_SHIFT};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::upcast;

use seat_pointer_support::{install_config, isolate_env, log};

/// `KEY_A`, `KEY_LEFTSHIFT` (linux/input-event-codes.h).
const KEY_A: u32 = 30;
const KEY_LEFTSHIFT: u32 = 42;

// ------------------------------------------------------------ fake devices

#[derive(Default)]
struct FakeKeyboard {
    base: backend_input::KeyboardBase,
    leds: RefCell<Vec<u32>>,
}

impl Object for FakeKeyboard {}
hyperwm_utils::impl_castable!(FakeKeyboard: dyn backend_input::IKeyboard);

impl backend_input::IKeyboard for FakeKeyboard {
    fn keyboard_base(&self) -> &backend_input::KeyboardBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "fake-keyboard".to_string()
    }
    fn update_leds(&self, leds: u32) {
        self.leds.borrow_mut().push(leds);
    }
}

#[derive(Default)]
struct FakePointer {
    base: backend_input::PointerBase,
}

impl Object for FakePointer {}
hyperwm_utils::impl_castable!(FakePointer: dyn backend_input::IPointer);

impl backend_input::IPointer for FakePointer {
    fn pointer_base(&self) -> &backend_input::PointerBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "fake-mouse".to_string()
    }
}

#[derive(Default)]
struct FakeTouch {
    base: backend_input::TouchBase,
}

impl Object for FakeTouch {}
hyperwm_utils::impl_castable!(FakeTouch: dyn backend_input::ITouch);

impl backend_input::ITouch for FakeTouch {
    fn touch_base(&self) -> &backend_input::TouchBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "fake-touch".to_string()
    }
}

#[derive(Default)]
struct FakeTablet {
    base: backend_input::TabletBase,
}

impl Object for FakeTablet {}
hyperwm_utils::impl_castable!(FakeTablet: dyn backend_input::ITablet);

impl backend_input::ITablet for FakeTablet {
    fn tablet_base(&self) -> &backend_input::TabletBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "fake-tablet".to_string()
    }
}

#[derive(Default)]
struct FakeTool {
    base: backend_input::TabletToolBase,
}

impl Object for FakeTool {}
hyperwm_utils::impl_castable!(FakeTool: dyn backend_input::ITabletTool);

impl backend_input::ITabletTool for FakeTool {
    fn tablet_tool_base(&self) -> &backend_input::TabletToolBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "fake-tool".to_string()
    }
}

#[derive(Default)]
struct FakePad {
    base: backend_input::TabletPadBase,
}

impl Object for FakePad {}
hyperwm_utils::impl_castable!(FakePad: dyn backend_input::ITabletPad);

impl backend_input::ITabletPad for FakePad {
    fn tablet_pad_base(&self) -> &backend_input::TabletPadBase {
        &self.base
    }
    fn get_name(&self) -> String {
        "fake-pad".to_string()
    }
}

// ------------------------------------------------------------ helpers

/// The seat manager a keymap update reaches (`update_active_keyboard_data`),
/// with the wl_seat protocol it talks to.
struct SeatFixture {
    _fixture: common::Fixture,
}

fn seat_fixture() -> SeatFixture {
    let fixture = common::Fixture::new(common::Globals {
        seat: true,
        seat_manager: true,
        ..common::Globals::default()
    });
    SeatFixture { _fixture: fixture }
}

impl Drop for SeatFixture {
    fn drop(&mut self) {
        G_SEAT_MANAGER.reset();
        hyperwm_compositor::protocols::core::seat::PROTO_SEAT.reset();
    }
}

fn us_rules(layout: &str) -> StringRuleNames {
    StringRuleNames {
        layout: layout.to_string(),
        model: "pc105".to_string(),
        rules: "evdev".to_string(),
        ..StringRuleNames::default()
    }
}

fn keyboard_with_keymap(layout: &str) -> (Sp<FakeKeyboard>, Sp<Keyboard>) {
    let fake = make_shared(FakeKeyboard::default());
    let keyboard = Keyboard::create(upcast!(fake.clone(), dyn backend_input::IKeyboard));
    keyboard.set_keymap(&us_rules(layout));
    (fake, keyboard)
}

/// Reads all of a keymap descriptor (it shares no offset with the writer).
fn read_fd(fd: i32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    let mut offset = 0u64;
    loop {
        // SAFETY: `fd` is the keyboard's open keymap descriptor during the call.
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
        let n = rustix::io::pread(borrowed, &mut buf, offset).expect("pread");
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        offset += n as u64;
    }
    out
}

// ------------------------------------------------------------ keyboard

#[test]
fn keyboard_reports_its_backend_name_type_and_capabilities() {
    isolate_env();
    let fake = make_shared(FakeKeyboard::default());
    let keyboard = Keyboard::create(upcast!(fake.clone(), dyn backend_input::IKeyboard));

    assert_eq!(keyboard.hid_base().device_name.get(), "fake-keyboard");
    assert_eq!(keyboard.get_type(), HidType::Keyboard);
    assert_eq!(
        keyboard.get_capabilities(),
        HidCapabilityType::Keyboard as u32
    );
    assert!(!keyboard.is_virtual());
    assert!(keyboard.backend_device() == fake);
    assert!(keyboard.get_client().is_none());
    // the keyboard's self reference is the keyboard
    assert!(keyboard.keyboard_base().self_.lock() == keyboard);
    // defaults of IKeyboard
    let base = keyboard.keyboard_base();
    assert!(base.enabled.get());
    assert!(base.allow_binds.get());
    assert!(base.allowed.get());
    assert!(!base.active.get());
    assert_eq!(base.numlock_on.get(), -1);
    assert!(keyboard.share_states());
}

#[test]
fn keyboard_set_keymap_builds_the_keymap_states_and_indexes() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (_fake, keyboard) = keyboard_with_keymap("us");
    let base = keyboard.keyboard_base();

    assert!(base.xkb_keymap.borrow().is_some());
    assert!(base.xkb_state.borrow().is_some());
    assert!(base.xkb_static_state.borrow().is_some());
    assert!(base.xkb_sym_state.borrow().is_some());
    assert_eq!(base.current_rules.get(), us_rules("us"));
    assert_eq!(keyboard.get_active_layout(), "English (US)");
    assert_eq!(keyboard.get_active_layout_index(), Some(0));

    // MODNAMES: Shift, Lock, Control, Mod1, Mod2, Mod3, Mod4, Mod5 are the
    // eight real modifiers, in index order.
    assert_eq!(base.mod_indexes.get(), [0, 1, 2, 3, 4, 5, 6, 7]);
    // LEDNAMES: every evdev keymap has Num Lock, Caps Lock and Scroll Lock.
    for idx in base.led_indexes.get() {
        assert_ne!(idx, hyperwm_xkb::XKB_LED_INVALID);
    }
}

#[test]
fn keyboard_keymap_descriptors_hold_both_formats() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (_fake, keyboard) = keyboard_with_keymap("us");
    let base = keyboard.keyboard_base();

    let v2 = base.xkb_keymap_string.get();
    let v1 = base.xkb_keymap_v1_string.get();
    assert!(v2.starts_with("xkb_keymap"));
    assert!(v1.starts_with("xkb_keymap"));

    let fd = base.xkb_keymap_fd.borrow().get();
    let fd_v1 = base.xkb_keymap_v1_fd.borrow().get();
    assert!(fd >= 0);
    assert!(fd_v1 >= 0);

    // length + 1 bytes: the string and its NUL
    let mut expected = v2.clone().into_bytes();
    expected.push(0);
    assert_eq!(read_fd(fd), expected);
    let mut expected_v1 = v1.clone().into_bytes();
    expected_v1.push(0);
    assert_eq!(read_fd(fd_v1), expected_v1);

    // FD_CLOEXEC on both read-only descriptors
    assert_ne!(
        base.xkb_keymap_fd.borrow().get_flags() & libc::FD_CLOEXEC,
        0
    );
    assert_ne!(
        base.xkb_keymap_v1_fd.borrow().get_flags() & libc::FD_CLOEXEC,
        0
    );

    // the descriptors are read-only
    // SAFETY: the keyboard's open descriptor for the call.
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    assert!(rustix::io::pwrite(borrowed, b"x", 0).is_err());
}

#[test]
fn keyboard_invalid_layout_falls_back_to_us_and_queues_an_error() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (_fake, keyboard) = keyboard_with_keymap("no-such-layout");
    let base = keyboard.keyboard_base();

    let current = base.current_rules.get();
    assert_eq!(current.layout, "us");
    assert_eq!(current.rules, "");
    assert_eq!(current.model, "");
    assert_eq!(current.variant, "");
    assert_eq!(current.options, "");
    assert!(base.xkb_keymap.borrow().is_some());
    assert_eq!(keyboard.get_active_layout(), "English (US)");

    let queued = hyperwm_compositor::error_overlay::overlay::overlay()
        .pin()
        .queued();
    assert!(
        queued.contains("Invalid keyboard layout passed. ( rules: evdev, model: pc105, variant: , options: , layout: no-such-layout )"),
        "{queued}"
    );
}

#[test]
fn keyboard_overridden_keymap_ignores_set_keymap() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let fake = make_shared(FakeKeyboard::default());
    let keyboard = Keyboard::create(upcast!(fake, dyn backend_input::IKeyboard));
    keyboard.keyboard_base().keymap_overridden.set(true);

    keyboard.set_keymap(&us_rules("us"));

    assert!(keyboard.keyboard_base().xkb_keymap.borrow().is_none());
    assert_eq!(
        keyboard.keyboard_base().current_rules.get(),
        StringRuleNames::default()
    );
}

#[test]
fn keyboard_keys_update_pressed_state_and_modifiers() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (fake, keyboard) = keyboard_with_keymap("us");
    let keys = log::<(u32, wayland::WlKeyboardKeyState)>();
    let mods = log::<KeyboardModifiersEvent>();
    let k = keys.clone();
    let _kl = keyboard
        .keyboard_base()
        .keyboard_events
        .key
        .listen(move |e| k.borrow_mut().push((e.keycode, e.state)));
    let m = mods.clone();
    let _ml = keyboard
        .keyboard_base()
        .keyboard_events
        .modifiers
        .listen(move |e| m.borrow_mut().push(*e));

    let key = |key: u32, pressed: bool| {
        fake.base.events.key.emit(backend_input::KeyboardKeyEvent {
            time_ms: 5,
            key,
            pressed,
        });
    };

    key(KEY_A, true);
    assert!(keyboard.get_pressed(KEY_A));
    assert_eq!(
        *keys.borrow(),
        vec![(KEY_A, wayland::WlKeyboardKeyState::PRESSED)]
    );
    assert!(mods.borrow().is_empty());

    // a repeated press is forwarded, but changes neither the pressed set nor the xkb state
    key(KEY_A, true);
    assert_eq!(keys.borrow().len(), 2);
    assert!(keyboard.get_pressed(KEY_A));
    assert!(mods.borrow().is_empty());

    key(KEY_LEFTSHIFT, true);
    // Shift is the real modifier 0 (mask 1)
    assert_eq!(
        *mods.borrow(),
        vec![KeyboardModifiersEvent {
            depressed: 1,
            latched: 0,
            locked: 0,
            group: 0,
        }]
    );
    assert_eq!(keyboard.get_modifiers(), MODIFIER_SHIFT);

    key(KEY_LEFTSHIFT, false);
    assert_eq!(mods.borrow().last().expect("event").depressed, 0);
    assert_eq!(keyboard.get_modifiers(), MODIFIER_NONE);

    key(KEY_A, false);
    assert!(!keyboard.get_pressed(KEY_A));
    assert_eq!(
        keys.borrow().last().expect("key").1,
        wayland::WlKeyboardKeyState::RELEASED
    );
}

#[test]
fn keyboard_backend_modifiers_event_reports_the_current_state() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (fake, keyboard) = keyboard_with_keymap("us");
    let mods = log::<KeyboardModifiersEvent>();
    let m = mods.clone();
    let _ml = keyboard
        .keyboard_base()
        .keyboard_events
        .modifiers
        .listen(move |e| m.borrow_mut().push(*e));

    fake.base
        .events
        .modifiers
        .emit(backend_input::KeyboardModifiersEvent::default());

    assert_eq!(*mods.borrow(), vec![KeyboardModifiersEvent::default()]);
}

#[test]
fn keyboard_update_modifiers_emits_only_on_change_and_updates_leds() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (fake, keyboard) = keyboard_with_keymap("us");
    let mods = log::<KeyboardModifiersEvent>();
    let m = mods.clone();
    let _ml = keyboard
        .keyboard_base()
        .keyboard_events
        .modifiers
        .listen(move |e| m.borrow_mut().push(*e));

    // lock Mod2 (Num Lock: compat/lednum lights "Num Lock")
    keyboard.update_modifiers(0, 0, 1 << 4, 0);
    assert_eq!(mods.borrow().len(), 1);
    assert_eq!(mods.borrow()[0].locked, 1 << 4);
    // bit 0 of getLEDs is LEDNAMES[0], Num Lock
    assert_eq!(keyboard.get_leds(), Some(1));
    assert_eq!(*fake.leds.borrow(), vec![1]);

    // the same state again: no event
    keyboard.update_modifiers(0, 0, 1 << 4, 0);
    assert_eq!(mods.borrow().len(), 1);
}

#[test]
fn keyboard_numlock_by_default_locks_num_lock() {
    let _config = install_config(&[("input:numlock_by_default", ConfigData::Int(1))], &[]);
    let _seat = seat_fixture();
    let (fake, keyboard) = keyboard_with_keymap("us");

    // Mod2 (Num Lock) is locked in the stored state and in xkb's
    assert_eq!(
        keyboard.keyboard_base().modifiers_state.get().locked & (1 << 4),
        1 << 4
    );
    let state = keyboard.keyboard_base().xkb_state.get().expect("state");
    assert_eq!(
        hyperwm_xkb::state::xkb_state_serialize_mods(&state, hyperwm_xkb::XKB_STATE_MODS_LOCKED)
            & (1 << 4),
        1 << 4
    );
    assert_eq!(keyboard.get_leds(), Some(1));
    // set_keymap stores the locked bit before update_modifiers, which then
    // sees no change: no modifiers event and no LED update
    assert!(fake.leds.borrow().is_empty());
}

#[test]
fn keyboard_without_state_has_no_leds_and_ignores_modifier_updates() {
    isolate_env();
    let fake = make_shared(FakeKeyboard::default());
    let keyboard = Keyboard::create(upcast!(fake.clone(), dyn backend_input::IKeyboard));

    assert_eq!(keyboard.get_leds(), None);
    keyboard.update_leds();
    keyboard.update_leds_to(7);
    assert!(fake.leds.borrow().is_empty());
    keyboard.update_modifiers(1, 0, 0, 0);
    assert!(!keyboard.update_modifiers_state());
}

#[test]
fn keyboard_share_states_auto() {
    isolate_env();
    let fake = make_shared(FakeKeyboard::default());
    let keyboard = Keyboard::create(upcast!(fake, dyn backend_input::IKeyboard));

    keyboard.set_share_states_auto(false);
    assert!(!keyboard.share_states());
    keyboard.set_share_states_auto(true);
    assert!(keyboard.share_states());
}

#[test]
fn keyboard_backend_destroy_and_drop_emit_destroy() {
    isolate_env();
    let fake = make_shared(FakeKeyboard::default());
    let keyboard = Keyboard::create(upcast!(fake.clone(), dyn backend_input::IKeyboard));
    let destroys = Rc::new(Cell::new(0));
    let d = destroys.clone();
    let _l = keyboard
        .hid_base()
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));

    fake.base.events.destroy.emit(());
    assert_eq!(destroys.get(), 1);
    assert!(keyboard.backend_device().is_null());

    // dropping the keyboard emits destroy again
    drop(keyboard);
    assert_eq!(destroys.get(), 2);
}

#[test]
fn keyboard_layout_groups_switch_the_active_layout() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (_fake, keyboard) = keyboard_with_keymap("us,de");

    assert_eq!(keyboard.get_active_layout(), "English (US)");
    assert_eq!(keyboard.get_active_layout_index(), Some(0));
    // the locked group selects the second layout
    keyboard.update_modifiers(0, 0, 0, 1);
    assert_eq!(keyboard.get_active_layout(), "German");
    assert_eq!(keyboard.get_active_layout_index(), Some(1));
    assert_eq!(keyboard.keyboard_base().modifiers_state.get().group, 1);
}

#[test]
#[should_panic(expected = "null state")]
fn keyboard_translation_state_without_a_keymap_argument_reads_the_reset_state() {
    // The xkb state is reset before it is read on this path (no caller
    // reaches it): libxkbcommon dereferences the null state.
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let (_fake, keyboard) = keyboard_with_keymap("us");
    keyboard.update_xkb_translation_state(None);
}

#[test]
fn keyboard_set_keymap_updates_the_seat_clients() {
    let _config = install_config(&[], &[]);
    let _seat = seat_fixture();
    let fake = make_shared(FakeKeyboard::default());
    let keyboard = Keyboard::create(upcast!(fake, dyn backend_input::IKeyboard));
    keyboard.keyboard_base().repeat_rate.set(30);
    keyboard.keyboard_base().repeat_delay.set(250);
    G_SEAT_MANAGER
        .pin()
        .set_keyboard(upcast!(keyboard.clone(), dyn IKeyboard));
    assert!(keyboard.keyboard_base().active.get());

    keyboard.set_keymap(&us_rules("us"));
    assert!(keyboard.keyboard_base().xkb_keymap_fd.borrow().is_valid());

    // a second keyboard takes over
    let other = Keyboard::create(upcast!(
        make_shared(FakeKeyboard::default()),
        dyn backend_input::IKeyboard
    ));
    G_SEAT_MANAGER
        .pin()
        .set_keyboard(upcast!(other.clone(), dyn IKeyboard));
    assert!(!keyboard.keyboard_base().active.get());
    assert!(other.keyboard_base().active.get());
}

// ------------------------------------------------------------ mouse

#[test]
fn mouse_forwards_every_backend_event() {
    isolate_env();
    let fake = make_shared(FakePointer::default());
    let mouse = Mouse::create(upcast!(fake.clone(), dyn backend_input::IPointer));

    assert_eq!(mouse.hid_base().device_name.get(), "fake-mouse");
    assert_eq!(mouse.get_type(), HidType::Pointer);
    assert_eq!(mouse.get_capabilities(), HidCapabilityType::Pointer as u32);
    assert!(!mouse.is_virtual());
    // no libinput device: not a touchpad
    assert!(!mouse.pointer_base().is_touchpad.get());
    let me: Sp<dyn IPointer> = upcast!(mouse.clone(), dyn IPointer);
    assert!(mouse.pointer_base().self_.lock() == me);

    let events = log::<String>();
    let ev = &mouse.pointer_base().pointer_events;
    let e = events.clone();
    let m1 = me.clone();
    let _l1 = ev.motion.listen(move |m| {
        assert!(m.device == m1);
        e.borrow_mut().push(format!(
            "motion {} {} {} {} {}",
            m.time_ms, m.delta.x, m.delta.y, m.unaccel.x, m.mouse
        ));
    });
    let e = events.clone();
    let m2 = me.clone();
    let _l2 = ev.motion_absolute.listen(move |m| {
        assert!(m.device == m2);
        e.borrow_mut()
            .push(format!("abs {} {} {}", m.absolute.x, m.absolute.y, m.mouse));
    });
    let e = events.clone();
    let _l3 = ev.button.listen(move |b| {
        e.borrow_mut()
            .push(format!("button {} {} {}", b.button, b.state.0, b.mouse));
    });
    let e = events.clone();
    let _l4 = ev.axis.listen(move |a| {
        e.borrow_mut().push(format!(
            "axis {} {} {} {} {} {}",
            a.source.0, a.axis.0, a.relative_direction.0, a.delta, a.delta_discrete, a.mouse
        ));
    });
    let e = events.clone();
    let _l5 = ev
        .frame
        .listen(move |_| e.borrow_mut().push("frame".into()));
    let e = events.clone();
    let _l6 = ev
        .swipe_begin
        .listen(move |s| e.borrow_mut().push(format!("swipe_begin {}", s.fingers)));
    let e = events.clone();
    let _l7 = ev.swipe_update.listen(move |s| {
        e.borrow_mut()
            .push(format!("swipe_update {} {}", s.fingers, s.delta.x))
    });
    let e = events.clone();
    let _l8 = ev
        .swipe_end
        .listen(move |s| e.borrow_mut().push(format!("swipe_end {}", s.cancelled)));
    let e = events.clone();
    let _l9 = ev
        .pinch_begin
        .listen(move |s| e.borrow_mut().push(format!("pinch_begin {}", s.fingers)));
    let e = events.clone();
    let _l10 = ev.pinch_update.listen(move |s| {
        e.borrow_mut()
            .push(format!("pinch_update {} {}", s.scale, s.rotation))
    });
    let e = events.clone();
    let _l11 = ev
        .pinch_end
        .listen(move |s| e.borrow_mut().push(format!("pinch_end {}", s.cancelled)));
    let e = events.clone();
    let _l12 = ev
        .hold_begin
        .listen(move |s| e.borrow_mut().push(format!("hold_begin {}", s.fingers)));
    let e = events.clone();
    let _l13 = ev
        .hold_end
        .listen(move |s| e.borrow_mut().push(format!("hold_end {}", s.cancelled)));

    let be = &fake.base.events;
    be.move_.emit(backend_input::PointerMoveEvent {
        time_ms: 7,
        delta: Vector2D::new(1.5, -2.0),
        unaccel: Vector2D::new(3.0, -4.0),
    });
    be.warp.emit(backend_input::PointerWarpEvent {
        time_ms: 8,
        absolute: Vector2D::new(0.25, 0.75),
        ..Default::default()
    });
    be.button.emit(backend_input::PointerButtonEvent {
        time_ms: 9,
        button: 272,
        pressed: true,
    });
    be.button.emit(backend_input::PointerButtonEvent {
        time_ms: 10,
        button: 272,
        pressed: false,
    });
    be.axis.emit(backend_input::PointerAxisEvent {
        time_ms: 11,
        axis: backend_input::PointerAxis::Horizontal,
        source: backend_input::PointerAxisSource::Finger,
        direction: backend_input::PointerAxisRelativeDirection::Inverted,
        delta: 2.5,
        discrete: 1.7,
    });
    be.frame.emit(());
    be.swipe_begin.emit(backend_input::PointerSwipeBeginEvent {
        time_ms: 1,
        fingers: 3,
    });
    be.swipe_update
        .emit(backend_input::PointerSwipeUpdateEvent {
            time_ms: 2,
            fingers: 3,
            delta: Vector2D::new(4.0, 0.0),
        });
    be.swipe_end.emit(backend_input::PointerSwipeEndEvent {
        time_ms: 3,
        cancelled: true,
    });
    be.pinch_begin.emit(backend_input::PointerPinchBeginEvent {
        time_ms: 1,
        fingers: 2,
    });
    be.pinch_update
        .emit(backend_input::PointerPinchUpdateEvent {
            time_ms: 2,
            fingers: 2,
            delta: Vector2D::default(),
            scale: 1.5,
            rotation: 10.0,
        });
    be.pinch_end.emit(backend_input::PointerPinchEndEvent {
        time_ms: 3,
        cancelled: false,
    });
    be.hold_begin.emit(backend_input::PointerHoldBeginEvent {
        time_ms: 1,
        fingers: 4,
    });
    be.hold_end.emit(backend_input::PointerHoldEndEvent {
        time_ms: 2,
        cancelled: true,
    });

    assert_eq!(
        *events.borrow(),
        vec![
            "motion 7 1.5 -2 3 true",
            "abs 0.25 0.75 true",
            "button 272 1 true",
            "button 272 0 true",
            // WL_POINTER_AXIS_SOURCE_FINGER 1, HORIZONTAL_SCROLL 1, INVERTED 1; the discrete double truncated
            "axis 1 1 1 2.5 1 true",
            "frame",
            "swipe_begin 3",
            "swipe_update 3 4",
            "swipe_end true",
            "pinch_begin 2",
            "pinch_update 1.5 10",
            "pinch_end false",
            "hold_begin 4",
            "hold_end true",
        ]
    );

    let destroys = Rc::new(Cell::new(0));
    let d = destroys.clone();
    let _ld = mouse
        .hid_base()
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    be.destroy.emit(());
    assert_eq!(destroys.get(), 1);
    assert!(mouse.backend_device().is_null());
}

// ------------------------------------------------------------ touch

#[test]
fn touch_device_forwards_every_backend_event() {
    isolate_env();
    let fake = make_shared(FakeTouch::default());
    let touch = TouchDevice::create(upcast!(fake.clone(), dyn backend_input::ITouch));

    assert_eq!(touch.hid_base().device_name.get(), "fake-touch");
    assert_eq!(touch.get_type(), HidType::Touch);
    assert_eq!(touch.get_capabilities(), HidCapabilityType::Touch as u32);
    assert!(!touch.is_virtual());
    let me: Sp<dyn ITouch> = upcast!(touch.clone(), dyn ITouch);

    let events = log::<String>();
    let ev = &touch.touch_base().touch_events;
    let e = events.clone();
    let m = me.clone();
    let _l1 = ev.down.listen(move |d| {
        assert!(d.device == m);
        e.borrow_mut().push(format!(
            "down {} {} {} {}",
            d.time_ms, d.touch_id, d.pos.x, d.pos.y
        ));
    });
    let e = events.clone();
    let _l2 = ev.up.listen(move |u| {
        e.borrow_mut()
            .push(format!("up {} {}", u.time_ms, u.touch_id))
    });
    let e = events.clone();
    let _l3 = ev.motion.listen(move |u| {
        e.borrow_mut()
            .push(format!("motion {} {}", u.touch_id, u.pos.x))
    });
    let e = events.clone();
    let _l4 = ev
        .cancel
        .listen(move |u| e.borrow_mut().push(format!("cancel {}", u.touch_id)));
    let e = events.clone();
    let _l5 = ev
        .frame
        .listen(move |_| e.borrow_mut().push("frame".into()));

    let be = &fake.base.events;
    be.down.emit(backend_input::TouchDownEvent {
        time_ms: 1,
        touch_id: 3,
        pos: Vector2D::new(0.5, 0.25),
    });
    be.move_.emit(backend_input::TouchMotionEvent {
        time_ms: 2,
        touch_id: 3,
        pos: Vector2D::new(0.75, 0.25),
    });
    be.frame.emit(());
    be.up.emit(backend_input::TouchUpEvent {
        time_ms: 3,
        touch_id: 3,
    });
    be.cancel.emit(backend_input::TouchCancelEvent {
        time_ms: 4,
        touch_id: 5,
    });

    assert_eq!(
        *events.borrow(),
        vec![
            "down 1 3 0.5 0.25",
            "motion 3 0.75",
            "frame",
            "up 3 3",
            "cancel 5"
        ]
    );

    // the destroy is emitted before the backend device is forgotten
    let seen_backend = Rc::new(Cell::new(true));
    let s = seen_backend.clone();
    let t = touch.downgrade();
    let _ld = touch
        .hid_base()
        .events
        .destroy
        .listen(move |_| s.set(t.pin().backend_device().valid()));
    be.destroy.emit(());
    assert!(seen_backend.get());
    assert!(touch.backend_device().is_null());
}

// ------------------------------------------------------------ tablets

struct TabletFixture {
    _fixture: common::Fixture,
}

fn tablet_fixture() -> TabletFixture {
    let fixture = common::Fixture::new(common::Globals::default());
    hyperwm_compositor::protocols::tablet::PROTO_TABLET.set(
        hyperwm_utils::memory::make_unique_cyclic(|this| {
            hyperwm_compositor::protocols::tablet::TabletV2Protocol::new(
                this,
                &hyperwm_protocols::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE,
                1,
                "TabletV2",
            )
        }),
    );
    TabletFixture { _fixture: fixture }
}

impl Drop for TabletFixture {
    fn drop(&mut self) {
        hyperwm_compositor::protocols::tablet::PROTO_TABLET.reset();
    }
}

#[test]
fn tablet_maps_backend_axes_and_forwards_events() {
    isolate_env();
    let _f = tablet_fixture();
    let fake = make_shared(FakeTablet::default());
    let tablet = Tablet::create(upcast!(fake.clone(), dyn backend_input::ITablet));

    assert_eq!(tablet.hid_base().device_name.get(), "fake-tablet");
    assert_eq!(tablet.get_type(), HidType::Tablet);
    assert_eq!(
        tablet.get_capabilities(),
        HidCapabilityType::Pointer as u32 | HidCapabilityType::Tablet as u32
    );
    assert!(tablet.self_.lock() == tablet);
    assert!(tablet.enabled.get());
    assert!(!tablet.relative_input.get());

    let axes = Rc::new(Cell::new(0u32));
    let a = axes.clone();
    let t = tablet.downgrade();
    let _l = tablet.tablet_events.axis.listen(move |e| {
        assert!(e.tablet == t);
        assert_eq!(e.axis, Vector2D::new(0.5, 0.5));
        assert_eq!(e.pressure, 0.75);
        a.set(e.updated_axes);
    });
    let tips = log::<bool>();
    let tp = tips.clone();
    let _lt = tablet
        .tablet_events
        .tip
        .listen(move |e| tp.borrow_mut().push(e.in_));
    let prox = log::<bool>();
    let p = prox.clone();
    let _lp = tablet
        .tablet_events
        .proximity
        .listen(move |e| p.borrow_mut().push(e.in_));
    let buttons = log::<(u32, bool)>();
    let b = buttons.clone();
    let _lb = tablet
        .tablet_events
        .button
        .listen(move |e| b.borrow_mut().push((e.button, e.down)));

    // the backend's X | DISTANCE | TILT_X | WHEEL (bits 0, 2, 4, 8)
    fake.base.events.axis.emit(backend_input::TabletAxisEvent {
        updated_axes: backend_input::TABLET_TOOL_AXIS_X
            | backend_input::TABLET_TOOL_AXIS_DISTANCE
            | backend_input::TABLET_TOOL_AXIS_TILT_X
            | backend_input::TABLET_TOOL_AXIS_WHEEL,
        absolute: Vector2D::new(0.5, 0.5),
        pressure: 0.75,
        ..Default::default()
    });
    // the compositor's X (bit 0), DISTANCE (bit 4), TILT_X (bit 2), WHEEL (bit 8)
    assert_eq!(
        axes.get(),
        tablet_tool_axes::HID_TABLET_TOOL_AXIS_X
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_DISTANCE
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_TILT_X
            | tablet_tool_axes::HID_TABLET_TOOL_AXIS_WHEEL
    );
    assert_eq!(axes.get(), 1 | 16 | 4 | 256);

    fake.base.events.tip.emit(backend_input::TabletTipEvent {
        down: true,
        ..Default::default()
    });
    fake.base
        .events
        .proximity
        .emit(backend_input::TabletProximityEvent {
            in_: true,
            ..Default::default()
        });
    fake.base
        .events
        .button
        .emit(backend_input::TabletButtonEvent {
            button: 331,
            down: true,
            ..Default::default()
        });
    assert_eq!(*tips.borrow(), vec![true]);
    assert_eq!(*prox.borrow(), vec![true]);
    assert_eq!(*buttons.borrow(), vec![(331, true)]);

    fake.base.events.destroy.emit(());
    assert!(tablet.backend_device().is_null());
}

#[test]
fn tablet_tool_maps_capabilities_and_names_itself_by_serial_and_id() {
    isolate_env();
    let _f = tablet_fixture();
    let fake = make_shared(FakeTool::default());
    fake.base.serial.set(0xabc);
    fake.base.id.set(0x12);
    fake.base.capabilities.set(
        backend_input::TABLET_TOOL_CAPABILITY_TILT
            | backend_input::TABLET_TOOL_CAPABILITY_ROTATION
            | backend_input::TABLET_TOOL_CAPABILITY_WHEEL,
    );
    let tool = TabletTool::create(upcast!(fake.clone(), dyn backend_input::ITabletTool));

    assert_eq!(tool.hid_base().device_name.get(), "abc-12");
    assert_eq!(tool.get_type(), HidType::TabletTool);
    assert_eq!(
        tool.get_capabilities(),
        HidCapabilityType::Pointer as u32 | HidCapabilityType::Tablet as u32
    );
    assert_eq!(
        tool.tool_capabilities.get(),
        tablet_tool_capabilities::HID_TABLET_TOOL_CAPABILITY_TILT
            | tablet_tool_capabilities::HID_TABLET_TOOL_CAPABILITY_ROTATION
            | tablet_tool_capabilities::HID_TABLET_TOOL_CAPABILITY_WHEEL
    );

    fake.base.events.destroy.emit(());
    assert!(tool.backend_device().is_null());
}

#[test]
fn tablet_pad_maps_ring_and_strip_sources() {
    isolate_env();
    let _f = tablet_fixture();
    let fake = make_shared(FakePad::default());
    fake.base
        .groups
        .push(make_shared(backend_input::TabletPadGroup::default()));
    let pad = TabletPad::create(upcast!(fake.clone(), dyn backend_input::ITabletPad));

    assert_eq!(pad.hid_base().device_name.get(), "fake-pad");
    assert_eq!(pad.get_type(), HidType::TabletPad);
    assert_eq!(pad.get_capabilities(), HidCapabilityType::Tablet as u32);
    assert_eq!(pad.groups().len(), 1);

    let events = log::<String>();
    let e = events.clone();
    let _l1 = pad.pad_events.ring.listen(move |r| {
        e.borrow_mut().push(format!(
            "ring {} {} {} {}",
            r.finger, r.ring, r.position, r.mode
        ))
    });
    let e = events.clone();
    let _l2 = pad.pad_events.strip.listen(move |r| {
        e.borrow_mut()
            .push(format!("strip {} {} {}", r.finger, r.strip, r.position))
    });
    let e = events.clone();
    let _l3 = pad.pad_events.button.listen(move |b| {
        e.borrow_mut().push(format!(
            "button {} {} {} {}",
            b.button, b.down, b.mode, b.group
        ))
    });

    fake.base
        .events
        .ring
        .emit(backend_input::TabletPadRingEvent {
            source: backend_input::TabletPadRingSource::Finger,
            ring: 1,
            pos: 45.0,
            mode: 2,
            ..Default::default()
        });
    fake.base
        .events
        .strip
        .emit(backend_input::TabletPadStripEvent {
            source: backend_input::TabletPadStripSource::Unknown,
            strip: 0,
            pos: 0.5,
            ..Default::default()
        });
    fake.base
        .events
        .button
        .emit(backend_input::TabletPadButtonEvent {
            button: 3,
            down: true,
            mode: 1,
            group: 2,
            ..Default::default()
        });
    fake.base.events.attach.emit(());

    assert_eq!(
        *events.borrow(),
        vec!["ring true 1 45 2", "strip false 0 0.5", "button 3 true 1 2"]
    );
}
