// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the layout space (src/layout/space) and the layout algorithm
// base classes (src/layout/algorithm) on real windows: the tiled and floating
// work areas (options, workspace rules, the monitor's reserved area and the
// layout-changed event), the space's target list, a space without an
// algorithm, routing targets between the tiled and floating algorithms, the
// next candidate (the layout, the focus history and the fallbacks), swapping a
// tiled with a floating target, switching either algorithm, recentering, and
// the mode algorithm's focal points and base bodies.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Expected values are worked out from the space and algorithm rules, dwindle
// and the default floating algorithm on the 1920x1080 test monitor with the
// option defaults of the option table (gaps_out 20, float_gaps 0, gaps_in 5,
// focus_on_close 0, dwindle's use_active_for_splits on).

mod layout_support;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::reserved::reserved_area::ReservedArea;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::layout::algorithm::floating::default::default_floating_algorithm::DefaultFloatingAlgorithm;
use hyperwm_compositor::layout::algorithm::floating_algorithm::i_floating_algorithm_recenter_base;
use hyperwm_compositor::layout::algorithm::tiled::master::master_algorithm::MasterAlgorithm;
use hyperwm_compositor::layout::layout_manager::{CORNER_NONE, G_LAYOUT_MANAGER};
use hyperwm_compositor::layout::space::space::{RecalculateReason, Space};
use hyperwm_compositor::layout::supplementary::workspace_algo_matcher::algo_matcher;
use hyperwm_compositor::layout::target::target::TARGET_UPDATE_NONE;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::{
    FullscreenMode, FullscreenMutationContext,
};
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_utils::math::CBox;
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

fn gaps(top: i64, right: i64, bottom: i64, left: i64) -> CssGapData {
    CssGapData {
        top,
        right,
        bottom,
        left,
    }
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

#[test]
fn work_areas_follow_gaps_out_and_float_gaps() {
    let d = dwindle(&[]);
    let s = d.space();
    assert_box(s.work_area(false), WORK_AREA);
    // float_gaps 0: floating windows may use the whole monitor
    assert_box(s.work_area(true), bx(0.0, 0.0, 1920.0, 1080.0));

    d.set(
        "general:float_gaps",
        ConfigData::CssGap(gaps(10, 10, 10, 10)),
    );
    s.recheck_work_area();
    assert_box(s.work_area(true), bx(10.0, 10.0, 1900.0, 1060.0));
    assert_box(s.work_area(false), WORK_AREA);

    // a negative float gap falls back to gaps_out
    d.set("general:float_gaps", ConfigData::CssGap(gaps(-1, 0, 0, 0)));
    d.set("general:gaps_out", ConfigData::CssGap(gaps(0, 10, 20, 30)));
    s.recheck_work_area();
    assert_box(s.work_area(false), bx(30.0, 0.0, 1880.0, 1060.0));
    assert_box(s.work_area(true), bx(30.0, 0.0, 1880.0, 1060.0));
    assert!(s.workspace() == d.workspace);
}

#[test]
fn workspace_rules_override_the_gaps() {
    let d = dwindle(&[]);
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "1".to_string();
    rule.gaps_out = Some(gaps(5, 6, 7, 8));
    rule.float_gaps = Some(gaps(1, 2, 3, 4));
    workspace_rule_mgr().pin().add(rule);

    d.space().recheck_work_area();
    assert_box(d.space().work_area(false), bx(8.0, 5.0, 1906.0, 1068.0));
    assert_box(d.space().work_area(true), bx(4.0, 1.0, 1914.0, 1076.0));
    workspace_rule_mgr().pin().clear();
}

#[test]
fn a_monitor_layout_change_rechecks_and_retiles() {
    let d = dwindle(&[]);
    // the pointer manager also hears the event and lays the cursor out over
    // monitors with an output
    d.pointer_on_monitor();
    let w1 = d.open("one");
    *d.monitor.reserved_area.borrow_mut() = ReservedArea::from_sides(30.0, 0.0, 0.0, 0.0);
    bus().events.monitor.layout_changed.emit(());
    assert_box(d.space().work_area(false), bx(20.0, 50.0, 1880.0, 1010.0));
    assert_box(target_box(&w1), bx(20.0, 50.0, 1880.0, 1010.0));
    assert_box(window_box(&w1), bx(20.0, 50.0, 1880.0, 1010.0));

    // recalculating rechecks the work area as well
    *d.monitor.reserved_area.borrow_mut() = ReservedArea::from_sides(0.0, 0.0, 40.0, 0.0);
    d.space().recalculate(RecalculateReason::Unknown);
    assert_box(target_box(&w1), bx(20.0, 20.0, 1880.0, 1000.0));
}

#[test]
fn the_space_lists_its_targets() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let list = |d: &LayoutDesktop| {
        d.space()
            .targets()
            .iter()
            .map(|t| t.lock())
            .collect::<Vec<_>>()
    };
    let l = list(&d);
    assert_eq!(l.len(), 2);
    assert!(l[0] == target(&w1) && l[1] == target(&w2));

    // swapping swaps their places in the list too
    G_LAYOUT_MANAGER
        .pin()
        .switch_targets(target(&w1), target(&w2), true);
    let l = list(&d);
    assert!(l[0] == target(&w2) && l[1] == target(&w1));

    G_LAYOUT_MANAGER.pin().remove_target(target(&w1));
    let l = list(&d);
    assert_eq!(l.len(), 1);
    assert!(l[0] == target(&w2));
}

