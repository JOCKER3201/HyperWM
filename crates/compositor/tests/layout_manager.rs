// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the layout manager (src/layout/layout_manager.rs) on real
// windows: the corner and edge helpers, the reasons a monitor is recalculated
// for, new and removed targets, floating toggles (with a fullscreen window and
// the floating event), the layout messages and the workspace they reach,
// moving and resizing only where the layout allows it, groups brought to the
// top, predicted sizes, recalculating and invalidating a monitor, and the snap
// against other windows and the monitor's edges.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Expected values are worked out from the layout manager's rules and the
// algorithms it forwards to, on the 1920x1080 test monitor with the option
// defaults of the option table (gaps_out 20, gaps_in 5, snap window_gap 10,
// monitor_gap 10, border_overlap and respect_gaps off). These tests create no
// decoration positioner (the compositor's startup does), so the windows'
// decoration extents are empty.

mod layout_support;

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::config_errors::{ConfigErrorCode, ConfigErrorLevel};
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::reserved::reserved_area::ReservedArea;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::group::Group;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::{
    CORNER_BOTTOM, CORNER_BOTTOMLEFT, CORNER_BOTTOMRIGHT, CORNER_LEFT, CORNER_NONE, CORNER_RIGHT,
    CORNER_TOP, CORNER_TOPLEFT, CORNER_TOPRIGHT, G_LAYOUT_MANAGER, RecalculateMonitorReason,
    SNAP_DOWN, SNAP_INVALID, SNAP_LEFT, SNAP_RIGHT, SNAP_UP, corner_from_box, edge_bottom,
    edge_left, edge_right, edge_top,
};
use hyperwm_compositor::layout::space::space::{
    RecalculateReason, is_hard_recalculate_reason, recalc_monitor_reason_to_recalc_reason,
};
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::{
    FullscreenMode, FullscreenMutationContext,
};
use hyperwm_compositor::managers::input::input_manager::MouseBindMode;
use hyperwm_compositor::workspace::special_workspace::SpecialWorkspace;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_utils::memory::Sp;
use hyperwm_utils::upcast;
use layout_support::*;

fn dwindle(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    LayoutDesktop::new("dwindle", overrides)
}

/// force_split 2 puts every new window right of / below the one it opens on.
fn right_split() -> Vec<(&'static str, ConfigData)> {
    vec![("dwindle:force_split", ConfigData::Int(2))]
}

/// Floats `w` and places it at `b`, with its animations finished (the
/// current box is the goal box, as perform_snap reads other windows).
fn float_at(w: &WindowSp, b: hyperwm_utils::math::CBox) {
    let t = target(w);
    if !t.floating() {
        G_LAYOUT_MANAGER.pin().change_floating_mode(t.clone());
    }
    G_LAYOUT_MANAGER.pin().set_target_geom(b, t.clone());
    t.warp_position_size();
}

#[test]
fn corner_from_box_picks_the_quadrant() {
    let b = bx(0.0, 0.0, 100.0, 100.0);
    assert_eq!(corner_from_box(&b, v(10.0, 10.0)), CORNER_TOPLEFT);
    assert_eq!(corner_from_box(&b, v(60.0, 10.0)), CORNER_TOPRIGHT);
    assert_eq!(corner_from_box(&b, v(10.0, 60.0)), CORNER_BOTTOMLEFT);
    assert_eq!(corner_from_box(&b, v(60.0, 60.0)), CORNER_BOTTOMRIGHT);
    // the middle itself is not left of / above the middle
    assert_eq!(corner_from_box(&b, v(50.0, 50.0)), CORNER_BOTTOMRIGHT);
}

