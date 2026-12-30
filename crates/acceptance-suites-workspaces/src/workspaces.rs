// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Workspace behaviour: relative selectors, history, back-and-forth,
//! multi-monitor focus, renaming, ids, rules, gaps and focus retention.

use std::time::Duration;

use hyperwm_ctl::events::EventStream;

use hyperwm_acceptance::{
    InstanceOptions, Need, Suite, Test, TestCase, TestResult, check_eq, require_contains,
    require_eq, require_ne, subtest,
};

use crate::util::*;

/// The suite with every workspace test.
pub fn suite() -> Suite {
    Suite {
        name: "workspaces",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "workspace_relative_negative_clamp",
                workspace_relative_negative_clamp,
            ),
            TestCase::new(
                "workspace_relative_negative_clamp_rules",
                workspace_relative_negative_clamp_rules,
            ),
            TestCase::new("workspaces_combined", workspaces_combined)
                .timeout(Duration::from_secs(240)),
            TestCase::new(
                "workspaces_follow_proper_no_gaps",
                workspaces_follow_proper_no_gaps,
            ),
            TestCase::new(
                "workspaces_smart_gaps_directional_move_across_monitors",
                workspaces_smart_gaps_directional_move_across_monitors,
            ),
            TestCase::new("workspace_rename_change_id", workspace_rename_change_id),
            TestCase::new(
                "workspace_rename_emits_global_event",
                workspace_rename_emits_global_event,
            )
            .needs(Need::Probe),
            TestCase::new("window_at_explicit_workspace", window_at_explicit_workspace)
                .needs(Need::Probe),
            TestCase::new(
                "workspace_change_id_updates_rules",
                workspace_change_id_updates_rules,
            ),
            TestCase::new(
                "workspace_rename_does_not_change_address",
                workspace_rename_does_not_change_address,
            ),
            TestCase::new(
                "workspace_rules_match_bare_addressable_names",
                workspace_rules_match_bare_addressable_names,
            ),
            TestCase::new("workspace_lookup_selectors", workspace_lookup_selectors),
            TestCase::new("set_workspace_on_monitors", set_workspace_on_monitors),
            TestCase::new(
                "set_special_workspace_on_monitors",
                set_special_workspace_on_monitors,
            ),
            TestCase::new(
                "workspaces_distinct_tiled_and_float_gaps",
                workspaces_distinct_tiled_and_float_gaps,
            ),
            TestCase::new(
                "workspace_switch_unfocuses_window_from_old_workspace",
                workspace_switch_unfocuses_window_from_old_workspace,
            ),
            TestCase::new(
                "focus_creates_bare_named_workspace",
                focus_creates_bare_named_workspace,
            ),
            TestCase::new("workspace_on_created_empty", workspace_on_created_empty),
            TestCase::new("workspace_create_events", workspace_create_events),
            TestCase::new(
                "workspace_last_focused_window_retention",
                workspace_last_focused_window_retention,
            ),
        ],
    }
}

/// Removes the output if it is still listed (cleanup of tests that create it).
fn remove_output_if_listed(t: &mut Test, name: &str) {
    if t.request("monitors all").contains(name) {
        t.request(&format!("output remove {name}"));
        wait_monitor(t, name, false, true);
    }
}

fn clamp_cleanup(t: &mut Test) {
    let killed = t.kill_all_windows();
    e_true!(t, killed, "windows did not close");
    remove_output_if_listed(t, "HEADLESS-3");
    reload(t);
    t.dispatch("focusmonitor HEADLESS-2");
    t.dispatch("workspace 1");
}

fn workspace_relative_negative_clamp(t: &mut Test) -> TestResult {
    let result = relative_negative_clamp_body(t);
    clamp_cleanup(t);
    result
}

fn relative_negative_clamp_body(t: &mut Test) -> TestResult {
    set_options(
        t,
        &[
            ("binds:workspace_back_and_forth", "0"),
            ("input:follow_mouse", "0"),
        ],
    )?;
    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "focusworkspaceoncurrentmonitor 1");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 1 (1) on monitor HEADLESS-2:"
    );
    spawn(t, "workspace_relative_negative_clamp")?;

    a_not_contains!(t, "monitors all", "HEADLESS-3");
    r_ok!(t, "output create headless HEADLESS-3");
    a_true!(
        t,
        wait_monitor(t, "HEADLESS-3", true, false),
        "HEADLESS-3 was not listed"
    );
    d_ok!(t, "focusmonitor HEADLESS-3");
    d_ok!(t, "focusworkspaceoncurrentmonitor 2");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 2 (2) on monitor HEADLESS-3:"
    );

    // An underflow must not focus workspace 1 on the other monitor.
    for selector in ["r-1", "r-100"] {
        d_ok!(t, format!("workspace {selector}"));
        a_contains!(
            t,
            "activeworkspace",
            "workspace 2 (2) on monitor HEADLESS-3:"
        );
        a_contains!(t, "workspaces", "workspace 1 (1) on monitor HEADLESS-2:");
    }

    d_ok!(t, "workspace r+1");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 3 (3) on monitor HEADLESS-3:"
    );
    d_ok!(t, "workspace r-1");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 2 (2) on monitor HEADLESS-3:"
    );

    // Clamp to the first available workspace, not simply the current one.
    d_ok!(t, "workspace 4");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 4 (4) on monitor HEADLESS-3:"
    );
    d_ok!(t, "workspace r-100");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 2 (2) on monitor HEADLESS-3:"
    );
    a_contains!(t, "workspaces", "workspace 1 (1) on monitor HEADLESS-2:");
    Ok(())
}

fn workspace_relative_negative_clamp_rules(t: &mut Test) -> TestResult {
    let result = relative_negative_clamp_rules_body(t);
    remove_output_if_listed(t, "HEADLESS-3");
    reload(t);
    t.dispatch("focusmonitor HEADLESS-2");
    t.dispatch("workspace 1");
    result
}

fn relative_negative_clamp_rules_body(t: &mut Test) -> TestResult {
    set_options(
        t,
        &[
            ("binds:workspace_back_and_forth", "0"),
            ("input:follow_mouse", "0"),
        ],
    )?;
    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "focusworkspaceoncurrentmonitor 10");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 10 (10) on monitor HEADLESS-2:"
    );

    a_not_contains!(t, "monitors all", "HEADLESS-3");
    r_ok!(t, "output create headless HEADLESS-3");
    a_true!(
        t,
        wait_monitor(t, "HEADLESS-3", true, false),
        "HEADLESS-3 was not listed"
    );
    d_ok!(t, "focusmonitor HEADLESS-3");
    d_ok!(t, "focusworkspaceoncurrentmonitor 4");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 4 (4) on monitor HEADLESS-3:"
    );

    workspace_rule(
        t,
        &[
            ("workspace", "1"),
            ("monitor", "HEADLESS-2"),
            ("persistent", "false"),
        ],
    )?;
    workspace_rule(
        t,
        &[
            ("workspace", "2"),
            ("monitor", "HEADLESS-2"),
            ("persistent", "false"),
        ],
    )?;
    t.sync(3);

    // Only rules exclude 1 and 2; the first available workspace must be created.
    let initial = t.request("workspaces");
    require_not_contains(t, &initial, "workspace 1 (1)")?;
    require_not_contains(t, &initial, "workspace 2 (2)")?;
    require_not_contains(t, &initial, "workspace 3 (3)")?;

    for selector in ["r-100", "r-1"] {
        d_ok!(t, format!("workspace {selector}"));
        a_contains!(
            t,
            "activeworkspace",
            "workspace 3 (3) on monitor HEADLESS-3:"
        );

        let workspaces = t.request("workspaces");
        require_not_contains(t, &workspaces, "workspace 1 (1)")?;
        require_not_contains(t, &workspaces, "workspace 2 (2)")?;
        hyperwm_acceptance::require_contains!(
            t,
            &workspaces,
            "workspace 10 (10) on monitor HEADLESS-2:"
        );
    }
    Ok(())
}

