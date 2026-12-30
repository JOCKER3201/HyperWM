// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the dwindle layout algorithm
// (src/layout/algorithm/tiled/dwindle) on real windows: inserting (split
// direction from the box's aspect, force_split, the cursor side, preselect),
// removing, resizing (smart and plain, one and two axes of freedom), split
// ratios, toggling, swapping, rotating and moving splits to the root,
// swapping and moving targets, pseudo-tiling, predicting sizes, the next
// candidate and every layout message.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Expected geometries are worked out from the dwindle algorithm and
// the window target's update_pos on the 1920x1080 test monitor
// with the option defaults of src/config/values: gaps_out 20
// (work area 20,20 1880x1040), gaps_in 5, split_width_multiplier 1,
// default_split_ratio 1, use_active_for_splits on, smart_resizing on. Without
// the pointer manager the cursor is at 0,0. These tests create no decoration
// positioner (the compositor's startup does), so the windows' decorations
// reserve nothing and their reserved area is empty.

mod layout_support;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::config_errors::{ConfigErrorCode, ConfigErrorLevel};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::layout::algorithm::tiled::dwindle::dwindle_algorithm::DwindleAlgorithm;
use hyperwm_compositor::layout::layout_manager::{CORNER_NONE, CORNER_TOPLEFT, G_LAYOUT_MANAGER};
use layout_support::*;

fn dwindle(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    LayoutDesktop::new("dwindle", overrides)
}

/// force_split 2 puts every new window right of / below the one it opens on.
fn right_split() -> Vec<(&'static str, ConfigData)> {
    vec![("dwindle:force_split", ConfigData::Int(2))]
}

#[test]
fn dwindle_first_window_fills_the_work_area() {
    let d = dwindle(&[]);
    let w1 = d.open("one");

    assert!(focus_state().window() == w1);
    assert_box(d.space().work_area(false), WORK_AREA);
    assert_box(target_box(&w1), WORK_AREA);
    // sticking to every work area edge: no inner gaps
    assert_box(window_box(&w1), WORK_AREA);
    assert_eq!(d.algorithm().tiled_targets(), 1);
    assert_eq!(d.algorithm().floating_targets(), 0);
}

#[test]
fn dwindle_second_window_splits_side_by_side_on_the_cursor_side() {
    // force_split 0 follows the cursor: at 0,0 it is over the first half, so
    // the new window becomes the first child
    let d = dwindle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");

    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w1), bx(960.0, 20.0, 940.0, 1040.0));
    // inner gaps of 5 where a window does not stick to the work area
    assert_box(window_box(&w2), bx(20.0, 20.0, 935.0, 1040.0));
    assert_box(window_box(&w1), bx(965.0, 20.0, 935.0, 1040.0));
}

#[test]
fn dwindle_force_split_left_and_right() {
    let d = dwindle(&[("dwindle:force_split", ConfigData::Int(1))]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w1), bx(960.0, 20.0, 940.0, 1040.0));
    drop(d);

    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));
}

#[test]
fn dwindle_third_window_splits_the_focused_one_top_and_bottom() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert!(focus_state().window() == w2);
    let w3 = d.open("three");

    // w2's box is taller than wide, so its split is top/bottom
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 520.0));
    assert_box(target_box(&w3), bx(960.0, 540.0, 940.0, 520.0));
    assert_box(window_box(&w2), bx(965.0, 20.0, 935.0, 515.0));
    assert_box(window_box(&w3), bx(965.0, 545.0, 935.0, 515.0));
    assert_eq!(d.algorithm().tiled_targets(), 3);
}

#[test]
fn dwindle_split_width_multiplier_changes_the_split_direction() {
    // with a multiplier of 2, 1880 > 1040 * 2 is false: the first split is top/bottom
    let d = dwindle(&[
        ("dwindle:force_split", ConfigData::Int(2)),
        ("dwindle:split_width_multiplier", ConfigData::Float(2.0)),
    ]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert_box(target_box(&w1), bx(20.0, 20.0, 1880.0, 520.0));
    assert_box(target_box(&w2), bx(20.0, 540.0, 1880.0, 520.0));
}

#[test]
fn dwindle_removing_a_window_gives_its_space_to_the_sibling() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");

    unmap(&w2);
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w3), bx(960.0, 20.0, 940.0, 1040.0));
    assert_eq!(d.algorithm().tiled_targets(), 2);

    unmap(&w1);
    assert_box(target_box(&w3), WORK_AREA);
    assert_eq!(d.algorithm().tiled_targets(), 1);

    unmap(&w3);
    assert_eq!(d.algorithm().tiled_targets(), 0);
    let dwindle = d.tiled::<DwindleAlgorithm>();
    assert!(!dwindle.get_node_from_window(w3.clone()).valid());
}

