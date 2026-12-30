// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Workspace placement and cursor warp state across two monitors: moving a
//! workspace to another monitor keeps window state (pinned, floating,
//! fullscreen), moving windows between monitors, the cursor warp options and
//! `cursor:no_warps`.

use hyperwm_acceptance::{
    Suite, Test, TestCase, TestResult, check_contains, check_eq, check_ne, check_not_contains,
    require, require_eq,
};

use crate::support::{
    Keep, create_output, cursor_pos, dsp, monitor_rule, remove_output, set_options,
    wait_monitor_enabled, window_block,
};

const MONITOR_LEFT: &str = "HEADLESS-2";
const MONITOR_RIGHT: &str = "TESTOUT-REFACTOR-R";

/// The suite of the workspace placement tests.
pub fn suite() -> Suite {
    Suite {
        name: "placement_state",
        options: Default::default,
        tests: vec![
            TestCase::new(
                "workspace_placement_active_move",
                workspace_placement_active_move,
            ),
            TestCase::new(
                "workspace_placement_window_state",
                workspace_placement_window_state,
            ),
            TestCase::new("global_window_move_state", global_window_move_state),
            TestCase::new(
                "pointer_no_warps_focuses_monitor_only",
                pointer_no_warps_focuses_monitor_only,
            ),
            TestCase::new(
                "cursor_warp_focus_on_monitor_change",
                cursor_warp_focus_on_monitor_change,
            ),
        ],
    }
}

/// Creates the second output and places both outputs side by side.
fn prepare_monitors(t: &mut Test) -> TestResult {
    if !t.request("monitors all").contains(MONITOR_RIGHT) {
        create_output(t, MONITOR_RIGHT)?;
    }
    monitor_rule(
        t,
        MONITOR_LEFT,
        &[
            ("disabled", "false"),
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", "1"),
            ("transform", "0"),
        ],
    )?;
    monitor_rule(
        t,
        MONITOR_RIGHT,
        &[
            ("disabled", "false"),
            ("mode", "1920x1080@60"),
            ("position", "1920x0"),
            ("scale", "1"),
            ("transform", "0"),
        ],
    )?;
    let enabled = wait_monitor_enabled(t, MONITOR_LEFT) && wait_monitor_enabled(t, MONITOR_RIGHT);
    require!(t, enabled, "both outputs are enabled");
    t.sync(2);
    Ok(())
}

/// Closes the windows and removes the second output.
fn cleanup_monitors(t: &mut Test) {
    let _ = t.kill_all_windows();
    remove_output(t, MONITOR_RIGHT);
    let _ = t.request("reload");
}

/// Runs a test body between the monitor preparation and its cleanup.
fn with_monitors(t: &mut Test, body: fn(&mut Test, &mut Keep) -> TestResult) -> TestResult {
    let mut keep = Keep::new();
    let result = prepare_monitors(t).and_then(|()| body(t, &mut keep));
    keep.clear();
    cleanup_monitors(t);
    result
}

fn workspace_placement_active_move(t: &mut Test) -> TestResult {
    with_monitors(t, active_move_body)
}

fn active_move_body(t: &mut Test, keep: &mut Keep) -> TestResult {
    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    dsp(t, "workspace 270")?;
    keep.window(t, "workspace_move_active")?;

    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    dsp(t, "workspace 271")?;

    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    dsp(t, "workspace 270")?;

    dsp(t, &format!("moveworkspacetomonitor 270 {MONITOR_RIGHT}"))?;

    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    {
        let reply = t.request("activeworkspace");
        check_contains!(t, reply, "workspace 270");
        check_contains!(t, reply, MONITOR_RIGHT);
    }

    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    {
        let reply = t.request("activeworkspace");
        check_not_contains!(t, reply, "workspace 270");
        check_contains!(t, reply, MONITOR_LEFT);
    }
    Ok(())
}

fn workspace_placement_window_state(t: &mut Test) -> TestResult {
    with_monitors(t, window_state_body)
}

fn window_state_body(t: &mut Test, keep: &mut Keep) -> TestResult {
    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    dsp(t, "workspace 280")?;

    keep.window(t, "workspace_move_pinned")?;
    dsp(t, "setfloating")?;
    dsp(t, "pin")?;

    keep.window(t, "workspace_move_float")?;
    dsp(t, "setfloating")?;
    dsp(t, "resizeactive exact 400 300")?;
    dsp(t, "moveactive exact 200 200")?;

    keep.window(t, "workspace_move_fullscreen")?;
    dsp(t, "fullscreen fullscreen set")?;

    dsp(t, &format!("moveworkspacetomonitor 280 {MONITOR_RIGHT}"))?;

    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    {
        let block = window_block(&t.request("clients"), "workspace_move_pinned");
        require!(t, block.is_some(), "workspace_move_pinned is listed");
        let block = block.unwrap_or_default();
        check_contains!(t, block, "pinned: 1");
        check_contains!(t, block, "floating: 1");
        check_contains!(t, block, "visible: 1");
    }

    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    dsp(t, "focuswindow class:workspace_move_float")?;
    {
        let reply = t.request("activewindow");
        check_contains!(t, reply, "class: workspace_move_float");
        check_contains!(t, reply, "at: 2120,200");
    }

    dsp(t, "focuswindow class:workspace_move_fullscreen")?;
    {
        let reply = t.request("activewindow");
        check_contains!(t, reply, "class: workspace_move_fullscreen");
        check_contains!(t, reply, "fullscreen: 2");
        check_contains!(t, reply, "at: 1920,0");
        check_contains!(t, reply, "size: 1920,1080");
    }
    Ok(())
}

fn global_window_move_state(t: &mut Test) -> TestResult {
    with_monitors(t, global_move_body)
}

