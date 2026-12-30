// HyperWM: the input route into the overview (docs/OVERVIEW.md sections 1 items 3 and 4, 4 and
// 12). The input manager asks these functions where it asks `embed::input::shell_element_at` today, after the session
// lock's checks: the lock screen first, then the overview in the work area of its output while it shows, then the
// shell's elements, then clients. While the overview holds the keyboard (`KeyboardMode::Exclusive`) it is the keyboard
// focus target and no client has the keyboard; key presses and repeats that pass the key bindings go to it. Touches it
// takes never become the long-press right click (the recogniser's pending long press is cancelled for them).
// BSD-3-Clause, as the rest of the compositor.
//
// How the route is wired: the pointer, the wheel, touches and a tablet's pen take the cancellable input events of the
// event bus (`input.mouse.*`, `input.touch.*`, `input.tablet.axis` and `tip`), whose listeners the overview's manager installs before the embedded shell
// installs its input offering, so the overview is offered them before the shell's elements and clients; nothing is
// taken while the session is locked (the lock screen comes first). Keys come from the input manager after the key
// bindings (`keyboard_key`). An event the overview takes is cancelled, so the input manager neither refocuses nor
// passes it on. Presses stay paired: the release of a press the overview took (and the motions and the lift of a
// touch it took) are its own, whatever happens in between; the release of a press that went to a client is never
// taken. Every press over the overview is taken, those it ignores (other buttons, further fingers, a press while it
// settles) included, so that nothing beneath it is clicked through it. The pairing holds across the session lock and
// `desktop:overview` turning off: the press the overview had then ends cancelled in the overview but stays the
// route's, so its release (or the motions and the lift of its finger) still reach nobody, and a release is matched
// with its press whether the session is locked or the overview is on.
//
// While the overview holds the keyboard, a layer surface above the windows (the top or overlay layer) that the
// compositor gave the keyboard meanwhile (an exclusive one that maps, as a launcher; a newly mapped
// keyboard-interactive layer gets the keyboard, as it did over the shell's overview layer) gets the keys: the overview
// takes them again once no such surface has the keyboard. The keyboard returns, when the overview lets go, only to a
// surface the compositor would focus: a window's while it is mapped, not hidden and on a workspace in sight (as the
// shell's overview layer letting go refocused no window on a hidden workspace); a shell element that lets the
// keyboard go while the overview holds it hands its surface to the overview (`keep_keyboard_return`).
//
// The monitor focus follows input the overview takes as it follows input elsewhere: the input manager moves it before
// it looks at what is under the pointer or the finger, and the overview takes the event before that
// (`follow_monitor_focus`).
//
// The shell's pointer area told a mouse from a touchpad by Qt's device type; to the overview only a finger
// (touchscreen, pen) differs from a pointer (`PointerDevice::finger`), so button presses come as `Mouse`.
// The shell's keys were Qt's key events with their auto-repeat; the compositor repeats a held key itself at the
// keyboard's repeat rate and delay (the values it gives clients) while the overview holds the keyboard.
//
// Keys and scrolls carry the keyboards' modifiers (`modifiers`; docs/OVERVIEW.md section 13.2 items 6 and 7).
//
// Owner (fleet Overview 2): unit overview2-glue; docs/OVERVIEW.md section 14 (the fleet Overview's unit overview-glue
// wrote it; the input manager's calls are targeted edits in crates/compositor/src/managers/input/). The architect of
// the fleet Overview 2 added `modifiers`.

//! The input route into the overview.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_overview::geometry::Point;
use hyperwm_overview::input::{Modifiers, PointerDevice, WheelInput, WheelSource};
use hyperwm_overview::overview::pointer::Cursor;
use hyperwm_protocols::wayland;
use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Pinned, Sp, Wp, make_shared};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::state::focus_state::{FOCUS_REASON_CLICK, focus_state};
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::view::ViewType;
use crate::devices::i_keyboard::{IKeyboard, KeyboardKeyEvent};
use crate::devices::i_pointer::{PointerAxisEvent, PointerButtonEvent};
use crate::devices::i_touch::{TouchDownEvent, TouchMotionEvent, TouchUpEvent};
use crate::event::event_bus::{CallbackInfo, bus};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::input::gesture_recognition::G_GESTURE_RECOGNITION;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The primary button (`BTN_LEFT`).
pub const BTN_LEFT: u32 = 0x110;

/// What pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PressKind {
    /// A pointer button.
    Button(u32),
    /// A touch point (its id; one point at a time, as the shell's exclusive PointHandler).
    Touch(i32),
    /// A tablet tool's tip (the tool's address): a pen is a finger to the overview.
    Tip(usize),
}

/// A press over the overview.
#[derive(Clone, Debug, PartialEq)]
struct Press {
    /// The output whose overview it is over.
    output: String,
    kind: PressKind,
    /// Whether the overview took it (a press it ignores is still kept from clients).
    took: bool,
    /// Where it is now, output-local logical.
    last: Point,
}

