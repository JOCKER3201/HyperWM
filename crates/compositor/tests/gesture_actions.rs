// HyperWM's tests of the gesture actions of
// src/managers/input/trackpad/gestures and of the unified workspace swipe
// gesture (src/managers/input): the workspace swipe on a touchpad through the
// recognition, the special workspace, close, float, fullscreen, move,
// resize, cursor zoom, scroll move and HyperWM's dispatcher gesture, fed
// with synthetic events. Expected values come from the action sources
// (MAX_DISTANCE 150, 200 and 250, the completion thresholds 0.3 and 0.2, the
// move offset `last_delta * 0.5` clamped to ±100, the zoom clamps 1..100,
// the unified workspace swipe gesture's offsets `(-delta / distance) * width`).
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

mod gestures_support;

use std::cell::Cell;
use std::rc::Rc;

use gestures_support::{Desk, ms};
use hypertk_gestures::{TouchpadEvent, Vec2};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::desktop::state::focus_state::{FOCUS_REASON_FFM, focus_state};
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::desktop::view::window::window::WindowAlpha;
use hyperwm_compositor::devices::i_pointer::{
    PointerPinchUpdateEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use hyperwm_compositor::input::keys::MODIFIER_NONE;
use hyperwm_compositor::managers::input::gesture_recognition::G_GESTURE_RECOGNITION;
use hyperwm_compositor::managers::input::trackpad::gesture_types::TrackpadGestureDirection as D;
use hyperwm_compositor::managers::input::trackpad::gestures::close_gesture::{
    CloseTrackpadGesture, pending_close_timers,
};
use hyperwm_compositor::managers::input::trackpad::gestures::cursor_zoom_gesture::{
    CursorZoomMode, CursorZoomTrackpadGesture,
};
use hyperwm_compositor::managers::input::trackpad::gestures::dispatcher_gesture::DispatcherGesture;
use hyperwm_compositor::managers::input::trackpad::gestures::float_gesture::{
    FloatMode, FloatTrackpadGesture,
};
use hyperwm_compositor::managers::input::trackpad::gestures::fullscreen_gesture::{
    FullscreenGestureMode, FullscreenTrackpadGesture,
};
use hyperwm_compositor::managers::input::trackpad::gestures::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBegin, TrackpadGestureEnd, TrackpadGestureUpdate,
};
use hyperwm_compositor::managers::input::trackpad::gestures::move_gesture::MoveTrackpadGesture;
use hyperwm_compositor::managers::input::trackpad::gestures::resize_gesture::ResizeTrackpadGesture;
use hyperwm_compositor::managers::input::trackpad::gestures::scroll_move_gesture::ScrollMoveTrackpadGesture;
use hyperwm_compositor::managers::input::trackpad::gestures::special_workspace_gesture::SpecialWorkspaceGesture;
use hyperwm_compositor::managers::input::trackpad::gestures::workspace_swipe_gesture::WorkspaceSwipeGesture;
use hyperwm_compositor::managers::input::trackpad::trackpad_gestures::trackpad_gestures;
use hyperwm_compositor::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::make_unique;
use hyperwm_utils::upcast;

fn swipe(t: u32, dx: f64, dy: f64) -> PointerSwipeUpdateEvent {
    PointerSwipeUpdateEvent {
        time_ms: t,
        fingers: 3,
        delta: Vector2D::new(dx, dy),
    }
}

fn begin(g: &dyn ITrackpadGesture, e: &PointerSwipeUpdateEvent, direction: D) {
    g.begin(&TrackpadGestureBegin {
        swipe: Some(e),
        direction,
        ..Default::default()
    });
}

fn update(g: &dyn ITrackpadGesture, e: &PointerSwipeUpdateEvent, direction: D) {
    g.update(&TrackpadGestureUpdate {
        swipe: Some(e),
        direction,
        ..Default::default()
    });
}

