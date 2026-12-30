// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the monocle layout algorithm
// (src/layout/algorithm/tiled/monocle) on real windows: every target on the
// work area, only the visible one shown and accepting input, cycling,
// following the focus, removing with and without history, swapping,
// predicting, moving to another monitor, the layout messages and the
// destructor's unhiding when the workspace switches layouts.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.

mod layout_support;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::config_errors::ConfigErrorCode;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use hyperwm_compositor::desktop::view::focusable::focusable::IFocusable;
use hyperwm_compositor::desktop::view::window::window::WindowAlpha;
use hyperwm_compositor::layout::algorithm::tiled::dwindle::dwindle_algorithm::DwindleAlgorithm;
use hyperwm_compositor::layout::algorithm::tiled::monocle::monocle_algorithm::MonocleAlgorithm;
use hyperwm_compositor::layout::layout_manager::{CORNER_NONE, G_LAYOUT_MANAGER};
use hyperwm_compositor::layout::supplementary::workspace_algo_matcher::algo_matcher;
use hyperwm_utils::memory::dynamic_pointer_cast;
use layout_support::*;

fn monocle(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    LayoutDesktop::new("monocle", overrides)
}

/// Whether the monocle layout shows `w`: its layout alpha's goal is 1 and its
/// input is not blocked by the monocle.
fn shown(w: &WindowSp) -> bool {
    let alpha = w.presentation().alpha_goal(WindowAlpha::Layout);
    let blocked = w.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE);
    assert_eq!(
        alpha == 1.0,
        !blocked,
        "the layout alpha and the input block agree"
    );
    alpha == 1.0
}

#[test]
fn monocle_every_target_gets_the_work_area_and_the_last_is_shown() {
    let d = monocle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");
    for w in [&w1, &w2, &w3] {
        assert_box(target_box(w), WORK_AREA);
        assert_box(window_box(w), WORK_AREA);
    }
    assert!(!shown(&w1));
    assert!(!shown(&w2));
    assert!(shown(&w3));
}

#[test]
fn monocle_cycle_messages_wrap_and_focus() {
    let d = monocle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    let w3 = d.open("three");

    G_LAYOUT_MANAGER.pin().layout_msg("cyclenext").unwrap();
    assert!(shown(&w1) && !shown(&w2) && !shown(&w3));
    assert!(focus_state().window() == w1);

    G_LAYOUT_MANAGER.pin().layout_msg("cycleprev").unwrap();
    assert!(shown(&w3));
    assert!(focus_state().window() == w3);

    G_LAYOUT_MANAGER.pin().layout_msg("cycleprev").unwrap();
    assert!(shown(&w2));
    assert!(focus_state().window() == w2);
}

#[test]
fn monocle_follows_the_focus() {
    let d = monocle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert!(shown(&w2));
    d.focus(&w1);
    assert!(shown(&w1));
    assert!(!shown(&w2));
}

#[test]
fn monocle_removing_uses_the_workspace_history() {
    let d = monocle(&[]);
    let w1 = d.open("one");
    let _w2 = d.open("two");
    let w3 = d.open("three");
    d.focus(&w1);
    d.focus(&w3);

    // w3 goes; the last window in the history still here is w1
    unmap(&w3);
    assert!(shown(&w1));
    // a removed window is shown and accepts input again
    assert_eq!(w3.presentation().alpha_goal(WindowAlpha::Layout), 1.0);
    assert!(!w3.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE));
}

#[test]
fn monocle_get_next_candidate_is_the_next_target() {
    let d = monocle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    let lm = G_LAYOUT_MANAGER.pin();
    assert!(lm.get_next_candidate(d.space(), target(&w1)) == target(&w2));
    assert!(lm.get_next_candidate(d.space(), target(&w2)) == target(&w1));
}

#[test]
fn monocle_swap_and_resize() {
    let d = monocle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert!(shown(&w2));
    // swapping exchanges the slots: w1 takes the visible slot
    G_LAYOUT_MANAGER
        .pin()
        .switch_targets(target(&w1), target(&w2), true);
    assert!(shown(&w1));
    assert!(!shown(&w2));

    // monocle doesn't support manual resizing
    G_LAYOUT_MANAGER
        .pin()
        .resize_target(v(100.0, 100.0), target(&w1), CORNER_NONE);
    assert_box(target_box(&w1), WORK_AREA);
}

#[test]
fn monocle_predicts_the_work_area() {
    let d = monocle(&[]);
    assert_eq!(
        G_LAYOUT_MANAGER.pin().predict_size_for_new_tiled_target(),
        Some(v(1880.0, 1040.0))
    );
    drop(d);
}

#[test]
fn monocle_unknown_message_is_an_error() {
    let d = monocle(&[]);
    let _w1 = d.open("one");
    let err = G_LAYOUT_MANAGER.pin().layout_msg("swapsplit").unwrap_err();
    assert_eq!(err.message, "Unknown monocle layoutmsg: swapsplit");
    assert_eq!(err.code, ConfigErrorCode::InvalidArgument);
    let err = G_LAYOUT_MANAGER.pin().layout_msg("").unwrap_err();
    assert_eq!(err.message, "layoutmsg requires at least 1 argument");
}

#[test]
fn monocle_moves_a_target_to_the_monitor_in_its_direction() {
    let d = monocle(&[]);
    let (_m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w1 = d.open("one");
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w1), "r", false);
    assert!(w1.workspace.get() == ws2);
    // there is no monitor left of the first one
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w1), "l", false);
    assert!(w1.workspace.get() == d.workspace);
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w1), "l", false);
    assert!(w1.workspace.get() == d.workspace);
}

#[test]
fn monocle_without_monitor_fallback_does_not_move() {
    let d = monocle(&[(
        "binds:window_direction_monitor_fallback",
        ConfigData::Bool(false),
    )]);
    let _ = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1920.0, 1080.0), 2);
    let w1 = d.open("one");
    G_LAYOUT_MANAGER
        .pin()
        .move_in_direction(target(&w1), "r", false);
    assert!(w1.workspace.get() == d.workspace);
}

#[test]
fn monocle_switching_layouts_unhides_every_window() {
    let d = monocle(&[]);
    let w1 = d.open("one");
    let w2 = d.open("two");
    assert!(!shown(&w1));

    d.set("general:layout", ConfigData::String("dwindle".into()));
    algo_matcher().update_workspace_layouts();

    let tiled = d.algorithm().tiled_algo();
    assert!(dynamic_pointer_cast::<DwindleAlgorithm, _>(&tiled).valid());
    assert!(!dynamic_pointer_cast::<MonocleAlgorithm, _>(&tiled).valid());
    assert_eq!(w1.presentation().alpha_goal(WindowAlpha::Layout), 1.0);
    assert_eq!(w2.presentation().alpha_goal(WindowAlpha::Layout), 1.0);
    assert!(!w1.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE));
    // dwindle laid both out
    assert!(target_box(&w1).w < 1880.0);
    assert!(target_box(&w2).w < 1880.0);
}