/// Fatal check that `hay` does not contain `needle`.
fn require_not_contains(t: &mut Test, hay: &str, needle: &str) -> TestResult {
    hyperwm_acceptance::require_not_contains!(t, hay, needle);
    Ok(())
}

// --- the combined test and its subtests -------------------------------------

fn workspaces_combined(t: &mut Test) -> TestResult {
    let result = combined_body(t);
    remove_output_if_listed(t, "HEADLESS-3");
    result
}

fn combined_body(t: &mut Test) -> TestResult {
    t.log("checking persistent workspace without a monitor");
    workspace_rule(t, &[("workspace", "966"), ("persistent", "true")])?;
    a_contains!(t, "workspaces", "workspace 966 (966)");
    reload_ok!(t);

    d_ok!(t, "workspace 1");
    spawn(t, "a")?;
    d_ok!(t, "workspace 3");
    spawn(t, "b")?;
    d_ok!(t, "workspace 1");

    d_ok!(t, "workspace +1");
    a_starts!(t, "activeworkspace", "workspace 2 (2)");
    // the other workspaces are alive
    a_contains!(t, "workspaces", "workspace 3 (3)");
    a_contains!(t, "workspaces", "workspace 1 (1)");

    d_ok!(t, "workspace 1");
    a_not_contains!(t, "workspaces", "workspace 2 (2)");

    d_ok!(t, "workspace m+1");
    a_starts!(t, "activeworkspace", "workspace 3 (3)");
    d_ok!(t, "workspace -1");
    a_starts!(t, "activeworkspace", "workspace 2 (2)");

    d_ok!(t, "workspace 1");
    d_ok!(t, "workspace r+1");
    a_starts!(t, "activeworkspace", "workspace 2 (2)");
    d_ok!(t, "workspace r+1");
    a_starts!(t, "activeworkspace", "workspace 3 (3)");
    d_ok!(t, "workspace r~1");
    a_starts!(t, "activeworkspace", "workspace 1 (1)");
    d_ok!(t, "workspace empty");
    a_starts!(t, "activeworkspace", "workspace 2 (2)");
    d_ok!(t, "workspace previous");
    a_starts!(t, "activeworkspace", "workspace 1 (1)");
    d_ok!(t, "workspace name:TEST_WORKSPACE_NULL");
    a_starts!(
        t,
        "activeworkspace",
        "workspace TEST_WORKSPACE_NULL (TEST_WORKSPACE_NULL)"
    );
    d_ok!(t, "workspace 1");

    t.log("adding a second monitor");
    r_ok!(t, "output create headless HEADLESS-3");
    // the new monitor takes workspace 2
    let monitors = t.request("monitors");
    hyperwm_acceptance::require_contains!(t, &monitors, "active workspace: 2 (2)");
    hyperwm_acceptance::require_contains!(t, &monitors, "active workspace: 1 (1)");
    hyperwm_acceptance::require_contains!(t, &monitors, "HEADLESS-3");

    d_ok!(t, "focusmonitor HEADLESS-2");
    a_starts!(t, "activeworkspace", "workspace 1 (1)");
    d_ok!(t, "workspace r+1");
    a_starts!(t, "activeworkspace", "workspace 3 (3)");

    d_ok!(t, "workspace 1");
    d_ok!(t, "workspace r~2");
    a_starts!(t, "activeworkspace", "workspace 3 (3)");
    d_ok!(t, "workspace m+1");
    a_starts!(t, "activeworkspace", "workspace 1 (1)");

    // switching to the current workspace is refused, as it should be
    t.dispatch("workspace 1");
    a_starts!(t, "activeworkspace", "workspace 1 (1)");

    t.log("testing back and forth");
    set_options(t, &[("binds:workspace_back_and_forth", "1")])?;
    d_ok!(t, "workspace 1");
    a_starts!(t, "activeworkspace", "workspace 3 (3)");
    set_options(t, &[("binds:workspace_back_and_forth", "0")])?;

    t.log("testing hide_special_on_workspace_change");
    set_options(t, &[("binds:hide_special_on_workspace_change", "true")])?;
    d_ok!(t, "workspace special:HELLO");
    a_contains!(
        t,
        "monitors",
        "special workspace: special:HELLO (special:HELLO)"
    );
    // refused, as the workspace is already shown
    t.dispatch("workspace 3");
    a_count!(t, "monitors", "special workspace:  ()", 2);
    set_options(t, &[("binds:hide_special_on_workspace_change", "false")])?;

    t.log("testing allow_workspace_cycles");
    set_options(t, &[("binds:allow_workspace_cycles", "true")])?;
    d_ok!(t, "workspace 1");
    d_ok!(t, "workspace 3");
    d_ok!(t, "workspace 1");
    for expected in ["workspace 3 (3)", "workspace 1 (1)", "workspace 3 (3)"] {
        d_ok!(t, "workspace previous");
        a_starts!(t, "activeworkspace", expected);
    }
    set_options(t, &[("binds:allow_workspace_cycles", "false")])?;
    d_ok!(t, "workspace 1");

    t.log("killing all windows");
    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");

    t.log("testing focus_preferred_method");
    set_options(t, &[("dwindle:force_split", "2")])?;
    spawn(t, "kitty_A")?;
    spawn(t, "kitty_B")?;
    spawn(t, "kitty_C")?;
    set_options(t, &[("dwindle:force_split", "0")])?;

    // kitty_B is the top right window (dwindle); make it a bit taller
    d_ok!(t, "focuswindow class:kitty_B");
    d_ok!(t, "resizeactive 20 20");

    set_options(t, &[("binds:focus_preferred_method", "0")])?;
    d_ok!(t, "focuswindow class:kitty_C");
    d_ok!(t, "focuswindow class:kitty_A");
    d_ok!(t, "movefocus r");
    a_contains!(t, "activewindow", "class: kitty_C");
    d_ok!(t, "focuswindow class:kitty_A");

    set_options(t, &[("binds:focus_preferred_method", "1")])?;
    d_ok!(t, "movefocus r");
    a_contains!(t, "activewindow", "class: kitty_B");

    t.log("testing movefocus_cycles_fullscreen");
    d_ok!(t, "focuswindow class:kitty_A");
    d_ok!(t, "focusmonitor HEADLESS-3");
    spawn(t, "kitty_D")?;
    a_contains!(t, "activewindow", "class: kitty_D");
    d_ok!(t, "focusmonitor l");
    a_contains!(t, "activewindow", "class: kitty_A");

    set_options(t, &[("binds:movefocus_cycles_fullscreen", "false")])?;
    d_ok!(t, "fullscreen 0");
    d_ok!(t, "movefocus r");
    a_contains!(t, "activewindow", "class: kitty_D");
    d_ok!(t, "focusmonitor l");
    a_contains!(t, "activewindow", "class: kitty_A");

    set_options(t, &[("binds:movefocus_cycles_fullscreen", "true")])?;
    d_ok!(t, "movefocus r");
    a_contains!(t, "activewindow", "class: kitty_B");

    t.log("killing all windows");
    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");

    subtest!(t, "multimon_baf", multimon_baf(t));
    // with the cursor warping both off and on
    for warps in ["true", "false"] {
        t.log(format!("setting cursor:no_warps = {warps}"));
        set_options(t, &[("cursor:no_warps", warps)])?;
        subtest!(t, "multimon_focus", multimon_focus(t));
    }
    subtest!(
        t,
        "workspace_history_multi_mon",
        workspace_history_multi_mon(t)
    );

    // destroy the headless output
    r_ok!(t, "output remove HEADLESS-3");

    subtest!(
        t,
        "special_workspace_fullscreen",
        special_workspace_fullscreen(t)
    );
    subtest!(t, "asymmetric_gaps", asymmetric_gaps(t));
    subtest!(t, "dynamic_ws_effects", dynamic_ws_effects(t));

    t.log("expecting 0 windows");
    let count = t.window_count();
    require_eq!(t, count, 0);
    Ok(())
}

