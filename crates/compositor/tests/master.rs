// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the master layout algorithm
// (src/layout/algorithm/tiled/master) on real windows: the master and slave
// stacks in every orientation (and the center fallback), new windows (status,
// on top, before the active one, too big to tile), removing, resizing (mfact
// and the stack, smart and plain), swapping, cycling, rolling, masters added
// and removed, the orientation cycles, predicted sizes and every layout
// message.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Expected geometries are worked out from the algorithm's workspace
// calculation on the work area 20,20 1880x1040 of the 1920x1080 test monitor
// with the defaults of the option table (mfact 0.55, new_status slave,
// orientation left, slave_count_for_center_master 2, center_master_fallback
// left, smart_resizing on, gaps_in 5).

mod layout_support;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::config_errors::{ConfigErrorCode, ConfigErrorLevel};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::layout::algorithm::tiled::master::master_algorithm::MasterAlgorithm;
use hyperwm_compositor::layout::layout_manager::{CORNER_NONE, G_LAYOUT_MANAGER};
use layout_support::*;

fn master(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    LayoutDesktop::new("master", overrides)
}

fn msg(m: &str) {
    G_LAYOUT_MANAGER.pin().layout_msg(m).unwrap();
}

/// The left-orientation stack of three windows: w1 master, w2 and w3 slaves.
fn three(
    d: &LayoutDesktop,
) -> (
    hyperwm_compositor::desktop::desktop_types::WindowSp,
    hyperwm_compositor::desktop::desktop_types::WindowSp,
    hyperwm_compositor::desktop::desktop_types::WindowSp,
) {
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");
    (w1, w2, w3)
}

const MASTER_LEFT: hyperwm_utils::math::CBox =
    hyperwm_utils::math::CBox::new(20.0, 20.0, 1034.0, 1040.0);

#[test]
fn master_single_window_fills_the_work_area() {
    let d = master(&[]);
    let w1 = d.open("one");
    assert_box(target_box(&w1), WORK_AREA);
    assert_box(window_box(&w1), WORK_AREA);
}

#[test]
fn master_always_keep_position_keeps_the_master_width() {
    let d = master(&[("master:always_keep_position", ConfigData::Bool(true))]);
    let w1 = d.open("one");
    assert_box(target_box(&w1), MASTER_LEFT);
    drop(d);

    let d = master(&[
        ("master:always_keep_position", ConfigData::Bool(true)),
        ("master:orientation", ConfigData::String("right".into())),
    ]);
    let w1 = d.open("one");
    assert_box(target_box(&w1), bx(866.0, 20.0, 1034.0, 1040.0));
}

#[test]
fn master_two_windows_split_by_mfact() {
    let d = master(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert_box(target_box(&w1), MASTER_LEFT);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 1040.0));
    assert_box(window_box(&w1), bx(20.0, 20.0, 1029.0, 1040.0));
    assert_box(window_box(&w2), bx(1059.0, 20.0, 841.0, 1040.0));
    let m = d.tiled::<MasterAlgorithm>();
    assert!(m.get_node_from_target(target(&w1)).is_master.get());
    assert!(!m.get_node_from_target(target(&w2)).is_master.get());
}

#[test]
fn master_slaves_share_the_stack() {
    let d = master(&[]);
    let (w1, w2, w3) = three(&d);
    assert_box(target_box(&w1), MASTER_LEFT);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w3), bx(1054.0, 540.0, 846.0, 520.0));
    assert_box(window_box(&w2), bx(1059.0, 20.0, 841.0, 515.0));
    assert_box(window_box(&w3), bx(1059.0, 545.0, 841.0, 515.0));
}

#[test]
fn master_new_status_master_takes_over() {
    let d = master(&[("master:new_status", ConfigData::String("master".into()))]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert_box(target_box(&w2), MASTER_LEFT);
    assert_box(target_box(&w1), bx(1054.0, 20.0, 846.0, 1040.0));
}

#[test]
fn master_new_on_top_and_before_active() {
    let d = master(&[("master:new_on_top", ConfigData::Bool(true))]);
    let (w1, w2, w3) = three(&d);
    // order w3, w2, w1: w1 stays master, w3 tops the stack
    assert_box(target_box(&w1), MASTER_LEFT);
    assert_box(target_box(&w3), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w2), bx(1054.0, 540.0, 846.0, 520.0));
    drop(d);

    let d = master(&[("master:new_on_active", ConfigData::String("before".into()))]);
    let (_w1, w2, w3) = three(&d);
    // w3 goes before the focused w2
    assert_box(target_box(&w3), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w2), bx(1054.0, 540.0, 846.0, 520.0));
}