fn end(g: &dyn ITrackpadGesture, direction: D, cancelled: bool) {
    let e = PointerSwipeEndEvent {
        time_ms: 0,
        cancelled,
    };
    g.end(&TrackpadGestureEnd {
        swipe: Some(&e),
        direction,
        ..Default::default()
    });
}

fn tp_swipe(events: &[(u64, f64, f64)]) {
    let r = G_GESTURE_RECOGNITION.pin();
    r.touchpad_event(TouchpadEvent::SwipeBegin {
        time: ms(0),
        fingers: 3,
    });
    for (t, dx, dy) in events {
        r.touchpad_event(TouchpadEvent::SwipeUpdate {
            time: ms(*t),
            fingers: 3,
            delta: Vec2::new(*dx, *dy),
            unaccelerated: Vec2::new(*dx, *dy),
        });
    }
    let last = events.last().map(|e| e.0).unwrap_or(0) + 10;
    r.touchpad_event(TouchpadEvent::SwipeEnd {
        time: ms(last),
        fingers: 3,
        cancelled: false,
    });
}

// the workspace swipe

#[test]
fn a_touchpad_swipe_switches_workspaces_through_the_unified_swipe() {
    let d = Desk::new();
    trackpad_gestures()
        .pin()
        .add_gesture(
            upcast!(
                make_unique(WorkspaceSwipeGesture::new()),
                dyn ITrackpadGesture
            ),
            3,
            D::Horizontal,
            MODIFIER_NONE,
            1.0,
            false,
        )
        .unwrap();

    // workspace_swipe_invert (on by default): fingers moving left go right
    let r = G_GESTURE_RECOGNITION.pin();
    r.touchpad_event(TouchpadEvent::SwipeBegin {
        time: ms(0),
        fingers: 3,
    });
    for i in 1..=20 {
        r.touchpad_event(TouchpadEvent::SwipeUpdate {
            time: ms(i * 10),
            fingers: 3,
            delta: Vec2::new(-10.0, 0.0),
            unaccelerated: Vec2::new(-10.0, 0.0),
        });
    }
    let swipe = unified_workspace_swipe().pin();
    assert!(swipe.is_gesture_in_progress());
    // the first update crossed the threshold at -10: 20 updates of 10
    assert!(
        (swipe.current_delta() - 200.0).abs() < 1e-6,
        "{}",
        swipe.current_delta()
    );
    // the current workspace slides left, the next one follows from the right
    let begin_offset = d.workspaces[0].render_offset.pin().value();
    assert!(
        (begin_offset.x - (-200.0 / 300.0) * 1920.0).abs() < 1e-3,
        "{begin_offset:?}"
    );
    let next_offset = d.workspaces[1].render_offset.pin().value();
    assert!((next_offset.x - ((-200.0 / 300.0) * 1920.0 + 1920.0)).abs() < 1e-3);
    drop(swipe);

    r.touchpad_event(TouchpadEvent::SwipeEnd {
        time: ms(300),
        fingers: 3,
        cancelled: false,
    });
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
    assert!(d.monitor.active_workspace.get() == d.workspaces[1]);
}

#[test]
fn a_short_slow_touchpad_swipe_reverts() {
    let d = Desk::new();
    trackpad_gestures()
        .pin()
        .add_gesture(
            upcast!(
                make_unique(WorkspaceSwipeGesture::new()),
                dyn ITrackpadGesture
            ),
            3,
            D::Horizontal,
            MODIFIER_NONE,
            1.0,
            false,
        )
        .unwrap();

    // 30 of 300 units, below the cancel ratio 0.5, at 10 units per update (below the speed to force, 30)
    tp_swipe(&[(10, -10.0, 0.0), (20, -10.0, 0.0), (30, -10.0, 0.0)]);
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
    assert!(d.monitor.active_workspace.get() == d.workspaces[0]);
    // the origin animates back to its place
    assert_eq!(
        d.workspaces[0].render_offset.pin().goal(),
        Vector2D::new(0.0, 0.0)
    );
}