fn special_workspace_fullscreen(t: &mut Test) -> TestResult {
    let result = special_workspace_fullscreen_body(t);
    t.log("cleaning up the special workspace fullscreen test");
    let monitors = t.request("monitors");
    if monitors.contains("(special:test_fs_special)")
        && !monitors.contains("special workspace:  ()")
    {
        t.dispatch("togglespecialworkspace test_fs_special");
    }
    t.kill_all_windows();
    reload(t);
    result
}

fn special_workspace_fullscreen_body(t: &mut Test) -> TestResult {
    t.dispatch("workspace 1");
    let count = t.window_count();
    require_eq!(t, count, 0);

    t.log("test 1: fullscreen detection on a special workspace");
    d_ok!(t, "workspace special:test_fs_special");
    spawn(t, "kitty_special")?;
    e_contains!(t, "activewindow", "class: kitty_special");
    e_contains!(t, "activewindow", "(special:test_fs_special)");
    d_ok!(t, "fullscreen 0");
    e_contains!(t, "activewindow", "fullscreen: 2");
    e_contains!(t, "monitors", "(special:test_fs_special)");

    t.log("test 2: special workspace fullscreen precedence");
    // close the special workspace before spawning on the regular one
    d_ok!(t, "togglespecialworkspace test_fs_special");
    t.dispatch("workspace 1");
    spawn(t, "kitty_regular")?;
    d_ok!(t, "fullscreen 0");
    e_contains!(t, "activewindow", "class: kitty_regular");
    e_contains!(t, "activewindow", "fullscreen: 2");

    d_ok!(t, "togglespecialworkspace test_fs_special");
    d_ok!(t, "focuswindow class:kitty_special");
    e_contains!(t, "activewindow", "class: kitty_special");

    t.log("test 3: toggling the special workspace hides it");
    d_ok!(t, "togglespecialworkspace test_fs_special");
    d_ok!(t, "focuswindow class:kitty_regular");
    e_contains!(t, "activewindow", "class: kitty_regular");
    e_contains!(t, "activewindow", "fullscreen: 2");
    e_contains!(t, "monitors", "special workspace:  ()");
    Ok(())
}

fn asymmetric_gaps(t: &mut Test) -> TestResult {
    t.log("testing asymmetric gap splits");
    let count = t.window_count();
    require_eq!(t, count, 0);
    t.dispatch("workspace 1");
    reload(t);

    d_ok!(t, "workspace name:gap_split_test");
    set_options(
        t,
        &[
            ("general:gaps_in", "0"),
            ("general:border_size", "0"),
            ("dwindle:split_width_multiplier", "1.0"),
        ],
    )?;
    workspace_rule(
        t,
        &[
            ("workspace", "name:gap_split_test"),
            ("gaps_out", "0 1000 0 0"),
        ],
    )?;

    t.log("testing the default split (force_split = 0)");
    set_options(t, &[("dwindle:force_split", "0")])?;
    spawn(t, "gaps_kitty_A")?;
    spawn(t, "gaps_kitty_B")?;

    t.log("expecting a vertical split (B below A)");
    d_ok!(t, "focuswindow class:gaps_kitty_A");
    e_contains!(t, "activewindow", "at: 0,0");
    d_ok!(t, "focuswindow class:gaps_kitty_B");
    e_contains!(t, "activewindow", "at: 0,540");

    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");
    let count = t.window_count();
    require_eq!(t, count, 0);

    t.log("testing force_split = 1");
    set_options(t, &[("dwindle:force_split", "1")])?;
    spawn(t, "gaps_kitty_A")?;
    spawn(t, "gaps_kitty_B")?;

    t.log("expecting a vertical split (B above A)");
    d_ok!(t, "focuswindow class:gaps_kitty_B");
    e_contains!(t, "activewindow", "at: 0,0");
    d_ok!(t, "focuswindow class:gaps_kitty_A");
    e_contains!(t, "activewindow", "at: 0,540");

    t.log("expecting a horizontal split (C left of B)");
    d_ok!(t, "focuswindow class:gaps_kitty_B");
    spawn(t, "gaps_kitty_C")?;
    d_ok!(t, "focuswindow class:gaps_kitty_C");
    e_contains!(t, "activewindow", "at: 0,0");
    d_ok!(t, "focuswindow class:gaps_kitty_B");
    e_contains!(t, "activewindow", "at: 460,0");

    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");
    let count = t.window_count();
    require_eq!(t, count, 0);

    t.log("testing force_split = 2");
    set_options(t, &[("dwindle:force_split", "2")])?;
    spawn(t, "gaps_kitty_A")?;
    spawn(t, "gaps_kitty_B")?;

    t.log("expecting a vertical split (B below A)");
    d_ok!(t, "focuswindow class:gaps_kitty_A");
    e_contains!(t, "activewindow", "at: 0,0");
    d_ok!(t, "focuswindow class:gaps_kitty_B");
    e_contains!(t, "activewindow", "at: 0,540");

    t.log("expecting a horizontal split (C right of A)");
    d_ok!(t, "focuswindow class:gaps_kitty_A");
    spawn(t, "gaps_kitty_C")?;
    d_ok!(t, "focuswindow class:gaps_kitty_A");
    e_contains!(t, "activewindow", "at: 0,0");
    d_ok!(t, "focuswindow class:gaps_kitty_C");
    e_contains!(t, "activewindow", "at: 460,0");

    t.log("killing all windows");
    t.kill_all_windows();
    Ok(())
}

fn workspace_history_multi_mon(t: &mut Test) -> TestResult {
    t.log("testing the multi-monitor workspace history tracker");
    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "workspace 10");
    spawn(t, "a")?;
    d_ok!(t, "workspace 11");
    spawn(t, "a")?;

    d_ok!(t, "focusmonitor HEADLESS-3");
    d_ok!(t, "workspace 12");
    spawn(t, "a")?;

    d_ok!(t, "focusmonitor HEADLESS-2");
    e_contains!(t, "activeworkspace", "workspace 11");
    d_ok!(t, "workspace previous_per_monitor");
    e_contains!(t, "activeworkspace", "workspace 10");

    t.log("killing all windows");
    t.kill_all_windows();
    Ok(())
}