#[test]
fn master_removing_the_master_promotes_the_first_slave() {
    let d = master(&[]);
    let (w1, w2, w3) = three(&d);
    unmap(&w1);
    assert_box(target_box(&w2), MASTER_LEFT);
    assert_box(target_box(&w3), bx(1054.0, 20.0, 846.0, 1040.0));
    unmap(&w3);
    assert_box(target_box(&w2), WORK_AREA);
    assert_eq!(d.algorithm().tiled_targets(), 1);
}

#[test]
fn master_orientations() {
    let d = master(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");

    msg("orientationtop");
    assert_box(target_box(&w1), bx(20.0, 20.0, 1880.0, 572.0));
    assert_box(target_box(&w2), bx(20.0, 592.0, 1880.0, 468.0));

    msg("orientationright");
    assert_box(target_box(&w1), bx(866.0, 20.0, 1034.0, 1040.0));
    assert_box(target_box(&w2), bx(20.0, 20.0, 846.0, 1040.0));

    msg("orientationbottom");
    assert_box(target_box(&w1), bx(20.0, 488.0, 1880.0, 572.0));
    assert_box(target_box(&w2), bx(20.0, 20.0, 1880.0, 468.0));

    // one slave is below slave_count_for_center_master: the left fallback
    msg("orientationcenter");
    assert_box(target_box(&w1), MASTER_LEFT);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 1040.0));

    msg("orientationleft");
    assert_box(target_box(&w1), MASTER_LEFT);
}

#[test]
fn master_center_orientation_puts_slaves_on_both_sides() {
    let d = master(&[("master:orientation", ConfigData::String("center".into()))]);
    let (w1, w2, w3) = three(&d);
    assert_box(target_box(&w1), bx(443.0, 20.0, 1034.0, 1040.0));
    assert_box(target_box(&w2), bx(20.0, 20.0, 423.0, 1040.0));
    assert_box(target_box(&w3), bx(1477.0, 20.0, 423.0, 1040.0));

    // a fourth slave goes left again: two left, one right
    let w4 = d.open("four");
    assert_box(target_box(&w2), bx(20.0, 20.0, 423.0, 520.0));
    assert_box(target_box(&w3), bx(1477.0, 20.0, 423.0, 1040.0));
    assert_box(target_box(&w4), bx(20.0, 540.0, 423.0, 520.0));
}

#[test]
fn master_center_fallback_right_starts_on_the_right() {
    let d = master(&[
        ("master:orientation", ConfigData::String("center".into())),
        (
            "master:center_master_fallback",
            ConfigData::String("right".into()),
        ),
    ]);
    let (w1, w2, w3) = three(&d);
    assert_box(target_box(&w1), bx(443.0, 20.0, 1034.0, 1040.0));
    assert_box(target_box(&w2), bx(1477.0, 20.0, 423.0, 1040.0));
    assert_box(target_box(&w3), bx(20.0, 20.0, 423.0, 1040.0));
}

#[test]
fn master_orientation_cycles() {
    let d = master(&[]);
    let w1 = d.open("one");
    let _w2 = d.open("two");

    // left -> top
    msg("orientationnext");
    assert_box(target_box(&w1), bx(20.0, 20.0, 1880.0, 572.0));
    // top -> left
    msg("orientationprev");
    assert_box(target_box(&w1), MASTER_LEFT);
    // left -> center (wraps backwards); one slave falls back to left
    msg("orientationprev");
    assert_box(target_box(&w1), MASTER_LEFT);
    // center -> left (wraps forwards)
    msg("orientationnext");
    assert_box(target_box(&w1), MASTER_LEFT);

    // a cycle of its own: left is not in it, so its first entry
    msg("orientationcycle right bottom");
    assert_box(target_box(&w1), bx(866.0, 20.0, 1034.0, 1040.0));
    msg("orientationcycle right bottom");
    assert_box(target_box(&w1), bx(20.0, 488.0, 1880.0, 572.0));
    msg("orientationcycle right bottom");
    assert_box(target_box(&w1), bx(866.0, 20.0, 1034.0, 1040.0));
}

#[test]
fn master_workspace_rule_orientation_is_the_default() {
    use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
    use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
    let d = master(&[]);
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = "1".to_string();
    rule.layoutopts
        .insert("orientation".to_string(), "top".to_string());
    workspace_rule_mgr().pin().add(rule);
    let w1 = d.open("one");
    let _w2 = d.open("two");
    assert_box(target_box(&w1), bx(20.0, 20.0, 1880.0, 572.0));
}