#[test]
fn corners_and_snap_edges_are_bit_sets() {
    assert_eq!(CORNER_NONE, 0);
    assert_eq!(
        (CORNER_TOP, CORNER_BOTTOM, CORNER_LEFT, CORNER_RIGHT),
        (1, 2, 4, 8)
    );
    assert_eq!(CORNER_TOPLEFT, CORNER_TOP | CORNER_LEFT);
    assert_eq!(CORNER_BOTTOMRIGHT, CORNER_BOTTOM | CORNER_RIGHT);
    assert_eq!(
        (SNAP_INVALID, SNAP_UP, SNAP_DOWN, SNAP_LEFT, SNAP_RIGHT),
        (0, 1, 2, 4, 8)
    );

    let c = i32::from(CORNER_TOPRIGHT);
    assert!(edge_top(c) && edge_right(c) && !edge_bottom(c) && !edge_left(c));
    let c = i32::from(CORNER_BOTTOMLEFT);
    assert!(!edge_top(c) && !edge_right(c) && edge_bottom(c) && edge_left(c));
    // a move snaps with corner -1: every edge
    assert!(edge_top(-1) && edge_bottom(-1) && edge_left(-1) && edge_right(-1));
    assert!(!edge_top(0) && !edge_bottom(0) && !edge_left(0) && !edge_right(0));
}

#[test]
fn monitor_reasons_map_to_space_reasons() {
    assert_eq!(
        recalc_monitor_reason_to_recalc_reason(RecalculateMonitorReason::Unknown),
        RecalculateReason::Unknown
    );
    assert_eq!(
        recalc_monitor_reason_to_recalc_reason(RecalculateMonitorReason::WorkspaceChange),
        RecalculateReason::WorkspaceChange
    );
    assert_eq!(
        recalc_monitor_reason_to_recalc_reason(RecalculateMonitorReason::ToggleSpecialWorkspace),
        RecalculateReason::SpecialWorkspaceToggle
    );
    assert_eq!(
        recalc_monitor_reason_to_recalc_reason(RecalculateMonitorReason::ToggleFullscreen),
        RecalculateReason::ToggleDefaultHandledFullscreen
    );

    // only an unknown reason is a hard one
    assert!(is_hard_recalculate_reason(RecalculateReason::Unknown));
    for reason in [
        RecalculateReason::WorkspaceChange,
        RecalculateReason::SpecialWorkspaceToggle,
        RecalculateReason::ToggleDefaultHandledFullscreen,
        RecalculateReason::ToggleLayoutHandledFullscreen,
        RecalculateReason::InvalidateMonitorGeometries,
        RecalculateReason::RenderMonitor,
    ] {
        assert!(!is_hard_recalculate_reason(reason), "{reason:?}");
    }
}

#[test]
fn new_target_remembers_the_desired_floating_size() {
    let d = dwindle(&[]);
    let w1 = d.open_with(|b| b.geometry.set(bx(0.0, 0.0, 300.0, 200.0)));
    assert_eq!(target(&w1).last_floating_size(), v(300.0, 200.0));
    assert!(target(&w1).space() == d.space());
    assert_box(target_box(&w1), WORK_AREA);

    // without a desired geometry nothing is remembered
    let w2 = d.open("two");
    assert_eq!(target(&w2).last_floating_size(), v(0.0, 0.0));
}

#[test]
fn remove_target_takes_it_out_of_its_space() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER.pin().remove_target(target(&w2));
    assert!(!target(&w2).space().valid());
    assert!(!target(&w2).workspace().valid());
    assert_eq!(d.algorithm().tiled_targets(), 1);
    assert_eq!(d.space().targets().len(), 1);
    assert_box(target_box(&w1), WORK_AREA);
}

#[test]
fn change_floating_mode_toggles_and_emits_the_floating_event() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let seen: Rc<RefCell<Vec<(WindowSp, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    let _l = {
        let seen = seen.clone();
        bus().events.window.floating.listen(move |w: &WindowSp| {
            seen.borrow_mut().push((w.clone(), w.is_floating()));
        })
    };

    G_LAYOUT_MANAGER.pin().change_floating_mode(target(&w2));
    assert!(target(&w2).floating());
    assert_box(target_box(&w1), WORK_AREA);
    G_LAYOUT_MANAGER.pin().change_floating_mode(target(&w2));
    assert!(!target(&w2).floating());
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));

    let seen = seen.borrow();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].0 == w2 && seen[0].1);
    assert!(seen[1].0 == w2 && !seen[1].1);
}

#[test]
fn change_floating_mode_without_a_space_does_nothing() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    G_LAYOUT_MANAGER.pin().remove_target(target(&w1));
    G_LAYOUT_MANAGER.pin().change_floating_mode(target(&w1));
    assert!(!target(&w1).floating());
    assert_eq!(d.algorithm().floating_targets(), 0);
}

