// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Focus across monitors and workspaces: the error bar's reserved area
//! follows the focused monitor, fullscreen windows on other monitors take
//! directional focus, and moving the last window away or showing an empty
//! workspace leaves no focused window.

use std::time::Duration;

use hyperwm_acceptance::{
    Suite, Test, TestCase, TestResult, check_contains, require, require_contains, require_eq,
    require_ne,
};

use crate::support::{
    Keep, attr, create_output, dsp, monitor_json, monitor_rule, push_entry, remove_output,
};

/// The suite of the focus tests.
pub fn suite() -> Suite {
    Suite {
        name: "focus",
        options: Default::default,
        tests: vec![
            TestCase::new(
                "error_bar_reservation_follows_focused_monitor",
                error_bar_reservation_follows_focused_monitor,
            ),
            TestCase::new(
                "cross_monitor_fullscreen_focus",
                cross_monitor_fullscreen_focus,
            ),
            TestCase::new(
                "silent_move_last_tiled_window_unfocuses_window",
                silent_move_last_tiled_window_unfocuses_window,
            ),
            TestCase::new(
                "cross_monitor_empty_workspace_unfocuses_window",
                cross_monitor_empty_workspace_unfocuses_window,
            ),
        ],
    }
}

/// The top reserved area of a monitor (the second entry of its `reserved`
/// array, which lists left, top, right and bottom).
fn reserved_top(t: &Test, monitor: &str) -> Option<i64> {
    monitor_json(t, monitor)?["reserved"].get(1)?.as_i64()
}

/// Waits until `reserved` has a top area and `clear` has none.
fn wait_for_reservations(t: &Test, reserved: &str, clear: &str) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        matches!(
            (reserved_top(t, reserved), reserved_top(t, clear)),
            (Some(r), Some(0)) if r > 0
        )
    })
}

/// Waits until neither monitor has a top area.
fn wait_for_reservations_cleared(t: &Test, a: &str, b: &str) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        reserved_top(t, a) == Some(0) && reserved_top(t, b) == Some(0)
    })
}

/// The error bar reserves space at the top of the focused monitor only.
fn error_bar_reservation_follows_focused_monitor(t: &mut Test) -> TestResult {
    const OUTPUT: &str = "TESTOUT-ERROR-BAR";

    remove_output(t, OUTPUT);
    let result = error_bar_body(t, OUTPUT);

    // Cleanup runs whether or not the body passed.
    let _ = t.request("seterror disable");
    let _ = t.dispatch("focusmonitor HEADLESS-2");
    wait_for_reservations_cleared(t, "HEADLESS-2", OUTPUT);
    remove_output(t, OUTPUT);
    result
}

fn error_bar_body(t: &mut Test, output: &str) -> TestResult {
    monitor_rule(
        t,
        "HEADLESS-2",
        &[
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", "1"),
        ],
    )?;
    monitor_rule(
        t,
        output,
        &[
            ("mode", "1920x1080@60"),
            ("position", "1920x0"),
            ("scale", "1"),
        ],
    )?;
    create_output(t, output)?;

    dsp(t, "focusmonitor HEADLESS-2")?;
    let reply = t.request("seterror rgb(ff0000) reservation-test");
    require_eq!(t, reply, "ok".to_string());
    let reserved = wait_for_reservations(t, "HEADLESS-2", output);
    require!(
        t,
        reserved,
        "the error bar reserves space on HEADLESS-2 only"
    );

    dsp(t, &format!("focusmonitor {output}"))?;
    let reserved = wait_for_reservations(t, output, "HEADLESS-2");
    require!(t, reserved, "the error bar follows the focus to {output}");

    dsp(t, "focusmonitor HEADLESS-2")?;
    let reserved = wait_for_reservations(t, "HEADLESS-2", output);
    require!(
        t,
        reserved,
        "the error bar follows the focus back to HEADLESS-2"
    );
    Ok(())
}

/// Directional focus into a monitor whose workspace has a fullscreen window
/// focuses that window.
fn cross_monitor_fullscreen_focus(t: &mut Test) -> TestResult {
    const OUTPUT: &str = "TESTOUT-2";

    let mut keep = Keep::new();
    let result = cross_monitor_fullscreen_body(t, &mut keep, OUTPUT);
    keep.clear();
    let _ = t.kill_all_windows();
    remove_output(t, OUTPUT);
    result
}