fn multimon_baf(t: &mut Test) -> TestResult {
    t.log("testing multi-monitor back and forth");
    set_options(t, &[("binds:workspace_back_and_forth", "1")])?;

    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "workspace 1");
    spawn(t, "a")?;
    d_ok!(t, "workspace 2");
    spawn(t, "a")?;

    d_ok!(t, "focusmonitor HEADLESS-3");
    d_ok!(t, "workspace 3");
    spawn(t, "a")?;

    d_ok!(t, "workspace 3");
    e_contains!(t, "activeworkspace", "workspace 2 ");

    d_ok!(t, "workspace 4");
    d_ok!(t, "workspace 4");
    e_contains!(t, "activeworkspace", "workspace 2 ");

    d_ok!(t, "workspace 2");
    e_contains!(t, "activeworkspace", "workspace 4 ");

    d_ok!(t, "workspace 3");
    d_ok!(t, "workspace 3");
    e_contains!(t, "activeworkspace", "workspace 4 ");

    d_ok!(t, "workspace 2");
    d_ok!(t, "workspace 3");
    d_ok!(t, "workspace 1");
    d_ok!(t, "workspace 1");
    e_contains!(t, "activeworkspace", "workspace 3 ");

    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "focusworkspaceoncurrentmonitor 1");
    d_ok!(t, "focusmonitor HEADLESS-3");
    d_ok!(t, "focusworkspaceoncurrentmonitor 3");
    d_ok!(t, "focusworkspaceoncurrentmonitor 4");
    d_ok!(t, "focusworkspaceoncurrentmonitor 2");
    d_ok!(t, "focusworkspaceoncurrentmonitor 2");
    e_contains!(t, "activeworkspace", "workspace 4 ");
    e_contains!(t, "activeworkspace", "on monitor HEADLESS-3:");

    d_ok!(t, "workspace 1");
    d_ok!(t, "workspace 1");
    e_contains!(t, "activeworkspace", "workspace 4 ");
    e_contains!(t, "activeworkspace", "on monitor HEADLESS-3:");

    set_options(t, &[("binds:workspace_back_and_forth", "2")])?;

    d_ok!(t, "workspace 1");
    d_ok!(t, "workspace 1");
    // there is no previous workspace on monitor HEADLESS-2
    e_contains!(t, "activeworkspace", "workspace 1 ");
    e_contains!(t, "activeworkspace", "on monitor HEADLESS-2:");

    d_ok!(t, "focusworkspaceoncurrentmonitor 3");
    d_ok!(t, "focusworkspaceoncurrentmonitor 3");
    e_contains!(t, "activeworkspace", "workspace 1 ");
    e_contains!(t, "activeworkspace", "on monitor HEADLESS-2:");

    d_ok!(t, "workspace 1");
    e_contains!(t, "activeworkspace", "workspace 3 ");
    e_contains!(t, "activeworkspace", "on monitor HEADLESS-2:");

    t.kill_all_windows();
    Ok(())
}

fn multimon_focus(t: &mut Test) -> TestResult {
    t.log("testing multi-monitor focus and move");
    set_options(t, &[("input:follow_mouse", "0")])?;
    d_ok!(t, "focusmonitor HEADLESS-3");
    d_ok!(t, "workspace 8");
    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "workspace 7");

    for class in ["a", "b"] {
        spawn(t, class)?;
    }

    // focusing a workspace without windows works
    d_ok!(t, "workspace 8");
    let active = t.request("activeworkspace");
    hyperwm_acceptance::require_contains!(t, &active, "workspace 8 (");
    hyperwm_acceptance::require_contains!(t, &active, ") on monitor HEADLESS-3:\n");

    d_ok!(t, "focuswindow class:a");
    d_ok!(t, "movefocus r");
    e_contains!(t, "activeworkspace", "workspace 7 ");
    e_contains!(t, "activewindow", "class: b");

    d_ok!(t, "movefocus r");
    e_contains!(t, "activeworkspace", "workspace 8 ");

    spawn(t, "c")?;
    e_contains!(t, "activewindow", "class: c");
    e_contains!(t, "activeworkspace", "workspace 8 ");

    d_ok!(t, "movefocus l");
    e_contains!(t, "activewindow", "class: b");
    e_contains!(t, "activeworkspace", "workspace 7 ");

    d_ok!(t, "movewindow r");
    a_contains!(t, "activewindow", "class: b");
    a_contains!(t, "activeworkspace", "workspace 8 ");

    d_ok!(t, "movefocus r");
    a_contains!(t, "activewindow", "class: c");
    a_contains!(t, "activeworkspace", "workspace 8 ");

    d_ok!(t, "movefocus l");

    set_options(
        t,
        &[
            ("general:no_focus_fallback", "true"),
            ("binds:window_direction_monitor_fallback", "false"),
        ],
    )?;

    d_nok!(t, "movefocus l");
    a_contains!(t, "activewindow", "class: b");
    a_contains!(t, "activeworkspace", "workspace 8 ");

    d_ok!(t, "movewindow l");
    a_contains!(t, "activewindow", "class: b");
    a_contains!(t, "activeworkspace", "workspace 8 ");

    reload_ok!(t);
    t.kill_all_windows();
    Ok(())
}

fn dynamic_ws_effects(t: &mut Test) -> TestResult {
    // dynamic workspace effects apply to windows that already exist
    d_ok!(t, "workspace 69");
    spawn(t, "bitch")?;

    workspace_rule(t, &[("workspace", "69"), ("border_size", "20")])?;
    workspace_rule(t, &[("workspace", "69"), ("no_rounding", "true")])?;

    let border = t.request("getprop class:bitch border_size");
    require_eq!(t, border.as_str(), "20");
    let rounding = t.request("getprop class:bitch rounding");
    require_eq!(t, rounding.as_str(), "0");

    reload(t);
    t.kill_all_windows();
    Ok(())
}

// --- tests of single behaviours ---------------------------------------------

fn workspaces_follow_proper_no_gaps(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 100");
    workspace_rule(
        t,
        &[("workspace", "w[tv1]"), ("gaps_out", "0"), ("gaps_in", "0")],
    )?;
    workspace_rule(
        t,
        &[("workspace", "f[1]"), ("gaps_out", "0"), ("gaps_in", "0")],
    )?;
    push_entry(
        t,
        "window-rules",
        &[
            ("name", "no-gaps-wtv1"),
            ("match", "float=false;workspace=w[tv1]"),
            ("border_size", "0"),
            ("rounding", "0"),
        ],
    )?;
    push_entry(
        t,
        "window-rules",
        &[
            ("name", "no-gaps-f1"),
            ("match", "float=false;workspace=f[1]"),
            ("border_size", "0"),
            ("rounding", "0"),
        ],
    )?;

    spawn(t, "a")?;
    a_contains!(t, "activewindow", "size: 1920,1080");

    spawn(t, "a")?;
    d_ok!(t, "movetoworkspace 101");
    a_contains!(t, "activewindow", "size: 1920,1080");
    a_contains!(t, "activeworkspace", "workspace 101 (101)");
    Ok(())
}

fn smart_gaps_cleanup(t: &mut Test) {
    t.kill_all_windows();
    t.request("output remove HSG-R");
    t.request("output remove HSG-L");
    reload(t);
}

fn workspaces_smart_gaps_directional_move_across_monitors(t: &mut Test) -> TestResult {
    let result = smart_gaps_body(t);
    smart_gaps_cleanup(t);
    result
}