/// A held key the compositor repeats while the overview holds the keyboard.
struct Repeat {
    keycode: u32,
    keysym: u32,
    interval: Duration,
    timer: Sp<EventLoopTimer>,
}

/// The route's state.
#[derive(Default)]
struct Route {
    /// The press the overview has (the primary button, or the first touch point).
    press: Option<Press>,
    /// Other buttons pressed over the overview: their releases reach nobody either.
    buttons: Vec<u32>,
    /// Further touch points over the overview: their motions and lifts reach nobody either.
    touches: Vec<i32>,
    /// Tablet tools whose tip went down over the overview while it had a press: their lifts reach nobody either.
    tips: Vec<usize>,
    /// Where the pen is (global logical), from its last axis event.
    pen: Option<Vector2D>,
    /// The output whose overview the pointer hovers.
    hover: Option<String>,
    /// The key that repeats.
    repeat: Option<Repeat>,
}

thread_local! {
    static ROUTE: RefCell<Route> = RefCell::new(Route::default());
}

/// The manager while the overview is enabled.
fn manager() -> Option<Pinned<OverviewManager>> {
    G_OVERVIEW_MANAGER
        .try_pin()
        .filter(|_| OverviewManager::enabled())
}

/// Forgets the route's state (a new manager, or the manager going away).
pub fn reset_route() {
    let old = ROUTE.with(|route| std::mem::take(&mut *route.borrow_mut()));
    if let Some(repeat) = old.repeat {
        stop_timer(&repeat.timer);
    }
}

fn locked() -> bool {
    crate::embed::input::session_locked()
}

fn local(pos: Vector2D, monitor: &MonitorSp) -> Point {
    let origin = monitor
        .try_deref()
        .map(|m| m.position.get())
        .unwrap_or_default();
    Point::new(pos.x - origin.x, pos.y - origin.y)
}

fn monitor_at(pos: Vector2D) -> MonitorSp {
    monitor_state().query().vec(pos).run()
}

/// Whether the overview takes the pointer or a touch at `pos` (global logical) on `monitor`: it shows there, `pos` is in
/// the work area, and the session is not locked.
pub fn takes_input_at(pos: Vector2D, monitor: &MonitorSp) -> bool {
    let Some(mgr) = manager() else {
        return false;
    };
    let Some(m) = monitor.try_deref() else {
        return false;
    };
    if locked() {
        return false;
    }
    let output = m.name.get();
    mgr.overviews
        .borrow()
        .takes_input_at(&output, local(pos, monitor))
}

/// Whether the overview holds the keyboard (no client gets the keyboard focus meanwhile).
pub fn holds_keyboard() -> bool {
    manager().is_some_and(|mgr| mgr.holds_keyboard()) && !locked()
}

/// Whether a layer surface above the windows (the top or overlay layer) has the keyboard focus: the compositor gave it
/// the keyboard while the overview holds it, and the keys are its own.
fn layer_above_has_keyboard() -> bool {
    let focus = client_keyboard_focus().lock();
    if !focus.valid() {
        return false;
    }
    let layer = view_state()
        .query()
        .type_(ViewType::LayerSurface)
        .surface(focus)
        .run_layer();
    layer.valid() && layer.layer.get() >= ZwlrLayerShellV1Layer::TOP.0
}

/// Whether the keys that passed the key bindings are the overview's: it holds the keyboard and no layer surface above
/// the windows has it.
fn takes_keys() -> bool {
    holds_keyboard() && !layer_above_has_keyboard()
}

/// The cursor over the overview.
fn set_cursor(cursor: Cursor) {
    let name = match cursor {
        Cursor::Pointer => "pointer",
        _ => "left_ptr",
    };
    // The renderer draws the cursor; without one (the glue's tests) there is none to set.
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.set_cursor_from_name_full(name, false);
    }
}

/// How the monitor focus follows input that the overview takes (and input the embedded shell keeps,
/// `InputManager::mouse_move_unified`, `on_mouse_button`, `on_touch_down`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MonitorFocus {
    /// A motion: with `misc:mouse_move_focuses_monitor`, unless a window forced the focus (`mouse_move_unified`).
    Motion,
    /// A click or a pen's tip: unless a window forced the focus (`mouse_move_unified` with `refocus`).
    Click,
    /// A touch down: always (`on_touch_down`).
    Touch,
}

/// The monitor focus follows input that the overview (or the embedded shell) takes onto `monitor`, as the input
/// manager moves it before it looks at what is under the pointer or the finger (the overview and the shell take the
/// event before that).
pub(crate) fn follow_monitor_focus(monitor: &MonitorSp, how: MonitorFocus) {
    thread_local! {
        static PMOUSEFOCUSMON: ConfigValue<i64> = ConfigValue::new("misc:mouse_move_focuses_monitor");
    }
    if !monitor.valid() || *monitor == focus_state().monitor() {
        return;
    }
    let forced = G_INPUT_MANAGER
        .try_pin()
        .is_some_and(|im| !im.forced_focus.get().expired());
    let follows = match how {
        MonitorFocus::Motion => !forced && PMOUSEFOCUSMON.with(|v| !v.good() || v.get() != 0),
        MonitorFocus::Click => !forced,
        MonitorFocus::Touch => true,
    };
    if follows {
        focus_state().raw_monitor_focus(monitor.clone());
    }
}