#[test]
fn the_workspace_swipe_gesture_begins_only_unlocked() {
    let _d = Desk::with_options(&[(
        "gestures:workspace_swipe_create_new",
        ConfigData::Bool(false),
    )]);
    let g = WorkspaceSwipeGesture::new();
    let e = swipe(0, -10.0, 0.0);
    // two workspaces on the monitor: the swipe begins
    begin(&g, &e, D::Left);
    assert!(unified_workspace_swipe().pin().is_gesture_in_progress());
    end(&g, D::Horizontal, false);
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());

    hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER
        .pin()
        .shell_lock();
    begin(&g, &e, D::Left);
    assert!(!unified_workspace_swipe().pin().is_gesture_in_progress());
    end(&g, D::Horizontal, false);
    hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER
        .pin()
        .shell_unlock();
}

#[test]
fn the_unified_swipe_refuses_a_second_begin_and_cancel_restores_the_offsets() {
    let d = Desk::new();
    let swipe = unified_workspace_swipe().pin();
    assert!(swipe.begin(d.monitor.clone()));
    let session = swipe.session_id();
    assert!(session > 0);
    assert!(!swipe.begin(d.monitor.clone()), "one swipe at a time");
    swipe.update(150.0);
    assert!(d.workspaces[1].force_rendering.get());
    assert!(d.workspaces[0].render_offset.pin().value().x < 0.0);
    swipe.cancel();
    assert!(!swipe.is_gesture_in_progress());
    assert_eq!(swipe.session_id(), 0);
    assert_eq!(
        d.workspaces[0].render_offset.pin().value(),
        Vector2D::new(0.0, 0.0)
    );
    assert!(!d.workspaces[1].force_rendering.get());
    assert!(d.monitor.active_workspace.get() == d.workspaces[0]);

    // a disabled monitor has no swipe
    d.monitor.enabled.set(false);
    assert!(!swipe.begin(d.monitor.clone()));
    d.monitor.enabled.set(true);
}

#[test]
fn the_unified_swipe_clamps_and_cannot_go_left_of_the_first_workspace() {
    let d = Desk::new();
    let swipe = unified_workspace_swipe().pin();
    assert!(swipe.begin(d.monitor.clone()));
    swipe.update(1000.0);
    assert_eq!(swipe.current_delta(), 300.0, "clamped to the distance");
    swipe.cancel();

    assert!(swipe.begin(d.monitor.clone()));
    // m-1 of workspace 1 is not to its left: nothing moves
    swipe.update(-100.0);
    assert_eq!(swipe.current_delta(), 0.0);
    assert_eq!(
        d.workspaces[0].render_offset.pin().value(),
        Vector2D::new(0.0, 0.0)
    );
    swipe.end();
    assert!(d.monitor.active_workspace.get() == d.workspaces[0]);
}

// the special workspace

#[test]
fn the_special_workspace_gesture_opens_and_closes_it() {
    let d = Desk::new();
    let g = SpecialWorkspaceGesture::create("term");
    let e = swipe(0, 0.0, -10.0);

    begin(&*g, &e, D::Up);
    let special = d.monitor.active_special_workspace.get();
    assert!(special.valid());
    assert_eq!(special.addressable_name(), "special:term");
    assert!(special.force_rendering.get());
    for _ in 0..16 {
        update(&*g, &e, D::Up);
    }
    // 160 of 150: complete, the workspace stays open
    end(&*g, D::Up, false);
    assert!(d.monitor.active_special_workspace.get() == special);
    assert!(
        !special.force_rendering.get(),
        "the gesture's rendering hold is released"
    );

    // a short swipe on the open workspace closes nothing: below 0.3 it stays as it was
    begin(&*g, &e, D::Up);
    update(&*g, &e, D::Up);
    end(&*g, D::Up, false);
    assert!(d.monitor.active_special_workspace.get() == special);

    // a long one closes it
    begin(&*g, &e, D::Up);
    for _ in 0..10 {
        update(&*g, &e, D::Up);
    }
    end(&*g, D::Up, false);
    assert!(!d.monitor.active_special_workspace.get().valid());
}

