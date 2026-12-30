// HyperWM tests of src/managers/input/trackpad (the trackpad gestures and the
// gesture interface) with the recognition of docs/DESKTOP.md section 4.6: the
// registration of gestures (the overshadow check and its text, removal, the
// direction names), the bindings they become, and the routing of libinput's
// touchpad events through hypertk-gestures' TouchpadRecognizer to a gesture
// that owns a binding, to nobody, while locked and while shortcuts are
// inhibited, with the events the focused client gets. Expected values come
// from the trackpad gestures' rules (thresholds 5 and 0.1, the begin fed with
// the update that crossed them, the end with the configured direction) and
// docs/api/hypertk-gestures.md.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

#[path = "embed_support/mod.rs"]
mod embed_support;
mod gestures_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gestures_support::Desk;
use hypertk_gestures::{
    Binding, DirectionFilter, GestureEvent, GestureKind, Owner, Phase, Routed, TouchpadEvent,
    Trigger, Vec2,
};
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::embed::registration::{start_shell, stop_shell};
use hyperwm_compositor::input::keys::{MODIFIER_META, MODIFIER_NONE, ModifierMask};
use hyperwm_compositor::managers::input::gesture_recognition::{
    G_GESTURE_RECOGNITION, TouchpadClientMode,
};
use hyperwm_compositor::managers::input::trackpad::gesture_types::TrackpadGestureDirection as D;
use hyperwm_compositor::managers::input::trackpad::gestures::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use hyperwm_compositor::managers::input::trackpad::trackpad_gestures::{
    TrackpadGestures, trackpad_gestures,
};
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_embed::gesture::{GestureKind as EmbedKind, GesturePhase, GestureSource};
use hyperwm_embed::input::{InputDisposition, InputEvent};
use hyperwm_test_client::client::keyboard_shortcuts_inhibit_unstable_v1::CcZwpKeyboardShortcutsInhibitManagerV1;
use hyperwm_test_client::client::wayland::CcWlSeat;
use hyperwm_utils::memory::{Object, Sp, Up, make_unique};
use hyperwm_utils::upcast;

type Log = Rc<RefCell<Vec<String>>>;

/// A gesture that records what it is fed.
struct Probe {
    base: TrackpadGestureBase,
    log: Log,
    sensitive: bool,
}

impl Object for Probe {}
hyperwm_utils::impl_castable!(Probe: dyn ITrackpadGesture);

impl ITrackpadGesture for Probe {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);
        let what = match (e.swipe, e.pinch) {
            (Some(s), _) => format!(
                "swipe {} {} {} f{}",
                s.time_ms, s.delta.x, s.delta.y, s.fingers
            ),
            (None, Some(p)) => format!("pinch {} {} f{}", p.time_ms, p.scale, p.fingers),
            _ => "none".to_string(),
        };
        self.log
            .borrow_mut()
            .push(format!("begin {:?} {} x{}", e.direction, what, e.scale));
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        let what = match (e.swipe, e.pinch) {
            (Some(s), _) => format!("swipe {} {} {}", s.time_ms, s.delta.x, s.delta.y),
            (None, Some(p)) => format!("pinch {} {}", p.time_ms, p.scale),
            _ => "none".to_string(),
        };
        self.log
            .borrow_mut()
            .push(format!("update {:?} {}", e.direction, what));
    }

    fn end(&self, e: &TrackpadGestureEnd) {
        let what = match (e.swipe, e.pinch) {
            (Some(s), _) => format!("swipe {} {}", s.time_ms, s.cancelled),
            (None, Some(p)) => format!("pinch {} {}", p.time_ms, p.cancelled),
            _ => "none".to_string(),
        };
        self.log
            .borrow_mut()
            .push(format!("end {:?} {}", e.direction, what));
    }

    fn is_direction_sensitive(&self) -> bool {
        self.sensitive
    }
}

fn probe(log: &Log, sensitive: bool) -> Up<dyn ITrackpadGesture> {
    upcast!(
        make_unique(Probe {
            base: TrackpadGestureBase::default(),
            log: log.clone(),
            sensitive,
        }),
        dyn ITrackpadGesture
    )
}