/// No client has the pointer while it is over the overview.
fn clear_client_pointer_focus() {
    if let Some(seat) = G_SEAT_MANAGER.try_pin() {
        seat.set_pointer_focus(Sp::null(), &Vector2D::default());
    }
}

/// The overview's press ends at `at`: released while the overview is on and the session unlocked, else (the session
/// locked, the overview turned off meanwhile) cancelled; nothing for a press it did not take.
fn end_press(press: &Press, at: Point) {
    if !press.took {
        return;
    }
    if let Some(mgr) = manager()
        && !locked()
    {
        let cursor = mgr.run(|ov, now| {
            ov.pointer_release(&press.output, at, now);
            ov.cursor(&press.output)
        });
        // A mouse's release hovers as HyperTK does (every event of a hovering device).
        if matches!(press.kind, PressKind::Button(_)) {
            set_cursor(cursor);
        }
    } else if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
        mgr.run(|ov, now| ov.pointer_cancel(&press.output, now));
    }
}

/// A pointer button (primary only) pressed or released at `pos` over `monitor`; whether the overview took it.
pub fn pointer_button(pos: Vector2D, monitor: &MonitorSp, pressed: bool) -> bool {
    button(BTN_LEFT, pos, monitor, pressed)
}

/// A pointer button pressed or released at `pos` over `monitor`; whether it is the overview's (the primary button goes
/// to the overview's pointer area, the others are kept from clients over it).
fn button(button: u32, pos: Vector2D, monitor: &MonitorSp, pressed: bool) -> bool {
    if !pressed {
        // A release is the overview's when its press was, whatever happened in between (the session locked, the
        // overview was turned off).
        let press = ROUTE.with(|route| {
            let mut route = route.borrow_mut();
            if let Some(i) = route.buttons.iter().position(|b| *b == button) {
                route.buttons.remove(i);
                return Some(None);
            }
            match &route.press {
                Some(p) if p.kind == PressKind::Button(button) => Some(route.press.take()),
                _ => None,
            }
        });
        return match press {
            Some(Some(press)) => {
                let at = local(pos, &crate::overview::model::monitor_by_name(&press.output));
                end_press(&press, at);
                true
            }
            Some(None) => true,
            None => false,
        };
    }
    let Some(mgr) = manager() else {
        return false;
    };
    if !takes_input_at(pos, monitor) {
        return false;
    }
    follow_monitor_focus(monitor, MonitorFocus::Click);
    let output = monitor.name.get();
    let at = local(pos, monitor);
    let busy = ROUTE.with(|route| route.borrow().press.is_some());
    if button != BTN_LEFT || busy {
        ROUTE.with(|route| route.borrow_mut().buttons.push(button));
        return true;
    }
    let (took, cursor) = mgr.run(|ov, now| {
        let took = ov.pointer_press(&output, at, PointerDevice::Mouse, now);
        (took, ov.cursor(&output))
    });
    set_cursor(cursor);
    ROUTE.with(|route| {
        route.borrow_mut().press = Some(Press {
            output,
            kind: PressKind::Button(button),
            took,
            last: at,
        })
    });
    clear_client_pointer_focus();
    true
}

/// The pointer moved to `pos`; whether the overview took it (a press under way, or hover over it).
pub fn pointer_motion(pos: Vector2D, monitor: &MonitorSp) -> bool {
    let Some(mgr) = manager() else {
        return false;
    };
    let press = ROUTE.with(|route| route.borrow().press.clone());
    if let Some(press) = press {
        if let PressKind::Button(_) = press.kind {
            follow_monitor_focus(monitor, MonitorFocus::Motion);
            let at = local(pos, &crate::overview::model::monitor_by_name(&press.output));
            if press.took {
                // A mouse carrying something hovers what is under it, so the cursor follows (HyperTK sets it on every
                // event of a hovering device).
                let cursor = mgr.run(|ov, now| {
                    ov.pointer_move(&press.output, at, now);
                    ov.cursor(&press.output)
                });
                set_cursor(cursor);
            }
            ROUTE.with(|route| {
                if let Some(p) = route.borrow_mut().press.as_mut() {
                    p.last = at;
                }
            });
            clear_client_pointer_focus();
            return true;
        }
        // A finger or a pen has the overview: the pointer hovers nothing meanwhile, and nothing beneath it.
        return takes_input_at(pos, monitor);
    }
    let hovered = ROUTE.with(|route| route.borrow().hover.clone());
    if takes_input_at(pos, monitor) {
        follow_monitor_focus(monitor, MonitorFocus::Motion);
        let output = monitor.name.get();
        if let Some(old) = hovered.filter(|old| *old != output) {
            mgr.run(|ov, _| ov.pointer_leave(&old));
        }
        let at = local(pos, monitor);
        let cursor = mgr.run(|ov, now| ov.pointer_hover(&output, at, now));
        ROUTE.with(|route| route.borrow_mut().hover = Some(output));
        set_cursor(cursor);
        clear_client_pointer_focus();
        return true;
    }
    if let Some(old) = hovered {
        ROUTE.with(|route| route.borrow_mut().hover = None);
        mgr.run(|ov, _| ov.pointer_leave(&old));
    }
    false
}

