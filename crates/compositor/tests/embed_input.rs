// HyperWM test (fleet Desktop, unit embed-desktop): input
// offered to the embedded shell before key bindings and clients, shell
// elements as focus targets, the shell's keyboard focus, cursor shape and
// popup grabs, gestures offered through hypertk-gestures' router, and a
// shell that panics during input and is restarted while the compositor
// keeps working.
//
// Expected values come from the embedding contract's documentation
// (crates/embed: `input`, `scene`, `gesture`, "Isolation"), docs/DESKTOP.md
// sections 4.4, 4.6 and 4.12, hypertk-gestures' API document
// (docs/api/hypertk-gestures.md, sections 4, 5 and 7) and the input
// events of the input manager (touch and tablet handling: what
// each cancellable event carries), never from running the code under test.

mod desktop_state_support;
mod embed_desktop_support;
mod embed_support;
mod surface_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use embed_desktop_support::Desk;
use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hypertk_gestures::{
    Binding, Bindings, Consumer, DirectionFilter, Edge, GestureEvent as TkGesture, GestureKind,
    OutputInfo, Owner, RouteContext, Router, TouchConfig, TouchEvent, TouchpadConfig,
    TouchpadEvent, TouchpadRecognizer, TouchscreenRecognizer, Trigger, Vec2,
};
use hyperwm_compositor::devices::i_keyboard::KeyboardKeyEvent;
use hyperwm_compositor::devices::i_pointer::{PointerAxisEvent, PointerButtonEvent};
use hyperwm_compositor::devices::i_touch::{TouchDownEvent, TouchMotionEvent, TouchUpEvent};
use hyperwm_compositor::devices::tablet::{TabletAxisEvent, TabletTipEvent};
use hyperwm_compositor::embed::gestures::ShellGestureConsumer;
use hyperwm_compositor::embed::input::{
    ShellElementHit, cursor_shape_name, note_pointer_motion, offer_modifiers, shell_cursor_shape,
    shell_cursor_shape_name, shell_element_at, shell_grab, shell_keyboard_focus,
};
use hyperwm_compositor::embed::input::{offer_axis, offer_key};
use hyperwm_compositor::embed::registration::{
    G_EMBED_MANAGER, restart_after_panic, shell_active, start_shell, stop_shell,
};
use hyperwm_compositor::embed::snapshot::snapshot;
use hyperwm_compositor::event::event_bus::{CallbackInfo, bus};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_embed::geometry::{Point, Rect};
use hyperwm_embed::gesture::{
    GestureDirection, GestureKind as EmbedKind, GesturePhase, GestureSource, ScreenEdge,
};
use hyperwm_embed::input::{
    Axis, AxisSource, ButtonState, CursorShape, GrabKind, InputDisposition, InputEvent, KeyState,
    TabletToolKind,
};
use hyperwm_embed::keyboard::ModifierState;
use hyperwm_embed::scene::{Element, InputRegion, SceneCommit, SceneLayer};
use hyperwm_embed::{ElementId, Event, GrabId, Host, HostError, OutputId};
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;