#[test]
fn target_positions_are_local_to_the_work_area() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert_box(
        d.space().target_position_local(target(&w1)),
        bx(0.0, 0.0, 940.0, 1040.0),
    );
    assert_box(
        d.space().target_position_local(target(&w2)),
        bx(940.0, 0.0, 940.0, 1040.0),
    );
}

#[test]
fn a_space_without_an_algorithm_answers_with_nothing() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    let ws = RegularWorkspace::create(
        WorkspaceNumberedId::new(5),
        d.monitor.clone(),
        String::new(),
        true,
    );
    let s = Space::create(ws.clone());
    assert!(s.workspace() == ws);
    assert!(!s.algorithm().valid());
    // the constructor computed the work area of the workspace's monitor
    assert_box(s.work_area(false), WORK_AREA);
    assert!(s.layout_msg("togglesplit").is_ok());
    assert_eq!(s.predict_size_for_new_tiled_target(), None);
    assert!(!s.get_next_candidate(target(&w1)).valid());
    s.resize_target(v(10.0, 10.0), target(&w1), CORNER_NONE);
    s.move_target(v(10.0, 10.0), target(&w1));
    s.set_target_geom(bx(0.0, 0.0, 10.0, 10.0), target(&w1));
    s.recalculate(RecalculateReason::Unknown);
    // w1 is untouched
    assert_box(target_box(&w1), WORK_AREA);
    drop(s);
    drop(ws);
}

#[test]
fn targets_are_routed_by_their_floating_state() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let a = d.algorithm();
    assert_eq!((a.tiled_targets(), a.floating_targets()), (2, 0));
    assert!(a.space() == d.space());

    G_LAYOUT_MANAGER.pin().change_floating_mode(target(&w2));
    assert_eq!((a.tiled_targets(), a.floating_targets()), (1, 1));

    // set_floating removes and re-adds through the other algorithm
    a.set_floating(target(&w1), true, false);
    assert!(target(&w1).floating());
    assert_eq!((a.tiled_targets(), a.floating_targets()), (0, 2));
    a.set_floating(target(&w1), false, false);
    assert_eq!((a.tiled_targets(), a.floating_targets()), (1, 1));
    assert_box(target_box(&w1), WORK_AREA);

    // the floating algorithm hands every message to the tiled one
    let err = a.layout_msg("bogus").unwrap_err();
    assert_eq!(err.message, "Unknown dwindle layoutmsg: bogus");
}

#[test]
fn next_candidate_from_the_layout_or_the_focus_history() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");
    float_at(&w3, bx(100.0, 100.0, 400.0, 300.0));
    d.focus(&w2);
    d.focus(&w3);
    G_LAYOUT_MANAGER.pin().remove_target(target(&w2));

    // focus_on_close 0: dwindle's node closest to the old middle
    assert!(d.algorithm().get_next_candidate(target(&w2)) == target(&w1));

    // focus_on_close 2: the most recent window of the history still in the space
    d.set("input:focus_on_close", ConfigData::Int(2));
    assert!(d.algorithm().get_next_candidate(target(&w2)) == target(&w3));
}