fn add(
    tg: &TrackpadGestures,
    log: &Log,
    fingers: usize,
    dir: D,
    mods: ModifierMask,
) -> Result<(), String> {
    tg.add_gesture(probe(log, false), fingers, dir, mods, 1.0, false)
}

fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}

fn swipe_begin(t: u64, fingers: u32) -> TouchpadEvent {
    TouchpadEvent::SwipeBegin {
        time: ms(t),
        fingers,
    }
}

fn swipe_update(t: u64, fingers: u32, dx: f64, dy: f64) -> TouchpadEvent {
    TouchpadEvent::SwipeUpdate {
        time: ms(t),
        fingers,
        delta: Vec2::new(dx, dy),
        unaccelerated: Vec2::new(dx, dy),
    }
}

fn swipe_end(t: u64, fingers: u32, cancelled: bool) -> TouchpadEvent {
    TouchpadEvent::SwipeEnd {
        time: ms(t),
        fingers,
        cancelled,
    }
}

fn pinch_update(t: u64, fingers: u32, scale: f64) -> TouchpadEvent {
    TouchpadEvent::PinchUpdate {
        time: ms(t),
        fingers,
        delta: Vec2::ZERO,
        unaccelerated: Vec2::ZERO,
        scale,
        angle_delta: 0.0,
    }
}

fn feed(events: &[TouchpadEvent]) {
    let recognition = G_GESTURE_RECOGNITION.pin();
    for e in events {
        recognition.touchpad_event(*e);
    }
}

/// Records every routed event as (kind, phase, owner).
fn watch_routes() -> Rc<RefCell<Vec<(GestureKind, Phase, Owner)>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    trackpad_gestures().pin().set_route_observer(Some(Rc::new(
        move |e: &GestureEvent, r: &Routed| {
            s.borrow_mut().push((e.kind, e.phase, r.owner));
        },
    )));
    seen
}

/// Records every touchpad event the focused client gets.
fn watch_client() -> Rc<RefCell<Vec<TouchpadEvent>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    G_GESTURE_RECOGNITION
        .pin()
        .set_client_observer(Some(Rc::new(move |e: &TouchpadEvent| {
            s.borrow_mut().push(*e)
        })));
    seen
}

// registration

#[test]
fn add_gesture_refuses_overshadowed_gestures_with_the_documented_text() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    let tg = trackpad_gestures().pin();

    add(&tg, &log, 3, D::Swipe, MODIFIER_NONE).unwrap();
    assert_eq!(
        add(&tg, &log, 3, D::Left, MODIFIER_NONE).unwrap_err(),
        "Gesture will be overshadowed by a previous gesture. Previous SWIPE shadows new LEFT"
    );
    assert_eq!(
        add(&tg, &log, 3, D::Vertical, MODIFIER_NONE).unwrap_err(),
        "Gesture will be overshadowed by a previous gesture. Previous SWIPE shadows new VERTICAL"
    );
    // other fingers, other modifiers, or a pinch: no shadow
    add(&tg, &log, 4, D::Left, MODIFIER_NONE).unwrap();
    add(&tg, &log, 3, D::Left, MODIFIER_META).unwrap();
    add(&tg, &log, 3, D::Pinch, MODIFIER_NONE).unwrap();
    assert_eq!(
        add(&tg, &log, 3, D::PinchIn, MODIFIER_NONE).unwrap_err(),
        "Gesture will be overshadowed by a previous gesture. Previous PINCH shadows new PINCH_IN"
    );

    // only an earlier gesture shadows a later one
    add(&tg, &log, 5, D::Left, MODIFIER_NONE).unwrap();
    add(&tg, &log, 5, D::Horizontal, MODIFIER_NONE).unwrap();
    assert_eq!(
        add(&tg, &log, 5, D::Right, MODIFIER_NONE).unwrap_err(),
        "Gesture will be overshadowed by a previous gesture. Previous HORIZONTAL shadows new RIGHT"
    );
    add(&tg, &log, 6, D::PinchOut, MODIFIER_NONE).unwrap();
    add(&tg, &log, 6, D::Pinch, MODIFIER_NONE).unwrap();
    assert_eq!(tg.gestures().len(), 8);
}

