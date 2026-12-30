// HyperWM tests of the touchscreen side of the gesture recognition
// (docs/DESKTOP.md, section 4.6): the recogniser's configuration from the
// options, the touch workspace swipe as the built-in binding of the workspace
// edges, the bottom edge swipe and the long press as built-in bindings, the
// deadline, the lock, multi-finger gestures with no binding, and a removed
// device. Expected values come from the touch handling's rules (the edge zones
// are gaps_out + border_size wide, the update is
// `SWIPEDISTANCE * (from_end ? 1 - POSITION : -POSITION)`), from the workspace
// swipe gesture's rule (the switch past
// `workspace_swipe_distance * workspace_swipe_cancel_ratio`) and from
// docs/api/hypertk-gestures.md.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

#[path = "embed_support/mod.rs"]
mod embed_support;
mod gestures_support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gestures_support::{Desk, ms, test_touch};
use hypertk_gestures::{Edge, GestureEvent, GestureKind, Owner, Phase, Routed, TouchEvent, Vec2};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::devices::i_touch::ITouch;
use hyperwm_compositor::embed::registration::{start_shell, stop_shell};
use hyperwm_compositor::managers::input::gesture_recognition::{
    G_GESTURE_RECOGNITION, GestureRecognition,
};
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::input::trackpad::trackpad_gestures::{
    BuiltInGesture, trackpad_gestures,
};
use hyperwm_compositor::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_embed::gesture::{GesturePhase, GestureSource};
use hyperwm_embed::input::{InputDisposition, InputEvent};
use hyperwm_utils::memory::Sp;

type Routes = Rc<RefCell<Vec<(GestureKind, Phase, Owner)>>>;

fn watch_routes() -> Routes {
    let seen: Routes = Rc::default();
    let s = seen.clone();
    trackpad_gestures().pin().set_route_observer(Some(Rc::new(
        move |e: &GestureEvent, r: &Routed| {
            s.borrow_mut().push((e.kind, e.phase, r.owner));
        },
    )));
    seen
}

fn builtin(owner: Owner) -> Option<BuiltInGesture> {
    match owner {
        Owner::Binding(id) => trackpad_gestures().pin().builtin_for(id),
        _ => None,
    }
}

fn touch(device: &Sp<dyn ITouch>, events: &[TouchEvent]) {
    let recognition = G_GESTURE_RECOGNITION.pin();
    for e in events {
        recognition.touch_event(device.clone(), *e);
        if !matches!(e, TouchEvent::Frame { .. }) {
            recognition.touch_event(device.clone(), TouchEvent::Frame { time: e.time() });
        }
    }
}

fn down(t: u64, slot: i32, x: f64, y: f64) -> TouchEvent {
    TouchEvent::Down {
        time: ms(t),
        slot,
        position: Vec2::new(x, y),
    }
}

fn motion(t: u64, slot: i32, x: f64, y: f64) -> TouchEvent {
    TouchEvent::Motion {
        time: ms(t),
        slot,
        position: Vec2::new(x, y),
    }
}

fn up(t: u64, slot: i32) -> TouchEvent {
    TouchEvent::Up { time: ms(t), slot }
}

fn consumed(device: &Sp<dyn ITouch>, slot: i32) -> bool {
    G_INPUT_MANAGER
        .pin()
        .touch_data
        .borrow()
        .consumed_touches
        .iter()
        .any(|t| t.device == *device && t.id == slot)
}