#[test]
fn change_floating_mode_keeps_a_fullscreen_window_fullscreen() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    fullscreen_controller().set_fullscreen_mode_full(
        &w1,
        Some(FullscreenMode::Fullscreen),
        None,
        None,
        FullscreenMutationContext::Normal,
    );
    assert!(fullscreen_controller().is_fullscreen(&w1));

    G_LAYOUT_MANAGER.pin().change_floating_mode(target(&w1));
    assert!(target(&w1).floating());
    assert!(fullscreen_controller().is_fullscreen(&w1));
    assert_eq!(
        fullscreen_controller().get_fullscreen_modes(&w1).internal,
        FullscreenMode::Fullscreen
    );
}

#[test]
fn layout_msg_needs_a_focused_monitor() {
    let d = dwindle(&[]);
    let _w1 = d.open("one");
    focus_state().raw_monitor_focus(Sp::null());
    let err = G_LAYOUT_MANAGER
        .pin()
        .layout_msg("togglesplit")
        .unwrap_err();
    assert_eq!(err.message, "No monitor, can't find ws to target");
    assert_eq!(err.level, ConfigErrorLevel::Error);
    assert_eq!(err.code, ConfigErrorCode::NoTarget);
}

#[test]
fn layout_msg_needs_a_workspace() {
    let d = dwindle(&[]);
    d.monitor.active_workspace.set(Sp::null());
    let err = G_LAYOUT_MANAGER
        .pin()
        .layout_msg("togglesplit")
        .unwrap_err();
    assert_eq!(err.message, "No workspace, can't target");
    assert_eq!(err.level, ConfigErrorLevel::Error);
    assert_eq!(err.code, ConfigErrorCode::NoTarget);
}

#[test]
fn layout_msg_reaches_the_shown_special_workspace_first() {
    let d = dwindle(&[]);
    // the regular workspace runs dwindle
    let err = G_LAYOUT_MANAGER.pin().layout_msg("bogus").unwrap_err();
    assert_eq!(err.message, "Unknown dwindle layoutmsg: bogus");

    // a special workspace made while general:layout is master runs master
    d.set("general:layout", ConfigData::String("master".into()));
    let special = SpecialWorkspace::create(d.monitor.clone(), "special:scratch".to_owned(), true);
    d.monitor.active_special_workspace.set(special.clone());
    let err = G_LAYOUT_MANAGER.pin().layout_msg("bogus").unwrap_err();
    assert_eq!(err.message, "Unknown master layoutmsg: bogus");
    assert_eq!(err.code, ConfigErrorCode::InvalidArgument);

    d.monitor.active_special_workspace.set(Sp::null());
    let err = G_LAYOUT_MANAGER.pin().layout_msg("bogus").unwrap_err();
    assert_eq!(err.message, "Unknown dwindle layoutmsg: bogus");
    drop(special);
}

#[test]
fn predict_size_follows_the_shown_workspace() {
    let d = dwindle(&[]);
    let _w1 = d.open("one");
    // half of the focused window's node
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(940.0, 1040.0))
    );

    // the empty special workspace has no candidate: the focused monitor's size
    let special = SpecialWorkspace::create(d.monitor.clone(), "special:scratch".to_owned(), true);
    d.monitor.active_special_workspace.set(special.clone());
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(1920.0, 1080.0))
    );
    d.monitor.active_special_workspace.set(Sp::null());

    // no active workspace: nothing to predict
    d.monitor.active_workspace.set(Sp::null());
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        None
    );
    drop(special);
}

#[test]
fn move_and_set_geometry_only_touch_floating_targets() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");

    // tiled: refused
    G_LAYOUT_MANAGER
        .pin()
        .move_target(v(50.0, 50.0), target(&w1));
    G_LAYOUT_MANAGER
        .pin()
        .set_target_geom(bx(0.0, 0.0, 100.0, 100.0), target(&w1));
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));

    // floating: the default floating algorithm moves it
    float_at(&w2, bx(100.0, 100.0, 400.0, 300.0));
    assert_box(target_box(&w2), bx(100.0, 100.0, 400.0, 300.0));
    assert_box(window_box(&w2), bx(100.0, 100.0, 400.0, 300.0));
    G_LAYOUT_MANAGER
        .pin()
        .move_target(v(50.0, -20.0), target(&w2));
    assert_box(target_box(&w2), bx(150.0, 80.0, 400.0, 300.0));
}

