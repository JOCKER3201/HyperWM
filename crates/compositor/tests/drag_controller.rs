// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the drag controller
// (src/layout/supplementary/drag_controller.rs) on real windows, driven through
// the layout manager as the input manager drives it: moving and resizing
// floating windows (the grabbed corner from the cursor, resize_corner and a
// forced edge; the ratio kept when forced), picking up a tiled window (with
// and without drag_threshold) and putting it back into the layout, the
// cursor overrides, the exclusive device grab, the motion and ended events,
// a drag refused on an unmapped window and a floating window dragged onto
// another monitor.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Expected values are worked out from the drag controller, the default
// floating algorithm and dwindle on the 1920x1080 test monitor with the
// option defaults of src/config/values (drag_threshold 0,
// drag_center_window on, resize_corner 0, snapping off, gaps_out 20,
// dwindle's use_active_for_splits on). Resizes are throttled to the
// monitor's refresh (60 Hz without a renderer), so the tests wait 25 ms
// before every resize step.

mod layout_support;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::layout::layout_manager::{
    CORNER_BOTTOMRIGHT, CORNER_TOPLEFT, G_LAYOUT_MANAGER,
};
use hyperwm_compositor::managers::input::input_manager::MouseBindMode;
use hyperwm_compositor::pointer::cursor::cursor_shape_override_controller::override_controller;
use hyperwm_utils::math::CBox;
use layout_support::*;

/// A dwindle desktop whose cursor can be moved over its monitor.
fn dwindle(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    let d = LayoutDesktop::new("dwindle", overrides);
    d.pointer_on_monitor();
    d
}

/// force_split 2 puts every new window right of / below the one it opens on.
fn right_split() -> Vec<(&'static str, ConfigData)> {
    vec![("dwindle:force_split", ConfigData::Int(2))]
}

/// Floats `w` and places it at `b` with its animations finished.
fn float_at(w: &WindowSp, b: CBox) {
    let t = target(w);
    if !t.floating() {
        G_LAYOUT_MANAGER.pin().change_floating_mode(t.clone());
    }
    G_LAYOUT_MANAGER.pin().set_target_geom(b, t.clone());
    t.warp_position_size();
}

/// The cursor shape the drag asked for.
fn cursor_override() -> String {
    override_controller().override_shape()
}

/// Waits past the 60 Hz resize throttle of mouse_move.
fn wait_a_frame() {
    std::thread::sleep(Duration::from_millis(25));
}

/// A motion to where the drag began: no tick, so nothing changes, but
/// mouse_move's function-local timers start (they start on
/// the first call, and that first resize step is dropped).
fn prime(at: hyperwm_utils::math::Vector2D) {
    G_LAYOUT_MANAGER.pin().move_mouse(at);
}

#[test]
fn dragging_moves_a_floating_window_with_the_cursor() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let t = target(&w);
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(150.0, 150.0));
    lm.begin_drag_target(t.clone(), MouseBindMode::Move, None, false);
    assert!(lm.drag_controller().target() == t);
    assert_eq!(lm.drag_controller().mode(), MouseBindMode::Move);
    assert!(lm.drag_controller().drag_threshold_reached());
    assert!(!lm.drag_controller().dragging_tiled());
    assert_eq!(cursor_override(), "grabbing");

    // the grab point (50, 50 into the window) stays under the cursor
    lm.move_mouse(v(300.0, 250.0));
    assert_box(target_box(&w), bx(250.0, 200.0, 400.0, 300.0));
    assert_box(window_box(&w), bx(250.0, 200.0, 400.0, 300.0));
    lm.move_mouse(v(300.4, 250.3));
    // less than a pixel since the last step: ignored
    assert_box(target_box(&w), bx(250.0, 200.0, 400.0, 300.0));

    assert!(lm.end_drag_target());
    assert!(!lm.drag_controller().target().valid());
    assert_eq!(lm.drag_controller().mode(), MouseBindMode::Invalid);
    assert!(!lm.drag_controller().was_dragging_window());
    assert_eq!(cursor_override(), "");
    assert_box(target_box(&w), bx(250.0, 200.0, 400.0, 300.0));
    assert!(t.floating());

    // nothing is dragged any more
    assert!(!lm.end_drag_target());
    lm.move_mouse(v(600.0, 600.0));
    assert_box(target_box(&w), bx(250.0, 200.0, 400.0, 300.0));
}