#[test]
fn the_touch_configuration_follows_the_options() {
    let d = Desk::new();
    let c = GestureRecognition::touch_config(&d.monitor);
    // every built-in is off by default (standalone HyperWM enables no built-in gesture by default)
    assert!(
        !c.edges.left.enabled
            && !c.edges.right.enabled
            && !c.edges.top.enabled
            && !c.edges.bottom.enabled
    );
    assert!(c.long_press.is_none());

    d.set_option("gestures:workspace_swipe_touch", ConfigData::Bool(true));
    let c = GestureRecognition::touch_config(&d.monitor);
    // gaps_out 20 + border_size 1, inward only, left and right (horizontal workspace animations)
    for zone in [c.edges.left, c.edges.right] {
        assert!(zone.enabled);
        assert_eq!(zone.zone_dp, 21.0);
        assert_eq!(zone.fast_zone_dp, 0.0);
        assert!(!zone.along_edge);
    }
    assert!(!c.edges.top.enabled && !c.edges.bottom.enabled);

    d.set_option("gestures:bottom_swipe_touch", ConfigData::Bool(true));
    d.set_option(
        "gestures:bottom_swipe_touch_fast_zone",
        ConfigData::Int(144),
    );
    d.set_option(
        "input:touchdevice:long_press_right_click",
        ConfigData::Bool(true),
    );
    d.set_option("input:touchdevice:long_press_time", ConfigData::Int(700));
    let c = GestureRecognition::touch_config(&d.monitor);
    assert!(c.edges.bottom.enabled);
    assert_eq!(c.edges.bottom.zone_dp, 32.0);
    assert_eq!(c.edges.bottom.fast_zone_dp, 144.0);
    assert!(c.edges.bottom.along_edge);
    assert_eq!(c.fast_time, Duration::from_millis(30));
    let lp = c.long_press.unwrap();
    assert_eq!(lp.timeout, Duration::from_millis(700));
    assert_eq!(lp.slop_dp, 10.0);

    let out = GestureRecognition::output_info(&d.monitor);
    assert_eq!(out.size, Vec2::new(1920.0, 1080.0));
    assert_eq!(out.px_per_dp, 1.0);
}

#[test]
fn the_built_in_bindings_follow_the_options_on_reload() {
    let d = Desk::new();
    let tg = trackpad_gestures().pin();
    assert_eq!(tg.bindings().iter().count(), 0);
    drop(tg);

    d.set_option("gestures:workspace_swipe_touch", ConfigData::Bool(true));
    d.set_option("gestures:bottom_swipe_touch", ConfigData::Bool(true));
    d.set_option(
        "input:touchdevice:long_press_right_click",
        ConfigData::Bool(true),
    );
    G_GESTURE_RECOGNITION.pin().reload_config();
    let tg = trackpad_gestures().pin();
    let kinds: Vec<_> = tg
        .bindings()
        .iter()
        .map(|(id, _)| tg.builtin_for(id).unwrap())
        .collect();
    // the bottom edge wins over its workspace edge
    assert_eq!(
        kinds,
        vec![
            BuiltInGesture::BottomSwipe,
            BuiltInGesture::WorkspaceEdge(Edge::Left),
            BuiltInGesture::WorkspaceEdge(Edge::Right),
            BuiltInGesture::WorkspaceEdge(Edge::Top),
            BuiltInGesture::LongPress,
        ]
    );
}