#[test]
fn remove_gesture_matches_every_field() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    let tg = trackpad_gestures().pin();

    tg.add_gesture(probe(&log, false), 3, D::Left, MODIFIER_NONE, 1.5, true)
        .unwrap();
    assert_eq!(
        tg.remove_gesture(3, D::Left, MODIFIER_NONE, 1.0, true)
            .unwrap_err(),
        "Can't remove a non-existent gesture"
    );
    assert_eq!(
        tg.remove_gesture(3, D::Left, MODIFIER_NONE, 1.5, false)
            .unwrap_err(),
        "Can't remove a non-existent gesture"
    );
    tg.remove_gesture(3, D::Left, MODIFIER_NONE, 1.5, true)
        .unwrap();
    assert!(tg.gestures().is_empty());
    assert_eq!(tg.bindings().iter().count(), 0, "the binding went with it");
    // the place is free again
    add(&tg, &log, 3, D::Left, MODIFIER_NONE).unwrap();
}

#[test]
fn clear_gestures_keeps_the_built_in_bindings() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    let tg = trackpad_gestures().pin();
    tg.set_builtin_bindings(true, true, true);
    let builtins = tg.bindings().iter().count();
    add(&tg, &log, 3, D::Swipe, MODIFIER_NONE).unwrap();
    add(&tg, &log, 4, D::Pinch, MODIFIER_NONE).unwrap();
    assert_eq!(tg.bindings().iter().count(), builtins + 2);
    tg.clear_gestures();
    assert!(tg.gestures().is_empty());
    assert_eq!(tg.bindings().iter().count(), builtins);
}

#[test]
fn directions_map_to_bindings_with_the_documented_pinch_names() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    let tg = trackpad_gestures().pin();
    let cases = [
        (D::Swipe, Trigger::TouchpadSwipe, DirectionFilter::Any),
        (D::Left, Trigger::TouchpadSwipe, DirectionFilter::Left),
        (D::Right, Trigger::TouchpadSwipe, DirectionFilter::Right),
        (D::Up, Trigger::TouchpadSwipe, DirectionFilter::Up),
        (D::Down, Trigger::TouchpadSwipe, DirectionFilter::Down),
        (
            D::Horizontal,
            Trigger::TouchpadSwipe,
            DirectionFilter::Horizontal,
        ),
        (
            D::Vertical,
            Trigger::TouchpadSwipe,
            DirectionFilter::Vertical,
        ),
        (D::Pinch, Trigger::TouchpadPinch, DirectionFilter::Any),
        // PinchIn is a growing scale, hypertk's PinchOut
        (
            D::PinchIn,
            Trigger::TouchpadPinch,
            DirectionFilter::PinchOut,
        ),
        (
            D::PinchOut,
            Trigger::TouchpadPinch,
            DirectionFilter::PinchIn,
        ),
    ];
    for (i, (dir, trigger, filter)) in cases.iter().enumerate() {
        tg.add_gesture(
            probe(&log, false),
            2 + i,
            *dir,
            MODIFIER_META,
            1.0,
            i % 2 == 0,
        )
        .unwrap();
        let g = tg.gestures().last().cloned().unwrap();
        let binding = *tg.bindings().get(g.binding.get().unwrap()).unwrap();
        assert_eq!(
            binding,
            Binding {
                trigger: *trigger,
                fingers: 2 + i as u32,
                direction: *filter,
                modifiers: u32::from(MODIFIER_META.value()),
                ignore_inhibit: i % 2 == 0,
            },
            "{dir:?}"
        );
    }
    assert_eq!(tg.dir_for_string("ZoomIn"), D::PinchIn);
    assert_eq!(tg.dir_for_string("zoomout"), D::PinchOut);
    assert_eq!(tg.dir_for_string("t"), D::Up);
    assert_eq!(tg.dir_for_string("horiz"), D::Horizontal);
    assert_eq!(tg.dir_for_string("diagonal"), D::None);
    assert_eq!(tg.string_for_dir(D::None), "ERROR");
}

// routing