/// A shell whose answer to each input event `answer` decides.
fn shell_answering(answer: impl Fn(usize, &InputEvent) -> InputDisposition + 'static) -> SharedLog {
    let log = new_log();
    let hooks = Hooks {
        on_input: Some(Box::new(move |id, _, event| answer(id, event))),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());
    log
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn key(keycode: u32, pressed: bool) -> (KeyboardKeyEvent, CallbackInfo) {
    let e = KeyboardKeyEvent {
        time_ms: 5,
        keycode,
        state: if pressed {
            wayland::WlKeyboardKeyState::PRESSED
        } else {
            wayland::WlKeyboardKeyState::RELEASED
        },
        ..Default::default()
    };
    (e, CallbackInfo::default())
}

/// Offers a key press as the input manager does once the key passed the
/// compositor's hotkeys and key bindings (contract 1.8); returns whether the
/// shell keeps it from clients.
fn emit_key(keycode: u32) -> bool {
    let (e, _) = key(keycode, true);
    offer_key(&e)
}

/// Emits a pointer motion to `pos`; returns whether it was cancelled.
fn emit_motion(pos: Vector2D) -> bool {
    let mut e = (pos, CallbackInfo::default());
    bus().events.input.mouse.move_.emit_ref(&mut e);
    e.1.cancelled
}

/// Emits a left button press or release; returns whether it was cancelled.
fn emit_button(pressed: bool) -> bool {
    let e = PointerButtonEvent {
        time_ms: 9,
        button: 0x110,
        state: if pressed {
            wayland::WlPointerButtonState::PRESSED
        } else {
            wayland::WlPointerButtonState::RELEASED
        },
        ..Default::default()
    };
    let mut e = (e, CallbackInfo::default());
    bus().events.input.mouse.button.emit_ref(&mut e);
    e.1.cancelled
}

#[test]
fn input_is_offered_first_and_consumed_input_is_cancelled() {
    let desk = Desk::new();
    // Without a shell nothing is offered and nothing cancelled.
    assert!(!emit_key(30));

    // The shell keeps the A key (KEY_A = 30) and passes the rest.
    let log = shell_answering(|_, e| match e {
        InputEvent::Key { keycode: 30, .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    assert!(emit_key(30));
    assert!(!emit_key(31));
    assert_eq!(
        log.borrow().inputs_of(0)[0],
        InputEvent::Key {
            time_ms: 5,
            keycode: 30,
            state: KeyState::Pressed,
            device: None
        }
    );
    assert_eq!(log.borrow().inputs_of(0).len(), 2);

    // Buttons (BTN_LEFT = 0x110) and scrolling.
    assert!(!emit_button(true));
    let axis = PointerAxisEvent {
        time_ms: 11,
        source: wayland::WlPointerAxisSource::WHEEL,
        axis: wayland::WlPointerAxis::VERTICAL_SCROLL,
        delta: 15.0,
        delta_discrete: 120,
        relative_direction: wayland::WlPointerAxisRelativeDirection::INVERTED,
        ..Default::default()
    };
    // A scroll is offered once it passed the axis bindings (contract 1.8).
    assert!(!offer_axis(&axis));
    let inputs = log.borrow().inputs_of(0);
    assert_eq!(
        inputs[2],
        InputEvent::PointerButton {
            time_ms: 9,
            button: 0x110,
            state: ButtonState::Pressed,
            device: None
        }
    );
    assert_eq!(
        inputs[3],
        InputEvent::PointerAxis {
            time_ms: 11,
            source: AxisSource::Wheel,
            axis: Axis::Vertical,
            delta: 15.0,
            value120: 120,
            inverted: true,
            device: None
        }
    );
    // A frame ends the axis event's group.
    assert_eq!(inputs[4], InputEvent::PointerFrame);

    // Motion: the input manager's details when it hands them over.
    note_pointer_motion(77, Vector2D::new(3.0, 4.0), Vector2D::new(1.0, 2.0), None);
    assert!(!emit_motion(Vector2D::new(100.0, 200.0)));
    match &log.borrow().inputs_of(0)[5] {
        InputEvent::PointerMotion {
            time_ms,
            position,
            delta,
            unaccelerated,
            ..
        } => {
            assert_eq!(*time_ms, 77);
            assert_eq!(*position, Point { x: 100.0, y: 200.0 });
            assert_eq!(*delta, Point { x: 3.0, y: 4.0 });
            assert_eq!(*unaccelerated, Point { x: 1.0, y: 2.0 });
        }
        other => panic!("not a motion: {other:?}"),
    }
    // Without them: the movement since the last motion.
    assert!(!emit_motion(Vector2D::new(110.0, 205.0)));
    match &log.borrow().inputs_of(0)[6] {
        InputEvent::PointerMotion {
            position, delta, ..
        } => {
            assert_eq!(*position, Point { x: 110.0, y: 205.0 });
            assert_eq!(*delta, Point { x: 10.0, y: 5.0 });
        }
        other => panic!("not a motion: {other:?}"),
    }

    // The modifiers come from the input manager; they are never consumed.
    offer_modifiers(1, 0, 2, 0);
    assert_eq!(
        log.borrow().inputs_of(0)[7],
        InputEvent::Modifiers(ModifierState {
            depressed: 1,
            latched: 0,
            locked: 2,
            group: 0
        })
    );

    // Once the shell is gone nothing is offered.
    stop_shell();
    assert!(!emit_key(30));
    drop(desk);
}

#[test]
fn touch_and_tablet_positions_are_global() {
    let desk = Desk::new();
    let left = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let right = desk.monitor("DP-2", Vector2D::new(1920.0, 0.0));
    let ws = desk.workspace(2, &right);
    desk.show(&right, &ws);
    let log = shell_answering(|_, e| match e {
        InputEvent::TouchDown { .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });

    // A device bound to no output: the focused monitor (on_touch_down), the
    // normalized position on it.
    let down = TouchDownEvent {
        time_ms: 1,
        touch_id: 4,
        pos: Vector2D::new(0.5, 0.5),
        ..Default::default()
    };
    let mut down = (down, CallbackInfo::default());
    bus().events.input.touch.down.emit_ref(&mut down);
    assert!(down.1.cancelled);
    let motion = TouchMotionEvent {
        time_ms: 2,
        touch_id: 4,
        pos: Vector2D::new(0.25, 0.5),
    };
    let mut motion = (motion, CallbackInfo::default());
    bus().events.input.touch.motion.emit_ref(&mut motion);
    // The motion of a point the shell kept at its down is kept too.
    assert!(motion.1.cancelled);
    let up = TouchUpEvent {
        time_ms: 3,
        touch_id: 4,
    };
    let mut up = (up, CallbackInfo::default());
    bus().events.input.touch.up.emit_ref(&mut up);

    let inputs = log.borrow().inputs_of(0);
    assert_eq!(
        inputs[0],
        InputEvent::TouchDown {
            time_ms: 1,
            id: 4,
            position: Point {
                x: 2880.0,
                y: 540.0
            },
            output: Some(Desk::output_id(&right)),
            device: None
        }
    );
    assert_eq!(
        inputs[1],
        InputEvent::TouchMotion {
            time_ms: 2,
            id: 4,
            position: Point {
                x: 2400.0,
                y: 540.0
            }
        }
    );
    assert_eq!(inputs[2], InputEvent::TouchUp { time_ms: 3, id: 4 });

    // A tablet tool's absolute axes on the focused monitor.
    use hyperwm_compositor::devices::tablet::tablet_tool_axes::{
        HID_TABLET_TOOL_AXIS_PRESSURE, HID_TABLET_TOOL_AXIS_X, HID_TABLET_TOOL_AXIS_Y,
    };
    let axis = TabletAxisEvent {
        time_ms: 4,
        updated_axes: HID_TABLET_TOOL_AXIS_X
            | HID_TABLET_TOOL_AXIS_Y
            | HID_TABLET_TOOL_AXIS_PRESSURE,
        axis: Vector2D::new(0.5, 0.25),
        pressure: 0.75,
        ..Default::default()
    };
    let mut axis = (axis, CallbackInfo::default());
    bus().events.input.tablet.axis.emit_ref(&mut axis);
    let tip = TabletTipEvent {
        time_ms: 5,
        in_: true,
        ..Default::default()
    };
    let mut tip = (tip, CallbackInfo::default());
    bus().events.input.tablet.tip.emit_ref(&mut tip);

    let inputs = log.borrow().inputs_of(0);
    match &inputs[3] {
        InputEvent::TabletToolAxis {
            time_ms,
            tool,
            position,
            pressure,
            ..
        } => {
            assert_eq!(*time_ms, 4);
            assert_eq!(tool.kind, TabletToolKind::Pen);
            assert_eq!(
                *position,
                Point {
                    x: 2880.0,
                    y: 270.0
                }
            );
            assert_eq!(*pressure, 0.75);
        }
        other => panic!("not a tablet axis: {other:?}"),
    }
    assert!(matches!(
        inputs[4],
        InputEvent::TabletToolTip {
            time_ms: 5,
            down: true,
            ..
        }
    ));
    drop((left, desk));
}

/// The elements of the tests' scene on `output`: a wallpaper, a panel, a
/// notification over everything, and a lock screen field.
fn commit_scene(host: &Rc<dyn Host>, output: OutputId) {
    let wallpaper = Element::new(
        ElementId(1),
        SceneLayer::Desktop,
        rect(0.0, 0.0, 1920.0, 1080.0),
    );
    let panel = Element::new(
        ElementId(2),
        SceneLayer::Panel,
        rect(0.0, 0.0, 1920.0, 40.0),
    );
    let mut notification = Element::new(
        ElementId(3),
        SceneLayer::Overlay,
        rect(1500.0, 50.0, 400.0, 100.0),
    );
    notification.z = 1;
    let mut lock_field = Element::new(
        ElementId(4),
        SceneLayer::Overlay,
        rect(800.0, 500.0, 320.0, 40.0),
    );
    lock_field.lock_screen = true;
    lock_field.input = InputRegion::Rects(vec![rect(800.0, 500.0, 320.0, 40.0)]);
    host.commit_scene(SceneCommit::new(
        output,
        vec![wallpaper, panel, notification, lock_field],
    ))
    .expect("committed");
}

#[test]
fn shell_elements_are_focus_targets() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    // Without a shell there is no shell element anywhere.
    assert_eq!(
        shell_element_at(Vector2D::new(10.0, 10.0), &m, SceneLayer::Desktop),
        None
    );

    let log = shell_answering(|_, _| InputDisposition::Pass);
    let host = log.borrow().host();
    commit_scene(&host, Desk::output_id(&m));

    let hit = |x, y, min| shell_element_at(Vector2D::new(x, y), &m, min);
    assert_eq!(
        hit(10.0, 10.0, SceneLayer::Desktop),
        Some(ShellElementHit {
            element: ElementId(2),
            layer: SceneLayer::Panel
        })
    );
    assert_eq!(
        hit(1600.0, 60.0, SceneLayer::Desktop).map(|h| h.element),
        Some(ElementId(3))
    );
    assert_eq!(
        hit(500.0, 500.0, SceneLayer::Desktop).map(|h| h.element),
        Some(ElementId(1))
    );
    // At or above a placement only.
    assert_eq!(hit(500.0, 500.0, SceneLayer::Panel), None);
    assert_eq!(hit(10.0, 10.0, SceneLayer::Raised), None);

    // While the session is locked only lock-screen elements count.
    assert_eq!(host.lock(), Ok(()));
    assert_eq!(hit(10.0, 10.0, SceneLayer::Desktop), None);
    assert_eq!(
        hit(900.0, 510.0, SceneLayer::Desktop).map(|h| h.element),
        Some(ElementId(4))
    );
    assert_eq!(host.unlock(), Ok(()));

    // An unknown output is refused; the elements go with the shell.
    assert_eq!(
        host.commit_scene(SceneCommit::new(OutputId(80), Vec::new())),
        Err(HostError::NoSuchOutput(OutputId(80)))
    );
    restart_after_panic();
    assert_eq!(hit(10.0, 10.0, SceneLayer::Desktop), None);
    drop(desk);
}

#[test]
fn the_keyboard_focus_goes_to_a_shell_element_and_back() {
    let desk = Desk::new();
    let server = desk.surface();
    // A mapped client surface: the keyboard returns only to a surface the
    // compositor would focus (the overview's rule, `focus_target`).
    server.mapped.set(true);
    let _keyboard = embed_desktop_support::seat_keyboard();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let log = shell_answering(|_, _| InputDisposition::Pass);
    let host = log.borrow().host();

    // A client has the keyboard focus.
    G_SEAT_MANAGER.pin().set_keyboard_focus(server.clone());
    let focus_events: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let seen = focus_events.clone();
    let _listener = bus()
        .events
        .input
        .keyboard
        .focus
        .listen(move |s: &Sp<_>| seen.borrow_mut().push(s.valid()));

    assert_eq!(
        host.set_keyboard_focus(Some(ElementId(2))),
        Err(HostError::NoSuchElement(ElementId(2)))
    );
    commit_scene(&host, Desk::output_id(&m));
    assert_eq!(host.set_keyboard_focus(Some(ElementId(2))), Ok(()));
    assert_eq!(shell_keyboard_focus(), Some(ElementId(2)));
    assert_eq!(snapshot().focus.element, Some(ElementId(2)));
    // No client has the keyboard focus meanwhile.
    assert!(!G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.valid());

    // Back to the surface that had it.
    assert_eq!(host.set_keyboard_focus(None), Ok(()));
    assert_eq!(shell_keyboard_focus(), None);
    assert_eq!(*focus_events.borrow(), vec![false, true]);

    // While locked only a lock-screen element takes it.
    assert_eq!(host.lock(), Ok(()));
    assert_eq!(
        host.set_keyboard_focus(Some(ElementId(2))),
        Err(HostError::Locked)
    );
    assert_eq!(host.set_keyboard_focus(Some(ElementId(4))), Ok(()));
    assert_eq!(shell_keyboard_focus(), Some(ElementId(4)));
    assert_eq!(host.unlock(), Ok(()));

    // An element that leaves the scene loses the focus.
    host.commit_scene(SceneCommit::new(
        Desk::output_id(&m),
        vec![Element::new(
            ElementId(9),
            SceneLayer::Panel,
            rect(0.0, 0.0, 10.0, 10.0),
        )],
    ))
    .expect("committed");
    assert_eq!(shell_keyboard_focus(), None);
    drop((m, desk));
}

#[test]
fn a_client_focused_meanwhile_keeps_the_keyboard() {
    // The shell's field had the keyboard when the compositor focused another
    // client (a window mapped and focused, a focus key binding): giving the
    // field's focus up leaves that newer focus alone instead of going back
    // to the surface the shell took the keyboard from.
    let desk = Desk::new();
    let first = desk.surface();
    let second = desk.surface();
    let _keyboard = embed_desktop_support::seat_keyboard();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let log = shell_answering(|_, _| InputDisposition::Pass);
    let host = log.borrow().host();
    commit_scene(&host, Desk::output_id(&m));

    G_SEAT_MANAGER.pin().set_keyboard_focus(first.clone());
    assert_eq!(host.set_keyboard_focus(Some(ElementId(2))), Ok(()));
    assert!(!G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.valid());

    G_SEAT_MANAGER.pin().set_keyboard_focus(second.clone());
    assert_eq!(host.set_keyboard_focus(None), Ok(()));
    assert!(G_SEAT_MANAGER.pin().state.borrow().keyboard_focus == second);
    drop((m, desk));
}

#[test]
fn the_cursor_shape_over_shell_elements() {
    let desk = Desk::new();
    let log = shell_answering(|_, _| InputDisposition::Pass);
    let host = log.borrow().host();

    assert_eq!(shell_cursor_shape(), CursorShape::Default);
    assert_eq!(shell_cursor_shape_name(), "default");
    assert_eq!(host.set_cursor_shape(CursorShape::Text), Ok(()));
    assert_eq!(shell_cursor_shape(), CursorShape::Text);
    assert_eq!(shell_cursor_shape_name(), "text");
    // cursor-shape-v1's names (CURSOR_SHAPE_NAMES); hidden has none.
    assert_eq!(cursor_shape_name(CursorShape::NwseResize), "nwse-resize");
    assert_eq!(cursor_shape_name(CursorShape::ZoomOut), "zoom-out");
    assert_eq!(cursor_shape_name(CursorShape::Hidden), "");
    // The shape goes with the shell.
    restart_after_panic();
    assert_eq!(shell_cursor_shape(), CursorShape::Default);
    drop(desk);
}

#[test]
fn a_popup_grab_keeps_input_and_ends_on_a_click_outside() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    // The cursor position comes from the motions offered: no pointer
    // manager from here on (the fixture's pointer manager does not follow
    // the test monitors, so it could not move the cursor onto them).
    pointer_manager::mgr().reset();
    let log = shell_answering(|_, _| InputDisposition::Pass);
    let host = log.borrow().host();
    let popup = Element::new(
        ElementId(5),
        SceneLayer::Raised,
        rect(100.0, 100.0, 200.0, 200.0),
    );
    let out = Desk::output_id(&m);
    host.commit_scene(SceneCommit::new(out, vec![popup]))
        .expect("committed");

    assert_eq!(
        host.grab_input(ElementId(6), GrabKind::Popup),
        Err(HostError::NoSuchElement(ElementId(6)))
    );
    let grab = host
        .grab_input(ElementId(5), GrabKind::Popup)
        .expect("grabbed");
    assert_eq!(grab, GrabId(1));
    assert_eq!(shell_grab().map(|g| g.element), Some(ElementId(5)));

    // Pointer and keyboard go to the shell and to nobody else, whatever it
    // answers.
    assert!(emit_motion(Vector2D::new(150.0, 150.0)));
    assert!(emit_button(true));
    assert!(emit_button(false));
    assert!(emit_key(1));
    let offered = log.borrow().inputs_of(0).len();
    assert_eq!(offered, 4);

    // A press outside ends the grab and reaches nobody.
    assert!(emit_motion(Vector2D::new(500.0, 500.0)));
    let before = log.borrow().inputs_of(0).len();
    assert!(emit_button(true));
    assert_eq!(log.borrow().inputs_of(0).len(), before);
    assert!(log.borrow().events_of(0).contains(&Event::GrabEnded(grab)));
    assert_eq!(shell_grab(), None);
    // Afterwards input passes again.
    assert!(!emit_key(1));

    // Releasing a grab that does not run fails; a grab whose element leaves
    // the scene ends.
    assert!(matches!(
        host.release_grab(grab),
        Err(HostError::InvalidArgument(_))
    ));
    let again = host
        .grab_input(ElementId(5), GrabKind::Popup)
        .expect("grabbed");
    host.commit_scene(SceneCommit::new(out, Vec::new()))
        .expect("committed");
    assert_eq!(shell_grab(), None);
    assert!(log.borrow().events_of(0).contains(&Event::GrabEnded(again)));
    let third = {
        host.commit_scene(SceneCommit::new(
            out,
            vec![Element::new(
                ElementId(5),
                SceneLayer::Raised,
                rect(100.0, 100.0, 200.0, 200.0),
            )],
        ))
        .expect("committed");
        host.grab_input(ElementId(5), GrabKind::Popup)
            .expect("grabbed")
    };
    assert_eq!(host.release_grab(third), Ok(()));
    assert_eq!(shell_grab(), None);
    drop((m, desk));
}

/// The touchpad events of a three-finger swipe to the right whose third
/// update passes the threshold of 5 (hypertk-gestures' API, 8:
/// "updates (2, 0) begins only at the third").
fn touchpad_swipe(recognizer: &mut TouchpadRecognizer) -> Vec<TkGesture> {
    let mut out = Vec::new();
    let ms = Duration::from_millis;
    recognizer.handle(
        &TouchpadEvent::SwipeBegin {
            time: ms(0),
            fingers: 3,
        },
        &mut out,
    );
    for i in 1..=4 {
        recognizer.handle(
            &TouchpadEvent::SwipeUpdate {
                time: ms(10 * i),
                fingers: 3,
                delta: Vec2::new(2.0, 0.0),
                unaccelerated: Vec2::new(2.0, 0.0),
            },
            &mut out,
        );
    }
    recognizer.handle(
        &TouchpadEvent::SwipeEnd {
            time: ms(50),
            fingers: 3,
            cancelled: false,
        },
        &mut out,
    );
    out
}

/// A router with a `gesture = 3, horizontal, workspace` binding.
fn router() -> Router {
    let mut bindings = Bindings::new();
    bindings
        .add(Binding {
            trigger: Trigger::TouchpadSwipe,
            fingers: 3,
            direction: DirectionFilter::Horizontal,
            modifiers: 0,
            ignore_inhibit: false,
        })
        .expect("bound");
    Router::new(bindings)
}

/// Routes the events with the shell's consumer, delivering what the shell
/// owns; returns the owners.
fn route(
    router: &mut Router,
    events: &[TkGesture],
    consumer: &mut ShellGestureConsumer,
) -> Vec<Owner> {
    let ctx = RouteContext::default();
    let mut owners = Vec::new();
    for e in events {
        let routed = router.route(e, &ctx, consumer).expect("routed");
        if routed.owner == Owner::Consumer && e.phase != hypertk_gestures::Phase::Begin {
            consumer.deliver(e);
        }
        owners.push(routed.owner);
    }
    owners
}

#[test]
fn the_shell_takes_a_gesture_at_its_begin() {
    let desk = Desk::new();
    let log = shell_answering(|_, e| match e {
        InputEvent::Gesture(_) => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    let events = touchpad_swipe(&mut TouchpadRecognizer::new(TouchpadConfig::default()));
    assert_eq!(events.len(), 3, "begin, update, end");

    let mut consumer = ShellGestureConsumer::new();
    let owners = route(&mut router(), &events, &mut consumer);
    assert_eq!(owners, vec![Owner::Consumer; 3]);

    let gestures: Vec<_> = log
        .borrow()
        .inputs_of(0)
        .into_iter()
        .filter_map(|e| match e {
            InputEvent::Gesture(g) => Some(g),
            _ => None,
        })
        .collect();
    assert_eq!(gestures.len(), 3);
    let phases: Vec<_> = gestures.iter().map(|g| g.phase).collect();
    assert_eq!(
        phases,
        vec![GesturePhase::Begin, GesturePhase::Update, GesturePhase::End]
    );
    let begin = gestures[0];
    assert_eq!(begin.kind, EmbedKind::Swipe { fingers: 3 });
    assert_eq!(begin.source, GestureSource::Touchpad);
    assert_eq!(begin.direction, Some(GestureDirection::Right));
    assert_eq!(begin.offset, Point { x: 6.0, y: 0.0 });
    assert_eq!(begin.time_ms, 30);
    assert_ne!(begin.id, 0);
    assert!(
        gestures
            .iter()
            .all(|g| g.id == begin.id && g.output.is_none())
    );
    assert_eq!(gestures[1].offset, Point { x: 8.0, y: 0.0 });
    drop(desk);
}

#[test]
fn a_declined_gesture_goes_to_the_bindings() {
    let desk = Desk::new();
    let log = shell_answering(|_, _| InputDisposition::Pass);
    let events = touchpad_swipe(&mut TouchpadRecognizer::new(TouchpadConfig::default()));
    let mut r = router();
    let mut consumer = ShellGestureConsumer::new();
    let owners = route(&mut r, &events, &mut consumer);
    assert!(matches!(owners[0], Owner::Binding(_)));
    assert!(owners.iter().all(|o| *o == owners[0]));
    // The shell saw only the begin.
    assert_eq!(log.borrow().inputs_of(0).len(), 1);

    // Without a shell every gesture is declined.
    stop_shell();
    let events = touchpad_swipe(&mut TouchpadRecognizer::new(TouchpadConfig::default()));
    assert_eq!(consumer.offer(&events[0]), hypertk_gestures::Offer::Decline);
    drop(desk);
}

#[test]
fn a_touchscreen_edge_swipe_reaches_the_shell_in_global_coordinates() {
    let desk = Desk::new();
    let log = shell_answering(|_, e| match e {
        InputEvent::Gesture(_) => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    // A 1920x1080 touchscreen at (1920, 0); the finger goes down 10 px above
    // the bottom edge and moves 20 px up (past the slop of 8).
    let mut recognizer = TouchscreenRecognizer::new(
        TouchConfig::default(),
        OutputInfo::new(Vec2::new(1920.0, 1080.0), 1.0),
    );
    let ms = Duration::from_millis;
    let mut out = Vec::new();
    recognizer.handle(
        &TouchEvent::Down {
            time: ms(0),
            slot: 0,
            position: Vec2::new(100.0, 1070.0),
        },
        &mut out,
    );
    recognizer.handle(
        &TouchEvent::Motion {
            time: ms(16),
            slot: 0,
            position: Vec2::new(100.0, 1050.0),
        },
        &mut out,
    );
    let begin = out
        .iter()
        .find(|e| e.phase == hypertk_gestures::Phase::Begin)
        .expect("an edge swipe began")
        .clone();
    assert_eq!(begin.kind, GestureKind::EdgeSwipe { edge: Edge::Bottom });

    let mut consumer =
        ShellGestureConsumer::for_output(Some(OutputId(1)), Vector2D::new(1920.0, 0.0));
    let ctx = RouteContext::default();
    let routed = router().route(&begin, &ctx, &mut consumer).expect("routed");
    assert_eq!(routed.owner, Owner::Consumer);
    // The touch points the clients had are cancelled by the recognition.
    assert!(routed.cancel_client_touch);

    let inputs = log.borrow().inputs_of(0);
    let InputEvent::Gesture(g) = inputs[0] else {
        panic!("a gesture: {:?}", inputs[0]);
    };
    assert_eq!(
        g.kind,
        EmbedKind::EdgeSwipe {
            edge: ScreenEdge::Bottom,
            fingers: 1
        }
    );
    assert_eq!(g.source, GestureSource::Touchscreen);
    assert_eq!(g.output, Some(OutputId(1)));
    assert_eq!(
        g.origin,
        Point {
            x: 2020.0,
            y: 1070.0
        }
    );
    assert_eq!(
        g.position,
        Point {
            x: 2020.0,
            y: 1050.0
        }
    );
    assert_eq!(g.offset, Point { x: 0.0, y: -20.0 });
    // The bottom edge's swipe carries the navigation state.
    assert!(g.navigation.is_some());
    drop(desk);
}

#[test]
fn a_taken_gesture_ends_with_the_shell_that_took_it() {
    let desk = Desk::new();
    let log = shell_answering(|_, e| match e {
        InputEvent::Gesture(_) => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    let events = touchpad_swipe(&mut TouchpadRecognizer::new(TouchpadConfig::default()));
    let mut r = router();
    let mut consumer = ShellGestureConsumer::new();
    let ctx = RouteContext::default();
    assert_eq!(
        r.route(&events[0], &ctx, &mut consumer).unwrap().owner,
        Owner::Consumer
    );

    restart_after_panic();
    // The new shell never took it: the rest reaches nobody.
    for e in &events[1..] {
        consumer.deliver(e);
    }
    assert!(log.borrow().inputs_of(1).is_empty());
    drop(desk);
}

#[test]
fn a_shell_that_panics_during_input_is_restarted() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = shell_answering(|id, e| match (id, e) {
        (0, InputEvent::Key { .. }) => panic!("test shell 0 panics on purpose during input"),
        (_, InputEvent::Key { .. }) => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    let host = log.borrow().host();
    assert_eq!(host.lock(), Ok(()));

    // The panicking call returns: the key goes on to clients.
    assert!(!emit_key(30));
    assert!(shell_active());
    assert_eq!(G_EMBED_MANAGER.pin().restarts(), 1);
    assert_eq!(log.borrow().created(), 2);
    // The lock held across the restart (the compositor's own locked screen
    // stood in until the new shell locked again).
    assert!(log.borrow().snapshot_of(1).lock.is_locked());

    // The new shell is offered input and keeps it.
    assert!(emit_key(30));
    assert_eq!(log.borrow().inputs_of(1).len(), 1);

    // The compositor keeps working: a window maps and the shell hears of it.
    let w = desk.window(
        "app.after",
        "After",
        hyperwm_utils::math::CBox::new(0.0, 0.0, 50.0, 50.0),
    );
    assert!(
        log.borrow()
            .events_of(1)
            .iter()
            .any(|e| matches!(e, Event::WindowOpened(i) if i.app_id == "app.after"))
    );
    drop((w, desk));
}

#[test]
fn a_shell_that_panics_on_a_gesture_declines_it() {
    let desk = Desk::new();
    let log = shell_answering(|id, e| match (id, e) {
        (0, InputEvent::Gesture(_)) => panic!("test shell 0 panics on a gesture"),
        _ => InputDisposition::Pass,
    });
    let events = touchpad_swipe(&mut TouchpadRecognizer::new(TouchpadConfig::default()));
    let mut consumer = ShellGestureConsumer::new();
    assert_eq!(consumer.offer(&events[0]), hypertk_gestures::Offer::Decline);
    assert_eq!(G_EMBED_MANAGER.pin().restarts(), 1);
    assert_eq!(log.borrow().created(), 2);
    drop(desk);
}

#[test]
fn a_client_lock_keeps_input_from_the_shell() {
    use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
    use hyperwm_compositor::protocols::lock_notify::{LockNotifyProtocol, PROTO_LOCK_NOTIFY};
    use hyperwm_compositor::protocols::session_lock::{PROTO_SESSION_LOCK, SessionLockProtocol};
    use hyperwm_utils::memory::make_unique_cyclic;

    let desk = Desk::new();
    PROTO_SESSION_LOCK.set(make_unique_cyclic(|this| {
        SessionLockProtocol::new(
            this,
            &hyperwm_protocols::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
            1,
            "ext_session_lock_manager_v1",
        )
    }));
    PROTO_LOCK_NOTIFY.set(make_unique_cyclic(|this| {
        LockNotifyProtocol::new(
            this,
            &hyperwm_protocols::hyperwm_lock_notify_v1::HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
            1,
            "LockNotify",
        )
    }));
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = shell_answering(|_, _| InputDisposition::Consume);
    let host = log.borrow().host();
    commit_scene(&host, Desk::output_id(&m));
    let popup = host
        .grab_input(ElementId(3), GrabKind::Popup)
        .expect("grabbed");
    assert_eq!(host.set_keyboard_focus(Some(ElementId(4))), Ok(()));
    assert!(emit_key(30));
    let offered = log.borrow().inputs_of(0).len();

    // A client locks the session (ext-session-lock-v1; here the lock of a
    // session started locked, whose locker client has not come yet): only
    // its lock surfaces receive input, so the shell is offered nothing, its
    // grab ends, and none of its elements is a focus target.
    G_SESSION_LOCK_MANAGER.pin().force_lock();
    assert!(log.borrow().events_of(0).contains(&Event::GrabEnded(popup)));
    assert_eq!(shell_grab(), None);
    assert!(!emit_key(30));
    assert!(!emit_motion(Vector2D::new(900.0, 510.0)));
    assert_eq!(log.borrow().inputs_of(0).len(), offered);
    assert_eq!(
        shell_element_at(Vector2D::new(900.0, 510.0), &m, SceneLayer::Desktop),
        None
    );
    assert_eq!(shell_keyboard_focus(), None);
    assert_eq!(
        host.set_keyboard_focus(Some(ElementId(4))),
        Err(HostError::Locked)
    );
    assert_eq!(
        host.grab_input(ElementId(4), GrabKind::Popup),
        Err(HostError::Locked)
    );
    let events = touchpad_swipe(&mut TouchpadRecognizer::new(TouchpadConfig::default()));
    assert_eq!(
        ShellGestureConsumer::new().offer(&events[0]),
        hypertk_gestures::Offer::Decline
    );

    // Unlocked, the shell is offered input again and its lock-screen field
    // has the keyboard focus it kept.
    G_SESSION_LOCK_MANAGER.pin().force_unlock();
    assert!(emit_key(30));
    assert_eq!(shell_keyboard_focus(), Some(ElementId(4)));
    stop_shell();
    PROTO_LOCK_NOTIFY.reset();
    PROTO_SESSION_LOCK.reset();
    drop(desk);
}

#[test]
fn presses_and_releases_stay_paired_for_clients() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    // The shell keeps every press of KEY_A (30), the first touch down and
    // nothing else.
    let log = shell_answering(|_, e| match e {
        InputEvent::Key {
            keycode: 30,
            state: KeyState::Pressed,
            ..
        } => InputDisposition::Consume,
        InputEvent::TouchDown { id: 1, .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    let host = log.borrow().host();
    // Keys are offered once they passed the key bindings (contract 1.8).
    let emit = |keycode: u32, pressed: bool| {
        let (e, _) = key(keycode, pressed);
        offer_key(&e)
    };

    // The release of a kept press reaches no client, whatever the shell
    // answers to it; the release of a passed press reaches clients.
    assert!(emit(30, true));
    assert!(emit(30, false));
    assert!(!emit(31, true));
    // A grab starting meanwhile keeps new input from clients, but not the
    // release of a press they saw.
    host.commit_scene(SceneCommit::new(
        Desk::output_id(&m),
        vec![Element::new(
            ElementId(5),
            SceneLayer::Raised,
            rect(0.0, 0.0, 100.0, 100.0),
        )],
    ))
    .expect("committed");
    let grab = host
        .grab_input(ElementId(5), GrabKind::Popup)
        .expect("grabbed");
    assert!(!emit(31, false));
    assert!(emit(32, true));
    assert!(emit(32, false));
    assert_eq!(host.release_grab(grab), Ok(()));
    // The shell was offered every one of them.
    assert_eq!(log.borrow().inputs_of(0).len(), 6);
    // A release whose press nobody saw goes on to clients.
    assert!(!emit(33, false));

    // A touch point the shell kept at its down: its motions and its up reach
    // no client either.
    let touch = |phase: &str, id: i32| -> bool {
        match phase {
            "down" => {
                let e = TouchDownEvent {
                    touch_id: id,
                    pos: Vector2D::new(0.5, 0.5),
                    ..Default::default()
                };
                let mut e = (e, CallbackInfo::default());
                bus().events.input.touch.down.emit_ref(&mut e);
                e.1.cancelled
            }
            "motion" => {
                let e = TouchMotionEvent {
                    touch_id: id,
                    pos: Vector2D::new(0.6, 0.5),
                    ..Default::default()
                };
                let mut e = (e, CallbackInfo::default());
                bus().events.input.touch.motion.emit_ref(&mut e);
                e.1.cancelled
            }
            _ => {
                let e = TouchUpEvent {
                    touch_id: id,
                    ..Default::default()
                };
                let mut e = (e, CallbackInfo::default());
                bus().events.input.touch.up.emit_ref(&mut e);
                e.1.cancelled
            }
        }
    };
    assert!(touch("down", 1));
    assert!(touch("motion", 1));
    assert!(touch("up", 1));
    assert!(!touch("down", 2));
    assert!(!touch("motion", 2));
    assert!(!touch("up", 2));
    drop(desk);
}