#[test]
fn resizing_follows_the_corner_under_the_cursor() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let t = target(&w);
    let lm = G_LAYOUT_MANAGER.pin();

    // the bottom right quarter of the window
    d.mouse(v(450.0, 350.0));
    lm.begin_drag_target(t.clone(), MouseBindMode::Resize, None, false);
    assert_eq!(cursor_override(), "se-resize");
    prime(v(450.0, 350.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 400.0, 300.0));

    wait_a_frame();
    lm.move_mouse(v(500.0, 400.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 450.0, 350.0));
    wait_a_frame();
    lm.move_mouse(v(300.0, 200.0));
    // the size is clamped to MIN_WINDOW_SIZE at most, so it shrinks freely here
    assert_box(target_box(&w), bx(100.0, 100.0, 250.0, 150.0));
    assert!(lm.end_drag_target());
    assert_eq!(cursor_override(), "");

    // the top left quarter: the size grows the other way and the position follows
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    d.mouse(v(150.0, 150.0));
    lm.begin_drag_target(t.clone(), MouseBindMode::Resize, None, false);
    assert_eq!(cursor_override(), "nw-resize");
    wait_a_frame();
    lm.move_mouse(v(100.0, 120.0));
    assert_box(target_box(&w), bx(50.0, 70.0, 450.0, 330.0));
    assert!(lm.end_drag_target());
}

#[test]
fn a_forced_edge_and_resize_corner_override_the_cursor_corner() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let t = target(&w);
    let lm = G_LAYOUT_MANAGER.pin();

    // a forced edge wins over the cursor's bottom right quarter
    d.mouse(v(450.0, 350.0));
    lm.begin_drag_target(
        t.clone(),
        MouseBindMode::Resize,
        Some(CORNER_TOPLEFT),
        false,
    );
    assert_eq!(cursor_override(), "nw-resize");
    prime(v(450.0, 350.0));
    wait_a_frame();
    lm.move_mouse(v(400.0, 320.0));
    assert_box(target_box(&w), bx(50.0, 70.0, 450.0, 330.0));
    assert!(lm.end_drag_target());

    // resize_corner 3 is the bottom right corner for floating windows
    d.set("general:resize_corner", ConfigData::Int(3));
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    d.mouse(v(150.0, 150.0));
    lm.begin_drag_target(t.clone(), MouseBindMode::Resize, None, false);
    assert_eq!(cursor_override(), "se-resize");
    wait_a_frame();
    lm.move_mouse(v(200.0, 180.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 450.0, 330.0));
    assert!(lm.end_drag_target());

    // a forced edge on one side only
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    d.set("general:resize_corner", ConfigData::Int(0));
    d.mouse(v(150.0, 150.0));
    lm.begin_drag_target(
        t.clone(),
        MouseBindMode::Resize,
        Some(hyperwm_compositor::layout::layout_manager::CORNER_RIGHT),
        false,
    );
    assert_eq!(cursor_override(), "e-resize");
    wait_a_frame();
    lm.move_mouse(v(200.0, 250.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 450.0, 300.0));
    assert!(lm.end_drag_target());
}

#[test]
fn forcing_the_ratio_keeps_the_begin_aspect() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 200.0));
    let t = target(&w);
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(450.0, 250.0));
    lm.begin_drag_target(
        t.clone(),
        MouseBindMode::ResizeForceRatio,
        Some(CORNER_BOTTOMRIGHT),
        false,
    );
    prime(v(450.0, 250.0));
    wait_a_frame();
    // 100 px wider: the height follows at the begin ratio 0.5
    lm.move_mouse(v(550.0, 250.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 500.0, 250.0));
    wait_a_frame();
    // 100 px taller: the width follows
    lm.move_mouse(v(450.0, 350.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 600.0, 300.0));
    assert!(lm.end_drag_target());
}

