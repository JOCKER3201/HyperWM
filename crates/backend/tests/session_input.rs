// HyperWM: the libinput half of the session on simulated evdev devices,
// libinput and the fake seat (backend-session). Expected values come from the
// session's mappings, the evdev codes, and libinput 1.31.3's documented
// conversions (wheel click angle 15 degrees and v120 units,
// `absinfo_scale_axis`, `evdev_device_get_size`, the fallback pad mode group,
// ring and strip normalisation, natural scrolling).

mod common;

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use common::{InputDeviceSpec, TestEnv, TestInputDevice, wait_for};
use hypertk_evdev::*;
use hypertk_libinput::libinput as li;
use hyperwm_backend::backend::session::{LibinputDevice, Session};
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendRequestMode, BackendType,
};
use hyperwm_backend::input::*;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;
use hyperwm_utils::signal::ListenerHandle;

struct World {
    env: TestEnv,
    backend: Sp<Backend>,
    session: Sp<Session>,
}

impl World {
    fn new(name: &str) -> World {
        let env = TestEnv::new(name, vec![]);
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Null,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            &env.backend_options(false),
        );
        assert!(backend.valid());
        let session = Session::attempt(backend.clone());
        assert!(session.valid(), "{:?}", env.logs.borrow());
        backend.session.set(session.clone());
        World {
            env,
            backend,
            session,
        }
    }

    /// A world whose backend reports `ready` (devices are announced).
    fn ready(name: &str) -> World {
        let w = World::new(name);
        w.backend.ready.set(true);
        w
    }

    fn dispatch(&self) {
        self.session.dispatch_libinput_events();
    }

    /// Adds a device and dispatches until the backend has it.
    fn add(&self, spec: &InputDeviceSpec) -> (TestInputDevice, Sp<LibinputDevice>) {
        let dev = self.env.add_input_device(spec);
        let mut found = Sp::null();
        assert!(
            wait_for(
                || self.dispatch(),
                || {
                    found = self.device_named(&spec.name);
                    found.valid()
                }
            ),
            "{} never appeared: {:?}",
            spec.name,
            self.env.logs.borrow()
        );
        (dev, found)
    }

    fn device_named(&self, name: &str) -> Sp<LibinputDevice> {
        self.session
            .libinput_devices
            .find(|d| d.name.get() == name)
            .unwrap_or_default()
    }
}

/// Collects the values a signal emits.
fn record<T: Clone + 'static>(
    signal: &hyperwm_utils::signal::SignalT<T>,
) -> (Rc<RefCell<Vec<T>>>, ListenerHandle) {
    let got = Rc::new(RefCell::new(Vec::new()));
    let g = got.clone();
    let listener = signal.listen(move |v: &T| g.borrow_mut().push(v.clone()));
    (got, listener)
}

fn count(signal: &hyperwm_utils::signal::SignalT<()>) -> (Rc<RefCell<usize>>, ListenerHandle) {
    let got = Rc::new(RefCell::new(0));
    let g = got.clone();
    let listener = signal.listen(move |_| *g.borrow_mut() += 1);
    (got, listener)
}

fn monotonic_ms() -> u32 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    ((ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000) / 1000) as u32
}

// ------------------------------------------------------------ devices

#[test]
fn devices_present_at_startup_become_libinput_devices() {
    let env = TestEnv::new("input-startup", vec![]);
    let keyboard = env.add_input_device(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Null,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &env.backend_options(false),
    );
    let session = Session::attempt(backend.clone());
    assert!(session.valid());
    let (announced, _l) = record(&backend.events.new_keyboard);

    session.dispatch_libinput_events();
    assert_eq!(session.libinput_devices.len(), 1);
    let dev = session.libinput_devices.at(0);
    assert_eq!(dev.name.get(), "hyperwm test keyboard");
    assert!(dev.keyboard.get().valid());
    assert!(dev.mouse.get().is_null());
    assert!(dev.self_.get() == dev);
    // not ready: nothing is announced
    assert!(announced.borrow().is_empty());
    // the evdev node was opened through the seat and is a session device
    assert!(
        session
            .session_devices
            .snapshot()
            .iter()
            .any(|d| d.dev.get() == keyboard.rdev && d.path.get() == keyboard.devnode)
    );
    assert!(env.logged("libinput: New device hyperwm test keyboard: 1-1"));
}