fn smart_gaps_body(t: &mut Test) -> TestResult {
    t.request("output remove HSG-R");
    a_true!(
        t,
        wait_monitor(t, "HSG-R", false, false),
        "HSG-R is still listed"
    );
    t.request("output remove HSG-L");
    a_true!(
        t,
        wait_monitor(t, "HSG-L", false, false),
        "HSG-L is still listed"
    );

    monitor_rule(
        t,
        &[
            ("output", "HSG-L"),
            ("mode", "1920x1080@60"),
            ("position", "20000x0"),
            ("scale", "1"),
        ],
    )?;
    monitor_rule(
        t,
        &[
            ("output", "HSG-R"),
            ("mode", "1920x1080@60"),
            ("position", "21920x0"),
            ("scale", "1"),
        ],
    )?;

    r_ok!(t, "output create headless HSG-L");
    a_true!(
        t,
        wait_monitor(t, "HSG-L", true, false),
        "HSG-L was not listed"
    );
    r_ok!(t, "output create headless HSG-R");
    a_true!(
        t,
        wait_monitor(t, "HSG-R", true, false),
        "HSG-R was not listed"
    );

    set_options(
        t,
        &[
            ("general:layout", "dwindle"),
            ("general:gaps_out", "20"),
            ("general:gaps_in", "5"),
            ("general:border_size", "2"),
            ("binds:window_direction_monitor_fallback", "true"),
        ],
    )?;
    workspace_rule(
        t,
        &[("workspace", "w[tv1]"), ("gaps_out", "0"), ("gaps_in", "0")],
    )?;
    push_entry(
        t,
        "window-rules",
        &[
            ("name", "smart-gaps-single-tiled-no-border"),
            ("match", "float=false;workspace=w[tv1]"),
            ("border_size", "0"),
            ("rounding", "0"),
        ],
    )?;

    d_ok!(t, "focusmonitor HSG-L");
    d_ok!(t, "workspace 230");
    spawn(t, "smart_gaps_src_a")?;
    spawn(t, "smart_gaps_src_b")?;
    a_contains!(t, "activewindow", "class: smart_gaps_src_b");
    a_contains!(t, "activewindow", "size: 931,1036");

    d_ok!(t, "focusmonitor HSG-R");
    d_ok!(t, "workspace 231");
    spawn(t, "smart_gaps_dst")?;
    a_contains!(t, "activewindow", "class: smart_gaps_dst");
    a_contains!(t, "activewindow", "size: 1920,1080");

    d_ok!(t, "focuswindow class:smart_gaps_src_b");
    d_ok!(t, "movewindow r");
    a_contains!(t, "activewindow", "class: smart_gaps_src_b");
    a_contains!(t, "activewindow", "size: 931,1036");

    d_ok!(t, "focusmonitor HSG-L");
    d_ok!(t, "focuswindow class:smart_gaps_src_a");
    a_contains!(t, "activewindow", "class: smart_gaps_src_a");
    a_contains!(t, "activewindow", "size: 1920,1080");
    Ok(())
}

fn workspace_rename_change_id(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 150");
    spawn(t, "a")?;
    d_ok!(t, "workspace name:coce");
    spawn(t, "a")?;
    d_ok!(t, "workspace 100");
    a_contains!(t, "activeworkspace", "workspace 100 (100)");

    d_ok!(t, "changeworkspaceid 100 101");
    a_contains!(t, "activeworkspace", "workspace 101 (101)");

    d_nok!(t, "changeworkspaceid 101 -1"); // bad id
    d_nok!(t, "changeworkspaceid 101 abc"); // bad id
    d_nok!(t, "changeworkspaceid 101"); // no target
    d_nok!(t, "changeworkspaceid 102 200"); // the source does not exist
    d_nok!(t, "changeworkspaceid 101 150"); // the id is taken
    d_nok!(t, "changeworkspaceid name:coce 105"); // a named workspace has no id
    a_contains!(t, "activeworkspace", "workspace 101 (101)");

    d_ok!(t, "renameworkspace 101 renamed_by_test");
    a_contains!(t, "activeworkspace", "workspace 101 (renamed_by_test)");

    d_ok!(t, "changeworkspaceid 101 102");
    a_contains!(t, "activeworkspace", "workspace 102 (renamed_by_test)");
    Ok(())
}

fn workspace_rename_emits_global_event(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 5201");
    spawn(t, "workspace_rename_event")?;

    p_ok!(
        t,
        "expect_workspace_rename_event 5201 renamed_by_event_test"
    );
    a_contains!(
        t,
        "activeworkspace",
        "workspace 5201 (renamed_by_event_test)"
    );

    t.kill_all_windows();
    d_ok!(t, "workspace 1");
    Ok(())
}

fn window_at_explicit_workspace(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 5101");
    spawn(t, "hit_workspace_tiled")?;
    spawn(t, "hit_workspace_floating")?;
    d_ok!(t, "setfloating class:hit_workspace_floating");
    d_ok!(
        t,
        "resizewindowpixel exact 300 300,class:hit_workspace_floating"
    );
    d_ok!(
        t,
        "movewindowpixel exact 300 300,class:hit_workspace_floating"
    );

    d_ok!(t, "workspace 5102");
    spawn(t, "hit_workspace_visible")?;

    p_ok!(
        t,
        "expect_window_at_workspace 5101 400 400 hit_workspace_floating"
    );
    p_ok!(
        t,
        "expect_window_at_workspace 5101 400 400 hit_workspace_tiled hit_workspace_floating"
    );
    p_ok!(
        t,
        "expect_window_at_workspace 5102 400 400 hit_workspace_visible"
    );

    t.kill_all_windows();
    d_ok!(t, "workspace 1");
    Ok(())
}

fn workspace_change_id_updates_rules(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 200");
    a_contains!(t, "activeworkspace", "workspace 200 (200)");

    workspace_rule(t, &[("workspace", "201"), ("gaps_out", "40 40 40 40")])?;
    spawn(t, "a")?;
    a_contains!(t, "activewindow", "at: 22,22");

    d_ok!(t, "changeworkspaceid 200 201");
    t.sync(3);
    a_contains!(t, "activewindow", "at: 42,42");
    Ok(())
}

fn workspace_rename_does_not_change_address(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 200");
    a_contains!(t, "activeworkspace", "workspace 200 (200)");

    workspace_rule(
        t,
        &[("workspace", "name:renamed"), ("gaps_out", "40 40 40 40")],
    )?;
    spawn(t, "a")?;
    a_contains!(t, "activewindow", "at: 22,22");

    d_ok!(t, "renameworkspace 200 renamed");
    t.sync(3);
    a_contains!(t, "activewindow", "at: 22,22");
    Ok(())
}

fn workspace_rules_match_bare_addressable_names(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace name:named_ws");
    a_contains!(t, "activeworkspace", "workspace named_ws (named_ws)");

    workspace_rule(t, &[("workspace", "named_ws"), ("gaps_out", "40 40 40 40")])?;
    spawn(t, "a")?;
    a_contains!(t, "activewindow", "at: 42,42");

    d_ok!(t, "renameworkspace named_ws renamed");
    t.sync(3);
    a_contains!(t, "activeworkspace", "workspace named_ws (renamed)");
    a_contains!(t, "activewindow", "at: 42,42");
    Ok(())
}

/// Looks workspaces up by selector through the dispatchers and the
/// workspace replies: a named workspace by `name:` and by its bare name, the
/// numeric id of a regular workspace, an existing-workspace relative selector
/// and selectors that name nothing (which must not create a workspace).
fn workspace_lookup_selectors(t: &mut Test) -> TestResult {
    let result = workspace_lookup_body(t);
    let killed = t.kill_all_windows();
    e_true!(t, killed, "windows did not close");
    reload(t);
    t.dispatch("workspace 1");
    result
}