fn cross_monitor_fullscreen_body(t: &mut Test, keep: &mut Keep, output: &str) -> TestResult {
    // A destination monitor to the right of the default one, with the
    // destination workspace pinned to it.
    monitor_rule(
        t,
        output,
        &[
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
        ],
    )?;
    create_output(t, output)?;
    push_entry(
        t,
        "workspace-rules",
        &[("workspace", "name:workspace2"), ("monitor", output)],
    )?;

    // One window on the left monitor.
    dsp(t, "workspace name:workspace1")?;
    keep.window(t, "1A")?;
    dsp(t, "focuswindow class:1A")?;
    let src = t.request("activewindow");
    let src_monitor = attr(&src, "monitor");

    // Two windows on the right monitor.
    dsp(t, "workspace name:workspace2")?;
    keep.window(t, "2A")?;
    keep.window(t, "2B")?;
    dsp(t, "focuswindow class:2B")?;
    let dst = t.request("activewindow");
    let dst_monitor = attr(&dst, "monitor");

    // The two windows really do live on different monitors.
    require_ne!(t, src_monitor, dst_monitor);

    // Float and fullscreen 2B.
    dsp(t, "focuswindow class:2B")?;
    dsp(t, "togglefloating")?;
    dsp(t, "fullscreen fullscreen toggle")?;

    // Focus 1A and move the focus to the right.
    dsp(t, "focuswindow class:1A")?;
    dsp(t, "movefocus right")?;

    let active = t.request("activewindow");
    check_contains!(t, active, "class: 2B");
    Ok(())
}

/// Moving the only tiled window to another workspace without following it
/// leaves nothing focused.
fn silent_move_last_tiled_window_unfocuses_window(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    dsp(t, "workspace 1")?;
    let count = t.window_count();
    require_eq!(t, count, 0);

    keep.window(t, "silent_move_last_tiled")?;
    let count = t.window_count();
    require_eq!(t, count, 1);

    let active = t.request("activewindow");
    require_contains!(t, active, "class: silent_move_last_tiled");
    require_contains!(t, active, "workspace: 1 (1)");
    require_contains!(t, active, "floating: 0");

    dsp(t, "movetoworkspacesilent 2")?;

    // Check focus before switching workspaces, which could hide stale focus.
    let workspace = t.request("activeworkspace");
    check_contains!(t, workspace, "workspace 1 ");
    let active = t.request("activewindow");
    hyperwm_acceptance::check_eq!(t, active, "Invalid".to_string());
    let count = t.window_count();
    require_eq!(t, count, 1);

    let clients = t.request("clients");
    check_contains!(t, clients, "class: silent_move_last_tiled");
    check_contains!(t, clients, "workspace: 2 (2)");
    Ok(())
}

/// Showing an empty workspace on one monitor, while a window on another
/// monitor was focused, leaves no window focused.
fn cross_monitor_empty_workspace_unfocuses_window(t: &mut Test) -> TestResult {
    const OUTPUT: &str = "TESTOUT-UNFOCUS";

    remove_output(t, OUTPUT);
    let mut keep = Keep::new();
    let result = cross_monitor_empty_body(t, &mut keep, OUTPUT);
    keep.clear();
    let _ = t.kill_all_windows();
    remove_output(t, OUTPUT);
    result
}

fn cross_monitor_empty_body(t: &mut Test, keep: &mut Keep, output: &str) -> TestResult {
    monitor_rule(
        t,
        "HEADLESS-2",
        &[
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", "1"),
        ],
    )?;
    monitor_rule(
        t,
        output,
        &[
            ("mode", "1920x1080@60"),
            ("position", "1920x0"),
            ("scale", "1"),
        ],
    )?;
    create_output(t, output)?;

    dsp(t, "focusmonitor HEADLESS-2")?;
    dsp(t, "workspace 1")?;
    let count = t.window_count();
    require_eq!(t, count, 0);

    dsp(t, &format!("focusmonitor {output}"))?;
    dsp(t, "workspace 2")?;

    keep.window(t, "cross_monitor_ws2")?;

    let active = t.request("activewindow");
    require_contains!(t, active, "class: cross_monitor_ws2");

    dsp(t, "workspace 1")?;

    let workspace = t.request("activeworkspace");
    require_contains!(t, workspace, "workspace 1 ");

    let active = t.request("activewindow");
    require_eq!(t, active, "Invalid".to_string());
    Ok(())
}