#[test]
fn next_candidate_of_a_floating_target_comes_from_the_history() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");
    float_at(&w3, bx(100.0, 100.0, 400.0, 300.0));
    d.focus(&w1);
    d.focus(&w3);
    G_LAYOUT_MANAGER.pin().remove_target(target(&w3));

    // w3 left the space, so the most recent window still in it is w1, not
    // the node closest to w3
    assert!(d.algorithm().get_next_candidate(target(&w3)) == target(&w1));
    let _ = w2;
}

#[test]
fn next_candidate_falls_back_to_any_target() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    float_at(&w2, bx(100.0, 100.0, 400.0, 300.0));
    G_LAYOUT_MANAGER.pin().remove_target(target(&w1));
    // dwindle has no node left: the last floating target
    assert!(d.algorithm().get_next_candidate(target(&w1)) == target(&w2));

    G_LAYOUT_MANAGER.pin().remove_target(target(&w2));
    assert!(!d.algorithm().get_next_candidate(target(&w1)).valid());
}

#[test]
fn set_target_geom_needs_a_floating_target_of_this_algorithm() {
    let d = dwindle(&right_split());
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w1 = d.open("one");
    let w2 = d.open("two");
    float_at(&w2, bx(100.0, 100.0, 400.0, 300.0));
    let a = d.algorithm();

    a.set_target_geom(bx(0.0, 0.0, 10.0, 10.0), target(&w1));
    assert_box(target_box(&w1), WORK_AREA);
    a.set_target_geom(bx(200.0, 200.0, 300.0, 300.0), target(&w2));
    assert_box(target_box(&w2), bx(200.0, 200.0, 300.0, 300.0));

    // a floating target of another space is not this algorithm's
    let w3 = d.open("three");
    target(&w3).assign_to_space(&ws2.space(), None);
    float_at(&w3, bx(2000.0, 100.0, 400.0, 300.0));
    a.set_target_geom(bx(0.0, 0.0, 300.0, 300.0), target(&w3));
    assert_box(target_box(&w3), bx(2000.0, 100.0, 400.0, 300.0));
}

#[test]
fn swapping_a_tiled_and_a_floating_target_swaps_their_roles() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let b = bx(100.0, 100.0, 400.0, 300.0);
    float_at(&w2, b);
    assert_box(target_box(&w1), WORK_AREA);

    G_LAYOUT_MANAGER
        .pin()
        .switch_targets(target(&w1), target(&w2), true);
    assert!(target(&w1).floating());
    assert!(!target(&w2).floating());
    assert!(w1.is_floating() && !w2.is_floating());
    assert_eq!(
        (
            d.algorithm().tiled_targets(),
            d.algorithm().floating_targets()
        ),
        (1, 1)
    );
    assert_box(target_box(&w2), WORK_AREA);
    assert_box(target_box(&w1), b);
}

#[test]
fn switching_the_tiled_algorithm_moves_and_unhides_every_target() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    w1.set_hidden(true);
    assert!(focus_state().window() == w2);

    d.algorithm()
        .update_tiled_algo(MasterAlgorithm::create_tiled());
    let tiled = d.algorithm().tiled_algo();
    assert_eq!(
        algo_matcher().get_name_for_tiled_algo_algo(Some(&*tiled.pin())),
        "master"
    );
    assert_eq!(d.algorithm().tiled_targets(), 2);
    assert!(!w1.is_hidden());
    // master: w1 the master at mfact 0.55, w2 on the stack
    assert_box(target_box(&w1), bx(20.0, 20.0, 1034.0, 1040.0));
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 1040.0));
    assert!(focus_state().window() == w2);
    // the new algorithm's parent is the same algorithm
    assert!(tiled.pin().mode_algorithm_base().parent.get().lock() == d.algorithm());
}

#[test]
fn switching_the_floating_algorithm_moves_every_floating_target() {
    let d = dwindle(&[]);
    let _w1 = d.open("one");
    let w2 = d.open("two");
    float_at(&w2, bx(100.0, 100.0, 400.0, 300.0));
    w2.set_hidden(true);
    let before = d.algorithm().floating_algo();

    d.algorithm().update_floating_algo(upcast!(
        DefaultFloatingAlgorithm::create(),
        dyn hyperwm_compositor::layout::algorithm::floating_algorithm::IFloatingAlgorithm
    ));
    let after = d.algorithm().floating_algo();
    assert!(before != after);
    assert!(!before.valid());
    assert_eq!(d.algorithm().floating_targets(), 1);
    assert!(!w2.is_hidden());
    assert!(target(&w2).floating());
    assert!(after.pin().mode_algorithm_base().parent.get().lock() == d.algorithm());
}