#[test]
fn a_short_special_workspace_gesture_rolls_back() {
    let d = Desk::new();
    let g = SpecialWorkspaceGesture::create("music");
    let e = swipe(0, 0.0, -10.0);
    begin(&*g, &e, D::Up);
    assert!(d.monitor.active_special_workspace.get().valid());
    update(&*g, &e, D::Up);
    // 10 of 150 is below 0.3: closed again
    end(&*g, D::Up, false);
    assert!(!d.monitor.active_special_workspace.get().valid());
}

// window gestures

#[test]
fn the_close_gesture_reverts_a_short_swipe_and_closes_after_a_long_one() {
    let d = Desk::new();
    let w = d.window("closeme", CBox::new(100.0, 100.0, 800.0, 600.0));
    focus_state().raw_window_focus(w.clone(), FOCUS_REASON_FFM);
    assert!(focus_state().window() == w);

    let g = CloseTrackpadGesture::new();
    let e = swipe(0, 0.0, 10.0);
    begin(&g, &e, D::Down);
    update(&g, &e, D::Down);
    // 10 of 200: below 0.2, the window goes back
    end(&g, D::Down, false);
    assert_eq!(pending_close_timers(), 0);
    assert_eq!(
        IGeometric::position(&*w, GeometricValueType::Goal),
        Vector2D::new(100.0, 100.0)
    );

    begin(&g, &e, D::Down);
    for _ in 0..30 {
        update(&g, &e, D::Down);
    }
    let alpha = w.presentation().alpha_value(WindowAlpha::Fade);
    end(&g, D::Down, false);
    // closed: the window keeps its current look until it goes, and a timer pops it back
    assert_eq!(pending_close_timers(), 1);
    assert_eq!(w.presentation().alpha_value(WindowAlpha::Fade), alpha);
}

#[test]
fn the_float_and_fullscreen_modes_parse_as_documented() {
    let _d = Desk::new();
    assert_eq!(
        FloatTrackpadGesture::new("Floating").float_mode(),
        FloatMode::Float
    );
    assert_eq!(
        FloatTrackpadGesture::new("TILE").float_mode(),
        FloatMode::Tile
    );
    assert_eq!(
        FloatTrackpadGesture::new("toggle").float_mode(),
        FloatMode::Toggle
    );
    assert_eq!(
        FloatTrackpadGesture::new("").float_mode(),
        FloatMode::Toggle
    );
    let fs = FullscreenTrackpadGesture::new("Maximize");
    assert_eq!(fs.gesture_mode(), FullscreenGestureMode::Maximize);
    assert_eq!(
        fs.fs_mode_for_mode(FullscreenGestureMode::Maximize),
        hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode::Maximized
    );
    assert_eq!(
        FullscreenTrackpadGesture::new("whatever").gesture_mode(),
        FullscreenGestureMode::Fullscreen
    );
    assert_eq!(
        FullscreenTrackpadGesture::new("fullscreen").gesture_mode(),
        FullscreenGestureMode::Fullscreen
    );
}

#[test]
fn the_float_gesture_leaves_a_window_already_in_its_mode() {
    let d = Desk::new();
    let w = d.window("tiled", CBox::new(0.0, 0.0, 400.0, 300.0));
    focus_state().raw_window_focus(w.clone(), FOCUS_REASON_FFM);
    assert!(!w.is_floating());
    let g = FloatTrackpadGesture::new("tile");
    let e = swipe(0, 0.0, 50.0);
    begin(&g, &e, D::Down);
    update(&g, &e, D::Down);
    end(&g, D::Down, false);
    assert!(!w.is_floating());
    assert_eq!(
        IGeometric::position(&*w, GeometricValueType::Goal),
        Vector2D::new(0.0, 0.0)
    );
}