#[test]
fn dwindle_closing_focuses_the_closest_remaining_node() {
    let d = dwindle(&right_split());
    let _w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");
    assert!(focus_state().window() == w3);

    unmap(&w3);
    // Algorithm::get_next_candidate asks dwindle for the node closest to w3's middle
    assert!(focus_state().window() == w2);
}

#[test]
fn dwindle_get_next_candidate_is_the_closest_node() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");

    let lm = G_LAYOUT_MANAGER.pin();
    // the closest node to a target's own middle is its own
    assert!(lm.get_next_candidate(d.space(), target(&w2)) == target(&w2));
    assert!(lm.get_next_candidate(d.space(), target(&w1)) == target(&w1));
}

#[test]
fn dwindle_splitratio_messages() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let lm = G_LAYOUT_MANAGER.pin();

    // relative: 1 + 0.5
    lm.layout_msg("splitratio 0.5").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 1410.0, 1040.0));
    assert_box(target_box(&w2), bx(1430.0, 20.0, 470.0, 1040.0));

    // relative and negative: 1.5 - 0.75
    lm.layout_msg("splitratio -0.75").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 705.0, 1040.0));

    // exact
    lm.layout_msg("splitratio 1.25 exact").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 1175.0, 1040.0));

    // clamped to 0.1 .. 1.9
    lm.layout_msg("splitratio 5").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 1786.0, 1040.0));
    lm.layout_msg("splitratio 0 exact").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 94.0, 1040.0));

    let err = lm.layout_msg("splitratio").unwrap_err();
    assert_eq!(err.message, "splitratio requires an arg");
    assert_eq!(err.code, ConfigErrorCode::InvalidArgument);

    let err = lm.layout_msg("splitratio abc").unwrap_err();
    assert_eq!(err.message, "failed to parse \"abc\" as a delta");
    assert_eq!(err.level, ConfigErrorLevel::Error);
}

#[test]
fn dwindle_splitratio_on_a_single_node_is_refused() {
    let d = dwindle(&[]);
    let _w1 = d.open("one");
    let err = G_LAYOUT_MANAGER
        .pin()
        .layout_msg("splitratio 0.2")
        .unwrap_err();
    assert_eq!(err.message, "cannot alter split ratio on no / single node");
    assert_eq!(err.level, ConfigErrorLevel::Warning);
    assert_eq!(err.code, ConfigErrorCode::InvalidState);
    // the node check comes before the delta's parse check
    let err = G_LAYOUT_MANAGER
        .pin()
        .layout_msg("splitratio abc")
        .unwrap_err();
    assert_eq!(err.message, "cannot alter split ratio on no / single node");
}

#[test]
fn dwindle_togglesplit_needs_preserve_split() {
    // without preserve_split the recalculation picks the direction from the aspect again
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER.pin().layout_msg("togglesplit").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));
    drop(d);

    let mut o = right_split();
    o.push(("dwindle:preserve_split", ConfigData::Bool(true)));
    let d = dwindle(&o);
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER.pin().layout_msg("togglesplit").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 1880.0, 520.0));
    assert_box(target_box(&w2), bx(20.0, 540.0, 1880.0, 520.0));
    G_LAYOUT_MANAGER.pin().layout_msg("togglesplit").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
}

#[test]
fn dwindle_swapsplit_swaps_the_parents_children() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER.pin().layout_msg("swapsplit").unwrap();
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w1), bx(960.0, 20.0, 940.0, 1040.0));
}