/// A touch went down (`id`) at `pos`; whether the overview took it.
pub fn touch_down(id: i32, pos: Vector2D, monitor: &MonitorSp) -> bool {
    let Some(mgr) = manager() else {
        return false;
    };
    if !takes_input_at(pos, monitor) {
        return false;
    }
    follow_monitor_focus(monitor, MonitorFocus::Touch);
    let busy = ROUTE.with(|route| route.borrow().press.is_some());
    if busy {
        ROUTE.with(|route| route.borrow_mut().touches.push(id));
        return true;
    }
    let output = monitor.name.get();
    let at = local(pos, monitor);
    let took = mgr.run(|ov, now| ov.pointer_press(&output, at, PointerDevice::TouchScreen, now));
    ROUTE.with(|route| {
        route.borrow_mut().press = Some(Press {
            output,
            kind: PressKind::Touch(id),
            took,
            last: at,
        })
    });
    // A touch in the overview never becomes the long-press right click (docs/OVERVIEW.md section 1 item 4).
    if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
        recognition.cancel_long_press();
    }
    true
}

/// A touch the overview took moved; whether it was the overview's.
pub fn touch_motion(id: i32, pos: Vector2D) -> bool {
    let press = ROUTE.with(|route| route.borrow().press.clone());
    match press {
        Some(press) if press.kind == PressKind::Touch(id) => {
            let at = local(pos, &crate::overview::model::monitor_by_name(&press.output));
            if press.took
                && !locked()
                && let Some(mgr) = manager()
            {
                mgr.run(|ov, now| ov.pointer_move(&press.output, at, now));
            }
            ROUTE.with(|route| {
                if let Some(p) = route.borrow_mut().press.as_mut() {
                    p.last = at;
                }
            });
            true
        }
        _ => ROUTE.with(|route| route.borrow().touches.contains(&id)),
    }
}

/// A touch the overview took went up; whether it was the overview's.
pub fn touch_up(id: i32) -> bool {
    let press = ROUTE.with(|route| {
        let mut route = route.borrow_mut();
        if let Some(i) = route.touches.iter().position(|t| *t == id) {
            route.touches.remove(i);
            return Some(None);
        }
        match &route.press {
            Some(p) if p.kind == PressKind::Touch(id) => Some(route.press.take()),
            _ => None,
        }
    });
    match press {
        Some(Some(press)) => {
            end_press(&press, press.last);
            true
        }
        Some(None) => true,
        None => false,
    }
}

/// The overview's touch press was cancelled. The further fingers it keeps from clients stay kept (each ends with its
/// own lift or cancel).
pub fn touch_cancel() {
    let press = ROUTE.with(|route| {
        let mut route = route.borrow_mut();
        match &route.press {
            Some(p) if matches!(p.kind, PressKind::Touch(_)) => route.press.take(),
            _ => None,
        }
    });
    if let Some(press) = press
        && press.took
        && let Some(mgr) = G_OVERVIEW_MANAGER.try_pin()
    {
        mgr.run(|ov, now| ov.pointer_cancel(&press.output, now));
    }
}

/// One touch point was cancelled (`on_touch_cancel`): the overview's press ends cancelled when it was that point.
pub fn touch_cancelled(id: i32) {
    let mine = ROUTE.with(|route| {
        let mut route = route.borrow_mut();
        route.touches.retain(|t| *t != id);
        matches!(&route.press, Some(p) if p.kind == PressKind::Touch(id))
    });
    if mine {
        touch_cancel();
    }
}

/// A routed touchscreen gesture (the navigation swipe from the bottom edge, an edge's workspace swipe) took these
/// points from clients (`cancel_client_touches`): the overview's press on one of them ends cancelled, as the shell's
/// pointer area lost a touch the compositor cancelled.
pub fn touches_taken(ids: &[i32]) {
    let mine = ROUTE.with(|route| {
        let mut route = route.borrow_mut();
        // The gesture's points are the input manager's now (consumed through their lift).
        route.touches.retain(|t| !ids.contains(t));
        matches!(&route.press, Some(Press { kind: PressKind::Touch(id), .. }) if ids.contains(id))
    });
    if mine {
        touch_cancel();
    }
}

/// The press under way ends cancelled in the overview (the session got locked); it stays the route's, so that its
/// release (or its finger's motions and lift) still reaches nobody.
pub fn cancel_press() {
    let press = ROUTE.with(|route| {
        let mut route = route.borrow_mut();
        let press = route.press.as_mut()?;
        let was = press.clone();
        press.took = false;
        Some(was)
    });
    if let Some(press) = press
        && press.took
        && let Some(mgr) = G_OVERVIEW_MANAGER.try_pin()
    {
        let now = OverviewManager::now();
        mgr.overviews
            .borrow_mut()
            .pointer_cancel(&press.output, now);
    }
}