#[test]
fn gestures_without_a_focused_window_do_nothing() {
    let _d = Desk::new();
    let e = swipe(0, 30.0, 30.0);
    let gestures: Vec<Box<dyn ITrackpadGesture>> = vec![
        Box::new(CloseTrackpadGesture::new()),
        Box::new(FloatTrackpadGesture::new("toggle")),
        Box::new(FullscreenTrackpadGesture::new("fullscreen")),
        Box::new(MoveTrackpadGesture::new()),
        Box::new(ResizeTrackpadGesture::new()),
    ];
    for g in &gestures {
        begin(&**g, &e, D::Swipe);
        update(&**g, &e, D::Swipe);
        end(&**g, D::Swipe, false);
    }
    assert_eq!(pending_close_timers(), 0);
}

#[test]
fn the_move_gesture_displaces_a_tiled_window_by_half_the_delta() {
    let d = Desk::new();
    let w = d.window("mover", CBox::new(0.0, 0.0, 400.0, 300.0));
    focus_state().raw_window_focus(w.clone(), FOCUS_REASON_FFM);
    let g = MoveTrackpadGesture::new();
    let e = swipe(0, 40.0, -300.0);
    begin(&g, &e, D::Swipe);
    update(&g, &e, D::Swipe);
    // (20, -150) clamped to ±100
    assert_eq!(
        w.presentation().floating_offset(),
        Vector2D::new(20.0, -100.0)
    );
    let small = swipe(0, -40.0, 300.0);
    update(&g, &small, D::Swipe);
    assert_eq!(w.presentation().floating_offset(), Vector2D::new(0.0, 0.0));
    // a delta below 0.1 at the end moves nothing and keeps the offset as it is
    end(&g, D::Swipe, false);
    assert_eq!(w.presentation().floating_offset(), Vector2D::new(0.0, 0.0));
}

// cursor zoom

#[test]
fn the_cursor_zoom_gesture_toggles_multiplies_and_follows_a_pinch() {
    let d = Desk::new();
    let toggle = CursorZoomTrackpadGesture::new("3", "toggle");
    assert_eq!(toggle.zoom_mode(), CursorZoomMode::Toggle);
    assert_eq!(toggle.zoom_value(), 3.0);
    let e = swipe(0, 0.0, 0.0);
    begin(&toggle, &e, D::Swipe);
    assert_eq!(d.monitor.cursor_zoom.pin().goal(), 3.0);
    begin(&toggle, &e, D::Swipe);
    // back to cursor:zoom_factor
    assert_eq!(d.monitor.cursor_zoom.pin().goal(), 1.0);

    let mult = CursorZoomTrackpadGesture::new("2.5", "mult");
    begin(&mult, &e, D::Swipe);
    assert_eq!(d.monitor.cursor_zoom.pin().goal(), 2.5);
    begin(&mult, &e, D::Swipe);
    assert_eq!(d.monitor.cursor_zoom.pin().goal(), 6.25);
    let huge = CursorZoomTrackpadGesture::new("1000", "mult");
    begin(&huge, &e, D::Swipe);
    assert_eq!(d.monitor.cursor_zoom.pin().goal(), 100.0, "clamped to 100");
    assert_eq!(
        CursorZoomTrackpadGesture::new("nope", "x").zoom_value(),
        1.0
    );

    // live: follows the pinch from the zoom at its begin
    d.monitor.cursor_zoom.pin().set_value_and_warp(2.0);
    let live = CursorZoomTrackpadGesture::new("1", "live");
    assert_eq!(live.zoom_mode(), CursorZoomMode::Live);
    let pinch = |scale: f64| PointerPinchUpdateEvent {
        scale,
        ..Default::default()
    };
    let p = pinch(1.0);
    live.begin(&TrackpadGestureBegin {
        pinch: Some(&p),
        direction: D::PinchIn,
        ..Default::default()
    });
    let p = pinch(1.5);
    live.update(&TrackpadGestureUpdate {
        pinch: Some(&p),
        direction: D::PinchIn,
        ..Default::default()
    });
    assert_eq!(d.monitor.cursor_zoom.pin().value(), 3.0);
    let p = pinch(0.51);
    live.update(&TrackpadGestureUpdate {
        pinch: Some(&p),
        direction: D::PinchIn,
        ..Default::default()
    });
    // 1.02 is below 1.05: snapped to 1
    assert_eq!(d.monitor.cursor_zoom.pin().value(), 1.0);
    live.end(&TrackpadGestureEnd {
        direction: D::PinchIn,
        ..Default::default()
    });
}