#[test]
fn dwindle_rotatesplit_by_angles() {
    let mut o = right_split();
    o.push(("dwindle:preserve_split", ConfigData::Bool(true)));
    let d = dwindle(&o);
    let w1 = d.open("one");
    let w2 = d.open("two");
    let lm = G_LAYOUT_MANAGER.pin();

    // 90: side by side becomes top/bottom without a swap
    lm.layout_msg("rotatesplit").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 1880.0, 520.0));
    assert_box(target_box(&w2), bx(20.0, 540.0, 1880.0, 520.0));

    // 90 again: top/bottom becomes side by side with a swap
    lm.layout_msg("rotatesplit 90").unwrap();
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w1), bx(960.0, 20.0, 940.0, 1040.0));

    // 180: only the swap
    lm.layout_msg("rotatesplit 180").unwrap();
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));

    // -90 normalizes to 270: side by side swaps and becomes top/bottom
    lm.layout_msg("rotatesplit -90").unwrap();
    assert_box(target_box(&w2), bx(20.0, 20.0, 1880.0, 520.0));
    assert_box(target_box(&w1), bx(20.0, 540.0, 1880.0, 520.0));

    // 360 is no change
    lm.layout_msg("rotatesplit 360").unwrap();
    assert_box(target_box(&w2), bx(20.0, 20.0, 1880.0, 520.0));

    let err = lm.layout_msg("rotatesplit abc").unwrap_err();
    assert_eq!(err.message, "Invalid angle argument");
    assert_eq!(err.code, ConfigErrorCode::InvalidArgument);
}

#[test]
fn dwindle_movetoroot_stable_and_unstable() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");
    assert!(focus_state().window() == w3);

    // w3 swaps places with the root's other child (w1); stable keeps w3 on its side
    G_LAYOUT_MANAGER.pin().layout_msg("movetoroot").unwrap();
    assert_box(target_box(&w3), bx(960.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 520.0));
    assert_box(target_box(&w1), bx(20.0, 540.0, 940.0, 520.0));

    // already at the root
    let err = G_LAYOUT_MANAGER.pin().layout_msg("movetoroot").unwrap_err();
    assert_eq!(err.message, "can't movetoroot in the current workspace");
    drop(d);

    let d = dwindle(&right_split());
    let _w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");
    G_LAYOUT_MANAGER
        .pin()
        .layout_msg("movetoroot title:three unstable")
        .unwrap();
    assert_box(target_box(&w3), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 520.0));
}

#[test]
fn dwindle_preselect_orders_the_next_window_once() {
    let mut o = right_split();
    o.push(("dwindle:preserve_split", ConfigData::Bool(true)));
    let d = dwindle(&o);
    let w1 = d.open("one");
    G_LAYOUT_MANAGER.pin().layout_msg("preselect u").unwrap();
    let w2 = d.open("two");
    // up: the new window goes first in a top/bottom split
    assert_box(target_box(&w2), bx(20.0, 20.0, 1880.0, 520.0));
    assert_box(target_box(&w1), bx(20.0, 540.0, 1880.0, 520.0));

    // the override did not persist: the third window follows force_split
    let w3 = d.open("three");
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 520.0));
    assert_box(target_box(&w3), bx(960.0, 20.0, 940.0, 520.0));
}

#[test]
fn dwindle_preselect_without_preserve_split_keeps_only_the_order() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    G_LAYOUT_MANAGER.pin().layout_msg("preselect l").unwrap();
    let w2 = d.open("two");
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w1), bx(960.0, 20.0, 940.0, 1040.0));

    let err = G_LAYOUT_MANAGER.pin().layout_msg("preselect").unwrap_err();
    assert_eq!(err.message, "No direction for preselect");
}

#[test]
fn dwindle_permanent_direction_override_persists() {
    // preserve_split keeps the right/right splits through the workspace's recalculation
    let d = dwindle(&[
        (
            "dwindle:permanent_direction_override",
            ConfigData::Bool(true),
        ),
        ("dwindle:preserve_split", ConfigData::Bool(true)),
    ]);
    let w1 = d.open("one");
    G_LAYOUT_MANAGER.pin().layout_msg("preselect r").unwrap();
    let w2 = d.open("two");
    let w3 = d.open("three");
    // right twice: w2 right of w1, w3 right of w2
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 470.0, 1040.0));
    assert_box(target_box(&w3), bx(1430.0, 20.0, 470.0, 1040.0));

    // any other character resets it
    G_LAYOUT_MANAGER.pin().layout_msg("preselect x").unwrap();
}