/// A scroll event at `pos`; whether the overview took it.
pub fn axis(pos: Vector2D, monitor: &MonitorSp, wheel: WheelInput) -> bool {
    let Some(mgr) = manager() else {
        return false;
    };
    if !takes_input_at(pos, monitor) {
        return false;
    }
    let output = monitor.name.get();
    mgr.run(|ov, now| ov.wheel(&output, wheel, now));
    // Nothing beneath the overview scrolls, whether it switched a desk or not.
    true
}

/// The overview's wheel input of one axis event (one axis; the discrete delta is the wheel's value120).
pub fn wheel_input(e: &PointerAxisEvent) -> WheelInput {
    let source = match e.source {
        wayland::WlPointerAxisSource::FINGER => WheelSource::Finger,
        wayland::WlPointerAxisSource::CONTINUOUS => WheelSource::Continuous,
        wayland::WlPointerAxisSource::WHEEL_TILT => WheelSource::WheelTilt,
        _ => WheelSource::Wheel,
    };
    let v120 = if matches!(source, WheelSource::Wheel | WheelSource::WheelTilt) {
        f64::from(e.delta_discrete)
    } else {
        0.0
    };
    let horizontal = e.axis == wayland::WlPointerAxis::HORIZONTAL_SCROLL;
    let (v120, delta) = if horizontal {
        (Point::new(v120, 0.0), Point::new(e.delta, 0.0))
    } else {
        (Point::new(0.0, v120), Point::new(0.0, e.delta))
    };
    WheelInput {
        source,
        v120,
        delta,
        inverted: e.relative_direction == wayland::WlPointerAxisRelativeDirection::INVERTED,
        modifiers: modifiers(),
    }
}

/// The keyboards' modifiers now (`get_mods_from_all_kbs`), as the overview takes them (docs/OVERVIEW.md section 13.2 items
/// 6 and 7: Shift with the wheel, Shift+Up, Shift+Down, Shift+F10).
pub fn modifiers() -> Modifiers {
    use crate::input::keys::{MODIFIER_ALT, MODIFIER_CTRL, MODIFIER_META, MODIFIER_SHIFT};
    let Some(im) = G_INPUT_MANAGER.try_pin() else {
        return Modifiers::default();
    };
    let mask = im.get_mods_from_all_kbs();
    Modifiers {
        shift: (mask & MODIFIER_SHIFT).any(),
        ctrl: (mask & MODIFIER_CTRL).any(),
        alt: (mask & MODIFIER_ALT).any(),
        logo: (mask & MODIFIER_META).any(),
    }
}

/// A key press or repeat (an xkb keysym) that passed the key bindings; whether the overview took it.
pub fn key(keysym: u32) -> bool {
    let Some(mgr) = manager() else {
        return false;
    };
    if !takes_keys() {
        return false;
    }
    let Some(output) = mgr.overviews.borrow().keyboard_target().map(str::to_owned) else {
        return false;
    };
    let modifiers = modifiers();
    mgr.run(|ov, now| ov.key(&output, keysym, modifiers, now))
}

/// A key of `keyboard` that passed the key bindings (`on_keyboard_key`): while the overview holds the keyboard it is
/// the overview's (presses and the compositor's repeats go to it, releases end the repeat), and no client sees it.
/// Whether it was the overview's.
pub fn keyboard_key(event: &KeyboardKeyEvent, keyboard: &Sp<dyn IKeyboard>) -> bool {
    if !takes_keys() {
        stop_repeat();
        return false;
    }
    let pressed = event.state == wayland::WlKeyboardKeyState::PRESSED;
    if !pressed {
        let repeating = ROUTE.with(|route| {
            route
                .borrow()
                .repeat
                .as_ref()
                .is_some_and(|r| r.keycode == event.keycode)
        });
        if repeating {
            stop_repeat();
        }
        return true;
    }
    let base = keyboard.keyboard_base();
    let Some(state) = base.xkb_state.get() else {
        return true;
    };
    let keycode = event.keycode + 8;
    let keysym = hyperwm_xkb::state::xkb_state_key_get_one_sym(&state, keycode);
    stop_repeat();
    key(keysym);
    let repeats = base
        .xkb_keymap
        .get()
        .is_some_and(|keymap| hyperwm_xkb::keymap::xkb_keymap_key_repeats(&keymap, keycode));
    let rate = base.repeat_rate.get();
    let delay = base.repeat_delay.get();
    if repeats && rate > 0 && takes_keys() {
        start_repeat(
            event.keycode,
            keysym,
            Duration::from_millis(u64::try_from(delay.max(0)).unwrap_or(0)),
            Duration::from_secs_f64(1.0 / f64::from(rate)),
        );
    }
    true
}