#[test]
fn recentering_a_floating_target() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    float_at(&w2, bx(100.0, 100.0, 400.0, 300.0));
    let t2 = target(&w2);

    // the default floating algorithm puts it back where it last placed it
    t2.set_position_global_box(bx(700.0, 700.0, 400.0, 300.0), TARGET_UPDATE_NONE);
    d.algorithm().recenter(t2.clone());
    assert_box(target_box(&w2), bx(100.0, 100.0, 400.0, 300.0));

    // The floating algorithm's recenter: the last floating size around the middle
    // of the work area
    t2.remember_floating_size(v(300.0, 200.0));
    let floating = d.algorithm().floating_algo().pin();
    i_floating_algorithm_recenter_base(&*floating, t2.clone());
    assert_box(target_box(&w2), bx(810.0, 440.0, 300.0, 200.0));
    // too small a size is not recentered
    t2.remember_floating_size(v(5.0, 300.0));
    i_floating_algorithm_recenter_base(&*floating, t2.clone());
    assert_box(target_box(&w2), bx(810.0, 440.0, 300.0, 200.0));
    drop(floating);

    // a tiled target is never recentered
    d.algorithm().recenter(target(&w1));
    assert_box(target_box(&w1), WORK_AREA);
}

#[test]
fn focal_points_lie_just_outside_the_ideal_box() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    let t1 = target(&w1);
    let tiled = d.algorithm().tiled_algo().pin();
    // the ideal box of a window filling the work area spans the monitor
    assert_eq!(
        tiled.focal_point_for_dir(t1.clone(), Direction::Up),
        Some(v(960.0, -1.0))
    );
    assert_eq!(
        tiled.focal_point_for_dir(t1.clone(), Direction::Down),
        Some(v(960.0, 1081.0))
    );
    assert_eq!(
        tiled.focal_point_for_dir(t1.clone(), Direction::Left),
        Some(v(-1.0, 540.0))
    );
    assert_eq!(
        tiled.focal_point_for_dir(t1.clone(), Direction::Right),
        Some(v(1921.0, 540.0))
    );
    assert_eq!(
        tiled.focal_point_for_dir(t1.clone(), Direction::Default),
        None
    );
    drop(tiled);

    let w2 = d.open("two");
    let t2 = target(&w2);
    float_at(&w2, bx(100.0, 100.0, 400.0, 300.0));
    let floating = d.algorithm().floating_algo().pin();
    assert_eq!(
        floating.focal_point_for_dir(t2.clone(), Direction::Right),
        Some(v(501.0, 250.0))
    );
    drop(floating);

    // a window the default handler made fullscreen: the monitor's box
    fullscreen_controller().set_fullscreen_mode_full(
        &w2,
        Some(FullscreenMode::Fullscreen),
        None,
        None,
        FullscreenMutationContext::Normal,
    );
    let floating = d.algorithm().floating_algo().pin();
    assert_eq!(
        floating.focal_point_for_dir(t2.clone(), Direction::Up),
        Some(v(960.0, -1.0))
    );
}

#[test]
fn mode_algorithm_base_bodies() {
    let d = dwindle(&[]);
    let floating = d.algorithm().floating_algo().pin();
    // the default floating algorithm keeps IModeAlgorithm's optional bodies
    assert!(floating.layout_msg("anything").is_ok());
    assert_eq!(floating.predict_size_for_new_target(), None);
    assert!(floating.get_fs_handler().valid());
    assert!(
        floating.get_fs_handler()
            == floating
                .mode_algorithm_base()
                .default_fullscreen_handler
                .downgrade()
    );
    // the default handler points back at its algorithm
    let handler = floating.get_fs_handler().pin();
    assert!(handler.fullscreen_handler_base().algorithm.get().valid());
    drop(handler);
    drop(floating);
    let _ = Sp::<Space>::null();
}