#[test]
fn new_devices_are_announced_when_ready() {
    let w = World::ready("input-announce");
    let (keyboards, _l1) = record(&w.backend.events.new_keyboard);
    let (pointers, _l2) = record(&w.backend.events.new_pointer);
    let (touches, _l3) = record(&w.backend.events.new_touch);
    let (switches, _l4) = record(&w.backend.events.new_switch);
    let (tablets, _l5) = record(&w.backend.events.new_tablet);
    let (pads, _l6) = record(&w.backend.events.new_tablet_pad);

    let (_k, kdev) = w.add(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let (_m, mdev) = w.add(&InputDeviceSpec::mouse("hyperwm test mouse"));
    let (_t, tdev) = w.add(&InputDeviceSpec::touchscreen("hyperwm test touchscreen"));
    let (_s, sdev) = w.add(&InputDeviceSpec::lid_switch("hyperwm test lid"));
    let (_p, pdev) = w.add(&InputDeviceSpec::pen_tablet("hyperwm test pen"));
    let (_q, qdev) = w.add(&InputDeviceSpec::tablet_pad("hyperwm test pad"));

    assert_eq!(keyboards.borrow().len(), 1);
    assert!(keyboards.borrow()[0] == kdev.keyboard.get());
    assert_eq!(keyboards.borrow()[0].get_name(), "hyperwm test keyboard");
    assert!(pointers.borrow().len() == 1 && pointers.borrow()[0] == mdev.mouse.get());
    assert!(touches.borrow().len() == 1 && touches.borrow()[0] == tdev.touch.get());
    assert!(switches.borrow().len() == 1 && switches.borrow()[0] == sdev.switchy.get());
    assert!(tablets.borrow().len() == 1 && tablets.borrow()[0] == pdev.tablet.get());
    assert!(pads.borrow().len() == 1 && pads.borrow()[0] == qdev.tablet_pad.get());
}

#[test]
fn device_handles_and_names() {
    let w = World::new("input-handles");
    let (_k, dev) = w.add(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let keyboard = dev.keyboard.get();
    assert!(keyboard.get_libinput_handle() == dev.device);
    assert_eq!(IKeyboard::get_name(&*keyboard), "hyperwm test keyboard");
    let data = li::libinput_device_get_user_data(&dev.device).expect("user data");
    assert!(
        data.downcast_ref::<hyperwm_utils::memory::Wp<LibinputDevice>>()
            .unwrap()
            .lock()
            == dev
    );

    // once the libinput device is gone the device reports "UNKNOWN" and no handle
    drop(dev);
    w.session.libinput_devices.clear();
    assert!(keyboard.get_libinput_handle().is_null());
    assert_eq!(keyboard.get_name(), "UNKNOWN");
}

#[test]
fn device_removal() {
    let w = World::new("input-removal");
    let (k, dev) = w.add(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let keyboard = dev.keyboard.get();
    let (destroyed, _l1) = count(&keyboard.keyboard.events.destroy);
    let sdev = w
        .session
        .session_devices
        .find(|d| d.path.get() == k.devnode)
        .expect("session device");
    let (removed, _l2) = count(&sdev.events.remove);
    drop(dev);
    drop(keyboard);

    w.env.remove_input_device(&k);
    assert!(wait_for(
        || w.dispatch(),
        || w.session.libinput_devices.is_empty()
    ));
    // close_restricted: the session device emitted remove and left the session
    assert_eq!(*removed.borrow(), 1);
    assert!(!w.session.session_devices.any(|d| d.path.get() == k.devnode));
    // SessionDevice::destructor closes it on the seat once the last reference is gone
    drop(sdev);
    assert!(
        !w.env
            .seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == k.devnode)
    );
    // the IKeyboard destructor emitted destroy
    assert_eq!(*destroyed.borrow(), 1);
}

#[test]
fn events_of_devices_without_backend_data_are_refused() {
    let w = World::new("input-no-data");
    let (k, dev) = w.add(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let (keys, _l) = record(&dev.keyboard.get().keyboard.events.key);
    li::libinput_device_set_user_data(&dev.device, None);

    k.event(EV_KEY, KEY_A, 1);
    k.sync();
    w.dispatch();
    assert!(keys.borrow().is_empty());
    assert!(
        w.env
            .logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error
                && m == "libinput: No backend device in event and not added")
    );
}

// ------------------------------------------------------------ keyboard

#[test]
fn keyboard_keys() {
    let w = World::new("input-keyboard-keys");
    let (k, dev) = w.add(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let (keys, _l) = record(&dev.keyboard.get().keyboard.events.key);

    let before = monotonic_ms();
    k.event(EV_KEY, KEY_A, 1);
    k.sync();
    w.dispatch();
    k.event(EV_KEY, KEY_A, 0);
    k.sync();
    w.dispatch();
    let after = monotonic_ms();

    let keys = keys.borrow();
    assert_eq!(keys.len(), 2);
    assert_eq!((keys[0].key, keys[0].pressed), (KEY_A as u32, true));
    assert_eq!((keys[1].key, keys[1].pressed), (KEY_A as u32, false));
    // timeMs = time_usec / 1000 on CLOCK_MONOTONIC
    assert!(
        keys.iter().all(|e| (before..=after).contains(&e.time_ms)),
        "{keys:?} not in {before}..={after}"
    );
}

#[test]
fn keyboard_leds() {
    let w = World::new("input-keyboard-leds");
    let (k, dev) = w.add(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let keyboard = dev.keyboard.get();
    // the constructor switched every LED off
    assert_eq!(k.sim.get_event_value(EV_LED, LED_CAPSL), 0);

    keyboard.update_leds(li::LIBINPUT_LED_CAPS_LOCK | li::LIBINPUT_LED_NUM_LOCK);
    assert_eq!(k.sim.get_event_value(EV_LED, LED_CAPSL), 1);
    assert_eq!(k.sim.get_event_value(EV_LED, LED_NUML), 1);
    assert_eq!(k.sim.get_event_value(EV_LED, LED_SCROLLL), 0);

    IKeyboard::update_leds(&*keyboard, 0);
    assert_eq!(k.sim.get_event_value(EV_LED, LED_CAPSL), 0);
}

// ------------------------------------------------------------ pointer

#[test]
fn pointer_motion() {
    let w = World::new("input-pointer-motion");
    let (m, dev) = w.add(&InputDeviceSpec::mouse("hyperwm test mouse"));
    let mouse = dev.mouse.get();
    let (moves, _l1) = record(&mouse.pointer.events.move_);
    let (frames, _l2) = count(&mouse.pointer.events.frame);

    m.event(EV_REL, REL_X, 5);
    m.event(EV_REL, REL_Y, -3);
    m.sync();
    w.dispatch();

    let moves = moves.borrow();
    assert_eq!(moves.len(), 1);
    // unaccelerated deltas are the raw ones at the default 1000 dpi
    assert_eq!(moves[0].unaccel, Vector2D::new(5.0, -3.0));
    assert!(moves[0].delta.x > 0.0 && moves[0].delta.y < 0.0);
    assert_eq!(*frames.borrow(), 1);
}

#[test]
fn pointer_absolute_motion() {
    let w = World::new("input-pointer-absolute");
    let spec = InputDeviceSpec {
        name: "hyperwm test absolute pointer".to_string(),
        id: InputId {
            bustype: 0x3,
            vendor: 0x627,
            product: 0x1,
            version: 0,
        },
        events: vec![
            (EV_KEY, BTN_LEFT),
            (EV_KEY, BTN_RIGHT),
            (EV_KEY, BTN_MIDDLE),
        ],
        abs: vec![(ABS_X, 0, 32767, 0), (ABS_Y, 0, 32767, 0)],
        udev_properties: vec![],
    };
    let (p, dev) = w.add(&spec);
    let mouse = dev.mouse.get();
    let (warps, _l1) = record(&mouse.pointer.events.warp);
    let (frames, _l2) = count(&mouse.pointer.events.frame);

    p.event(EV_ABS, ABS_X, 16384);
    p.event(EV_ABS, ABS_Y, 8192);
    p.sync();
    w.dispatch();

    let warps = warps.borrow();
    assert_eq!(warps.len(), 1);
    // absinfo_scale_axis(value, 1) = (value - min) / (max - min + 1)
    assert_eq!(
        warps[0].absolute,
        Vector2D::new(16384.0 / 32768.0, 8192.0 / 32768.0)
    );
    assert!(warps[0].output.is_null());
    assert_eq!(*frames.borrow(), 1);
}

#[test]
fn pointer_buttons_count_seat_buttons() {
    let w = World::new("input-pointer-buttons");
    let (m1, d1) = w.add(&InputDeviceSpec::mouse("hyperwm test mouse 1"));
    let (m2, d2) = w.add(&InputDeviceSpec::mouse("hyperwm test mouse 2"));
    let (b1, _l1) = record(&d1.mouse.get().pointer.events.button);
    let (b2, _l2) = record(&d2.mouse.get().pointer.events.button);
    let (f1, _l3) = count(&d1.mouse.get().pointer.events.frame);

    let press = |m: &TestInputDevice, v: i32| {
        m.event(EV_KEY, BTN_LEFT, v);
        m.sync();
    };
    // let each change pass libinput's button debouncing before the next one
    let settle = || {
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            w.dispatch();
        }
    };

    press(&m1, 1); // seat count 1: forwarded
    settle();
    press(&m2, 1); // seat count 2: dropped
    settle();
    press(&m1, 0); // seat count 1: dropped
    settle();
    press(&m2, 0); // seat count 0: forwarded
    settle();

    let b1 = b1.borrow();
    let b2 = b2.borrow();
    assert_eq!(b1.len(), 1, "{b1:?}");
    assert_eq!((b1[0].button, b1[0].pressed), (BTN_LEFT as u32, true));
    assert_eq!(b2.len(), 1, "{b2:?}");
    assert_eq!((b2[0].button, b2[0].pressed), (BTN_LEFT as u32, false));
    // a frame follows each forwarded button only
    assert_eq!(*f1.borrow(), 1);
}

#[test]
fn pointer_wheel() {
    let w = World::new("input-pointer-wheel");
    let (m, dev) = w.add(&InputDeviceSpec::mouse("hyperwm test mouse"));
    let mouse = dev.mouse.get();
    let (axes, _l1) = record(&mouse.pointer.events.axis);
    let (frames, _l2) = count(&mouse.pointer.events.frame);

    // one click up
    m.event(EV_REL, REL_WHEEL_HI_RES, 120);
    m.event(EV_REL, REL_WHEEL, 1);
    m.sync();
    w.dispatch();
    // one click right
    m.event(EV_REL, REL_HWHEEL_HI_RES, 120);
    m.event(EV_REL, REL_HWHEEL, 1);
    m.sync();
    w.dispatch();

    let axes = axes.borrow();
    assert_eq!(axes.len(), 2, "{axes:?}");
    // up is negative in libinput, 15 degrees per click, 120 v120 units per click
    assert_eq!(axes[0].axis, PointerAxis::Vertical);
    assert_eq!(axes[0].source, PointerAxisSource::Wheel);
    assert_eq!(axes[0].direction, PointerAxisRelativeDirection::Identical);
    assert_eq!(axes[0].delta, -15.0);
    assert_eq!(axes[0].discrete, -120.0);
    assert_eq!(axes[1].axis, PointerAxis::Horizontal);
    assert_eq!(axes[1].delta, 15.0);
    assert_eq!(axes[1].discrete, 120.0);
    assert_eq!(*frames.borrow(), 2);
}

#[test]
fn pointer_wheel_natural_scroll() {
    let w = World::new("input-pointer-natural");
    let (m, dev) = w.add(&InputDeviceSpec::mouse("hyperwm test mouse"));
    assert_eq!(
        li::libinput_device_config_scroll_set_natural_scroll_enabled(&dev.device, 1),
        li::LibinputConfigStatus::Success
    );
    let (axes, _l) = record(&dev.mouse.get().pointer.events.axis);

    m.event(EV_REL, REL_WHEEL_HI_RES, 120);
    m.event(EV_REL, REL_WHEEL, 1);
    m.sync();
    w.dispatch();

    let axes = axes.borrow();
    assert_eq!(axes.len(), 1);
    // libinput inverts the value, the backend marks the direction as inverted
    assert_eq!(axes[0].direction, PointerAxisRelativeDirection::Inverted);
    assert_eq!(axes[0].delta, 15.0);
    assert_eq!(axes[0].discrete, 120.0);
}

#[test]
fn pointer_continuous_scroll() {
    let w = World::new("input-pointer-continuous");
    let (m, dev) = w.add(&InputDeviceSpec::mouse("hyperwm test mouse"));
    assert_eq!(
        li::libinput_device_config_scroll_set_method(
            &dev.device,
            li::LibinputConfigScrollMethod::OnButtonDown
        ),
        li::LibinputConfigStatus::Success
    );
    let (axes, _l) = record(&dev.mouse.get().pointer.events.axis);

    m.event(EV_KEY, BTN_MIDDLE, 1);
    m.sync();
    // past the button-scroll timeout (200 ms)
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        w.dispatch();
    }
    for _ in 0..5 {
        m.event(EV_REL, REL_Y, 5);
        m.sync();
        w.dispatch();
    }
    m.event(EV_KEY, BTN_MIDDLE, 0);
    m.sync();
    w.dispatch();

    let axes = axes.borrow();
    assert!(!axes.is_empty(), "{:?}", w.env.logs.borrow());
    assert!(
        axes.iter()
            .all(|a| a.source == PointerAxisSource::Continuous && a.discrete == 0.0)
    );
    assert!(
        axes.iter()
            .any(|a| a.axis == PointerAxis::Vertical && a.delta > 0.0)
    );
}

// ------------------------------------------------------------ touchpad gestures

/// A multi-touch clickpad (the layout of a generic USB touchpad) and the
/// slot bookkeeping litest does for it.
struct Touchpad {
    dev: TestInputDevice,
    fingers: RefCell<BTreeMap<u32, i32>>,
    next_id: RefCell<i32>,
}

fn touchpad_spec(name: &str) -> InputDeviceSpec {
    InputDeviceSpec {
        name: name.to_string(),
        id: InputId {
            bustype: 0x3,
            vendor: 0x1209,
            product: 0x1,
            version: 0,
        },
        events: vec![
            (EV_KEY, BTN_LEFT),
            (EV_KEY, BTN_TOOL_FINGER),
            (EV_KEY, BTN_TOOL_QUINTTAP),
            (EV_KEY, BTN_TOUCH),
            (EV_KEY, BTN_TOOL_DOUBLETAP),
            (EV_KEY, BTN_TOOL_TRIPLETAP),
            (EV_KEY, BTN_TOOL_QUADTAP),
            (INPUT_PROP_MAX, INPUT_PROP_POINTER),
            (INPUT_PROP_MAX, INPUT_PROP_BUTTONPAD),
        ],
        abs: vec![
            (ABS_X, 0, 1151, 12),
            (ABS_Y, 0, 738, 14),
            (ABS_MT_SLOT, 0, 14, 0),
            (ABS_MT_POSITION_X, 0, 1151, 12),
            (ABS_MT_POSITION_Y, 0, 738, 14),
            (ABS_MT_TRACKING_ID, 0, 65535, 0),
        ],
        udev_properties: vec![],
    }
}

impl Touchpad {
    fn x(pct: f64) -> i32 {
        (1151.0 * pct / 100.0) as i32
    }

    fn y(pct: f64) -> i32 {
        (738.0 * pct / 100.0) as i32
    }

    fn btntool(&self) {
        let n = self.fingers.borrow().len();
        self.dev.event(EV_KEY, BTN_TOUCH, (n != 0) as i32);
        self.dev.event(EV_KEY, BTN_TOOL_FINGER, (n == 1) as i32);
        self.dev.event(EV_KEY, BTN_TOOL_DOUBLETAP, (n == 2) as i32);
        self.dev.event(EV_KEY, BTN_TOOL_TRIPLETAP, (n == 3) as i32);
        self.dev.event(EV_KEY, BTN_TOOL_QUADTAP, (n == 4) as i32);
        self.dev.event(EV_KEY, BTN_TOOL_QUINTTAP, (n == 5) as i32);
    }

    fn position(&self, slot: u32, x: f64, y: f64) {
        self.dev.event(EV_ABS, ABS_MT_SLOT, slot as i32);
        self.dev.event(EV_ABS, ABS_MT_POSITION_X, Self::x(x));
        self.dev.event(EV_ABS, ABS_MT_POSITION_Y, Self::y(y));
        if slot == *self.fingers.borrow().keys().next().unwrap_or(&slot) {
            self.dev.event(EV_ABS, ABS_X, Self::x(x));
            self.dev.event(EV_ABS, ABS_Y, Self::y(y));
        }
    }

    /// Puts fingers down at once, `(slot, x%, y%)`.
    fn down(&self, touches: &[(u32, f64, f64)]) {
        for &(slot, x, y) in touches {
            let id = {
                let mut next = self.next_id.borrow_mut();
                *next += 1;
                *next
            };
            self.fingers.borrow_mut().insert(slot, id);
            self.dev.event(EV_ABS, ABS_MT_SLOT, slot as i32);
            self.dev.event(EV_ABS, ABS_MT_TRACKING_ID, id);
            self.position(slot, x, y);
        }
        self.btntool();
        self.dev.sync();
    }

    /// Moves fingers in one frame, 12 ms after the previous one (the frame
    /// interval libinput's touch jump detection is normalised to).
    fn move_to(&self, touches: &[(u32, f64, f64)]) {
        std::thread::sleep(std::time::Duration::from_millis(12));
        for &(slot, x, y) in touches {
            self.position(slot, x, y);
        }
        self.dev.sync();
    }

    fn up(&self, slots: &[u32]) {
        for &slot in slots {
            self.fingers.borrow_mut().remove(&slot);
            self.dev.event(EV_ABS, ABS_MT_SLOT, slot as i32);
            self.dev.event(EV_ABS, ABS_MT_TRACKING_ID, -1);
        }
        self.btntool();
        self.dev.sync();
    }
}

fn touchpad(w: &World) -> (Touchpad, Sp<LibinputDevice>) {
    let (dev, ldev) = w.add(&touchpad_spec("hyperwm test touchpad"));
    assert!(ldev.mouse.get().valid());
    (
        Touchpad {
            dev,
            fingers: RefCell::new(BTreeMap::new()),
            next_id: RefCell::new(0),
        },
        ldev,
    )
}

#[test]
fn touchpad_finger_scroll() {
    let w = World::new("input-touchpad-scroll");
    let (tp, dev) = touchpad(&w);
    let (axes, _l) = record(&dev.mouse.get().pointer.events.axis);

    tp.down(&[(0, 40.0, 30.0), (1, 55.0, 30.0)]);
    w.dispatch();
    for step in 1..=10 {
        let y = 30.0 + step as f64 * 4.0;
        tp.move_to(&[(0, 40.0, y), (1, 55.0, y)]);
        w.dispatch();
    }
    tp.up(&[0, 1]);
    w.dispatch();

    let axes = axes.borrow();
    assert!(!axes.is_empty(), "{:?}", w.env.logs.borrow());
    assert!(
        axes.iter()
            .all(|a| a.source == PointerAxisSource::Finger && a.discrete == 0.0)
    );
    // downwards, natural scrolling off
    assert!(
        axes.iter()
            .any(|a| a.axis == PointerAxis::Vertical && a.delta > 0.0)
    );
    assert!(
        axes.iter()
            .all(|a| a.direction == PointerAxisRelativeDirection::Identical)
    );
}

#[test]
fn touchpad_swipe() {
    let w = World::new("input-touchpad-swipe");
    let (tp, dev) = touchpad(&w);
    let mouse = dev.mouse.get();
    let (begins, _l1) = record(&mouse.pointer.events.swipe_begin);
    let (updates, _l2) = record(&mouse.pointer.events.swipe_update);
    let (ends, _l3) = record(&mouse.pointer.events.swipe_end);

    tp.down(&[(0, 40.0, 40.0), (1, 50.0, 40.0), (2, 60.0, 40.0)]);
    w.dispatch();
    for step in 1..=10 {
        let dx = step as f64 * 3.0;
        tp.move_to(&[
            (0, 40.0 + dx, 40.0),
            (1, 50.0 + dx, 40.0),
            (2, 60.0 + dx, 40.0),
        ]);
        w.dispatch();
    }
    tp.up(&[0, 1, 2]);
    w.dispatch();

    assert_eq!(begins.borrow().len(), 1, "{:?}", w.env.logs.borrow());
    assert_eq!(begins.borrow()[0].fingers, 3);
    assert!(!updates.borrow().is_empty());
    assert!(
        updates
            .borrow()
            .iter()
            .all(|u| u.fingers == 3 && u.delta.x >= 0.0)
    );
    assert!(updates.borrow().iter().any(|u| u.delta.x > 0.0));
    assert_eq!(ends.borrow().len(), 1);
    assert!(!ends.borrow()[0].cancelled);
}

#[test]
fn touchpad_pinch() {
    let w = World::new("input-touchpad-pinch");
    let (tp, dev) = touchpad(&w);
    let mouse = dev.mouse.get();
    let (begins, _l1) = record(&mouse.pointer.events.pinch_begin);
    let (updates, _l2) = record(&mouse.pointer.events.pinch_update);
    let (ends, _l3) = record(&mouse.pointer.events.pinch_end);

    // two fingers 60% apart vertically, moving towards each other (libinput's pinch test)
    let mut dir = 30.0;
    tp.down(&[(0, 50.0, 50.0 + dir), (1, 50.0, 50.0 - dir)]);
    w.dispatch();
    for _ in 0..8 {
        dir -= 2.0;
        tp.move_to(&[(0, 50.0, 50.0 + dir), (1, 50.0, 50.0 - dir)]);
        w.dispatch();
    }
    tp.up(&[0, 1]);
    w.dispatch();

    assert_eq!(begins.borrow().len(), 1, "{:?}", w.env.logs.borrow());
    assert_eq!(begins.borrow()[0].fingers, 2);
    let updates = updates.borrow();
    assert!(!updates.is_empty());
    assert!(updates.iter().all(|u| u.fingers == 2));
    // shrinking
    assert!(updates.last().unwrap().scale < 1.0);
    assert!(updates.iter().all(|u| u.rotation.abs() <= 1.0));
    assert_eq!(ends.borrow().len(), 1);
    assert!(!ends.borrow()[0].cancelled);
}

#[test]
fn touchpad_hold() {
    let w = World::new("input-touchpad-hold");
    let (tp, dev) = touchpad(&w);
    let mouse = dev.mouse.get();
    let (begins, _l1) = record(&mouse.pointer.events.hold_begin);
    let (ends, _l2) = record(&mouse.pointer.events.hold_end);

    tp.down(&[(0, 40.0, 40.0), (1, 60.0, 40.0)]);
    // past the hold timeout
    assert!(
        wait_for(|| w.dispatch(), || !begins.borrow().is_empty()),
        "{:?}",
        w.env.logs.borrow()
    );
    tp.up(&[0, 1]);
    w.dispatch();

    assert_eq!(begins.borrow()[0].fingers, 2);
    assert_eq!(ends.borrow().len(), 1);
    assert!(!ends.borrow()[0].cancelled);
}

// ------------------------------------------------------------ touch

#[test]
fn touch_events() {
    let w = World::new("input-touch");
    let (t, dev) = w.add(&InputDeviceSpec::touchscreen("hyperwm test touchscreen"));
    let touch = dev.touch.get();
    // evdev_device_get_size: max / resolution
    assert_eq!(
        touch.touch.physical_size.get(),
        Vector2D::new(999.0 / 10.0, 499.0 / 10.0)
    );
    let (downs, _l1) = record(&touch.touch.events.down);
    let (moves, _l2) = record(&touch.touch.events.move_);
    let (ups, _l3) = record(&touch.touch.events.up);
    let (frames, _l4) = count(&touch.touch.events.frame);

    t.event(EV_ABS, ABS_X, 500);
    t.event(EV_ABS, ABS_Y, 250);
    t.event(EV_KEY, BTN_TOUCH, 1);
    t.sync();
    w.dispatch();
    t.event(EV_ABS, ABS_X, 750);
    t.sync();
    w.dispatch();
    t.event(EV_KEY, BTN_TOUCH, 0);
    t.sync();
    w.dispatch();

    let downs = downs.borrow();
    assert_eq!(downs.len(), 1);
    assert_eq!(downs[0].touch_id, 0);
    // (value - min) / (max - min + 1)
    assert_eq!(downs[0].pos, Vector2D::new(500.0 / 1000.0, 250.0 / 500.0));
    let moves = moves.borrow();
    assert_eq!(moves.len(), 1);
    assert_eq!(
        (moves[0].touch_id, moves[0].pos),
        (0, Vector2D::new(750.0 / 1000.0, 250.0 / 500.0))
    );
    assert_eq!(ups.borrow().len(), 1);
    assert_eq!(ups.borrow()[0].touch_id, 0);
    assert_eq!(*frames.borrow(), 3);
}

#[test]
fn touch_cancel() {
    let w = World::new("input-touch-cancel");
    let (t, dev) = w.add(&InputDeviceSpec::touchscreen("hyperwm test touchscreen"));
    let touch = dev.touch.get();
    let (cancels, _l1) = record(&touch.touch.events.cancel);
    let (frames, _l2) = count(&touch.touch.events.frame);

    t.event(EV_ABS, ABS_X, 100);
    t.event(EV_ABS, ABS_Y, 100);
    t.event(EV_KEY, BTN_TOUCH, 1);
    t.sync();
    w.dispatch();
    // disabling the device cancels the touch
    assert_eq!(
        li::libinput_device_config_send_events_set_mode(
            &dev.device,
            li::LIBINPUT_CONFIG_SEND_EVENTS_DISABLED
        ),
        li::LibinputConfigStatus::Success
    );
    w.dispatch();

    assert_eq!(cancels.borrow().len(), 1, "{:?}", w.env.logs.borrow());
    assert_eq!(cancels.borrow()[0].touch_id, 0);
    assert_eq!(*frames.borrow(), 2);
}

// ------------------------------------------------------------ switches

#[test]
fn lid_switch() {
    let w = World::new("input-lid");
    let (s, dev) = w.add(&InputDeviceSpec::lid_switch("hyperwm test lid"));
    let switchy = dev.switchy.get();
    assert_eq!(switchy.type_.get(), SwitchType::Unknown);
    assert!(!switchy.state.get());
    let (fires, _l) = record(&switchy.switch.events.fire);

    s.event(EV_SW, SW_LID, 1);
    s.sync();
    w.dispatch();
    s.event(EV_SW, SW_LID, 0);
    s.sync();
    w.dispatch();

    let fires = fires.borrow();
    assert_eq!(fires.len(), 2, "{:?}", w.env.logs.borrow());
    assert_eq!((fires[0].type_, fires[0].enable), (SwitchType::Lid, true));
    assert_eq!((fires[1].type_, fires[1].enable), (SwitchType::Lid, false));
    assert_eq!(switchy.type_.get(), SwitchType::Lid);
    assert!(!switchy.state.get());
}

#[test]
fn tablet_mode_switch() {
    let w = World::new("input-tablet-mode");
    let (s, dev) = w.add(&InputDeviceSpec::tablet_mode_switch(
        "hyperwm test tablet mode",
    ));
    let switchy = dev.switchy.get();
    let (fires, _l) = record(&switchy.switch.events.fire);

    s.event(EV_SW, SW_TABLET_MODE, 1);
    s.sync();
    w.dispatch();

    let fires = fires.borrow();
    assert_eq!(fires.len(), 1, "{:?}", w.env.logs.borrow());
    assert_eq!(
        (fires[0].type_, fires[0].enable),
        (SwitchType::TabletMode, true)
    );
    assert!(switchy.state.get());
}

// ------------------------------------------------------------ tablets

#[test]
fn tablet_properties() {
    let w = World::new("input-tablet-props");
    let (p, dev) = w.add(&InputDeviceSpec::pen_tablet("hyperwm test pen"));
    let tablet = dev.tablet.get();
    // BUS_USB: the USB ids are copied
    assert_eq!(tablet.tablet.usb_vendor_id.get(), 0x1234);
    assert_eq!(tablet.tablet.usb_product_id.get(), 0x4321);
    assert_eq!(
        tablet.tablet.physical_size.get(),
        Vector2D::new(20000.0 / 200.0, 10000.0 / 200.0)
    );
    assert_eq!(
        tablet.tablet.paths.get(),
        vec![p.syspath.to_string_lossy().into_owned()]
    );
    assert_eq!(tablet.get_name(), "hyperwm test pen");
    assert!(ITablet::get_libinput_handle(&*tablet) == dev.device);
}

#[test]
fn tablet_tool_events() {
    let w = World::ready("input-tablet-tool");
    let (p, dev) = w.add(&InputDeviceSpec::pen_tablet("hyperwm test pen"));
    let tablet = dev.tablet.get();
    let (tools, _l0) = record(&w.backend.events.new_tablet_tool);
    let (proximity, _l1) = record(&tablet.tablet.events.proximity);
    let (axes, _l2) = record(&tablet.tablet.events.axis);
    let (tips, _l3) = record(&tablet.tablet.events.tip);
    let (buttons, _l4) = record(&tablet.tablet.events.button);

    // proximity in
    p.event(EV_ABS, ABS_X, 10000);
    p.event(EV_ABS, ABS_Y, 5000);
    p.event(EV_ABS, ABS_DISTANCE, 10);
    p.event(EV_KEY, BTN_TOOL_PEN, 1);
    p.sync();
    w.dispatch();

    assert_eq!(tools.borrow().len(), 1, "{:?}", w.env.logs.borrow());
    let tool = tools.borrow()[0].clone();
    assert_eq!(dev.tablet_tools.len(), 1);
    assert_eq!(tool.tablet_tool_base().type_.get(), TabletToolType::Pen);
    // no MSC_SERIAL: serial and tool id 0, not unique
    assert_eq!(tool.tablet_tool_base().serial.get(), 0);
    assert_eq!(tool.tablet_tool_base().id.get(), 0);
    // without libwacom a pen gets every pen axis the tablet has: pressure and distance
    assert_eq!(
        tool.tablet_tool_base().capabilities.get(),
        TABLET_TOOL_CAPABILITY_PRESSURE | TABLET_TOOL_CAPABILITY_DISTANCE
    );
    assert!(tool.get_libinput_tool().valid());
    assert!(tool.get_libinput_handle() == dev.device);
    assert_eq!(tool.get_name(), "hyperwm test pen");

    assert_eq!(proximity.borrow().len(), 1);
    let prox = proximity.borrow()[0].clone();
    assert!(prox.in_);
    assert!(prox.tool == tool);
    assert_eq!(
        prox.absolute,
        Vector2D::new(10000.0 / 20001.0, 5000.0 / 10001.0)
    );
    // proximity in is followed by an axis event with every axis of the tool
    assert_eq!(axes.borrow().len(), 1);
    let axis = axes.borrow()[0].clone();
    assert!(axis.tool == tool);
    assert_eq!(
        axis.updated_axes & (TABLET_TOOL_AXIS_X | TABLET_TOOL_AXIS_Y),
        TABLET_TOOL_AXIS_X | TABLET_TOOL_AXIS_Y
    );
    assert_eq!(
        axis.absolute,
        Vector2D::new(10000.0 / 20001.0, 5000.0 / 10001.0)
    );
    assert_eq!(
        axis.updated_axes
            & (TABLET_TOOL_AXIS_TILT_X | TABLET_TOOL_AXIS_ROTATION | TABLET_TOOL_AXIS_WHEEL),
        0
    );

    // tip down
    p.event(EV_ABS, ABS_DISTANCE, 0);
    p.event(EV_ABS, ABS_PRESSURE, 1000);
    p.event(EV_KEY, BTN_TOUCH, 1);
    p.sync();
    w.dispatch();
    assert_eq!(tips.borrow().len(), 1, "{:?}", w.env.logs.borrow());
    assert!(tips.borrow()[0].down);
    assert!(tips.borrow()[0].tool == tool);
    assert!(axes.borrow().len() >= 2);
    assert!(
        axes.borrow()
            .iter()
            .any(|a| a.updated_axes & TABLET_TOOL_AXIS_PRESSURE != 0 && a.pressure > 0.0)
    );

    // stylus button
    p.event(EV_KEY, BTN_STYLUS, 1);
    p.sync();
    w.dispatch();
    p.event(EV_KEY, BTN_STYLUS, 0);
    p.sync();
    w.dispatch();
    let buttons = buttons.borrow();
    assert_eq!(buttons.len(), 2);
    assert_eq!(
        (buttons[0].button, buttons[0].down),
        (BTN_STYLUS as u32, true)
    );
    assert_eq!(
        (buttons[1].button, buttons[1].down),
        (BTN_STYLUS as u32, false)
    );

    // tip up, proximity out
    p.event(EV_ABS, ABS_PRESSURE, 0);
    p.event(EV_KEY, BTN_TOUCH, 0);
    p.sync();
    w.dispatch();
    p.event(EV_KEY, BTN_TOOL_PEN, 0);
    p.sync();
    assert!(
        wait_for(|| w.dispatch(), || proximity.borrow().len() == 2),
        "{:?}",
        w.env.logs.borrow()
    );
    assert!(!tips.borrow().last().unwrap().down);
    assert!(!proximity.borrow()[1].in_);
    // a tool that is not unique is forgotten on proximity out
    assert!(dev.tablet_tools.is_empty());
}

#[test]
fn tablet_tool_is_reused_while_in_proximity() {
    let w = World::new("input-tablet-tool-reuse");
    let (p, dev) = w.add(&InputDeviceSpec::pen_tablet("hyperwm test pen"));
    let tablet = dev.tablet.get();
    let (axes, _l) = record(&tablet.tablet.events.axis);

    p.event(EV_ABS, ABS_X, 1000);
    p.event(EV_ABS, ABS_Y, 1000);
    p.event(EV_ABS, ABS_DISTANCE, 10);
    p.event(EV_KEY, BTN_TOOL_PEN, 1);
    p.sync();
    w.dispatch();
    for x in [3000, 6000, 9000] {
        p.event(EV_ABS, ABS_X, x);
        p.sync();
        w.dispatch();
    }

    let axes = axes.borrow();
    assert!(axes.len() >= 2);
    assert!(axes.iter().all(|a| a.tool == axes[0].tool));
    assert_eq!(dev.tablet_tools.len(), 1);
    // later motion changes x only
    let last = axes.last().unwrap();
    assert_eq!(last.updated_axes & TABLET_TOOL_AXIS_X, TABLET_TOOL_AXIS_X);
    assert_eq!(last.updated_axes & TABLET_TOOL_AXIS_Y, 0);
}

#[test]
fn tablet_pad_properties() {
    let w = World::new("input-pad-props");
    let (p, dev) = w.add(&InputDeviceSpec::tablet_pad("hyperwm test pad"));
    let pad = dev.tablet_pad.get();
    // BTN_0..BTN_8 are pad buttons, BTN_STYLUS is not
    assert_eq!(pad.tablet_pad.buttons.get(), 9);
    assert_eq!(pad.tablet_pad.rings.get(), 1);
    assert_eq!(pad.tablet_pad.strips.get(), 1);
    assert_eq!(
        pad.tablet_pad.paths.get(),
        vec![p.syspath.to_string_lossy().into_owned()]
    );
    // without libwacom: one fallback group with everything and one mode
    let groups = pad.tablet_pad.groups.get();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        *groups[0],
        TabletPadGroup {
            buttons: (0..9).collect(),
            strips: vec![0],
            rings: vec![0],
            modes: 1,
        }
    );
    assert_eq!(pad.get_name(), "hyperwm test pad");
    assert!(ITabletPad::get_libinput_handle(&*pad) == dev.device);
}

#[test]
fn tablet_pad_events() {
    let w = World::new("input-pad-events");
    let (p, dev) = w.add(&InputDeviceSpec::tablet_pad("hyperwm test pad"));
    let pad = dev.tablet_pad.get();
    let (buttons, _l1) = record(&pad.tablet_pad.events.button);
    let (rings, _l2) = record(&pad.tablet_pad.events.ring);
    let (strips, _l3) = record(&pad.tablet_pad.events.strip);

    p.event(EV_KEY, BTN_3, 1);
    p.sync();
    w.dispatch();
    p.event(EV_KEY, BTN_3, 0);
    p.sync();
    w.dispatch();
    let buttons = buttons.borrow();
    assert_eq!(buttons.len(), 2);
    assert_eq!(
        (
            buttons[0].button,
            buttons[0].down,
            buttons[0].mode,
            buttons[0].group
        ),
        (3, true, 0, 0)
    );
    assert_eq!((buttons[1].button, buttons[1].down), (3, false));

    // ring at half its range: (36 / 72 - 0.25) * 360 degrees
    p.event(EV_ABS, ABS_WHEEL, 36);
    p.event(EV_ABS, ABS_MISC, 15);
    p.sync();
    w.dispatch();
    let rings = rings.borrow();
    assert_eq!(rings.len(), 1, "{:?}", w.env.logs.borrow());
    assert_eq!(rings[0].ring, 0);
    assert_eq!(rings[0].source, TabletPadRingSource::Finger);
    assert_eq!(rings[0].pos, 90.0);
    assert_eq!(rings[0].mode, 0);

    // strip at a quarter: (value - min) / (max - min)
    p.event(EV_ABS, ABS_RX, 1024);
    p.sync();
    w.dispatch();
    let strips = strips.borrow();
    assert_eq!(strips.len(), 1, "{:?}", w.env.logs.borrow());
    assert_eq!(strips[0].strip, 0);
    assert_eq!(strips[0].source, TabletPadStripSource::Finger);
    assert_eq!(strips[0].pos, 0.25);
    assert_eq!(strips[0].mode, 0);
}

#[test]
fn device_destruction_emits_destroy_for_every_part() {
    let w = World::new("input-destroy-order");
    let (_p, dev) = w.add(&InputDeviceSpec::tablet_pad("hyperwm test pad"));
    let order = Rc::new(RefCell::new(Vec::new()));
    let o = order.clone();
    let _l = dev
        .tablet_pad
        .get()
        .tablet_pad
        .events
        .destroy
        .listen(move |_| o.borrow_mut().push("pad"));
    let pad = dev.tablet_pad.get().downgrade();
    drop(dev);
    w.session.libinput_devices.clear();
    assert_eq!(*order.borrow(), vec!["pad"]);
    assert!(pad.expired());
}