#[test]
fn master_mfact_messages() {
    let d = master(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");

    msg("mfact 0.1");
    assert_box(target_box(&w1), bx(20.0, 20.0, 1222.0, 1040.0));
    assert_box(target_box(&w2), bx(1242.0, 20.0, 658.0, 1040.0));

    msg("mfact exact 0.3");
    assert_box(target_box(&w1), bx(20.0, 20.0, 564.0, 1040.0));

    // clamped to 0.05 .. 0.95
    msg("mfact exact 2");
    assert_box(target_box(&w1), bx(20.0, 20.0, 1786.0, 1040.0));
    msg("mfact -5");
    assert_box(target_box(&w1), bx(20.0, 20.0, 94.0, 1040.0));

    let err = G_LAYOUT_MANAGER.pin().layout_msg("mfact abc").unwrap_err();
    assert_eq!(err.message, "bad ratio");
    assert_eq!(err.code, ConfigErrorCode::InvalidArgument);
}

#[test]
fn master_addmaster_and_removemaster() {
    let d = master(&[]);
    let (w1, w2, w3) = three(&d);
    assert!(focus_state().window() == w3);

    msg("addmaster");
    assert_box(target_box(&w1), bx(20.0, 20.0, 1034.0, 520.0));
    assert_box(target_box(&w3), bx(20.0, 540.0, 1034.0, 520.0));
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 1040.0));

    // two masters and one slave: nothing left to add without allow_small_split
    let err = G_LAYOUT_MANAGER.pin().layout_msg("addmaster").unwrap_err();
    assert_eq!(err.message, "nothing to do");
    assert_eq!(err.level, ConfigErrorLevel::Warning);

    msg("removemaster");
    assert_box(target_box(&w1), MASTER_LEFT);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w3), bx(1054.0, 540.0, 846.0, 520.0));

    let err = G_LAYOUT_MANAGER
        .pin()
        .layout_msg("removemaster")
        .unwrap_err();
    assert_eq!(err.message, "nothing to do");
}

#[test]
fn master_swapwithmaster() {
    let d = master(&[]);
    let (w1, w2, w3) = three(&d);
    msg("swapwithmaster");
    assert_box(target_box(&w3), MASTER_LEFT);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w1), bx(1054.0, 540.0, 846.0, 520.0));
    assert!(focus_state().window() == w3);

    // focused master: swaps with the first slave, focus to the new child
    msg("swapwithmaster");
    assert_box(target_box(&w2), MASTER_LEFT);
    assert_box(target_box(&w3), bx(1054.0, 20.0, 846.0, 520.0));
    assert!(focus_state().window() == w3);

    // ignoremaster on the focused master does nothing
    d.focus(&w2);
    msg("swapwithmaster auto ignoremaster");
    assert_box(target_box(&w2), MASTER_LEFT);
}

#[test]
fn master_focusmaster() {
    let d = master(&[]);
    let (w1, w2, w3) = three(&d);
    d.focus(&w2);
    msg("focusmaster previous");
    assert!(focus_state().window() == w1);
    msg("focusmaster previous");
    assert!(focus_state().window() == w2);

    d.focus(&w1);
    // auto on the master: the first slave
    msg("focusmaster");
    assert!(focus_state().window() == w2);
    d.focus(&w3);
    msg("focusmaster master");
    assert!(focus_state().window() == w1);
    msg("focusmaster master");
    assert!(focus_state().window() == w1);
}

#[test]
fn master_cycle_and_swap_next_prev() {
    let d = master(&[]);
    let (w1, w2, w3) = three(&d);

    d.focus(&w1);
    msg("cyclenext");
    assert!(focus_state().window() == w2);
    msg("cyclenext");
    assert!(focus_state().window() == w3);
    msg("cyclenext");
    assert!(focus_state().window() == w1);
    msg("cycleprev");
    assert!(focus_state().window() == w3);

    // noloop: from the last slave there is no next
    msg("cyclenext noloop");
    assert!(focus_state().window() == w3);

    d.focus(&w2);
    msg("swapnext");
    assert_box(target_box(&w3), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w2), bx(1054.0, 540.0, 846.0, 520.0));
    assert!(focus_state().window() == w2);

    msg("swapprev");
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w3), bx(1054.0, 540.0, 846.0, 520.0));
}

#[test]
fn master_rollnext_and_rollprev() {
    let d = master(&[]);
    let (w1, w2, w3) = three(&d);
    d.focus(&w1);

    // w1, w2, w3 -> w2 (master), w3, w1
    msg("rollnext");
    assert_box(target_box(&w2), MASTER_LEFT);
    assert_box(target_box(&w3), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w1), bx(1054.0, 540.0, 846.0, 520.0));
    assert!(focus_state().window() == w2);

    // w2, w3, w1 -> w1 (master), w2, w3
    msg("rollprev");
    assert_box(target_box(&w1), MASTER_LEFT);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 520.0));
    assert_box(target_box(&w3), bx(1054.0, 540.0, 846.0, 520.0));
    assert!(focus_state().window() == w1);
}