#[test]
fn keep_aspect_ratio_rule_forces_the_ratio() {
    use hyperwm_compositor::desktop::types::overridable_var::{OverridableVar, OverridePriority};
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 200.0));
    w.rule_applicator
        .keep_aspect_ratio_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    let t = target(&w);
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(450.0, 250.0));
    lm.begin_drag_target(
        t.clone(),
        MouseBindMode::Resize,
        Some(CORNER_BOTTOMRIGHT),
        false,
    );
    prime(v(450.0, 250.0));
    wait_a_frame();
    lm.move_mouse(v(550.0, 250.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 500.0, 250.0));
    assert!(lm.end_drag_target());

    // blocking the ratio wins over the rule
    float_at(&w, bx(100.0, 100.0, 400.0, 200.0));
    lm.begin_drag_target(
        t.clone(),
        MouseBindMode::ResizeBlockRatio,
        Some(CORNER_BOTTOMRIGHT),
        false,
    );
    wait_a_frame();
    lm.move_mouse(v(550.0, 250.0));
    assert_box(target_box(&w), bx(100.0, 100.0, 500.0, 200.0));
    assert!(lm.end_drag_target());
}

#[test]
fn dragging_a_tiled_window_floats_it_and_drops_it_back_into_the_layout() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let t2 = target(&w2);
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(1430.0, 540.0));
    lm.begin_drag_target(t2.clone(), MouseBindMode::Move, None, false);
    assert!(lm.drag_controller().dragging_tiled());
    assert!(t2.floating());
    assert_eq!(d.algorithm().tiled_targets(), 1);
    assert_eq!(d.algorithm().floating_targets(), 1);
    assert_box(target_box(&w1), WORK_AREA);
    // the floating algorithm leaves a dragged target where it is; with
    // drag_center_window the window is centered on the cursor
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));
    // the size remembered for floating: 0.8489 of the tile, floored
    assert_eq!(t2.last_floating_size(), v(797.0, 882.0));
    assert_eq!(cursor_override(), "grabbing");

    lm.move_mouse(v(1530.0, 640.0));
    assert_box(target_box(&w2), bx(1060.0, 120.0, 940.0, 1040.0));

    // dropped: tiled again next to w1, its float size back to what it was
    assert!(lm.end_drag_target());
    assert!(!t2.floating());
    assert!(!lm.drag_controller().dragging_tiled());
    assert_eq!(d.algorithm().tiled_targets(), 2);
    assert_eq!(d.algorithm().floating_targets(), 0);
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));
    assert_eq!(t2.last_floating_size(), v(0.0, 0.0));
}

#[test]
fn resizing_a_tiled_window_resizes_its_split() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let t1 = target(&w1);
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(900.0, 540.0));
    lm.begin_drag_target(t1.clone(), MouseBindMode::Resize, None, false);
    // a tiled target is not floated by a resize
    assert!(!t1.floating());
    assert!(!lm.drag_controller().dragging_tiled());
    assert_eq!(cursor_override(), "se-resize");
    prime(v(900.0, 540.0));
    wait_a_frame();
    // the tick delta goes to dwindle's smart resizing: the split moves 94 px
    lm.move_mouse(v(994.0, 540.0));
    assert_box(target_box(&w1), bx(20.0, 20.0, 1034.0, 1040.0));
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 1040.0));
    assert!(lm.end_drag_target());
    assert!(!t1.floating());
}

#[test]
fn drag_threshold_defers_picking_up_a_tiled_window() {
    let d = dwindle(&[
        ("dwindle:force_split", ConfigData::Int(2)),
        ("binds:drag_threshold", ConfigData::Int(10)),
    ]);
    let _w1 = d.open("one");
    let w2 = d.open("two");
    let t2 = target(&w2);
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(1430.0, 540.0));
    lm.begin_drag_target(t2.clone(), MouseBindMode::Move, None, false);
    assert!(!lm.drag_controller().drag_threshold_reached());
    assert!(!t2.floating());
    assert_eq!(cursor_override(), "grabbing");

    // the pointer has not moved past the threshold: still tiled
    lm.move_mouse(v(1435.0, 540.0));
    assert!(!t2.floating());
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));

    // 20 px away: picked up, floated and centered on the cursor
    d.mouse(v(1450.0, 540.0));
    lm.move_mouse(v(1450.0, 540.0));
    assert!(lm.drag_controller().drag_threshold_reached());
    assert!(lm.drag_controller().dragging_tiled());
    assert!(t2.floating());
    assert_box(target_box(&w2), bx(980.0, 20.0, 940.0, 1040.0));

    lm.drag_controller().reset_drag_threshold_reached();
    assert!(!lm.drag_controller().drag_threshold_reached());
    assert!(lm.end_drag_target());
    assert!(!t2.floating());
}

