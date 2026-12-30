// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Touchpad gestures: gestures from the `gestures` list, driven by the probe's
//! synthetic swipe and pinch events.

use std::time::Duration;

use hyperwm_acceptance::{InstanceOptions, Need, Suite, Test, TestCase, TestResult};

use crate::util::key::*;
use crate::util::*;

/// The suite `gestures`.
pub fn suite() -> Suite {
    Suite {
        name: "gestures",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("pinch_delta_scale_propagation", pinch_delta_scale_propagation)
                .needs(Need::Probe),
            TestCase::new(
                "default_special_workspace_gesture",
                default_special_workspace_gesture,
            )
            .needs(Need::Probe),
            TestCase::new("live_gesture_callbacks", live_gesture_callbacks)
                .skip("needs phased Lua gesture callbacks (start, update and finish with event tables); a HyperWM gesture's Lua action is one function run when the gesture fires"),
            TestCase::new("gestures", gestures)
                .needs(Need::Probe)
                .timeout(Duration::from_secs(90)),
            TestCase::new("gesture_dispatcher_actions", gesture_dispatcher_actions)
                .needs(Need::Probe),
            TestCase::new("gesture_scale_validation", gesture_scale_validation),
        ],
    }
}

/// Pushes a gesture entry and applies the configuration.
fn add_gesture(t: &Test, fields: &[(&str, &str)]) -> Result<(), String> {
    retried(|| {
        let since = t.log_offset();
        t.config().push_list("gestures", fields)?;
        t.config().apply()?;
        settle_config(t, since);
        Ok(())
    })
}

fn pinch_delta_scale_propagation(t: &mut Test) -> TestResult {
    require_res!(
        t,
        "pinch delta scale 2.5",
        probe_ok(t, "test_pinch_delta_scale 2.5")
    )?;
    require_res!(
        t,
        "pinch delta scale -2.0",
        probe_ok(t, "test_pinch_delta_scale -2.0")
    )?;
    Ok(())
}

fn default_special_workspace_gesture(t: &mut Test) -> TestResult {
    let result = default_special_workspace_gesture_body(t);
    // Leave no special workspace and no gesture behind.
    if t.request("monitors").contains("(special:special)") {
        t.dispatch("togglespecialworkspace special");
    }
    let _ = t.config().remove_from_list("gestures", "fingers", "8");
    let _ = t.config().apply();
    result
}

fn default_special_workspace_gesture_body(t: &mut Test) -> TestResult {
    require_res!(
        t,
        "gesture for the special workspace",
        add_gesture(
            t,
            &[
                ("fingers", "8"),
                ("direction", "left"),
                ("action", "special")
            ]
        )
    )?;
    require_res!(
        t,
        "swipe left with 8 fingers",
        probe_ok(t, "gesture left 8")
    )?;
    require_contains!(t, "monitors", t.request("monitors"), "(special:special)")?;
    require_res!(
        t,
        "swipe left with 8 fingers",
        probe_ok(t, "gesture left 8")
    )?;
    require_not_contains!(t, "monitors", t.request("monitors"), "(special:special)")?;
    Ok(())
}

fn live_gesture_callbacks(_t: &mut Test) -> TestResult {
    Ok(())
}

/// Waits for the window count to reach `count`, logging what was expected on a timeout.
fn wait_for_window_count(t: &Test, count: usize, what: &str) -> bool {
    let ok = t.wait_until_windows(count);
    if !ok {
        t.log(format!("unmet expectation: {what}"));
    }
    ok
}