#[test]
fn resizing_a_floating_target_grows_it_around_its_middle() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    float_at(&w1, bx(100.0, 100.0, 400.0, 300.0));
    // The default floating algorithm's resize of a target: the size grows by the delta and
    // the box moves by half of it
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(40.0, 20.0), target(&w1), CORNER_NONE);
    assert_box(target_box(&w1), bx(80.0, 90.0, 440.0, 320.0));
}

#[test]
fn move_in_direction_with_an_invalid_direction_does_nothing() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w2), "x", false);
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));

    // a target without a space is not moved either
    G_LAYOUT_MANAGER.pin().remove_target(target(&w2));
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w2), "l", false);
    assert!(!target(&w2).space().valid());
}

#[test]
fn get_next_candidate_and_reachability() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert!(G_LAYOUT_MANAGER.pin().is_reachable(target(&w1)));
    // the node closest to w2's middle is its own
    assert!(
        G_LAYOUT_MANAGER
            .pin()
            .get_next_candidate(d.space(), target(&w2))
            == target(&w2)
    );
    G_LAYOUT_MANAGER.pin().remove_target(target(&w2));
    assert!(
        G_LAYOUT_MANAGER
            .pin()
            .get_next_candidate(d.space(), target(&w2))
            == target(&w1)
    );
}

#[test]
fn bring_target_to_top_makes_a_grouped_window_current() {
    let d = dwindle(&[]);
    let a = d.open("a");
    let b = d.open("b");
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    assert!(g.current() == b);

    // the window's own target, as a keybind brings a grouped window up
    G_LAYOUT_MANAGER.pin().bring_target_to_top(upcast!(
        a.window_target(),
        dyn hyperwm_compositor::layout::target::target::ITarget
    ));
    assert!(g.current() == a);

    // a null target is ignored
    G_LAYOUT_MANAGER.pin().bring_target_to_top(Sp::null());
    assert!(g.current() == a);
    g.destroy();
}

#[test]
fn recalculate_monitor_retiles_with_the_current_options() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    d.set(
        "general:gaps_out",
        ConfigData::CssGap(CssGapData {
            top: 0,
            right: 0,
            bottom: 0,
            left: 0,
        }),
    );
    assert_box(target_box(&w1), WORK_AREA);
    G_LAYOUT_MANAGER
        .pin()
        .recalculate_monitor(d.monitor.clone(), RecalculateMonitorReason::Unknown);
    assert_box(target_box(&w1), bx(0.0, 0.0, 1920.0, 1080.0));
    assert_box(window_box(&w1), bx(0.0, 0.0, 1920.0, 1080.0));
}

#[test]
fn invalidate_monitor_geometries_rechecks_the_work_areas_of_its_workspaces() {
    let d = dwindle(&[]);
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w1 = d.open("one");

    *d.monitor.reserved_area.borrow_mut() = ReservedArea::from_sides(30.0, 0.0, 0.0, 0.0);
    // nothing reads the reserved area before the monitor is invalidated
    assert_box(d.space().work_area(false), WORK_AREA);

    G_LAYOUT_MANAGER
        .pin()
        .invalidate_monitor_geometries(d.monitor.clone());
    assert_box(d.space().work_area(false), bx(20.0, 50.0, 1880.0, 1010.0));
    assert_box(target_box(&w1), bx(20.0, 50.0, 1880.0, 1010.0));
    // the other monitor's workspace is left alone
    assert_box(
        ws2.space().work_area(false),
        bx(1940.0, 20.0, 1880.0, 1040.0),
    );
}

#[test]
fn drag_controller_is_the_managers_own() {
    let _d = dwindle(&[]);
    let lm = G_LAYOUT_MANAGER.pin();
    let a: *const _ = lm.drag_controller();
    let b: *const _ = lm.drag_controller();
    assert_eq!(a, b);
    assert!(!lm.drag_controller().target().valid());
    assert_eq!(lm.drag_controller().mode(), MouseBindMode::Invalid);
    // ending a drag that never began reports nothing ended
    assert!(!lm.end_drag_target());
}