#[test]
fn a_swipe_begins_at_the_threshold_with_the_update_that_crossed_it() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    let tg = trackpad_gestures().pin();
    tg.add_gesture(
        probe(&log, false),
        3,
        D::Horizontal,
        MODIFIER_NONE,
        2.0,
        false,
    )
    .unwrap();
    drop(tg);
    let routes = watch_routes();
    let client = watch_client();

    feed(&[
        swipe_begin(0, 3),
        swipe_update(10, 3, 2.0, 0.0),
        swipe_update(20, 3, 2.0, 0.0),
    ]);
    assert!(log.borrow().is_empty(), "pending below 5 units");
    assert!(client.borrow().is_empty(), "held while pending");
    assert_eq!(
        G_GESTURE_RECOGNITION.pin().touchpad_client_mode(),
        TouchpadClientMode::Holding
    );

    feed(&[swipe_update(30, 3, 2.0, 0.0)]);
    // begin and update with the same event, the actual direction (not direction-sensitive)
    assert_eq!(
        *log.borrow(),
        vec![
            "begin Right swipe 30 2 0 f3 x2".to_string(),
            "update Right swipe 30 2 0".to_string()
        ]
    );
    // the binding owns it; the client gets the gesture too, as it is sent every event
    assert_eq!(routes.borrow().len(), 1);
    assert!(matches!(routes.borrow()[0].2, Owner::Binding(_)));
    assert_eq!(
        client.borrow().len(),
        4,
        "held begin and updates replayed, then the current update"
    );
    assert_eq!(client.borrow()[0], swipe_begin(0, 3));
    assert_eq!(
        G_GESTURE_RECOGNITION.pin().touchpad_client_mode(),
        TouchpadClientMode::Forward
    );

    feed(&[swipe_update(40, 3, -1.0, 3.0), swipe_end(50, 3, false)]);
    assert_eq!(log.borrow()[2], "update Right swipe 40 -1 3");
    // the end carries the configured direction
    assert_eq!(log.borrow()[3], "end Horizontal swipe 50 false");
    assert_eq!(client.borrow().len(), 6);
    assert_eq!(*client.borrow().last().unwrap(), swipe_end(50, 3, false));
    assert!(!trackpad_gestures().pin().active_gesture().valid());
}

#[test]
fn a_direction_sensitive_gesture_is_updated_with_its_configured_direction() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    trackpad_gestures()
        .pin()
        .add_gesture(probe(&log, true), 4, D::Vertical, MODIFIER_NONE, 1.0, false)
        .unwrap();

    feed(&[
        swipe_begin(0, 4),
        swipe_update(5, 4, 0.0, -6.0),
        swipe_end(9, 4, true),
    ]);
    assert_eq!(
        *log.borrow(),
        vec![
            "begin Up swipe 5 0 -6 f4 x1".to_string(),
            "update Vertical swipe 5 0 -6".to_string(),
            "end Vertical swipe 9 true".to_string(),
        ]
    );
}

#[test]
fn an_unrecognised_swipe_goes_to_the_client_whole() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    add(&trackpad_gestures().pin(), &log, 3, D::Swipe, MODIFIER_NONE).unwrap();
    let routes = watch_routes();
    let client = watch_client();

    feed(&[
        swipe_begin(0, 3),
        swipe_update(10, 3, 1.0, 1.0),
        swipe_end(20, 3, false),
    ]);
    assert!(log.borrow().is_empty());
    assert!(routes.borrow().is_empty(), "nothing was recognised");
    assert_eq!(
        *client.borrow(),
        vec![
            swipe_begin(0, 3),
            swipe_update(10, 3, 1.0, 1.0),
            swipe_end(20, 3, false)
        ]
    );
    assert_eq!(
        G_GESTURE_RECOGNITION.pin().touchpad_client_mode(),
        TouchpadClientMode::Idle
    );
}

#[test]
fn a_swipe_without_a_matching_binding_belongs_to_nobody() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    let tg = trackpad_gestures().pin();
    // other fingers, another direction, other modifiers
    add(&tg, &log, 4, D::Right, MODIFIER_NONE).unwrap();
    add(&tg, &log, 3, D::Left, MODIFIER_NONE).unwrap();
    add(&tg, &log, 3, D::Right, MODIFIER_META).unwrap();
    drop(tg);
    let routes = watch_routes();
    let client = watch_client();

    feed(&[
        swipe_begin(0, 3),
        swipe_update(10, 3, 6.0, 0.0),
        swipe_update(20, 3, 1.0, 0.0),
        swipe_end(30, 3, false),
    ]);
    assert!(log.borrow().is_empty());
    assert_eq!(routes.borrow().len(), 3);
    assert!(routes.borrow().iter().all(|(_, _, o)| *o == Owner::Nobody));
    assert_eq!(client.borrow().len(), 4);
}