fn workspace_lookup_body(t: &mut Test) -> TestResult {
    set_options(t, &[("binds:workspace_back_and_forth", "0")])?;
    d_ok!(t, "workspace name:test");
    a_contains!(t, "activeworkspace", "workspace test (test)");
    spawn(t, "a")?;

    // the bare name and the prefixed name select the same workspace
    d_ok!(t, "workspace 1");
    a_contains!(t, "activeworkspace", "workspace 1 (1)");
    d_ok!(t, "workspace test");
    a_contains!(t, "activeworkspace", "workspace test (test)");
    let active = t.request_json("activeworkspace");
    let name = active
        .get("name")
        .and_then(|n| n.as_str())
        .unwrap_or("")
        .to_string();
    require_eq!(t, name, "test".to_string());

    // a regular workspace has its number as id
    d_ok!(t, "workspace 1");
    a_contains!(t, "activeworkspace", "workspace 1 (1)");
    let active = t.request_json("activeworkspace");
    let id = active.get("id").and_then(|i| i.as_i64());
    require_eq!(t, id, Some(1));

    // e-1 from workspace 1 is the previous existing workspace: the named one
    d_ok!(t, "workspace e-1");
    a_contains!(t, "activeworkspace", "workspace test (test)");

    // looking up a workspace number that does not exist creates nothing
    a_not_contains!(t, "workspaces", "workspace 42 (42)");
    a_not_contains!(t, "workspaces", "workspace 43 (43)");
    Ok(())
}

/// The monitor named in the header of an `activeworkspace` reply
/// (`workspace N (N) on monitor NAME:`).
fn focused_monitor(t: &Test) -> String {
    let reply = t.request("activeworkspace");
    reply
        .split("on monitor ")
        .nth(1)
        .and_then(|rest| rest.split(':').next())
        .unwrap_or("")
        .to_string()
}

/// Shows the workspace selected by `selector` on `monitor` and leaves the
/// focus on the monitor that had it before. A workspace that is hidden on
/// another monitor is moved over; one that is shown on another monitor is
/// swapped with the workspace shown on `monitor`. The workspace is placed
/// through the target monitor's own context, so relative selectors are
/// relative to it.
fn set_workspace_on(t: &mut Test, monitor: &str, selector: &str) -> TestResult {
    let origin = focused_monitor(t);
    if origin != monitor {
        d_ok!(t, format!("focusmonitor {monitor}"));
    }
    d_ok!(t, format!("focusworkspaceoncurrentmonitor {selector}"));
    if origin != monitor {
        d_ok!(t, format!("focusmonitor {origin}"));
    }
    Ok(())
}

/// Shows (or hides, when it is already shown there) the special workspace
/// `name` on `monitor` and leaves the focus where it was.
fn toggle_special_on(t: &mut Test, monitor: &str, name: &str) -> TestResult {
    let origin = focused_monitor(t);
    if origin != monitor {
        d_ok!(t, format!("focusmonitor {monitor}"));
    }
    d_ok!(t, format!("togglespecialworkspace {name}"));
    if origin != monitor {
        d_ok!(t, format!("focusmonitor {origin}"));
    }
    Ok(())
}

/// Removes the second output if it is still listed and goes back to the
/// first monitor and workspace 1.
fn second_monitor_cleanup(t: &mut Test) {
    let killed = t.kill_all_windows();
    e_true!(t, killed, "windows did not close");
    remove_output_if_listed(t, "HEADLESS-3");
    reload(t);
    t.dispatch("focusmonitor HEADLESS-2");
    t.dispatch("workspace 1");
}

/// Placing workspaces on monitors: creating, taking an inactive or an active
/// workspace of another monitor, and relative selectors, each for the focused
/// and for an unfocused monitor. The order of the steps matters.
fn set_workspace_on_monitors(t: &mut Test) -> TestResult {
    let result = set_workspace_body(t);
    second_monitor_cleanup(t);
    result
}

fn set_workspace_body(t: &mut Test) -> TestResult {
    r_ok!(t, "output create headless HEADLESS-3");
    wait_monitor(t, "HEADLESS-3", true, false);

    // the new monitor takes workspace 2
    let monitors = t.request("monitors");
    require_contains!(t, &monitors, "active workspace: 2 (2)");
    require_contains!(t, &monitors, "active workspace: 1 (1)");
    require_contains!(t, &monitors, "HEADLESS-3");

    // a recognisable window on the first monitor
    d_ok!(t, "focusmonitor HEADLESS-2");
    spawn(t, "ws1")?;
    let window = t.request("activewindow");
    require_contains!(t, &window, "workspace: 1 (1)");

    // four new workspaces on the second monitor
    d_ok!(t, "focusmonitor HEADLESS-3");
    a_contains!(t, "activeworkspace", "on monitor HEADLESS-3:");
    set_workspace_on(t, "HEADLESS-3", "100")?;
    spawn(t, "ws100")?;
    set_workspace_on(t, "HEADLESS-3", "101")?;
    spawn(t, "ws101")?;
    let workspaces = t.request("workspaces");
    require_contains!(t, &workspaces, "workspace 100 (100) on monitor HEADLESS-3:");
    require_contains!(t, &workspaces, "workspace 101 (101) on monitor HEADLESS-3:");
    d_ok!(t, "focusmonitor HEADLESS-2");
    a_contains!(t, "activeworkspace", "on monitor HEADLESS-2:");

    // focused monitor 1 takes a workspace that is inactive on monitor 2
    set_workspace_on(t, "HEADLESS-2", "100")?;
    a_contains!(t, "activewindow", "class: ws100");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 100 (100) on monitor HEADLESS-2:"
    );
    d_ok!(t, "focusmonitor HEADLESS-3");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 101 (101) on monitor HEADLESS-3:"
    );
    d_ok!(t, "focusmonitor HEADLESS-2");

    // focused monitor 1 takes a workspace that is active on monitor 2: the
    // dispatcher swaps the two, so monitor 2 gets the workspace monitor 1 had
    set_workspace_on(t, "HEADLESS-2", "101")?;
    a_contains!(t, "activewindow", "class: ws101");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 101 (101) on monitor HEADLESS-2:"
    );
    d_ok!(t, "focusmonitor HEADLESS-3");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 100 (100) on monitor HEADLESS-3:"
    );
    d_ok!(t, "focusmonitor HEADLESS-2");

    // unfocused monitor 2 takes a workspace that is inactive on monitor 1
    // (workspace 1, hidden since monitor 1 left it); monitor 1 is unchanged
    set_workspace_on(t, "HEADLESS-3", "1")?;
    a_contains!(t, "activewindow", "class: ws101");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 101 (101) on monitor HEADLESS-2:"
    );
    d_ok!(t, "focusmonitor HEADLESS-3");
    a_contains!(t, "activewindow", "class: ws1");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 1 (1) on monitor HEADLESS-3:"
    );
    d_ok!(t, "focusmonitor HEADLESS-2");

    // unfocused monitor 2 takes a workspace that is active on monitor 1:
    // swap again, monitor 1 shows workspace 1 afterwards
    set_workspace_on(t, "HEADLESS-3", "101")?;
    a_contains!(t, "activewindow", "class: ws1");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 1 (1) on monitor HEADLESS-2:"
    );
    d_ok!(t, "focusmonitor HEADLESS-3");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 101 (101) on monitor HEADLESS-3:"
    );
    d_ok!(t, "focusmonitor HEADLESS-2");

    // a relative selector is relative to the targeted monitor
    set_workspace_on(t, "HEADLESS-3", "m-1")?;
    d_ok!(t, "focusmonitor HEADLESS-3");
    a_contains!(t, "activewindow", "class: ws100");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 100 (100) on monitor HEADLESS-3:"
    );
    d_ok!(t, "focusmonitor HEADLESS-2");
    Ok(())
}

/// Showing special workspaces on the focused and on an unfocused monitor,
/// moving a shown special workspace to the other monitor and hiding it.
fn set_special_workspace_on_monitors(t: &mut Test) -> TestResult {
    let result = set_special_body(t);
    second_monitor_cleanup(t);
    wait_monitor(t, "HEADLESS-3", false, true);
    result
}