fn start_repeat(keycode: u32, keysym: u32, delay: Duration, interval: Duration) {
    let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() else {
        return;
    };
    let timer = make_shared(EventLoopTimer::new(
        Some(delay),
        Rc::new(|timer: Sp<EventLoopTimer>| repeat_fired(&timer)),
    ));
    event_loop.add_timer(timer.clone());
    ROUTE.with(|route| {
        route.borrow_mut().repeat = Some(Repeat {
            keycode,
            keysym,
            interval,
            timer,
        })
    });
}

fn repeat_fired(timer: &Sp<EventLoopTimer>) {
    let repeat = ROUTE.with(|route| {
        route
            .borrow()
            .repeat
            .as_ref()
            .filter(|r| r.timer == *timer)
            .map(|r| (r.keysym, r.interval))
    });
    let Some((keysym, interval)) = repeat else {
        return;
    };
    if !takes_keys() {
        stop_repeat();
        return;
    }
    key(keysym);
    if takes_keys() {
        timer.update_timeout(Some(interval));
    } else {
        stop_repeat();
    }
}

fn stop_repeat() {
    let repeat = ROUTE.with(|route| route.borrow_mut().repeat.take());
    if let Some(repeat) = repeat {
        stop_timer(&repeat.timer);
    }
}

fn stop_timer(timer: &Sp<EventLoopTimer>) {
    timer.cancel();
    if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
        event_loop.remove_timer(timer.clone());
    }
}

// --------------------------------------------------------------------- //
// The keyboard focus target

/// The client surface that has the keyboard focus now.
pub(crate) fn client_keyboard_focus() -> Wp<WlSurfaceResource> {
    G_SEAT_MANAGER
        .try_pin()
        .map(|seat| seat.state.borrow().keyboard_focus.clone())
        .unwrap_or_default()
}

/// No client has the keyboard focus while the overview holds it.
pub(crate) fn clear_client_keyboard_focus() {
    let Some(seat) = G_SEAT_MANAGER.try_pin() else {
        return;
    };
    if !seat.state.borrow().keyboard_focus.valid() {
        return;
    }
    seat.set_keyboard_focus(Sp::null());
    drop(seat);
    // As a raw surface focus change tells the keyboard focus's listeners (the input method relay).
    bus().events.input.keyboard.focus.emit(Sp::null());
}

/// Whether the keyboard may return to `surface`: a window's surface while the window is mapped, not hidden and on a
/// workspace in sight (`is_visible_not_covered`, as `refocus_last_window` asks), any other surface while it is mapped.
pub(crate) fn focus_target(surface: &Sp<WlSurfaceResource>) -> bool {
    if !surface.valid() {
        return false;
    }
    let window = view_state()
        .query()
        .type_(ViewType::Window)
        .surface(surface.clone())
        .run_window();
    if !window.valid() {
        return surface.mapped.get();
    }
    let workspace = window.workspace.get();
    window.mapped()
        && !window.is_hidden()
        && workspace.valid()
        && workspace.is_visible_not_covered()
}

/// The keyboard focus returns to the surface that had it when the overview took it, or else to the focused window's
/// surface, while that is a target the compositor would focus ([`focus_target`]); a client the compositor gave the
/// keyboard meanwhile keeps it, a shell element that took it keeps it (and returns the surface later), and while the
/// session is locked nothing but a lock surface gets it. When nothing takes it back, a desktop focus on a window out of
/// sight is dropped ([`forget_window_focus_out_of_sight`]).
pub(crate) fn return_keyboard_focus(surface: Wp<WlSurfaceResource>) {
    if G_SEAT_MANAGER
        .try_pin()
        .is_some_and(|seat| seat.state.borrow().keyboard_focus.valid())
    {
        return;
    }
    let surface = match surface.lock() {
        s if focus_target(&s) => s,
        _ => focus_state().surface(),
    };
    let target = focus_target(&surface);
    // A shell element that took the keyboard meanwhile keeps it, and returns the surface when it lets go.
    let kept = if target {
        surface.downgrade()
    } else {
        Wp::default()
    };
    if crate::embed::input::keep_keyboard_return_for_element(kept) {
        return;
    }
    let locked = G_SESSION_LOCK_MANAGER
        .try_pin()
        .is_some_and(|slm| slm.is_session_locked());
    if !target {
        if !locked {
            forget_window_focus_out_of_sight();
        }
        return;
    }
    if locked
        && G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|slm| !slm.is_surface_session_lock(surface.clone()))
    {
        return;
    }
    let Some(seat) = G_SEAT_MANAGER.try_pin() else {
        return;
    };
    // As rawSurfaceFocus: the seat's keyboard focus only with a keyboard.
    if seat.keyboard.borrow().valid() {
        seat.set_keyboard_focus(surface.clone());
    }
    drop(seat);
    bus().events.input.keyboard.focus.emit(surface);
}