#[test]
fn dwindle_unknown_message_is_an_error() {
    let d = dwindle(&[]);
    let _w1 = d.open("one");
    let err = G_LAYOUT_MANAGER
        .pin()
        .layout_msg("frobnicate 1")
        .unwrap_err();
    assert_eq!(err.message, "Unknown dwindle layoutmsg: frobnicate 1");
    assert_eq!(err.level, ConfigErrorLevel::Error);
    assert_eq!(err.code, ConfigErrorCode::InvalidArgument);
}

#[test]
fn dwindle_smart_resize_moves_the_split() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");

    // 1 + 100 * 2 / 1880: the divider moves 100 to the right
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(100.0, 0.0), target(&w1), CORNER_NONE);
    assert_box(target_box(&w1), bx(20.0, 20.0, 1040.0, 1040.0));
    assert_box(target_box(&w2), bx(1060.0, 20.0, 840.0, 1040.0));

    // a vertical delta has no top/bottom split to move
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(0.0, 80.0), target(&w2), CORNER_NONE);
    assert_box(target_box(&w2), bx(1060.0, 20.0, 840.0, 1040.0));

    // resizing the second child by -100 moves the divider back
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(-100.0, 0.0), target(&w2), CORNER_NONE);
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
}

#[test]
fn dwindle_plain_resize_with_two_axes_of_freedom() {
    let mut o = right_split();
    o.push(("dwindle:smart_resizing", ConfigData::Bool(false)));
    let d = dwindle(&o);
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");

    // w3's parent splits top/bottom, the root side by side
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(50.0, 40.0), target(&w3), CORNER_NONE);
    // root: 1 + 50 * 2 / 1880, w3's parent: 1 + 40 * 2 / 1040
    assert_box(target_box(&w1), bx(20.0, 20.0, 990.0, 1040.0));
    assert_box(target_box(&w2), bx(1010.0, 20.0, 890.0, 560.0));
    assert_box(target_box(&w3), bx(1010.0, 580.0, 890.0, 480.0));
}

#[test]
fn dwindle_plain_resize_with_one_axis_of_freedom() {
    let mut o = right_split();
    o.push(("dwindle:smart_resizing", ConfigData::Bool(false)));
    let d = dwindle(&o);
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(-200.0, 300.0), target(&w2), CORNER_NONE);
    assert_box(target_box(&w1), bx(20.0, 20.0, 740.0, 1040.0));
    assert_box(target_box(&w2), bx(760.0, 20.0, 1140.0, 1040.0));

    // the only window on a workspace is not resized
    unmap(&w1);
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(-200.0, 0.0), target(&w2), CORNER_NONE);
    assert_box(target_box(&w2), WORK_AREA);
}

#[test]
fn dwindle_swap_targets_swaps_places() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    G_LAYOUT_MANAGER
        .pin()
        .switch_targets(target(&w1), target(&w2), true);
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w1), bx(960.0, 20.0, 940.0, 1040.0));
    assert!(focus_state().window() == w2);

    // without preserving focus, the focus follows to the other window
    G_LAYOUT_MANAGER
        .pin()
        .switch_targets(target(&w1), target(&w2), false);
    assert!(focus_state().window() == w1);
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
}

#[test]
fn dwindle_move_in_direction_reinserts_on_the_other_side() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");

    // moving left toward the immediate divider: w2 ends up first
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w2), "l", false);
    assert_box(target_box(&w2), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w1), bx(960.0, 20.0, 940.0, 1040.0));
    assert_eq!(d.algorithm().tiled_targets(), 2);

    // and back right
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w2), "r", false);
    assert_box(target_box(&w1), bx(20.0, 20.0, 940.0, 1040.0));
    assert_box(target_box(&w2), bx(960.0, 20.0, 940.0, 1040.0));
}

#[test]
fn dwindle_move_in_direction_silent_keeps_focus_at_the_old_position() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert!(focus_state().window() == w2);
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w2), "l", true);
    // the node now at w2's old middle is w1's
    assert!(focus_state().window() == w1);
}

#[test]
fn dwindle_move_to_another_monitor_without_fallback_is_a_noop() {
    let d = dwindle(&[(
        "binds:window_direction_monitor_fallback",
        ConfigData::Bool(false),
    )]);
    let _ = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w1 = d.open("one");
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w1), "r", false);
    assert!(w1.workspace.get() == d.workspace);
    assert_box(target_box(&w1), WORK_AREA);
}