#[test]
fn perform_snap_moves_to_a_neighbouring_window() {
    let d = dwindle(&[]);
    let a = d.open("a");
    float_at(&a, bx(100.0, 100.0, 400.0, 300.0));
    let b = d.open("b");
    float_at(&b, bx(505.0, 150.0, 200.0, 200.0));

    // 5 px right of a's right edge, within window_gap 10: snapped flush
    let mut pos = v(505.0, 150.0);
    let mut size = v(200.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(500.0, 150.0));
    assert_eq!(size, v(200.0, 200.0));

    // too far: unchanged
    let mut pos = v(520.0, 150.0);
    let mut size = v(200.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(520.0, 150.0));

    // no overlap on the other axis: no snap
    let mut pos = v(505.0, 500.0);
    let mut size = v(200.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(505.0, 500.0));
}

#[test]
fn perform_snap_respects_inner_gaps_when_asked() {
    let d = dwindle(&[("general:snap:respect_gaps", ConfigData::Bool(true))]);
    let a = d.open("a");
    float_at(&a, bx(100.0, 100.0, 400.0, 300.0));
    let b = d.open("b");
    float_at(&b, bx(515.0, 150.0, 200.0, 200.0));

    // gaps_in 5 on each side: a's range grows by 10, so b snaps 10 px away
    let mut pos = v(515.0, 150.0);
    let mut size = v(200.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(510.0, 150.0));
}

#[test]
fn perform_snap_moves_to_the_monitor_edge() {
    let d = dwindle(&[]);
    let b = d.open("b");
    float_at(&b, bx(7.0, 300.0, 200.0, 200.0));

    let mut pos = v(7.0, 300.0);
    let mut size = v(200.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(0.0, 300.0));

    // the bottom right corner
    let mut pos = v(1715.0, 872.0);
    let mut size = v(200.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(1720.0, 880.0));

    // with snapping to the monitor turned off nothing moves
    d.set("general:snap:monitor_gap", ConfigData::Int(0));
    let mut pos = v(7.0, 300.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(7.0, 300.0));
}

#[test]
fn perform_snap_resize_keeps_the_ratio_when_forced() {
    let d = dwindle(&[]);
    let a = d.open("a");
    float_at(&a, bx(600.0, 100.0, 400.0, 300.0));
    let b = d.open("b");
    float_at(&b, bx(100.0, 150.0, 495.0, 200.0));

    // resizing from the bottom right: only the right edge moves to a's left edge,
    // then the height follows the begin size's ratio (500 * 250 / 500)
    let mut pos = v(100.0, 150.0);
    let mut size = v(495.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::ResizeForceRatio,
        i32::from(CORNER_BOTTOMRIGHT),
        v(500.0, 250.0),
    );
    assert_eq!(pos, v(100.0, 150.0));
    assert_eq!(size, v(500.0, 250.0));

    // a plain resize only moves the edge
    let mut pos = v(100.0, 150.0);
    let mut size = v(495.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Resize,
        i32::from(CORNER_BOTTOMRIGHT),
        v(500.0, 250.0),
    );
    assert_eq!(pos, v(100.0, 150.0));
    assert_eq!(size, v(500.0, 200.0));

    // resizing from the top left: the right edge is not grabbed, nothing snaps
    let mut pos = v(100.0, 150.0);
    let mut size = v(495.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&b),
        MouseBindMode::Resize,
        i32::from(CORNER_TOPLEFT),
        v(500.0, 250.0),
    );
    assert_eq!(size, v(495.0, 200.0));
}

#[test]
fn perform_snap_ignores_an_unmapped_window() {
    let d = dwindle(&[]);
    let w = d.window("org.example.Layout", "unmapped");
    let mut pos = v(7.0, 300.0);
    let mut size = v(200.0, 200.0);
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        target(&w),
        MouseBindMode::Move,
        -1,
        v(200.0, 200.0),
    );
    assert_eq!(pos, v(7.0, 300.0));
    assert_eq!(size, v(200.0, 200.0));
}