/// When the overview lets go and nothing takes the keyboard back, the desktop's focused window loses the focus if it
/// stands out of sight (a window the overview or a key binding moved to a desk not shown, hidden or unmapped), as
/// the refocus after the shell's overview layer let go (the last window's refocus falling back to a plain refocus) cleared
/// the focus when no window took it. While the overview held the keyboard, the move's own refocus was refused, and the
/// focus stayed on the moved window: key bindings (`killactive`, `togglefloating`) would act on a window on another
/// desk. After a move the focus does not go to the other desk (docs/OVERVIEW.md section 13.1 item 5; review fix, unit
/// review-overview2-compositor).
pub(crate) fn forget_window_focus_out_of_sight() {
    let window = focus_state().window();
    if !window.valid() || focus_target(&window.wl_surface().resource()) {
        return;
    }
    // A plain refocus is a pointer motion update whose reason is a click.
    focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_CLICK);
}

/// A shell element lets the keyboard go while the overview holds it (`embed::input::set_keyboard_focus(None)`): the
/// surface it would return the keyboard to (`surface`, else the focused window's) is the overview's to return when it
/// lets go, unless the overview took the keyboard from a surface itself. Whether the overview kept it (it holds the
/// keyboard); without that the caller returns it.
pub(crate) fn keep_keyboard_return(surface: Wp<WlSurfaceResource>) -> bool {
    if !holds_keyboard() {
        return false;
    }
    let surface = match surface.lock() {
        s if s.valid() => s.downgrade(),
        _ => focus_state().surface().downgrade(),
    };
    if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
        mgr.keep_focus_return(surface);
    }
    true
}

// --------------------------------------------------------------------- //
// The listeners on the event bus

/// The monitor a touch device's points are measured on: its bound output, else the focused monitor (as
/// the input manager's touch-down handling chooses it).
fn touch_monitor(e: &TouchDownEvent) -> MonitorSp {
    let bound = e
        .device
        .try_deref()
        .map(|d| d.touch_base().bound_output.get())
        .unwrap_or_default();
    if !bound.is_empty() {
        let monitor = monitor_state().query().name(&bound).run();
        if monitor.valid() {
            return monitor;
        }
    }
    focus_state().monitor()
}

/// The global position of a touch point measured on `monitor`.
fn touch_position(pos: Vector2D, monitor: &MonitorSp) -> Vector2D {
    match monitor.try_deref() {
        Some(m) => m.position.get() + pos * m.size.get(),
        None => Vector2D::default(),
    }
}

/// The cursor's position (global logical).
fn cursor_position() -> Vector2D {
    G_INPUT_MANAGER
        .try_pin()
        .map(|im| im.get_mouse_coords_internal())
        .unwrap_or_default()
}

fn on_mouse_move(pos: Vector2D, info: &mut CallbackInfo) {
    if info.cancelled || manager().is_none() {
        return;
    }
    if locked() {
        cancel_press();
        return;
    }
    if pointer_motion(pos, &monitor_at(pos)) {
        info.cancelled = true;
    }
}

fn on_mouse_button(e: &PointerButtonEvent, info: &mut CallbackInfo) {
    let pressed = e.state == wayland::WlPointerButtonState::PRESSED;
    // Releases are matched with their presses whatever the lock and the option say now.
    if info.cancelled || (pressed && (manager().is_none() || locked())) {
        return;
    }
    let pos = cursor_position();
    if button(e.button, pos, &monitor_at(pos), pressed) {
        info.cancelled = true;
    }
}

fn on_mouse_axis(e: &PointerAxisEvent, info: &mut CallbackInfo) {
    if info.cancelled || manager().is_none() || locked() {
        return;
    }
    let pos = cursor_position();
    if axis(pos, &monitor_at(pos), wheel_input(e)) {
        info.cancelled = true;
    }
}

fn on_touch_down(e: &TouchDownEvent, info: &mut CallbackInfo) {
    if info.cancelled || manager().is_none() || locked() {
        return;
    }
    let monitor = touch_monitor(e);
    if touch_down(e.touch_id, touch_position(e.pos, &monitor), &monitor) {
        info.cancelled = true;
    }
}

fn on_touch_motion(e: &TouchMotionEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let output = ROUTE.with(|route| route.borrow().press.as_ref().map(|p| p.output.clone()));
    let monitor = match output {
        Some(output) => crate::overview::model::monitor_by_name(&output),
        None => focus_state().monitor(),
    };
    if touch_motion(e.touch_id, touch_position(e.pos, &monitor)) {
        info.cancelled = true;
    }
}

fn on_touch_up(e: &TouchUpEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    if touch_up(e.touch_id) {
        info.cancelled = true;
    }
}

/// The monitor a tablet's positions are measured on: its bound output, else the focused monitor.
fn tablet_monitor(tablet: &Sp<crate::devices::tablet::Tablet>) -> MonitorSp {
    let bound = tablet
        .try_deref()
        .map(|t| t.bound_output.get())
        .unwrap_or_default();
    if !bound.is_empty() {
        let monitor = monitor_state().query().name(&bound).run();
        if monitor.valid() {
            return monitor;
        }
    }
    focus_state().monitor()
}