#[test]
fn dwindle_move_to_another_monitor_with_a_focal_point() {
    let d = dwindle(&[]);
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w1 = d.open("one");
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w1), "r", false);
    assert!(w1.workspace.get() == ws2);
    assert!(w1.layout_target().space() == ws2.space());
    assert_box(target_box(&w1), bx(1940.0, 20.0, 1880.0, 1040.0));
    assert_eq!(d.algorithm().tiled_targets(), 0);
    assert_eq!(ws2.space().algorithm().tiled_targets(), 1);
}

#[test]
fn dwindle_assigning_to_another_space_moves_the_target() {
    let d = dwindle(&right_split());
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1280.0, 720.0), 2);
    let w1 = d.open("one");
    let w2 = d.open("two");

    w2.layout_target().assign_to_space(&ws2.space(), None);
    assert!(w2.workspace.get() == ws2);
    assert_box(target_box(&w1), WORK_AREA);
    assert_box(target_box(&w2), bx(1940.0, 20.0, 1240.0, 680.0));
}

#[test]
fn dwindle_pseudo_tiling_centers_the_pseudo_size() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    let t = target(&w1);

    t.set_pseudo_size(v(1280.0, 720.0));
    t.set_pseudo(true);
    // fits: centered in the tile
    assert_box(target_box(&w1), WORK_AREA);
    assert_box(window_box(&w1), bx(320.0, 180.0, 1280.0, 720.0));

    // too wide: scaled to the tile's width and centered vertically
    t.set_pseudo_size(v(2000.0, 500.0));
    assert_box(window_box(&w1), bx(20.0, 305.0, 1880.0, 470.0));

    t.set_pseudo(false);
    assert_box(window_box(&w1), WORK_AREA);
}

#[test]
fn dwindle_resizing_a_pseudo_target_changes_its_pseudo_size() {
    let d = dwindle(&[]);
    let w1 = d.open("one");
    let t = target(&w1);
    t.set_pseudo_size(v(1280.0, 720.0));
    t.set_pseudo(true);

    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(100.0, 50.0), t.clone(), CORNER_NONE);
    assert_eq!(t.pseudo_size(), v(1380.0, 770.0));
    assert_box(window_box(&w1), bx(270.0, 155.0, 1380.0, 770.0));

    // from the top left corner the delta is mirrored
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(100.0, 50.0), t.clone(), CORNER_TOPLEFT);
    assert_eq!(t.pseudo_size(), v(1280.0, 720.0));

    // clamped to the tile and to MIN_WINDOW_SIZE
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(5000.0, 5000.0), t.clone(), CORNER_NONE);
    assert_eq!(t.pseudo_size(), v(1880.0, 1040.0));
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(-5000.0, -5000.0), t.clone(), CORNER_NONE);
    assert_eq!(t.pseudo_size(), v(20.0, 20.0));
}

#[test]
fn dwindle_predicts_half_of_the_focused_node() {
    let d = dwindle(&[]);
    // no window: the focused monitor's size
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(1920.0, 1080.0))
    );
    let _w1 = d.open("one");
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(940.0, 1040.0))
    );
}

#[test]
fn dwindle_toggling_floating_retiles_the_rest() {
    let d = dwindle(&right_split());
    let w1 = d.open("one");
    let w2 = d.open("two");

    G_LAYOUT_MANAGER.pin().change_floating_mode(target(&w2));
    assert!(target(&w2).floating());
    assert!(w2.is_floating());
    assert_eq!(d.algorithm().tiled_targets(), 1);
    assert_eq!(d.algorithm().floating_targets(), 1);
    assert_box(target_box(&w1), WORK_AREA);

    G_LAYOUT_MANAGER.pin().change_floating_mode(target(&w2));
    assert!(!target(&w2).floating());
    assert_eq!(d.algorithm().tiled_targets(), 2);
    assert_eq!(d.algorithm().floating_targets(), 0);
}

#[test]
fn dwindle_too_small_max_size_makes_a_window_float() {
    let d = dwindle(&[]);
    let _w1 = d.open("one");
    let w2 = d.open_with(|b| {
        b.hints.set(
            hyperwm_compositor::desktop::view::window::window_backend::GeometryHints {
                max_size: Some(v(300.0, 300.0)),
                ..Default::default()
            },
        );
    });
    assert!(target(&w2).floating());
    assert_eq!(d.algorithm().tiled_targets(), 1);
    assert_eq!(d.algorithm().floating_targets(), 1);
}
