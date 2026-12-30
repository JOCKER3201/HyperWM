// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Synthetic input through the probe's devices: buttons, wheel, keys,
// modifiers, the virtual keyboard state check, swipes and pinches, and the
// keyboard event recorder in the seat's handler stack.
//
// Modifiers: the bindings see the input manager's current modifiers, which
// HyperWM computes from the keyboards' modifier states (the manager's own
// field is not public). The probe therefore sets a modifier mask as the
// depressed modifiers of a test keyboard; the input manager takes them over
// through the keyboard's modifiers event, exactly as for a hardware keyboard,
// and the focused client receives the same modifiers.

use std::cell::{Cell, RefCell};

use hyperwm_compositor::devices::i_keyboard::{IKeyboard, KeyboardKeyEvent};
use hyperwm_compositor::devices::i_pointer::{
    PointerAxisEvent, PointerButtonEvent, PointerPinchBeginEvent, PointerPinchEndEvent,
    PointerPinchUpdateEvent, PointerSwipeBeginEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use hyperwm_compositor::input::keys::{MODIFIER_ALT, MODIFIER_NONE, ModifierMask};
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::input::trackpad::gesture_types::TrackpadGestureDirection;
use hyperwm_compositor::managers::input::trackpad::gestures::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use hyperwm_compositor::managers::input::trackpad::trackpad_gestures::trackpad_gestures;
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, IKeyboardEventHandler};
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::vector2d::Vector2D;
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique};
use hyperwm_utils::upcast;

use crate::devices::{self, TestKeyboard, now_ms, with_devices};
use crate::{Args, Reply, ok};

/// The xkb keycode offset: the probe's keycode arguments are xkb keycodes
/// (evdev code + 8), the devices send evdev codes.
const XKB_OFFSET: u32 = 8;

/// Sets `mask` (a modifier mask of HyperWM's `MODIFIER_*` bits) as the
/// depressed modifiers of `keyboard`, which makes it the input manager's
/// current modifiers.
fn set_modifier_mask(keyboard: &Sp<dyn IKeyboard>, mask: ModifierMask) {
    let xkb = G_INPUT_MANAGER
        .pin()
        .modifiers_to_xkb_mods(keyboard.clone(), mask);
    let state = keyboard.keyboard_base().modifiers_state.get();
    devices::set_mods(keyboard, xkb, state.latched, state.locked, state.group);
}

/// The modifier mask of a modifier index: 0 is none, `n` is bit `n - 1`
/// of the `MODIFIER_*` mask (1 shift, 2 caps, 3 ctrl, 4 alt, 5 mod2, 6 mod3,
/// 7 super, 8 mod5).
fn modifier_from_index(index: u32) -> Result<ModifierMask, String> {
    match index {
        0 => Ok(MODIFIER_NONE),
        1..=8 => Ok(ModifierMask((1u32 << (index - 1)) as _)),
        _ => Err(format!("invalid input: modifier index {index}")),
    }
}

/// `click <button> <pressed>`: a button event of `test-mouse-1`.
pub fn click(args: &Args) -> Reply {
    let button: u32 = args.num(0)?;
    let pressed = args.bool(1)?;
    with_devices(|d| {
        d.mouse
            .pointer_base()
            .pointer_events
            .button
            .emit(PointerButtonEvent {
                time_ms: now_ms(),
                button,
                state: if pressed {
                    wayland::WlPointerButtonState::PRESSED
                } else {
                    wayland::WlPointerButtonState::RELEASED
                },
                mouse: true,
            });
    })?;
    ok()
}

/// `scroll <delta>`: a vertical wheel event of `test-mouse-1` with one
/// detent (120) as the discrete value.
pub fn scroll(args: &Args) -> Reply {
    let delta: f64 = args.num(0)?;
    with_devices(|d| {
        d.mouse
            .pointer_base()
            .pointer_events
            .axis
            .emit(PointerAxisEvent {
                time_ms: now_ms(),
                delta,
                delta_discrete: 120,
                mouse: true,
                ..PointerAxisEvent::default()
            });
    })?;
    ok()
}