fn gestures(t: &mut Test) -> TestResult {
    // A window that records the keys the gestures send to it.
    let mut window = spawn_focused(t, "a")?;
    require_eq!(t, "window count", t.window_count(), 1)?;
    let mut events = Events::default();
    events.pump(&mut window, 200);
    events.clear();

    // Five-finger and four-finger gestures send the keys of "exit" and Return.
    require_res!(t, "5 fingers up", probe_ok(t, "gesture up 5"))?;
    require_res!(t, "5 fingers down", probe_ok(t, "gesture down 5"))?;
    require_res!(t, "5 fingers left", probe_ok(t, "gesture left 5"))?;
    require_res!(t, "5 fingers right", probe_ok(t, "gesture right 5"))?;
    require_res!(t, "4 fingers right", probe_ok(t, "gesture right 4"))?;
    sleep_ms(200);
    events.pump(&mut window, 200);
    let pressed: Vec<u32> = events
        .lines
        .iter()
        .filter_map(|l| l.strip_prefix("key "))
        .filter_map(|l| l.strip_suffix(" pressed"))
        .filter_map(|c| c.parse().ok())
        .collect();
    expect_eq!(
        t,
        "keys the gestures sent",
        pressed,
        vec![KEY_E, KEY_X, KEY_I, KEY_T, KEY_RETURN]
    );

    // The window is closed by the test.
    t.kill_all_windows();
    expect_that!(
        t,
        wait_for_window_count(t, 0, "the window is gone"),
        "no windows"
    );
    expect_eq!(t, "window count", t.window_count(), 0);

    // Three fingers left start a window.
    require_res!(t, "3 fingers left", probe_ok(t, "gesture left 3"))?;
    expect_that!(
        t,
        wait_for_window_count(t, 1, "the gesture spawned a window"),
        "one window"
    );
    expect_eq!(t, "window count", t.window_count(), 1);

    require_res!(t, "3 fingers right", probe_ok(t, "gesture right 3"))?;
    expect_contains!(t, "clients", t.request("clients"), "floating: 1");

    require_res!(t, "3 fingers down", probe_ok(t, "gesture down 3"))?;
    expect_contains!(t, "clients", t.request("clients"), "fullscreen: 2");

    require_res!(t, "3 fingers down", probe_ok(t, "gesture down 3"))?;
    expect_contains!(t, "clients", t.request("clients"), "fullscreen: 0");

    // With ALT held the horizontal swipe changes the workspace.
    require_res!(t, "alt down", probe_ok(t, "alt 1"))?;
    require_res!(t, "3 fingers left", probe_ok(t, "gesture left 3"))?;
    expect_contains!(t, "workspaces", t.request("workspaces"), "workspace 2 (2)");

    require_res!(t, "3 fingers right", probe_ok(t, "gesture right 3"))?;
    expect_not_contains!(t, "workspaces", t.request("workspaces"), "workspace 2 (2)");

    // Once more, to check for crashes.
    require_res!(t, "3 fingers right", probe_ok(t, "gesture right 3"))?;
    expect_not_contains!(t, "workspaces", t.request("workspaces"), "workspace 2 (2)");

    require_res!(
        t,
        "gestures:workspace_swipe_invert 0",
        set_option(t, "gestures:workspace_swipe_invert", "0")
    )?;
    require_res!(t, "3 fingers right", probe_ok(t, "gesture right 3"))?;
    expect_contains!(t, "workspaces", t.request("workspaces"), "workspace 2 (2)");
    require_res!(t, "3 fingers left", probe_ok(t, "gesture left 3"))?;
    expect_not_contains!(t, "workspaces", t.request("workspaces"), "workspace 2 (2)");

    require_res!(
        t,
        "gestures:workspace_swipe_invert 1",
        set_option(t, "gestures:workspace_swipe_invert", "1")
    )?;
    require_res!(
        t,
        "gestures:workspace_swipe_create_new 0",
        set_option(t, "gestures:workspace_swipe_create_new", "0")
    )?;
    require_res!(t, "3 fingers left", probe_ok(t, "gesture left 3"))?;
    {
        let workspaces = t.request("workspaces");
        expect_not_contains!(t, "workspaces", workspaces.clone(), "workspace 2 (2)");
        expect_contains!(t, "workspaces", workspaces, "workspace 1 (1)");
    }

    require_res!(t, "3 fingers down", probe_ok(t, "gesture down 3"))?;
    expect_contains!(t, "clients", t.request("clients"), "floating: 0");

    require_res!(t, "alt up", probe_ok(t, "alt 0"))?;

    // Three fingers up close the window.
    require_res!(t, "3 fingers up", probe_ok(t, "gesture up 3"))?;
    expect_that!(
        t,
        wait_for_window_count(t, 0, "the gesture closed the window"),
        "no windows"
    );
    require_eq!(t, "window count", t.window_count(), 0)?;

    // movecursortocorner takes a one-character corner argument; the gesture
    // must parse it the same way.
    let _window = spawn_focused(t, "a")?;
    require_ok!(
        t,
        "movecursortocorner",
        t.dispatch("movecursortocorner 0,activewindow")
    )?;
    let cursor_before = t.request("cursorpos");
    require_res!(t, "4 fingers left", probe_ok(t, "gesture left 4"))?;
    let cursor_after = t.request("cursorpos");
    expect_that!(
        t,
        cursor_before != cursor_after,
        &format!("the gesture moved the cursor ({cursor_before} -> {cursor_after})")
    );

    // `workspace previous` works after a workspace gesture.
    require_res!(
        t,
        "gestures:workspace_swipe_invert 0",
        set_option(t, "gestures:workspace_swipe_invert", "0")
    )?;
    require_res!(
        t,
        "gestures:workspace_swipe_create_new 1",
        set_option(t, "gestures:workspace_swipe_create_new", "1")
    )?;
    require_ok!(t, "workspace 3", t.dispatch("workspace 3"))?;

    // Come to workspace 5 from workspace 3: 5 remembers that.
    require_ok!(t, "workspace 5", t.dispatch("workspace 5"))?;
    let _keep_open = spawn_focused(t, "a")?; // keeps workspace 5 open

    // Swipe from 1 to 5: 5 shall remember that.
    require_ok!(t, "workspace 1", t.dispatch("workspace 1"))?;
    require_res!(t, "alt down", probe_ok(t, "alt 1"))?;
    require_res!(t, "3 fingers right", probe_ok(t, "gesture right 3"))?;
    require_res!(t, "alt up", probe_ok(t, "alt 0"))?;
    require_contains!(
        t,
        "active workspace",
        t.request("activeworkspace"),
        "workspace 5 (5)"
    )?;

    // Must return to 1 rather than 3.
    require_ok!(t, "workspace previous", t.dispatch("workspace previous"))?;
    expect_contains!(
        t,
        "active workspace",
        t.request("activeworkspace"),
        "workspace 1 (1)"
    );
    require_ok!(t, "workspace previous", t.dispatch("workspace previous"))?;
    expect_contains!(
        t,
        "active workspace",
        t.request("activeworkspace"),
        "workspace 5 (5)"
    );
    require_ok!(t, "workspace 1", t.dispatch("workspace 1"))?;

    let cursor_before_pinch = t.request("cursorpos");

    // Pinch changes the cursor zoom.
    require_ok!(t, "movecursor", t.dispatch("movecursor 500 500"))?;
    require_res!(
        t,
        "cursor:zoom_factor 1",
        set_option(t, "cursor:zoom_factor", "1")
    )?;
    require_res!(t, "zoom is 1", probe_ok(t, "expect_cursor_zoom 1 0.01"))?;

    require_res!(t, "pinch to 1.2", probe_ok(t, "pinch_update 2 1.2"))?;
    require_res!(t, "zoom is 1.2", probe_ok(t, "expect_cursor_zoom 1.2 0.01"))?;
    require_res!(t, "pinch to 1.6", probe_ok(t, "pinch_update 2 1.6"))?;
    require_res!(t, "zoom is 1.6", probe_ok(t, "expect_cursor_zoom 1.6 0.01"))?;
    require_res!(t, "pinch end", probe_ok(t, "pinch_end"))?;
    require_res!(
        t,
        "zoom stays 1.6",
        probe_ok(t, "expect_cursor_zoom 1.6 0.01")
    )?;

    require_res!(t, "pinch to 0.64", probe_ok(t, "pinch_update 2 0.64"))?;
    require_res!(t, "zoom is 1", probe_ok(t, "expect_cursor_zoom 1 0.01"))?;
    require_res!(t, "pinch end", probe_ok(t, "pinch_end"))?;
    require_res!(t, "zoom stays 1", probe_ok(t, "expect_cursor_zoom 1 0.01"))?;

    // Put the cursor back where it was.
    if let Some((x, y)) = cursor_before_pinch.split_once(',') {
        let (x, y) = (x.trim().parse::<i32>(), y.trim().parse::<i32>());
        let (Ok(x), Ok(y)) = (x, y) else {
            return Err(t.fail("failed to restore the cursor position"));
        };
        require_ok!(t, "movecursor", t.dispatch(&format!("movecursor {x} {y}")))?;
    }
    Ok(())
}