/// A tablet tool moved: while its tip has the overview, it moves there; over the overview it reaches nothing beneath.
fn on_tablet_axis(e: &crate::devices::tablet::TabletAxisEvent, info: &mut CallbackInfo) {
    use crate::devices::tablet::tablet_tool_axes::{
        HID_TABLET_TOOL_AXIS_X, HID_TABLET_TOOL_AXIS_Y,
    };
    if info.cancelled || manager().is_none() || locked() {
        return;
    }
    let monitor = tablet_monitor(&e.tablet);
    let last = ROUTE
        .with(|route| route.borrow().pen)
        .unwrap_or_else(cursor_position);
    let x_changed = e.updated_axes & HID_TABLET_TOOL_AXIS_X != 0;
    let y_changed = e.updated_axes & HID_TABLET_TOOL_AXIS_Y != 0;
    let pos = match monitor.try_deref() {
        Some(m) if x_changed || y_changed => {
            let mapped = m.position.get() + e.axis * m.size.get();
            Vector2D::new(
                if x_changed { mapped.x } else { last.x },
                if y_changed { mapped.y } else { last.y },
            )
        }
        _ => last,
    };
    ROUTE.with(|route| route.borrow_mut().pen = Some(pos));
    let tool = e.tool.addr();
    let press = ROUTE.with(|route| route.borrow().press.clone());
    match press {
        Some(press) if press.kind == PressKind::Tip(tool) => {
            let at = local(pos, &crate::overview::model::monitor_by_name(&press.output));
            if press.took
                && let Some(mgr) = manager()
            {
                mgr.run(|ov, now| ov.pointer_move(&press.output, at, now));
            }
            ROUTE.with(|route| {
                if let Some(p) = route.borrow_mut().press.as_mut() {
                    p.last = at;
                }
            });
            info.cancelled = true;
        }
        _ => {
            if takes_input_at(pos, &monitor) {
                info.cancelled = true;
            }
        }
    }
}

/// A tablet tool's tip went down or up: over the overview a pen presses as a finger (`PointerDevice::Stylus`).
fn on_tablet_tip(e: &crate::devices::tablet::TabletTipEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let tool = e.tool.addr();
    if !e.in_ {
        let press = ROUTE.with(|route| {
            let mut route = route.borrow_mut();
            if let Some(i) = route.tips.iter().position(|t| *t == tool) {
                route.tips.remove(i);
                return Some(None);
            }
            match &route.press {
                Some(p) if p.kind == PressKind::Tip(tool) => Some(route.press.take()),
                _ => None,
            }
        });
        match press {
            Some(Some(press)) => {
                end_press(&press, press.last);
                info.cancelled = true;
            }
            Some(None) => info.cancelled = true,
            None => {}
        }
        return;
    }
    let Some(mgr) = manager() else {
        return;
    };
    if locked() {
        return;
    }
    let monitor = tablet_monitor(&e.tablet);
    let pos = ROUTE
        .with(|route| route.borrow().pen)
        .unwrap_or_else(|| touch_position(e.tip, &monitor));
    if !takes_input_at(pos, &monitor) {
        return;
    }
    info.cancelled = true;
    let busy = ROUTE.with(|route| route.borrow().press.is_some());
    if busy {
        ROUTE.with(|route| route.borrow_mut().tips.push(tool));
        return;
    }
    follow_monitor_focus(&monitor, MonitorFocus::Click);
    let output = monitor.name.get();
    let at = local(pos, &monitor);
    let took = mgr.run(|ov, now| ov.pointer_press(&output, at, PointerDevice::Stylus, now));
    ROUTE.with(|route| {
        route.borrow_mut().press = Some(Press {
            output,
            kind: PressKind::Tip(tool),
            took,
            last: at,
        })
    });
}

/// The listeners of the route on the event bus (installed by the manager, before the shell's input offering).
pub fn install_listeners() -> Vec<ListenerHandle> {
    let bus = bus();
    let ev = &bus.events.input;
    vec![
        ev.mouse
            .move_
            .listen_mut(|(pos, info): &mut (Vector2D, CallbackInfo)| on_mouse_move(*pos, info)),
        ev.mouse
            .button
            .listen_mut(|(e, info): &mut (PointerButtonEvent, CallbackInfo)| {
                on_mouse_button(e, info)
            }),
        ev.mouse
            .axis
            .listen_mut(|(e, info): &mut (PointerAxisEvent, CallbackInfo)| on_mouse_axis(e, info)),
        ev.touch
            .down
            .listen_mut(|(e, info): &mut (TouchDownEvent, CallbackInfo)| on_touch_down(e, info)),
        ev.touch
            .motion
            .listen_mut(|(e, info): &mut (TouchMotionEvent, CallbackInfo)| {
                on_touch_motion(e, info)
            }),
        ev.touch
            .up
            .listen_mut(|(e, info): &mut (TouchUpEvent, CallbackInfo)| on_touch_up(e, info)),
        ev.tablet.axis.listen_mut(
            |(e, info): &mut (crate::devices::tablet::TabletAxisEvent, CallbackInfo)| {
                on_tablet_axis(e, info)
            },
        ),
        ev.tablet.tip.listen_mut(
            |(e, info): &mut (crate::devices::tablet::TabletTipEvent, CallbackInfo)| {
                on_tablet_tip(e, info)
            },
        ),
    ]
}