/// Shared part of `keybind` and `keybind2`: sets the modifier, then sends
/// the key on `keyboard`.
fn key_with_modifier(args: &Args, second: bool) -> Reply {
    let press = args.bool(0)?;
    let modifier = modifier_from_index(args.num(1)?)?;
    let key: u32 = args.num(2)?;
    let key = key
        .checked_sub(XKB_OFFSET)
        .ok_or_else(|| "invalid input: keycode below 8".to_string())?;
    let keyboard = with_devices(|d| {
        if second {
            d.keyboard2.clone()
        } else {
            d.keyboard.clone()
        }
    })?;
    set_modifier_mask(&keyboard, modifier);
    devices::send_key(&keyboard, key, press);
    ok()
}

/// `keybind <press> <modifier index> <xkb keycode>` on `test-keyboard-1`.
pub fn keybind(args: &Args) -> Reply {
    key_with_modifier(args, false)
}

/// `keybind2 <press> <modifier index> <xkb keycode>` on `test-keyboard-2`.
pub fn keybind2(args: &Args) -> Reply {
    key_with_modifier(args, true)
}

/// `keybind_modmask <press> <xkb modifier mask> <xkb keycode>`: the xkb mask
/// becomes the depressed modifiers of `test-keyboard-1`, then the key is
/// sent.
pub fn keybind_modmask(args: &Args) -> Reply {
    let press = args.bool(0)?;
    let mask: u32 = args.num(1)?;
    let key: u32 = args.num(2)?;
    let key = key
        .checked_sub(XKB_OFFSET)
        .ok_or_else(|| "invalid input: keycode below 8".to_string())?;
    let keyboard = with_devices(|d| d.keyboard.clone())?;
    devices::set_mods(&keyboard, mask, 0, 0, 0);
    devices::send_key(&keyboard, key, press);
    ok()
}

/// `set_mods <keyboard index> <depressed> <latched> <locked> <group>`:
/// keyboard 0 is `test-keyboard-1`, any other `test-keyboard-2`.
pub fn set_mods(args: &Args) -> Reply {
    let index: u32 = args.num(0)?;
    let depressed: u32 = args.num(1)?;
    let latched: u32 = args.num(2)?;
    let locked: u32 = args.num(3)?;
    let group: u32 = args.num(4)?;
    let keyboard = with_devices(|d| {
        if index == 0 {
            d.keyboard.clone()
        } else {
            d.keyboard2.clone()
        }
    })?;
    devices::set_mods(&keyboard, depressed, latched, locked, group);
    ok()
}

/// `alt <pressed>`: Alt becomes (or stops being) the current modifier.
pub fn alt(args: &Args) -> Reply {
    let pressed = args.bool(0)?;
    let keyboard = with_devices(|d| d.keyboard.clone())?;
    set_modifier_mask(
        &keyboard,
        if pressed { MODIFIER_ALT } else { MODIFIER_NONE },
    );
    ok()
}

/// `vkb`: two keyboards share their pressed keys, a virtual keyboard does
/// not. Key 1 pressed on keyboard A is pressed; pressed on B and released on
/// A it stays pressed; pressed on the virtual keyboard and released on B it
/// is released.
pub fn vkb(_args: &Args) -> Reply {
    let input = G_INPUT_MANAGER.pin();
    let tkb0 = TestKeyboard::create(false);
    let tkb1 = TestKeyboard::create(false);
    let vkb0 = TestKeyboard::create(true);
    input.new_keyboard(tkb0.clone());
    input.new_keyboard(tkb1.clone());
    input.new_keyboard(vkb0.clone());
    input.update_capabilities();
    drop(input);

    let result = (|| {
        const TESTKEY: u32 = 1;
        let pressed = || G_INPUT_MANAGER.pin().get_keys_from_all_kbs();

        devices::send_key(&tkb0, TESTKEY, true);
        if !pressed().contains(&TESTKEY) {
            return Err("Expected pressed key not found".to_string());
        }

        devices::send_key(&tkb1, TESTKEY, true);
        devices::send_key(&tkb0, TESTKEY, false);
        if !pressed().contains(&TESTKEY) {
            return Err("Expected pressed key not found (kb share state)".to_string());
        }

        devices::send_key(&vkb0, TESTKEY, true);
        devices::send_key(&tkb1, TESTKEY, false);
        if pressed().contains(&TESTKEY) {
            return Err("Expected released key found in pressed (vkb no share state)".to_string());
        }
        ok()
    })();

    devices::destroy_keyboard(&tkb0);
    devices::destroy_keyboard(&tkb1);
    devices::destroy_keyboard(&vkb0);
    result
}