#[test]
fn a_swipe_in_from_the_right_edge_switches_to_the_next_workspace() {
    let d = Desk::with_options(&[("gestures:workspace_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("");
    let routes = watch_routes();

    // 5 px from the right edge: inside gaps_out + border_size
    touch(&dev, &[down(0, 0, 1915.0, 500.0)]);
    assert!(
        !unified_workspace_swipe().pin().is_gesture_in_progress(),
        "not before the slop"
    );
    touch(&dev, &[motion(10, 0, 1905.0, 500.0)]);
    assert_eq!(
        routes.borrow()[0].0,
        GestureKind::EdgeSwipe { edge: Edge::Right }
    );
    assert_eq!(
        builtin(routes.borrow()[0].2),
        Some(BuiltInGesture::WorkspaceEdge(Edge::Right))
    );
    let swipe = unified_workspace_swipe().pin();
    assert!(swipe.is_gesture_in_progress());
    assert!(swipe.workspace_begin() == d.workspaces[0]);
    // the touch was taken from the client
    assert!(consumed(&dev, 0));
    // the first update: 300 * (1 - 1905 / 1920)
    assert!(
        (swipe.current_delta() - 300.0 * (1.0 - 1905.0 / 1920.0)).abs() < 1e-6,
        "{}",
        swipe.current_delta()
    );
    drop(swipe);

    touch(&dev, &[motion(20, 0, 300.0, 500.0)]);
    let expected = 300.0 * (1.0 - 300.0 / 1920.0);
    assert!((unified_workspace_swipe().pin().current_delta() - expected).abs() < 1e-6);
    // the next workspace is previewed beside the current one
    let offset = d.workspaces[1].render_offset.pin().value();
    assert!(
        (offset.x - ((-expected / 300.0) * 1920.0 + 1920.0)).abs() < 1e-6,
        "{offset:?}"
    );

    touch(&dev, &[up(30, 0)]);
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
    assert!(
        d.monitor.active_workspace.get() == d.workspaces[1],
        "past half of the distance: switched"
    );
}

#[test]
fn a_short_edge_swipe_reverts() {
    let d = Desk::with_options(&[("gestures:workspace_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("");
    touch(
        &dev,
        &[
            down(0, 0, 1915.0, 500.0),
            motion(100, 0, 1905.0, 500.0),
            motion(200, 0, 1890.0, 500.0),
        ],
    );
    assert!(unified_workspace_swipe().pin().is_gesture_in_progress());
    touch(&dev, &[up(300, 0)]);
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
    assert!(d.monitor.active_workspace.get() == d.workspaces[0]);
}

#[test]
fn a_cancelled_edge_swipe_is_cancelled() {
    let d = Desk::with_options(&[("gestures:workspace_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("");
    touch(
        &dev,
        &[
            down(0, 0, 1915.0, 500.0),
            motion(10, 0, 1905.0, 500.0),
            motion(20, 0, 100.0, 500.0),
        ],
    );
    assert!(unified_workspace_swipe().pin().is_gesture_in_progress());
    touch(
        &dev,
        &[TouchEvent::Cancel {
            time: ms(30),
            slot: 0,
        }],
    );
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
    assert!(
        d.monitor.active_workspace.get() == d.workspaces[0],
        "a cancelled gesture decides nothing"
    );
}

#[test]
fn a_removed_device_cancels_its_edge_swipe() {
    let _d = Desk::with_options(&[("gestures:workspace_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("");
    touch(&dev, &[down(0, 0, 5.0, 500.0), motion(10, 0, 15.0, 500.0)]);
    assert!(unified_workspace_swipe().pin().is_gesture_in_progress());
    G_GESTURE_RECOGNITION
        .pin()
        .update_touch_device(dev.clone(), None);
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
}

#[test]
fn edge_swipes_are_left_alone_without_the_option() {
    let _d = Desk::new();
    let dev = test_touch("");
    let routes = watch_routes();
    touch(
        &dev,
        &[
            down(0, 0, 1915.0, 500.0),
            motion(10, 0, 1800.0, 500.0),
            up(20, 0),
        ],
    );
    assert!(routes.borrow().is_empty());
    assert!(!consumed(&dev, 0));
}

#[test]
fn the_bottom_edge_swipe_takes_the_finger_from_the_client() {
    let _d = Desk::with_options(&[("gestures:bottom_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("");
    let routes = watch_routes();

    // 10 px above the bottom edge, inside the 32 px zone; 5 px up is within the slop
    touch(
        &dev,
        &[down(0, 3, 960.0, 1070.0), motion(10, 3, 960.0, 1065.0)],
    );
    assert!(routes.borrow().is_empty());
    touch(&dev, &[motion(20, 3, 960.0, 1050.0)]);
    assert_eq!(routes.borrow().len(), 1);
    assert_eq!(
        routes.borrow()[0].0,
        GestureKind::EdgeSwipe { edge: Edge::Bottom }
    );
    assert_eq!(
        builtin(routes.borrow()[0].2),
        Some(BuiltInGesture::BottomSwipe)
    );
    assert!(
        consumed(&dev, 3),
        "the bottom swipe: the client sees no more of the finger"
    );

    touch(&dev, &[motion(30, 3, 980.0, 900.0), up(40, 3)]);
    let r = routes.borrow();
    assert_eq!(r.last().unwrap().1, Phase::End { cancelled: false });
    assert_eq!(
        builtin(r.last().unwrap().2),
        Some(BuiltInGesture::BottomSwipe)
    );
}

#[test]
fn a_finger_moving_down_into_the_bottom_edge_is_no_swipe() {
    let _d = Desk::with_options(&[("gestures:bottom_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("");
    let routes = watch_routes();
    touch(
        &dev,
        &[
            down(0, 0, 960.0, 1060.0),
            motion(10, 0, 960.0, 1075.0),
            motion(20, 0, 960.0, 1000.0),
        ],
    );
    assert!(routes.borrow().is_empty());
    assert!(!consumed(&dev, 0));
}

#[test]
fn a_resting_finger_becomes_a_long_press_at_the_deadline() {
    let _d = Desk::with_options(&[(
        "input:touchdevice:long_press_right_click",
        ConfigData::Bool(true),
    )]);
    let dev = test_touch("");
    let routes = watch_routes();

    touch(&dev, &[down(1000, 0, 500.0, 500.0)]);
    let recognition = G_GESTURE_RECOGNITION.pin();
    assert_eq!(recognition.next_deadline(), Some(ms(1500)));
    recognition.on_time(ms(1499));
    assert!(routes.borrow().is_empty());
    recognition.on_time(ms(1500));
    assert_eq!(routes.borrow().len(), 1);
    assert_eq!(routes.borrow()[0].0, GestureKind::LongPress);
    assert_eq!(routes.borrow()[0].1, Phase::Begin);
    assert_eq!(
        builtin(routes.borrow()[0].2),
        Some(BuiltInGesture::LongPress)
    );
    drop(recognition);

    touch(&dev, &[up(1600, 0)]);
    assert_eq!(
        routes.borrow().last().unwrap().1,
        Phase::End { cancelled: false }
    );
}

#[test]
fn cancel_long_press_drops_the_waiting_press() {
    let _d = Desk::with_options(&[(
        "input:touchdevice:long_press_right_click",
        ConfigData::Bool(true),
    )]);
    let dev = test_touch("");
    let routes = watch_routes();
    touch(&dev, &[down(0, 0, 500.0, 500.0)]);
    // the long press through the input manager's dispatcher action
    G_INPUT_MANAGER.pin().cancel_touch_long_press();
    let recognition = G_GESTURE_RECOGNITION.pin();
    assert!(!recognition.cancel_long_press(), "nothing waits any more");
    assert_eq!(recognition.next_deadline(), None);
    recognition.on_time(ms(600));
    assert!(routes.borrow().is_empty());
}

#[test]
fn no_long_press_while_locked_or_after_moving() {
    let _d = Desk::with_options(&[(
        "input:touchdevice:long_press_right_click",
        ConfigData::Bool(true),
    )]);
    let dev = test_touch("");
    let routes = watch_routes();

    // a move farther than the slop of 10
    touch(
        &dev,
        &[down(0, 0, 500.0, 500.0), motion(100, 0, 511.0, 500.0)],
    );
    G_GESTURE_RECOGNITION.pin().on_time(ms(600));
    touch(&dev, &[up(700, 0)]);
    assert!(routes.borrow().is_empty());

    // locked
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    touch(&dev, &[down(1000, 1, 500.0, 500.0)]);
    G_GESTURE_RECOGNITION.pin().on_time(ms(1600));
    assert!(routes.borrow().is_empty());
    touch(&dev, &[up(1700, 1)]);
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

#[test]
fn a_three_finger_touch_swipe_has_no_binding() {
    let _d = Desk::with_options(&[("gestures:workspace_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("");
    let routes = watch_routes();
    let recognition = G_GESTURE_RECOGNITION.pin();
    for (slot, x) in [(0, 800.0), (1, 900.0), (2, 1000.0)] {
        recognition.touch_event(dev.clone(), down(0, slot, x, 600.0));
    }
    recognition.touch_event(dev.clone(), TouchEvent::Frame { time: ms(0) });
    for (slot, x) in [(0, 800.0), (1, 900.0), (2, 1000.0)] {
        recognition.touch_event(dev.clone(), motion(10, slot, x, 570.0));
    }
    recognition.touch_event(dev.clone(), TouchEvent::Frame { time: ms(10) });
    drop(recognition);
    assert_eq!(routes.borrow().len(), 1);
    assert!(matches!(
        routes.borrow()[0].0,
        GestureKind::TouchSwipe { fingers: 3, .. }
    ));
    assert_eq!(routes.borrow()[0].2, Owner::Nobody);
    assert!(
        !consumed(&dev, 0),
        "nobody owns it: the touches stay with the client"
    );
}

#[test]
fn the_convenience_entry_points_scale_normalized_positions() {
    let _d = Desk::with_options(&[("gestures:workspace_swipe_touch", ConfigData::Bool(true))]);
    let dev = test_touch("A-1");
    assert!(GestureRecognition::touch_monitor(&dev).valid());
    let recognition = G_GESTURE_RECOGNITION.pin();
    recognition.on_touch_down(&hyperwm_compositor::devices::i_touch::TouchDownEvent {
        time_ms: 0,
        touch_id: 0,
        pos: hyperwm_utils::math::Vector2D::new(1915.0 / 1920.0, 0.5),
        device: dev.clone(),
    });
    recognition.on_touch_frame(&dev);
    recognition.on_touch_move(
        &hyperwm_compositor::devices::i_touch::TouchMotionEvent {
            time_ms: 10,
            touch_id: 0,
            pos: hyperwm_utils::math::Vector2D::new(1905.0 / 1920.0, 0.5),
        },
        &dev,
    );
    recognition.on_touch_frame(&dev);
    assert!(unified_workspace_swipe().pin().is_gesture_in_progress());
    recognition.on_touch_cancel(
        &hyperwm_compositor::devices::i_touch::TouchCancelEvent {
            time_ms: 20,
            touch_id: 0,
        },
        &dev,
    );
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
}

// the embedded shell (docs/DESKTOP.md, section 4.6)

/// Starts a test shell that consumes every gesture offered to it.
fn shell_taking_gestures() -> embed_support::SharedLog {
    let log = embed_support::new_log();
    let hooks = embed_support::Hooks {
        on_input: Some(Box::new(|_, _, e| match e {
            InputEvent::Gesture(_) => InputDisposition::Consume,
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

#[test]
fn the_shell_takes_a_bottom_edge_swipe_before_the_built_in_binding() {
    let _d = Desk::with_options(&[("gestures:bottom_swipe_touch", ConfigData::Bool(true))]);
    let shell_log = shell_taking_gestures();
    let dev = test_touch("");
    let routes = watch_routes();

    touch(
        &dev,
        &[down(0, 2, 960.0, 1070.0), motion(10, 2, 960.0, 1050.0)],
    );
    assert_eq!(routes.borrow().len(), 1);
    assert_eq!(routes.borrow()[0].2, Owner::Consumer);
    // the shell owns the finger: the client's touch is cancelled
    assert!(consumed(&dev, 2));
    // the built-in action (the bottom swipe) runs only for a gesture its binding owns
    assert!(builtin(routes.borrow()[0].2).is_none());

    touch(&dev, &[motion(20, 2, 960.0, 900.0), up(30, 2)]);
    assert!(
        routes
            .borrow()
            .iter()
            .all(|(_, _, o)| *o == Owner::Consumer)
    );
    let gestures: Vec<_> = shell_log
        .borrow()
        .inputs_of(0)
        .into_iter()
        .filter_map(|e| match e {
            InputEvent::Gesture(g) => Some(g),
            _ => None,
        })
        .collect();
    let phases: Vec<_> = gestures.iter().map(|g| g.phase).collect();
    assert_eq!(phases.first(), Some(&GesturePhase::Begin));
    assert_eq!(phases.last(), Some(&GesturePhase::End));
    assert!(
        phases[1..phases.len() - 1]
            .iter()
            .all(|p| *p == GesturePhase::Update)
    );
    assert!(
        gestures
            .iter()
            .all(|g| g.source == GestureSource::Touchscreen)
    );
    stop_shell();
}

#[test]
fn the_shell_takes_a_workspace_edge_swipe_and_no_workspace_moves() {
    let d = Desk::with_options(&[("gestures:workspace_swipe_touch", ConfigData::Bool(true))]);
    let _shell_log = shell_taking_gestures();
    let dev = test_touch("");
    let routes = watch_routes();

    touch(
        &dev,
        &[
            down(0, 0, 1915.0, 500.0),
            motion(10, 0, 1700.0, 500.0),
            motion(20, 0, 800.0, 500.0),
            up(30, 0),
        ],
    );
    assert!(
        routes
            .borrow()
            .iter()
            .all(|(_, _, o)| *o == Owner::Consumer)
    );
    assert!(consumed(&dev, 0));
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
    assert!(d.monitor.active_workspace.get() == d.workspaces[0]);
    stop_shell();
}