fn set_special_body(t: &mut Test) -> TestResult {
    r_ok!(t, "output create headless HEADLESS-3");
    if !wait_monitor(t, "HEADLESS-3", true, false) {
        return Err(fail(t, "HEADLESS-3 was not listed".into()));
    }
    let monitors = t.request("monitors");
    require_contains!(t, &monitors, "active workspace: 2 (2)");
    require_contains!(t, &monitors, "active workspace: 1 (1)");
    require_contains!(t, &monitors, "HEADLESS-3");

    // a special workspace with a window on the focused monitor
    toggle_special_on(t, "HEADLESS-2", "1")?;
    spawn(t, "a")?;
    let window = t.request("activewindow");
    require_contains!(t, &window, "workspace: special:1 (special:1)");
    require_contains!(t, &window, "monitor: 0");

    // a new special workspace on the unfocused monitor
    toggle_special_on(t, "HEADLESS-3", "2")?;
    a_contains!(
        t,
        "workspaces",
        "workspace special:2 (special:2) on monitor HEADLESS-3:"
    );

    // the shown special workspace moves to the unfocused monitor
    toggle_special_on(t, "HEADLESS-3", "1")?;
    a_contains!(
        t,
        "activeworkspace",
        "workspace 1 (1) on monitor HEADLESS-2:"
    );
    d_ok!(t, "focusmonitor HEADLESS-3");
    let window = t.request("activewindow");
    require_contains!(t, &window, "workspace: special:1 (special:1)");
    d_ok!(t, "focusmonitor HEADLESS-2");

    // hiding the special workspace on the unfocused monitor
    toggle_special_on(t, "HEADLESS-3", "1")?;
    d_ok!(t, "focusmonitor HEADLESS-3");
    a_contains!(
        t,
        "activeworkspace",
        "workspace 2 (2) on monitor HEADLESS-3:"
    );
    d_ok!(t, "focusmonitor HEADLESS-2");
    Ok(())
}

fn workspaces_distinct_tiled_and_float_gaps(t: &mut Test) -> TestResult {
    const WS: &str = "name:workspacesDistinctTiledAndFloatGaps";
    workspace_rule(
        t,
        &[
            ("workspace", WS),
            ("gaps_out", "200 200 200 200"),
            ("float_gaps", "10 10 10 10"),
            ("no_border", "true"),
        ],
    )?;
    push_entry(
        t,
        "window-rules",
        &[
            ("name", "float-distinct-gaps"),
            (
                "match",
                "workspace=name:workspacesDistinctTiledAndFloatGaps;class=workspacesDistinctTiledAndFloatGaps",
            ),
            ("float", "true"),
        ],
    )?;
    d_ok!(t, format!("workspace {WS}"));

    spawn(t, "kitty")?;
    let active = t.request("activewindow");
    require_eq!(t, window_at(&active).map(|p| p.0), Some(200));

    spawn(t, "workspacesDistinctTiledAndFloatGaps")?;
    d_ok!(t, "movewindow l");
    let active = t.request("activewindow");
    require_eq!(t, window_at(&active).map(|p| p.0), Some(10));
    Ok(())
}

/// The focused window is lost on an empty workspace and restored when
/// switching back.
fn switch_workspace_and_check_active_window_focus_is_lost_and_restored(t: &mut Test) -> TestResult {
    let before = t.request("activewindow");
    let first = window_address(&before);
    require_ne!(t, first.as_str(), "");

    d_ok!(t, "workspace 2");
    let after = t.request("activewindow");
    check_eq!(t, after.as_str(), "Invalid");
    d_ok!(t, "workspace previous");
    let restored = t.request("activewindow");
    let second = window_address(&restored);
    require_eq!(t, first.as_str(), second.as_str());
    Ok(())
}

fn workspace_switch_unfocuses_window_from_old_workspace(t: &mut Test) -> TestResult {
    let result = switch_unfocus_body(t);
    remove_output_if_listed(t, "HEADLESS-1");
    result
}

fn switch_unfocus_body(t: &mut Test) -> TestResult {
    spawn(t, "a")?;
    for follow_mouse in 0..=3 {
        t.log(format!("setting follow_mouse = {follow_mouse}"));
        set_options(t, &[("input:follow_mouse", &follow_mouse.to_string())])?;
        subtest!(
            t,
            "switch_workspace_and_check_active_window_focus_is_lost_and_restored",
            switch_workspace_and_check_active_window_focus_is_lost_and_restored(t)
        );
    }

    t.kill_all_windows();
    d_ok!(t, "workspace 1");
    workspace_rule(t, &[("workspace", "2"), ("monitor", "HEADLESS-1")])?;
    r_ok!(t, "output create headless HEADLESS-1");

    a_contains!(t, "activeworkspace", "workspace 1 (");
    spawn(t, "a")?;
    for follow_mouse in 0..=3 {
        t.log(format!("setting follow_mouse = {follow_mouse}"));
        set_options(t, &[("input:follow_mouse", &follow_mouse.to_string())])?;
        subtest!(
            t,
            "switch_workspace_and_check_active_window_focus_is_lost_and_restored",
            switch_workspace_and_check_active_window_focus_is_lost_and_restored(t)
        );
    }
    Ok(())
}

fn focus_creates_bare_named_workspace(t: &mut Test) -> TestResult {
    a_not_contains!(t, "workspaces", "workspace hi (hi)");
    d_ok!(t, "workspace hi");
    a_contains!(t, "activeworkspace", "workspace hi (hi)");
    Ok(())
}

fn workspace_on_created_empty(t: &mut Test) -> TestResult {
    workspace_rule(
        t,
        &[
            ("workspace", "2"),
            ("on_created_empty", "hyperwm-test-window --class kitty"),
        ],
    )?;
    d_ok!(t, "workspace 2");
    t.wait_until_windows(1);
    let count = t.window_count();
    require_eq!(t, count, 1);
    Ok(())
}

/// The command a workspace-created rule runs: a window of class `created`.
const CREATED_CMD: &str = "hyperwm-test-window --class created";

/// Adds a rule that starts a window whenever the named workspace is created
/// empty: the creation of the workspace is the event whose handler starts
/// the window.
fn open_on_create(t: &mut Test, fields: &[(&str, &str)]) -> TestResult {
    let mut all = fields.to_vec();
    all.push(("on_created_empty", CREATED_CMD));
    workspace_rule(t, &all)
}

/// Workspaces created in different ways announce their creation on the event
/// socket, and the creation handler of a workspace rule runs for workspaces
/// created empty: by focusing, by a silent exec rule (a window creates the
/// workspace), as a special workspace, together with a new monitor (a
/// persistent workspace and the monitor's first workspace) and through
/// workspace placement on the focused monitor. Removing the monitor again
/// must not create a workspace.
fn workspace_create_events(t: &mut Test) -> TestResult {
    let result = workspace_create_events_body(t);
    let killed = t.kill_all_windows();
    e_true!(t, killed, "windows did not close");
    remove_output_if_listed(t, "HEADLESS-3");
    reload(t);
    t.dispatch("focusmonitor HEADLESS-2");
    t.dispatch("workspace 1");
    result
}

/// Discards the events that are already waiting on the stream.
fn drain_events(events: &mut EventStream) {
    while let Ok(Some(_)) = events.read_event() {}
}

/// Waits (5 s, scaled) for the creation event of the workspace with this
/// addressable name.
fn wait_created(t: &Test, events: &mut EventStream, workspace: &str) -> bool {
    let prefix = format!("{workspace},");
    let deadline = std::time::Instant::now() + hyperwm_acceptance::env::wait_timeout();
    while std::time::Instant::now() < deadline && t.alive() {
        match events.read_event() {
            Ok(Some(e)) if e.name == "createworkspacev2" && e.data.starts_with(&prefix) => {
                return true;
            }
            Ok(Some(_)) => {}
            Ok(None) => return false,
            Err(_) => {}
        }
    }
    false
}