/// `gesture <up|down|left|right> [fingers]`: a whole touchpad swipe of
/// 300 units in that direction (3 fingers by default) through the input
/// manager, as libinput delivers it: begin, one update, end.
pub fn gesture(args: &Args) -> Reply {
    let direction = args.str(0)?;
    let fingers: u32 = args.num_or(1, 3)?;
    let delta = match direction {
        "down" => Vector2D::new(0.0, 300.0),
        "up" => Vector2D::new(0.0, -300.0),
        "left" => Vector2D::new(-300.0, 0.0),
        _ => Vector2D::new(300.0, 0.0),
    };
    let input = G_INPUT_MANAGER.pin();
    // The begin carries the finger count as well: HyperWM's gesture
    // recognition starts from the begin event.
    input.on_swipe_begin(PointerSwipeBeginEvent {
        time_ms: now_ms(),
        fingers,
    });
    input.on_swipe_update(PointerSwipeUpdateEvent {
        time_ms: now_ms(),
        fingers,
        delta,
    });
    input.on_swipe_end(PointerSwipeEndEvent {
        time_ms: now_ms(),
        cancelled: false,
    });
    ok()
}

thread_local! {
    /// Whether a pinch the probe began is in progress.
    static PINCH_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// `pinch_update <fingers> <scale> [dx] [dy] [rotation]`: a pinch update
/// through the input manager. The first update of a pinch is preceded by
/// its begin, as libinput always sends one.
pub fn pinch_update(args: &Args) -> Reply {
    let fingers: u32 = args.num(0)?;
    let scale: f64 = args.num(1)?;
    let dx: f64 = args.num_or(2, 0.0)?;
    let dy: f64 = args.num_or(3, 0.0)?;
    let rotation: f64 = args.num_or(4, 0.0)?;
    let input = G_INPUT_MANAGER.pin();
    if !PINCH_ACTIVE.with(Cell::get) {
        input.on_pinch_begin(PointerPinchBeginEvent {
            time_ms: now_ms(),
            fingers,
        });
        PINCH_ACTIVE.with(|p| p.set(true));
    }
    input.on_pinch_update(PointerPinchUpdateEvent {
        time_ms: now_ms(),
        fingers,
        delta: Vector2D::new(dx, dy),
        scale,
        rotation,
    });
    ok()
}

/// `pinch_end`: ends the pinch through the input manager.
pub fn pinch_end(_args: &Args) -> Reply {
    PINCH_ACTIVE.with(|p| p.set(false));
    G_INPUT_MANAGER.pin().on_pinch_end(PointerPinchEndEvent {
        time_ms: now_ms(),
        cancelled: false,
    });
    ok()
}

/// What the pinch recorder saw.
#[derive(Default)]
struct PinchScaleEvents {
    begin_count: Cell<usize>,
    end_count: Cell<usize>,
    begin_scale: Cell<f32>,
    end_scale: Cell<f32>,
    update_scales: RefCell<Vec<f32>>,
}

impl Object for PinchScaleEvents {}

/// A trackpad gesture that records the scale each callback receives.
struct PinchScaleRecorder {
    base: TrackpadGestureBase,
    events: Sp<PinchScaleEvents>,
}

impl Object for PinchScaleRecorder {}
hyperwm_utils::impl_castable!(PinchScaleRecorder: dyn ITrackpadGesture);

impl ITrackpadGesture for PinchScaleRecorder {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        self.events
            .begin_count
            .set(self.events.begin_count.get() + 1);
        self.events.begin_scale.set(e.scale);
        i_trackpad_gesture_begin_base(self, e);
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        self.events.update_scales.borrow_mut().push(e.scale);
    }

    fn end(&self, e: &TrackpadGestureEnd) {
        self.events.end_count.set(self.events.end_count.get() + 1);
        self.events.end_scale.set(e.scale);
    }
}