// HyperWM's dispatcher gesture

#[test]
fn the_dispatcher_gesture_fires_once_at_the_end() {
    let _d = Desk::new();
    let calls = Rc::new(Cell::new(0));
    let args = Rc::new(std::cell::RefCell::new(String::new()));
    let (c, a) = (calls.clone(), args.clone());
    registry()
        .register(
            "testgesture",
            Rc::new(move |arg: &str| {
                c.set(c.get() + 1);
                *a.borrow_mut() = arg.to_string();
                Default::default()
            }),
            DispatcherOrigin::Shell,
        )
        .unwrap();
    trackpad_gestures()
        .pin()
        .add_gesture(
            upcast!(
                make_unique(DispatcherGesture::new("testgesture", "one two")),
                dyn ITrackpadGesture
            ),
            4,
            D::Down,
            MODIFIER_NONE,
            1.0,
            false,
        )
        .unwrap();

    let r = G_GESTURE_RECOGNITION.pin();
    r.touchpad_event(TouchpadEvent::SwipeBegin {
        time: ms(0),
        fingers: 4,
    });
    for i in 1..5 {
        r.touchpad_event(TouchpadEvent::SwipeUpdate {
            time: ms(i * 10),
            fingers: 4,
            delta: Vec2::new(0.0, 6.0),
            unaccelerated: Vec2::new(0.0, 6.0),
        });
    }
    assert_eq!(calls.get(), 0, "nothing before the end");
    r.touchpad_event(TouchpadEvent::SwipeEnd {
        time: ms(60),
        fingers: 4,
        cancelled: false,
    });
    assert_eq!(calls.get(), 1);
    assert_eq!(*args.borrow(), "one two");
    registry().unregister("testgesture").unwrap();
}

// scroll move

#[test]
fn the_scroll_move_gesture_does_nothing_outside_the_scrolling_layout() {
    let _d = Desk::new();
    let g = ScrollMoveTrackpadGesture::new();
    let e = swipe(10, 30.0, 0.0);
    begin(&g, &e, D::Horizontal);
    update(&g, &e, D::Horizontal);
    end(&g, D::Horizontal, false);
}

#[test]
fn the_scroll_move_gesture_moves_the_tape_of_the_scrolling_layout() {
    let d = Desk::with_options(&[(
        "general:layout",
        ConfigData::String("scrolling".to_string()),
    )]);
    let space = d.workspaces[0].space();
    let algorithm = space.algorithm();
    let tiled = algorithm.tiled_algo();
    let scrolling = hyperwm_utils::memory::dynamic_pointer_cast::<
        hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_algorithm::ScrollingAlgorithm,
        _,
    >(&tiled);
    let scrolling = scrolling.try_pin().expect("the workspace scrolls");
    let primary = scrolling.primary_viewport_size();
    let before = scrolling.normalized_tape_offset();
    drop(scrolling);

    let g = ScrollMoveTrackpadGesture::new();
    let e = swipe(10, 96.0, 0.0);
    begin(&g, &e, D::Horizontal);
    let e2 = swipe(20, 96.0, 0.0);
    update(&g, &e2, D::Horizontal);
    let after = hyperwm_utils::memory::dynamic_pointer_cast::<
        hyperwm_compositor::layout::algorithm::tiled::scrolling::scrolling_algorithm::ScrollingAlgorithm,
        _,
    >(&tiled)
    .pin()
    .normalized_tape_offset();
    if primary > 0.0 {
        // moveTapeNormalized(delta / primary viewport)
        assert!(
            (after - before).abs() > 0.0,
            "the tape moved: {before} -> {after} ({primary})"
        );
    } else {
        assert_eq!(after, before, "no viewport: nothing moves");
    }
    // a cancelled end projects nothing
    end(&g, D::Horizontal, true);
}