/// Gestures that run a dispatcher: the dispatcher runs exactly once per swipe.
fn gesture_dispatcher_actions(t: &mut Test) -> TestResult {
    let result = gesture_dispatcher_actions_body(t);
    let _ = t.config().remove_from_list("gestures", "fingers", "6");
    let _ = t.config().apply();
    clear_flag(t, "gesture-left");
    clear_flag(t, "gesture-right");
    result
}

fn gesture_dispatcher_actions_body(t: &mut Test) -> TestResult {
    clear_flag(t, "gesture-left");
    clear_flag(t, "gesture-right");
    require_res!(
        t,
        "dispatcher gesture, 6 fingers left",
        add_gesture(
            t,
            &[
                ("fingers", "6"),
                ("direction", "left"),
                ("action", "dispatcher"),
                ("dispatcher", "exec"),
                ("arg", &count_cmd("gesture-left")),
            ]
        )
    )?;
    require_res!(
        t,
        "dispatcher gesture, 6 fingers right",
        add_gesture(
            t,
            &[
                ("fingers", "6"),
                ("direction", "right"),
                ("action", "dispatcher"),
                ("dispatcher", "exec"),
                ("arg", &count_cmd("gesture-right")),
            ]
        )
    )?;

    require_res!(t, "6 fingers left", probe_ok(t, "gesture left 6"))?;
    let result = counts_settle(t, &["gesture-left", "gesture-right"], "1:0");
    expect_res!(t, "the left gesture ran once", result);

    require_res!(t, "6 fingers right", probe_ok(t, "gesture right 6"))?;
    let result = counts_settle(t, &["gesture-left", "gesture-right"], "1:1");
    expect_res!(t, "the right gesture ran once", result);
    Ok(())
}

/// The scale of a gesture must lie in [-10, -0.1] or [0.1, 10].
fn gesture_scale_validation(t: &mut Test) -> TestResult {
    let result = add_gesture(
        t,
        &[
            ("fingers", "8"),
            ("direction", "up"),
            ("action", "dispatcher"),
            ("dispatcher", "noop"),
            ("scale", "0"),
        ],
    );
    expect_res!(t, "the gesture entry is written", result);
    let errors = t.request("configerrors");
    let _ = t.config().remove_from_list("gestures", "fingers", "8");
    let _ = t.config().apply();
    expect_contains!(
        t,
        "config errors",
        errors,
        "value must be between -10 and -0.1 or between 0.1 and 10"
    );
    Ok(())
}