#[test]
fn pinches_use_the_documented_names_for_the_direction() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    // PinchOut: the scale falls below 1
    add(
        &trackpad_gestures().pin(),
        &log,
        2,
        D::PinchOut,
        MODIFIER_NONE,
    )
    .unwrap();

    feed(&[
        TouchpadEvent::PinchBegin {
            time: ms(0),
            fingers: 2,
        },
        pinch_update(10, 2, 0.95),
    ]);
    assert!(log.borrow().is_empty(), "|0.95 - 1| < 0.1");
    feed(&[pinch_update(20, 2, 0.85)]);
    assert_eq!(
        *log.borrow(),
        vec![
            "begin PinchOut pinch 20 0.85 f2 x1".to_string(),
            "update PinchOut pinch 20 0.85".to_string()
        ]
    );
    feed(&[TouchpadEvent::PinchEnd {
        time: ms(30),
        fingers: 2,
        cancelled: false,
    }]);
    assert_eq!(log.borrow()[2], "end PinchOut pinch 30 false");

    // a growing pinch is pinchin: no binding
    let routes = watch_routes();
    feed(&[
        TouchpadEvent::PinchBegin {
            time: ms(40),
            fingers: 2,
        },
        pinch_update(50, 2, 1.2),
    ]);
    assert_eq!(log.borrow().len(), 3);
    assert_eq!(routes.borrow()[0].2, Owner::Nobody);
}

#[test]
fn a_new_libinput_begin_ends_the_active_gesture_cancelled() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    add(&trackpad_gestures().pin(), &log, 3, D::Swipe, MODIFIER_NONE).unwrap();

    feed(&[swipe_begin(0, 3), swipe_update(10, 3, 0.0, 9.0)]);
    // libinput changes the finger count by a new begin
    feed(&[swipe_begin(20, 4)]);
    assert_eq!(log.borrow().last().unwrap(), "end Swipe swipe 20 true");
    assert!(!trackpad_gestures().pin().active_gesture().valid());
}

#[test]
fn gestures_go_to_no_binding_while_the_session_is_locked() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    add(&trackpad_gestures().pin(), &log, 3, D::Swipe, MODIFIER_NONE).unwrap();
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
    let routes = watch_routes();

    feed(&[
        swipe_begin(0, 3),
        swipe_update(10, 3, 9.0, 0.0),
        swipe_end(20, 3, false),
    ]);
    assert!(log.borrow().is_empty());
    assert!(routes.borrow().iter().all(|(_, _, o)| *o == Owner::Nobody));
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn only_gestures_with_disable_inhibit_act_while_shortcuts_are_inhibited() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    let tg = trackpad_gestures().pin();
    tg.add_gesture(probe(&log, false), 3, D::Swipe, MODIFIER_NONE, 1.0, false)
        .unwrap();
    tg.add_gesture(probe(&log, false), 4, D::Swipe, MODIFIER_NONE, 1.0, true)
        .unwrap();
    let three = GestureKind::TouchpadSwipe {
        fingers: 3,
        direction: hypertk_gestures::Direction::Left,
    };
    let four = GestureKind::TouchpadSwipe {
        fingers: 4,
        direction: hypertk_gestures::Direction::Left,
    };
    let bindings = tg.bindings();
    assert!(bindings.find(&three, 0, false).is_some());
    assert!(bindings.find(&three, 0, true).is_none());
    assert!(bindings.find(&four, 0, true).is_some());

    // no client inhibits shortcuts here: the context says so
    let ctx = tg.route_context(false);
    assert!(!ctx.shortcuts_inhibited);
    assert!(!ctx.locked);
    assert_eq!(ctx.modifiers, 0);
    // touchscreens route with no modifiers and no inhibitor
    let touch = tg.route_context(true);
    assert_eq!(touch.modifiers, 0);
    assert!(!touch.shortcuts_inhibited);
}