#[test]
fn the_exclusive_device_grab_lasts_while_dragging() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(150.0, 150.0));
    lm.begin_drag_target(target(&w), MouseBindMode::Move, None, true);
    assert!(lm.drag_controller().exclusive_device_grab());
    assert!(lm.end_drag_target());
    assert!(!lm.drag_controller().exclusive_device_grab());

    lm.begin_drag_target(target(&w), MouseBindMode::Move, None, false);
    assert!(!lm.drag_controller().exclusive_device_grab());
    assert!(lm.end_drag_target());
}

#[test]
fn motion_and_ended_events_fire() {
    let d = dwindle(&[]);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let lm = G_LAYOUT_MANAGER.pin();
    let motions = Rc::new(Cell::new(0u32));
    let ends = Rc::new(Cell::new(0u32));
    let _m = {
        let motions = motions.clone();
        lm.drag_controller()
            .events
            .motion
            .listen(move |_| motions.set(motions.get() + 1))
    };
    let _e = {
        let ends = ends.clone();
        lm.drag_controller()
            .events
            .ended
            .listen(move |_| ends.set(ends.get() + 1))
    };

    d.mouse(v(150.0, 150.0));
    lm.begin_drag_target(target(&w), MouseBindMode::Move, None, false);
    lm.move_mouse(v(200.0, 200.0));
    lm.move_mouse(v(250.0, 200.0));
    // a step under a pixel emits nothing
    lm.move_mouse(v(250.5, 200.0));
    assert_eq!(motions.get(), 2);
    assert_eq!(ends.get(), 0);
    assert!(lm.end_drag_target());
    assert_eq!(ends.get(), 1);
    // no drag: no event
    assert!(!lm.end_drag_target());
    assert_eq!(ends.get(), 1);
}

#[test]
fn a_drag_on_an_unmapped_window_is_refused() {
    let d = dwindle(&[]);
    let w = d.window("org.example.Layout", "unmapped");
    let lm = G_LAYOUT_MANAGER.pin();
    let ends = Rc::new(Cell::new(0u32));
    let _e = {
        let ends = ends.clone();
        lm.drag_controller()
            .events
            .ended
            .listen(move |_| ends.set(ends.get() + 1))
    };

    lm.begin_drag_target(target(&w), MouseBindMode::Move, None, true);
    assert!(!lm.drag_controller().target().valid());
    assert_eq!(lm.drag_controller().mode(), MouseBindMode::Invalid);
    assert!(!lm.drag_controller().exclusive_device_grab());
    assert_eq!(ends.get(), 1);
    assert_eq!(cursor_override(), "");
}

#[test]
fn a_floating_window_dragged_onto_another_monitor_moves_there() {
    let d = dwindle(&[]);
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w = d.open("one");
    float_at(&w, bx(100.0, 100.0, 400.0, 300.0));
    let t = target(&w);
    let lm = G_LAYOUT_MANAGER.pin();

    d.mouse(v(150.0, 150.0));
    lm.begin_drag_target(t.clone(), MouseBindMode::Move, None, false);
    // the window's middle lands on the second monitor
    lm.move_mouse(v(2200.0, 400.0));
    assert_box(target_box(&w), bx(2150.0, 350.0, 400.0, 300.0));
    assert!(w.workspace.get() == ws2);
    assert!(t.space() == ws2.space());
    assert_eq!(ws2.space().algorithm().floating_targets(), 1);
    assert_eq!(d.algorithm().floating_targets(), 0);
    assert!(lm.end_drag_target());
    assert_box(target_box(&w), bx(2150.0, 350.0, 400.0, 300.0));
}