/// The `windows:` count in the block of the workspace with this header in
/// the `workspaces` reply.
fn windows_on(t: &Test, header: &str) -> Option<i64> {
    let reply = t.request("workspaces");
    let block = workspace_block(&reply, header);
    let n = hyperwm_acceptance::text::attribute(&block, "windows");
    n.trim().parse().ok()
}

/// Closes every window and returns to workspace 1.
fn create_events_cleanup(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 1");
    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");
    Ok(())
}

fn workspace_create_events_body(t: &mut Test) -> TestResult {
    let mut events = match t.events() {
        Ok(e) => e,
        Err(e) => return Err(fail(t, format!("event socket: {e}"))),
    };
    let _ = events.set_read_timeout(Some(Duration::from_millis(200)));

    // a window is started when one of these workspaces is created empty
    open_on_create(t, &[("workspace", "2")])?;

    // focusing a new workspace creates it and the handler adds a window
    drain_events(&mut events);
    d_ok!(t, "workspace 2");
    a_true!(
        t,
        wait_created(t, &mut events, "2"),
        "no creation event for workspace 2"
    );
    t.wait_until_windows(1);
    let workspace = t.request("activeworkspace");
    require_contains!(t, &workspace, "workspace 2 (2) on monitor HEADLESS-2:");
    require_contains!(t, &workspace, "windows: 1");
    create_events_cleanup(t)?;

    // a window started silently on a new workspace creates it without
    // taking the focus
    drain_events(&mut events);
    d_ok!(
        t,
        "exec [workspace 2 silent] hyperwm-test-window --class silent"
    );
    a_true!(
        t,
        wait_created(t, &mut events, "2"),
        "no creation event for the silent workspace 2"
    );
    t.wait_until_windows(1);
    let count = windows_on(t, "workspace 2 (2) on monitor HEADLESS-2:");
    require_ne!(t, count, None);
    a_contains!(
        t,
        "activeworkspace",
        "workspace 1 (1) on monitor HEADLESS-2:"
    );
    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");

    // a special workspace announces its creation (the toggle dispatcher
    // creates it with a window-less state that is not "created empty", so no
    // handler window is expected) and is shown on the focused monitor
    drain_events(&mut events);
    d_ok!(t, "togglespecialworkspace special");
    a_true!(
        t,
        wait_created(t, &mut events, "special:special"),
        "no creation event for the special workspace"
    );
    a_contains!(
        t,
        "workspaces",
        "workspace special:special (special:special) on monitor HEADLESS-2:"
    );
    d_ok!(t, "togglespecialworkspace special");

    // a new monitor: its first workspace (created empty, so it gets a window
    // from the handler) and a persistent workspace (created by the placement
    // of persistent workspaces, which the handler does not cover) both
    // announce their creation
    workspace_rule(
        t,
        &[
            ("workspace", "name:persistent"),
            ("monitor", "HEADLESS-3"),
            ("persistent", "true"),
        ],
    )?;
    drain_events(&mut events);
    r_ok!(t, "output create headless HEADLESS-3");
    a_true!(
        t,
        wait_created(t, &mut events, "2"),
        "no creation event for the first workspace of the new monitor"
    );
    a_true!(
        t,
        wait_created(t, &mut events, "persistent"),
        "no creation event for the persistent workspace"
    );
    t.wait_until_windows(1);
    let workspaces = t.request("workspaces");
    require_contains!(t, &workspaces, "workspace 2 (2) on monitor HEADLESS-3:");
    require_contains!(
        t,
        &workspaces,
        "workspace persistent (persistent) on monitor HEADLESS-3:"
    );
    let count = windows_on(t, "workspace 2 (2) on monitor HEADLESS-3:");
    require_eq!(t, count, Some(1));
    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");
    r_ok!(t, "output remove HEADLESS-3");
    wait_monitor(t, "HEADLESS-3", false, true);

    // removing the monitor must not create a workspace with a window
    pause(500);
    let count = t.window_count();
    require_eq!(t, count, 0);

    // placing a workspace on the focused monitor
    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "focusworkspaceoncurrentmonitor 2");
    t.wait_until_windows(1);
    let workspace = t.request("activeworkspace");
    require_contains!(t, &workspace, "workspace 2 (2) on monitor HEADLESS-2:");
    require_contains!(t, &workspace, "windows: 1");

    // and a named special workspace
    drain_events(&mut events);
    d_ok!(t, "togglespecialworkspace asdf");
    a_true!(
        t,
        wait_created(t, &mut events, "special:asdf"),
        "no creation event for special:asdf"
    );
    a_contains!(
        t,
        "workspaces",
        "workspace special:asdf (special:asdf) on monitor HEADLESS-2:"
    );
    d_ok!(t, "togglespecialworkspace asdf");
    d_ok!(t, "workspace 1");
    Ok(())
}

fn workspace_last_focused_window_retention(t: &mut Test) -> TestResult {
    d_ok!(t, "workspace 1");

    // two tiled (T_1, T_2) and two floating (F_1, F_2) windows on the focused workspace
    spawn_retention_windows(t)?;

    // normal workspace <-> normal workspace
    retention_round(t, "T_1", "T_2", "workspace 2", "workspace 1")?;
    retention_round(t, "F_1", "F_2", "workspace 2", "workspace 1")?;

    // normal workspace <-> special workspace (the windows stay on workspace 1)
    retention_round(
        t,
        "T_1",
        "T_2",
        "togglespecialworkspace retention_a",
        "togglespecialworkspace retention_a",
    )?;
    retention_round(
        t,
        "F_1",
        "F_2",
        "togglespecialworkspace retention_a",
        "togglespecialworkspace retention_a",
    )?;

    // special workspace <-> special workspace (the windows live on special:retention_a);
    // class names repeat, so close the windows of workspace 1 first
    let killed = t.kill_all_windows();
    a_true!(t, killed, "windows did not close");
    let count = t.window_count();
    require_eq!(t, count, 0);

    d_ok!(t, "workspace special:retention_a");
    spawn_retention_windows(t)?;
    retention_round(
        t,
        "T_1",
        "T_2",
        "workspace special:retention_b",
        "workspace special:retention_a",
    )?;
    retention_round(
        t,
        "F_1",
        "F_2",
        "workspace special:retention_b",
        "workspace special:retention_a",
    )?;
    Ok(())
}

fn spawn_retention_windows(t: &mut Test) -> TestResult {
    spawn(t, "T_1")?;
    spawn(t, "T_2")?;
    spawn(t, "F_1")?;
    d_ok!(t, "setfloating class:F_1");
    spawn(t, "F_2")?;
    d_ok!(t, "setfloating class:F_2");
    Ok(())
}

/// Focuses `focused`, leaves its workspace with `away`, puts the cursor over
/// `other` while away, returns with `back` and expects `focused` to still be
/// the focused window.
fn retention_round(t: &mut Test, focused: &str, other: &str, away: &str, back: &str) -> TestResult {
    d_ok!(t, format!("focuswindow class:{focused}"));
    // remember a point inside the other window while its workspace is visible
    let Some((x, y)) = client_position(t, other) else {
        return Err(fail(t, format!("window {other} is not in the client list")));
    };
    d_ok!(t, away.to_string());
    // put the cursor on the remembered point while away
    d_ok!(t, format!("movecursor {} {}", x + 10, y + 10));
    d_ok!(t, back.to_string());
    e_contains!(t, "activewindow", &format!("class: {focused}"));
    Ok(())
}