#[test]
fn holds_reach_the_client_and_no_binding() {
    let _d = Desk::new();
    let routes = watch_routes();
    let client = watch_client();

    feed(&[
        TouchpadEvent::HoldBegin {
            time: ms(0),
            fingers: 2,
        },
        TouchpadEvent::HoldEnd {
            time: ms(100),
            fingers: 2,
            cancelled: true,
        },
    ]);
    assert_eq!(routes.borrow().len(), 2);
    assert!(matches!(
        routes.borrow()[0].0,
        GestureKind::TouchpadHold { fingers: 2 }
    ));
    assert!(routes.borrow().iter().all(|(_, _, o)| *o == Owner::Nobody));
    assert_eq!(client.borrow().len(), 2);
}

#[test]
fn updates_without_a_begin_go_to_the_client_as_they_are_sent() {
    let _d = Desk::new();
    let client = watch_client();
    feed(&[swipe_update(0, 3, 4.0, 4.0)]);
    assert_eq!(*client.borrow(), vec![swipe_update(0, 3, 4.0, 4.0)]);
}

#[test]
fn reset_ends_the_active_gesture_cancelled() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    add(&trackpad_gestures().pin(), &log, 3, D::Swipe, MODIFIER_NONE).unwrap();
    let client = watch_client();
    feed(&[swipe_begin(0, 3), swipe_update(10, 3, 9.0, 0.0)]);
    G_GESTURE_RECOGNITION.pin().reset(ms(20));
    assert_eq!(log.borrow().last().unwrap(), "end Swipe swipe 20 true");
    // the client's open swipe ends cancelled too
    assert_eq!(
        *client.borrow().last().unwrap(),
        TouchpadEvent::SwipeEnd {
            time: ms(20),
            fingers: 0,
            cancelled: true
        }
    );
}

// the embedded shell (docs/DESKTOP.md, section 4.6: the begin is offered to the shell first)

/// Starts a test shell that consumes every gesture offered to it when `take`
/// is set, and passes them on otherwise.
fn shell(take: bool) -> embed_support::SharedLog {
    let log = embed_support::new_log();
    let hooks = embed_support::Hooks {
        on_input: Some(Box::new(move |_, _, e| match e {
            InputEvent::Gesture(_) if take => InputDisposition::Consume,
            _ => InputDisposition::Pass,
        })),
        ..Default::default()
    };
    start_shell(
        embed_support::factory(&log, hooks),
        embed_support::default_policy(),
    );
    log
}