fn global_move_body(t: &mut Test, keep: &mut Keep) -> TestResult {
    set_options(t, &[("group:group_on_movetoworkspace", "true")])?;

    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    dsp(t, "workspace 291")?;

    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    dsp(t, "workspace 290")?;
    keep.window(t, "global_move_fullscreen")?;
    dsp(t, "fullscreen fullscreen set")?;
    dsp(t, "movetoworkspacesilent 291")?;

    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    dsp(t, "workspace 291")?;
    dsp(t, "focuswindow class:global_move_fullscreen")?;
    let reply = t.request("activewindow");
    check_contains!(t, reply, "fullscreen: 2");

    dsp(t, "workspace 294")?;

    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    dsp(t, "workspace 292")?;
    keep.window(t, "global_move_float")?;
    dsp(t, "setfloating")?;
    dsp(t, "resizeactive exact 400 300")?;
    dsp(t, "moveactive exact 200 200")?;

    dsp(t, "movetoworkspace 294")?;
    {
        let reply = t.request("activewindow");
        check_contains!(t, reply, "class: global_move_float");
        check_contains!(t, reply, "at: 2120,200");
    }

    dsp(t, "workspace 293")?;
    keep.window(t, "global_move_group_anchor")?;
    dsp(t, "togglegroup")?;

    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    dsp(t, "workspace 295")?;
    keep.window(t, "global_move_group_member")?;
    dsp(t, "movetoworkspace 293")?;
    let reply = t.request("activewindow");
    check_contains!(t, reply, "class: global_move_group_member");

    dsp(t, "changegroupactive next")?;
    let reply = t.request("activewindow");
    check_contains!(t, reply, "class: global_move_group_anchor");
    Ok(())
}

fn pointer_no_warps_focuses_monitor_only(t: &mut Test) -> TestResult {
    with_monitors(t, no_warps_body)
}

fn no_warps_body(t: &mut Test, _keep: &mut Keep) -> TestResult {
    let _ = t.kill_all_windows();

    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    dsp(t, "workspace 301")?;
    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    dsp(t, "workspace 300")?;

    dsp(t, "movecursor 100 100")?;
    let original = t.request("cursorpos");
    set_options(t, &[("cursor:no_warps", "true")])?;

    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    let reply = t.request("cursorpos");
    check_eq!(t, reply, original.clone());
    {
        let reply = t.request("activeworkspace");
        check_contains!(t, reply, "workspace 301");
        check_contains!(t, reply, MONITOR_RIGHT);
    }

    dsp(t, "movecursor 2000 10")?;
    let reply = t.request("cursorpos");
    check_ne!(t, reply, original.clone());
    Ok(())
}

/// Switches the workspace with the given cursor warp options and checks
/// whether the cursor moved.
fn cursor_warp_when_switching(
    t: &mut Test,
    no_warps: bool,
    warp_on_change_workspace: i32,
    warp_on_monitor_change: i32,
    expect_move: bool,
) -> TestResult {
    t.log(format!(
        "no_warps = {no_warps}, warp_on_change_workspace = {warp_on_change_workspace}, warp_on_monitor_change = {warp_on_monitor_change}"
    ));
    set_options(
        t,
        &[
            ("cursor:no_warps", if no_warps { "true" } else { "false" }),
            (
                "cursor:warp_on_change_workspace",
                &warp_on_change_workspace.to_string(),
            ),
            (
                "cursor:warp_on_monitor_change",
                &warp_on_monitor_change.to_string(),
            ),
        ],
    )?;

    dsp(t, "workspace 300")?;
    dsp(t, "movecursor 5 5")?;
    let pos = cursor_pos(t);
    require_eq!(t, pos, Some((5, 5)));

    dsp(t, "workspace 301")?;
    let pos = cursor_pos(t);
    if expect_move {
        check_ne!(t, pos, Some((5, 5)));
    } else {
        check_eq!(t, pos, Some((5, 5)));
    }
    Ok(())
}

fn cursor_warp_focus_on_monitor_change(t: &mut Test) -> TestResult {
    with_monitors(t, cursor_warp_body)
}

fn cursor_warp_body(t: &mut Test, keep: &mut Keep) -> TestResult {
    dsp(t, &format!("focusmonitor {MONITOR_RIGHT}"))?;
    dsp(t, "workspace 301")?;
    // A window must exist on the workspace.
    keep.window(t, "window301")?;
    dsp(t, &format!("focusmonitor {MONITOR_LEFT}"))?;
    keep.window(t, "window300")?;
    dsp(t, "workspace 300")?;

    // no_warps, warp_on_change_workspace, warp_on_monitor_change, expect_move.
    // The combinations in which the warp on a monitor change depends on the
    // workspace option being the same as the monitor option are not covered.
    let cases: &[(bool, i32, i32, bool)] = &[
        (false, 0, 1, true),
        (false, 0, 2, true),
        (false, 1, -1, true),
        (false, 1, 1, true),
        (false, 1, 2, true),
        (false, 2, -1, true),
        (false, 2, 1, true),
        (false, 2, 2, true),
        (true, 0, -1, false),
        (true, 0, 0, false),
        (true, 0, 1, false),
        (true, 0, 2, true),
        (true, 1, -1, false),
        (true, 1, 0, false),
        (true, 1, 1, false),
        (true, 1, 2, true),
        (true, 2, -1, true),
        (true, 2, 0, false),
        (true, 2, 1, false),
        (true, 2, 2, true),
    ];
    for &(no_warps, workspace, monitor, expect_move) in cases {
        // A failure is recorded in the test; the remaining combinations still run.
        let _ = cursor_warp_when_switching(t, no_warps, workspace, monitor, expect_move);
    }
    Ok(())
}
