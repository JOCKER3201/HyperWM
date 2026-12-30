// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! A floating window keeps its position when its output is removed and
//! created again.

use std::time::Duration;

use hyperwm_acceptance::{InstanceOptions, Suite, Test, TestCase, TestResult, check_eq};

use crate::util::*;

const OUTPUT: &str = "TEST-RECONNECT";
const CLASS: &str = "reconnect_floating";

/// The suite with the reconnect test.
pub fn suite() -> Suite {
    Suite {
        name: "monitor_reconnect",
        options: InstanceOptions::default,
        tests: vec![TestCase::new(
            "floating_window_keeps_position_after_monitor_reconnect",
            floating_window_keeps_position_after_monitor_reconnect,
        )],
    }
}

/// Focuses the floating window and returns its position attribute.
fn floating_window_position(t: &Test) -> String {
    if t.dispatch(&format!("focuswindow class:{CLASS}")) != "ok" {
        return String::new();
    }
    hyperwm_acceptance::text::attribute(&t.request("activewindow"), "at")
}

/// Waits until the floating window is reported at `expected`.
fn wait_for_floating_window_position(t: &Test, expected: &str) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        t.sync(3);
        floating_window_position(t) == expected
    })
}

fn floating_window_keeps_position_after_monitor_reconnect(t: &mut Test) -> TestResult {
    t.request(&format!("output remove {OUTPUT}"));
    wait_monitor(t, OUTPUT, false, true);

    let result = reconnect_body(t);

    t.kill_all_windows();
    t.request(&format!("output remove {OUTPUT}"));
    wait_monitor(t, OUTPUT, false, true);
    reload(t);
    result
}

fn reconnect_body(t: &mut Test) -> TestResult {
    monitor_rule(
        t,
        &[
            ("output", "HEADLESS-2"),
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", "1"),
        ],
    )?;
    monitor_rule(
        t,
        &[
            ("output", OUTPUT),
            ("mode", "1920x1080@60"),
            ("position", "1920x0"),
            ("scale", "1"),
        ],
    )?;
    r_ok!(t, format!("output create headless {OUTPUT}"));
    a_true!(
        t,
        wait_monitor(t, OUTPUT, true, true),
        "{OUTPUT} was not listed"
    );

    d_ok!(t, format!("focusmonitor {OUTPUT}"));
    d_ok!(t, "workspace name:reconnect_floating");

    spawn(t, CLASS)?;
    d_ok!(t, "setfloating");
    d_ok!(t, "resizeactive exact 400 300");
    // move away from the center, so that re-centering the window cannot make this pass by accident
    d_ok!(t, "moveactive -300 -200");
    t.sync(3);

    let active = t.request("activewindow");
    hyperwm_acceptance::require_contains!(t, &active, &format!("class: {CLASS}"));
    hyperwm_acceptance::require_contains!(t, &active, "floating: 1");
    hyperwm_acceptance::require_contains!(t, &active, "(reconnect_floating)");

    let before = hyperwm_acceptance::text::attribute(&active, "at");
    a_true!(t, !before.is_empty(), "the window has no position");
    // sanity check: the window really is on the output about to be disconnected
    let x: i64 = before
        .split(',')
        .next()
        .and_then(|x| x.trim().parse().ok())
        .unwrap_or(-1);
    a_true!(t, x >= 1920, "the window is not on {OUTPUT}: at {before}");

    r_ok!(t, format!("output remove {OUTPUT}"));
    a_true!(
        t,
        wait_monitor(t, OUTPUT, false, true),
        "{OUTPUT} did not go away"
    );
    t.sync(3);

    r_ok!(t, format!("output create headless {OUTPUT}"));
    a_true!(
        t,
        wait_monitor(t, OUTPUT, true, true),
        "{OUTPUT} did not come back"
    );

    // The workspace, and the floating window on it, goes back to the
    // reconnected output at the same position.
    let settled = wait_for_floating_window_position(t, &before);
    e_true!(t, settled, "the window did not return to {before}");
    let position = floating_window_position(t);
    check_eq!(t, position.as_str(), before.as_str());

    e_contains!(t, "activewindow", "(reconnect_floating)");
    e_contains!(t, "activewindow", "floating: 1");
    Ok(())
}