/// The gestures the first shell got, as (phase, kind, source).
fn shell_gestures(log: &embed_support::SharedLog) -> Vec<(GesturePhase, EmbedKind, GestureSource)> {
    log.borrow()
        .inputs_of(0)
        .into_iter()
        .filter_map(|e| match e {
            InputEvent::Gesture(g) => Some((g.phase, g.kind, g.source)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_gesture_the_shell_takes_reaches_neither_the_binding_nor_the_client() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    add(&trackpad_gestures().pin(), &log, 3, D::Swipe, MODIFIER_NONE).unwrap();
    let shell_log = shell(true);
    let routes = watch_routes();
    let client = watch_client();

    feed(&[swipe_begin(0, 3), swipe_update(10, 3, 6.0, 0.0)]);
    assert_eq!(
        G_GESTURE_RECOGNITION.pin().touchpad_client_mode(),
        TouchpadClientMode::Blocked
    );
    feed(&[swipe_update(20, 3, 2.0, 0.0), swipe_end(30, 3, false)]);

    assert!(log.borrow().is_empty(), "the binding is not fed");
    assert_eq!(routes.borrow().len(), 3);
    assert!(
        routes
            .borrow()
            .iter()
            .all(|(_, _, o)| *o == Owner::Consumer)
    );
    assert!(
        client.borrow().is_empty(),
        "the held begin is dropped, the rest never reaches the client"
    );
    // the shell got the begin through its offer and the rest through deliver
    let kind = EmbedKind::Swipe { fingers: 3 };
    assert_eq!(
        shell_gestures(&shell_log),
        vec![
            (GesturePhase::Begin, kind, GestureSource::Touchpad),
            (GesturePhase::Update, kind, GestureSource::Touchpad),
            (GesturePhase::End, kind, GestureSource::Touchpad),
        ]
    );
    assert_eq!(
        G_GESTURE_RECOGNITION.pin().touchpad_client_mode(),
        TouchpadClientMode::Idle
    );
    stop_shell();
}

#[test]
fn a_gesture_the_shell_declines_goes_to_the_binding() {
    let _d = Desk::new();
    let log: Log = Rc::default();
    add(&trackpad_gestures().pin(), &log, 3, D::Swipe, MODIFIER_NONE).unwrap();
    let shell_log = shell(false);
    let routes = watch_routes();
    let client = watch_client();

    feed(&[
        swipe_begin(0, 3),
        swipe_update(10, 3, 0.0, 6.0),
        swipe_end(20, 3, false),
    ]);
    assert_eq!(
        log.borrow().len(),
        3,
        "begin, update and end of the binding"
    );
    assert!(
        routes
            .borrow()
            .iter()
            .all(|(_, _, o)| matches!(o, Owner::Binding(_)))
    );
    assert_eq!(client.borrow().len(), 3);
    // the shell was offered only the begin
    assert_eq!(
        shell_gestures(&shell_log),
        vec![(
            GesturePhase::Begin,
            EmbedKind::Swipe { fingers: 3 },
            GestureSource::Touchpad
        )]
    );
    stop_shell();
}

#[test]
fn a_hold_the_shell_takes_never_reaches_the_client() {
    let _d = Desk::new();
    let shell_log = shell(true);
    let client = watch_client();

    feed(&[
        TouchpadEvent::HoldBegin {
            time: ms(0),
            fingers: 2,
        },
        TouchpadEvent::HoldEnd {
            time: ms(80),
            fingers: 2,
            cancelled: false,
        },
    ]);
    assert!(client.borrow().is_empty());
    let phases: Vec<_> = shell_gestures(&shell_log)
        .into_iter()
        .map(|(p, _, _)| p)
        .collect();
    assert_eq!(phases, vec![GesturePhase::Begin, GesturePhase::End]);
    stop_shell();
}

#[test]
fn a_focused_shortcut_inhibitor_leaves_only_gestures_with_disable_inhibit() {
    let d = Desk::new();
    let log3: Log = Rc::default();
    let log4: Log = Rc::default();
    let tg = trackpad_gestures().pin();
    tg.add_gesture(probe(&log3, false), 3, D::Swipe, MODIFIER_NONE, 1.0, false)
        .unwrap();
    tg.add_gesture(probe(&log4, false), 4, D::Swipe, MODIFIER_NONE, 1.0, true)
        .unwrap();
    drop(tg);

    // a client surface with the keyboard focus inhibits shortcuts
    let (surface, server) = gestures_support::create_surface(&d.env, &d.client, &d.compositor);
    let seat = CcWlSeat::new(
        d.client
            .bind(&hyperwm_test_client::client::wayland::WL_SEAT_INTERFACE, 9),
    );
    let manager = CcZwpKeyboardShortcutsInhibitManagerV1::new(d.client.bind(
        &hyperwm_test_client::client::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
        1,
    ));
    let _inhibitor = manager.send_inhibit_shortcuts(&surface, &seat);
    d.env.roundtrip(&d.client);
    focus_state().raw_surface_focus(server.clone(), WindowSp::null());
    assert!(
        trackpad_gestures()
            .pin()
            .route_context(false)
            .shortcuts_inhibited
    );
    let routes = watch_routes();

    feed(&[
        swipe_begin(0, 3),
        swipe_update(10, 3, 9.0, 0.0),
        swipe_end(20, 3, false),
    ]);
    assert!(log3.borrow().is_empty(), "inhibited");
    assert_eq!(routes.borrow()[0].2, Owner::Nobody);

    feed(&[
        swipe_begin(30, 4),
        swipe_update(40, 4, 9.0, 0.0),
        swipe_end(50, 4, false),
    ]);
    assert_eq!(log4.borrow().len(), 3, "disable_inhibit acts anyway");

    // binds:disable_keybind_grabbing ignores the inhibitor
    d.set_option(
        "binds:disable_keybind_grabbing",
        hyperwm_compositor::config::config_value::ConfigData::Bool(true),
    );
    assert!(
        !trackpad_gestures()
            .pin()
            .route_context(false)
            .shortcuts_inhibited
    );
    feed(&[
        swipe_begin(60, 3),
        swipe_update(70, 3, 9.0, 0.0),
        swipe_end(80, 3, false),
    ]);
    assert_eq!(log3.borrow().len(), 3);
    focus_state().raw_surface_focus(Sp::null(), WindowSp::null());
}