/// `test_pinch_delta_scale <scale>`: a pinch gesture bound with `scale` as
/// its delta scale receives that scale in its begin, every update and its
/// end. The gesture is bound for 42 fingers, driven through the input
/// manager without modifiers and removed again.
pub fn test_pinch_delta_scale(args: &Args) -> Reply {
    let scale: f32 = args.num(0)?;
    const FINGERS: u32 = 42;
    const DIRECTION: TrackpadGestureDirection = TrackpadGestureDirection::Pinch;
    const DISABLE_INHIBIT: bool = true;

    let gestures = trackpad_gestures().pin();
    if gestures.active_gesture().valid() {
        return Err("A trackpad gesture is already active".to_string());
    }

    // No modifier may be held while the gesture is matched; the previous
    // modifier states come back afterwards.
    let keyboards = with_devices(|d| vec![d.keyboard.clone(), d.keyboard2.clone()])?;
    let saved: Vec<_> = keyboards
        .iter()
        .map(|k| k.keyboard_base().modifiers_state.get())
        .collect();
    for k in &keyboards {
        devices::set_mods(k, 0, 0, 0, 0);
    }

    let events = make_shared(PinchScaleEvents::default());
    let recorder = make_unique(PinchScaleRecorder {
        base: TrackpadGestureBase::default(),
        events: events.clone(),
    });
    let added = gestures.add_gesture(
        upcast!(recorder, dyn ITrackpadGesture),
        FINGERS as usize,
        DIRECTION,
        MODIFIER_NONE,
        scale,
        DISABLE_INHIBIT,
    );
    drop(gestures);

    let result = (|| {
        added?;
        let input = G_INPUT_MANAGER.pin();
        input.on_pinch_begin(PointerPinchBeginEvent {
            time_ms: now_ms(),
            fingers: FINGERS,
        });
        input.on_pinch_update(PointerPinchUpdateEvent {
            time_ms: now_ms(),
            fingers: FINGERS,
            scale: 1.2,
            ..PointerPinchUpdateEvent::default()
        });
        input.on_pinch_update(PointerPinchUpdateEvent {
            time_ms: now_ms(),
            fingers: FINGERS,
            scale: 1.4,
            ..PointerPinchUpdateEvent::default()
        });
        input.on_pinch_end(PointerPinchEndEvent {
            time_ms: now_ms(),
            cancelled: true,
        });
        drop(input);

        trackpad_gestures().pin().remove_gesture(
            FINGERS as usize,
            DIRECTION,
            MODIFIER_NONE,
            scale,
            DISABLE_INHIBIT,
        )?;

        let matches = |actual: f32| (actual - scale).abs() < 0.001;
        let updates = events.update_scales.borrow().clone();
        if events.begin_count.get() != 1 || updates.len() != 2 || events.end_count.get() != 1 {
            return Err(format!(
                "Unexpected pinch callback counts: begin {}, update {}, end {}",
                events.begin_count.get(),
                updates.len(),
                events.end_count.get()
            ));
        }
        if !matches(events.begin_scale.get())
            || !updates.iter().all(|s| matches(*s))
            || !matches(events.end_scale.get())
        {
            return Err(format!(
                "Configured pinch scale {scale} was not propagated to every callback"
            ));
        }
        ok()
    })();

    for (k, s) in keyboards.iter().zip(saved) {
        devices::set_mods(k, s.depressed, s.latched, s.locked, s.group);
    }
    result
}