#[test]
fn master_messages_without_a_window() {
    let d = master(&[]);
    let err = G_LAYOUT_MANAGER
        .pin()
        .layout_msg("swapwithmaster")
        .unwrap_err();
    assert_eq!(err.message, "No focused window");
    assert_eq!(err.code, ConfigErrorCode::NoTarget);
    let err = G_LAYOUT_MANAGER.pin().layout_msg("cyclenext").unwrap_err();
    assert_eq!(err.message, "no window");
    let err = G_LAYOUT_MANAGER.pin().layout_msg("rollnext").unwrap_err();
    assert_eq!(err.message, "window couldnt be found");
    let err = G_LAYOUT_MANAGER.pin().layout_msg("").unwrap_err();
    assert_eq!(err.message, "layoutmsg without params");
    let err = G_LAYOUT_MANAGER.pin().layout_msg("frob").unwrap_err();
    assert_eq!(err.message, "Unknown master layoutmsg: frob");
    drop(d);
}

#[test]
fn master_resize_changes_mfact() {
    let d = master(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");

    // 192 / 1920 = 0.1 more master
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(192.0, 0.0), target(&w1), CORNER_NONE);
    assert_box(target_box(&w1), bx(20.0, 20.0, 1222.0, 1040.0));
    assert_box(target_box(&w2), bx(1242.0, 20.0, 658.0, 1040.0));

    // from the slave side the same delta grows the master as well
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(-192.0, 0.0), target(&w2), CORNER_NONE);
    assert_box(target_box(&w1), MASTER_LEFT);

    // a single window is not resized
    unmap(&w2);
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(192.0, 0.0), target(&w1), CORNER_NONE);
    assert_box(target_box(&w1), WORK_AREA);
}

#[test]
fn master_smart_resize_of_the_stack() {
    let d = master(&[]);
    let (_w1, w2, w3) = three(&d);
    // the next slave gives up what w2 takes
    // the stack's size is the monitor's logical box minus reserved (1080 / 2), not the work area
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(0.0, 108.0), target(&w2), CORNER_NONE);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 624.0));
    assert_box(target_box(&w3), bx(1054.0, 644.0, 846.0, 416.0));
}

#[test]
fn master_plain_resize_of_the_stack() {
    let d = master(&[("master:smart_resizing", ConfigData::Bool(false))]);
    let (_w1, w2, w3) = three(&d);
    // the stack's size is the monitor's logical box minus reserved (1080 / 2), not the work area
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(0.0, 108.0), target(&w2), CORNER_NONE);
    assert_box(target_box(&w2), bx(1054.0, 20.0, 846.0, 624.0));
    assert_box(target_box(&w3), bx(1054.0, 644.0, 846.0, 416.0));
}

#[test]
fn master_predicts_new_sizes() {
    let d = master(&[]);
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(1920.0, 1080.0))
    );
    let _w1 = d.open("one");
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(960.0, 1080.0))
    );
    let _w2 = d.open("two");
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(886.0, 540.0))
    );
}

#[test]
fn master_too_big_max_size_floats_the_window() {
    let d = master(&[]);
    let _w1 = d.open("one");
    let w2 = d.open_with(|b| {
        b.hints.set(
            hyperwm_compositor::desktop::view::window::window_backend::GeometryHints {
                max_size: Some(v(400.0, 2000.0)),
                ..Default::default()
            },
        );
    });
    // 400 < 1920 * (1 - 0.55)
    assert!(target(&w2).floating());
    assert_eq!(d.algorithm().tiled_targets(), 1);
    assert_eq!(d.algorithm().floating_targets(), 1);
}

#[test]
fn master_swap_targets_and_next_candidate() {
    let d = master(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER
        .pin()
        .switch_targets(target(&w1), target(&w2), true);
    assert_box(target_box(&w2), MASTER_LEFT);
    assert_box(target_box(&w1), bx(1054.0, 20.0, 846.0, 1040.0));
    assert!(
        G_LAYOUT_MANAGER
            .pin()
            .get_next_candidate(d.space(), target(&w1))
            == target(&w1)
    );
    drop(d);

    // focus_master_on_close: the master first
    let d = master(&[("master:focus_master_on_close", ConfigData::Bool(true))]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert!(
        G_LAYOUT_MANAGER
            .pin()
            .get_next_candidate(d.space(), target(&w2))
            == target(&w1)
    );
}

#[test]
fn master_move_in_direction_switches_with_the_neighbour() {
    let d = master(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w2), "l", false);
    assert_box(target_box(&w2), MASTER_LEFT);
    assert_box(target_box(&w1), bx(1054.0, 20.0, 846.0, 1040.0));
}