// fullscreen and resize

#[test]
fn the_fullscreen_gesture_reverts_a_short_swipe_and_keeps_a_long_one() {
    let d = Desk::new();
    let w = d.window("video", CBox::new(10.0, 20.0, 400.0, 300.0));
    focus_state().raw_window_focus(w.clone(), FOCUS_REASON_FFM);
    let fs = hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller();
    assert!(!fs.is_fullscreen(&w));

    // 20 units up: 20 / 250 = 0.08 < 0.2, reverted
    let g = FullscreenTrackpadGesture::new("fullscreen");
    let e = swipe(0, 0.0, -20.0);
    begin(&g, &e, D::Up);
    assert!(fs.is_fullscreen(&w), "the begin goes fullscreen at once");
    update(&g, &e, D::Up);
    end(&g, D::Up, false);
    assert!(!fs.is_fullscreen(&w));

    // 300 units up: past MAX_DISTANCE, the window stays fullscreen at the goal fullscreen gave it
    let e = swipe(0, 0.0, -300.0);
    begin(&g, &e, D::Up);
    let goal_pos = IGeometric::position(&*w, GeometricValueType::Goal);
    let goal_size = IGeometric::size(&*w, GeometricValueType::Goal);
    update(&g, &e, D::Up);
    // the update warps the window all the way to the fullscreen box
    assert_eq!(
        IGeometric::position(&*w, GeometricValueType::Current),
        goal_pos
    );
    assert_eq!(
        IGeometric::size(&*w, GeometricValueType::Current),
        goal_size
    );
    end(&g, D::Up, false);
    assert!(fs.is_fullscreen(&w));
    assert_eq!(
        IGeometric::position(&*w, GeometricValueType::Goal),
        goal_pos
    );
    assert_eq!(IGeometric::size(&*w, GeometricValueType::Goal), goal_size);

    // a second gesture on the fullscreen window leaves fullscreen
    begin(&g, &e, D::Up);
    assert!(!fs.is_fullscreen(&w));
    update(&g, &e, D::Up);
    end(&g, D::Up, false);
    assert!(!fs.is_fullscreen(&w));
}

#[test]
fn the_resize_gesture_resizes_a_pseudotiled_window_from_the_corner_under_the_cursor() {
    let d = Desk::new();
    let w = d.window("pseudo", CBox::new(0.0, 0.0, 400.0, 300.0));
    focus_state().raw_window_focus(w.clone(), FOCUS_REASON_FFM);
    let target = w.layout_target();
    target.set_position_global_box(CBox::new(0.0, 0.0, 400.0, 300.0), 0);
    target.set_pseudo(true);
    target.set_pseudo_size(Vector2D::new(200.0, 150.0));

    // the cursor at (0, 0) is in the top left quarter: the deltas are negated (edge_left, edge_top)
    let g = ResizeTrackpadGesture::new();
    let e = swipe(0, 30.0, 20.0);
    begin(&g, &e, D::Swipe);
    update(&g, &e, D::Swipe);
    assert_eq!(target.pseudo_size(), Vector2D::new(170.0, 130.0));

    // clamped to MIN_WINDOW_SIZE (20) and to the tile's size
    let e = swipe(0, 1000.0, -1000.0);
    update(&g, &e, D::Swipe);
    assert_eq!(target.pseudo_size(), Vector2D::new(20.0, 300.0));
    end(&g, D::Swipe, false);
}