/// `expect_cursor_zoom <expected> [delta]`: the cursor zoom of the monitor
/// under the cursor is `expected` within `delta` (0.01 by default).
pub fn expect_cursor_zoom(args: &Args) -> Reply {
    let expected: f32 = args.num(0)?;
    let delta: f32 = args.num_or(1, 0.01)?;
    let position = pointer_manager::mgr().pin().untransformed_position();
    let monitor = monitor_state().query().vec(position).run();
    if !monitor.valid() {
        return Err("No monitor under cursor".to_string());
    }
    let actual = monitor.cursor_zoom.pin().value();
    if (actual - expected).abs() > delta {
        return Err(format!(
            "Expected cursor zoom {expected} ± {delta}, got {actual}"
        ));
    }
    ok()
}

/// A keyboard event the recorder saw: keycode and state (0 released,
/// 1 pressed).
#[derive(Clone, Copy, PartialEq)]
struct RecordedKey {
    keycode: u32,
    state: u32,
}

/// A keyboard event handler in the seat's stack that records every key it
/// is offered.
#[derive(Default)]
struct KeyboardEventRecorder {
    events: RefCell<Vec<RecordedKey>>,
}

impl Object for KeyboardEventRecorder {}
hyperwm_utils::impl_castable!(KeyboardEventRecorder: dyn IKeyboardEventHandler);

impl IKeyboardEventHandler for KeyboardEventRecorder {
    fn on_keyboard_key(&self, event: &KeyboardKeyEvent, _keyboard: Sp<dyn IKeyboard>) {
        self.events.borrow_mut().push(RecordedKey {
            keycode: event.keycode,
            state: event.state.0,
        });
    }
}

thread_local! {
    static RECORDER: RefCell<Sp<KeyboardEventRecorder>> = const { RefCell::new(Sp::null()) };
}

fn recorder_handler(recorder: &Sp<KeyboardEventRecorder>) -> Sp<dyn IKeyboardEventHandler> {
    upcast!(recorder.clone(), dyn IKeyboardEventHandler)
}

/// `register_keyboard_event_recorder`: pushes the recorder (cleared) on top
/// of the seat's keyboard event handlers, moving it there when it was
/// already registered.
pub fn register_keyboard_event_recorder(_args: &Args) -> Reply {
    let seat = G_SEAT_MANAGER.pin();
    RECORDER.with(|r| {
        let mut r = r.borrow_mut();
        if r.is_null() {
            *r = make_shared(KeyboardEventRecorder::default());
        } else {
            seat.keyboard_event_handlers
                .remove(recorder_handler(&r).downgrade());
        }
        r.events.borrow_mut().clear();
        seat.keyboard_event_handlers
            .push(recorder_handler(&r).downgrade());
    });
    ok()
}

/// `remove_keyboard_event_recorder`: removes the recorder from the seat's
/// keyboard event handlers.
pub fn remove_keyboard_event_recorder(_args: &Args) -> Reply {
    RECORDER.with(|r| {
        let r = r.borrow();
        if r.valid() {
            G_SEAT_MANAGER
                .pin()
                .keyboard_event_handlers
                .remove(recorder_handler(&r).downgrade());
        }
    });
    ok()
}

/// `expect_keyboard_events [<keycode> <state>]...`: the recorder saw exactly
/// these events (evdev keycodes; state 1 pressed, 0 released), in order.
pub fn expect_keyboard_events(args: &Args) -> Reply {
    if !args.len().is_multiple_of(2) {
        return Err("expected keycode/state pairs".to_string());
    }
    let mut expected = Vec::new();
    for i in (0..args.len()).step_by(2) {
        expected.push(RecordedKey {
            keycode: args.num(i)?,
            state: args.num(i + 1)?,
        });
    }
    RECORDER.with(|r| {
        let r = r.borrow();
        if r.is_null() {
            return Err("Keyboard event recorder has not been registered".to_string());
        }
        let recorded = r.events.borrow();
        if recorded.len() != expected.len() {
            return Err(format!(
                "Expected {} keyboard events, recorded {}",
                expected.len(),
                recorded.len()
            ));
        }
        for (i, (actual, want)) in recorded.iter().zip(&expected).enumerate() {
            if actual == want {
                continue;
            }
            return Err(format!(
                "Keyboard event {}: expected keycode {} state {}, recorded keycode {} state {}",
                i, want.keycode, want.state, actual.keycode, actual.state
            ));
        }
        ok()
    })
}
