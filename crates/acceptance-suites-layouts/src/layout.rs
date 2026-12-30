// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Layout behaviour that is not specific to one layout: single-window aspect
//! ratio, geometry changes while windows are open, monitor teardown with a
//! pending layout refresh, position preservation across fullscreen, and focus
//! after a close or a layout change.

use crate::common::{active, apply, cfg, dsp, focus_class, push_rule, spawn, wait_for_monitor};
use hyperwm_acceptance::{
    Client, Suite, Test, TestCase, TestResult, check_contains, check_eq, require_contains,
    require_eq, require_ok,
};
use std::time::Duration;

/// The suite of the general layout tests.
pub fn suite() -> Suite {
    Suite {
        name: "layout",
        options: Default::default,
        tests: vec![
            TestCase::new("single_window_aspect_ratio", single_window_aspect_ratio),
            TestCase::new("crash_on_geom_update", crash_on_geom_update),
            TestCase::new(
                "layout_refresh_during_monitor_teardown",
                layout_refresh_during_monitor_teardown,
            ),
            TestCase::new("pos_preserve", pos_preserve),
            TestCase::new("focus_mru_after_close", focus_mru_after_close),
            TestCase::new(
                "focus_preserved_layout_change",
                focus_preserved_layout_change,
            ),
        ],
    }
}

fn single_window_aspect_ratio(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "layout:single_window_aspect_ratio", "1 1")?;

    spawn(t, &mut keep, "a")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 442,22");
        check_contains!(t, str, "size: 1036,1036");
    }

    spawn(t, &mut keep, "a")?;

    dsp(t, "killactive")?;

    check_eq!(t, t.wait_until_windows(1), true);

    {
        let str = active(t);
        check_contains!(t, str, "at: 442,22");
        check_contains!(t, str, "size: 1036,1036");
    }

    // The aspect ratio does not apply to a maximized window.
    dsp(t, "fullscreen maximized")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 22,22");
        check_contains!(t, str, "size: 1876,1036");
    }
    Ok(())
}

// No crash when the focus changes after a global geometry change.
fn crash_on_geom_update(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    spawn(t, &mut keep, "a")?;
    spawn(t, &mut keep, "a")?;
    spawn(t, &mut keep, "a")?;

    // Move the layout.
    push_rule(
        t,
        "monitors",
        &[
            ("output", "HEADLESS-2"),
            ("mode", "1920x1080@60"),
            ("position", "1000x0"),
            ("scale", "1"),
        ],
    )?;

    // Must not crash.
    dsp(t, "movefocus right")?;

    // Restore the position of HEADLESS-2 so later tests do not inherit the
    // relocated monitor.
    push_rule(
        t,
        "monitors",
        &[
            ("output", "HEADLESS-2"),
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", "1"),
        ],
    )?;
    Ok(())
}

const TEST_OUTPUT: &str = "HEADLESS-5";

/// Undoes what the monitor teardown test set up: closes the windows, enables
/// the output again, removes it and reloads the configuration.
fn teardown_cleanup(t: &mut Test) {
    t.kill_all_windows();
    let rule = [
        ("output", TEST_OUTPUT),
        ("disabled", "false"),
        ("mode", "1920x1080@60"),
        ("position", "1920x0"),
        ("scale", "1"),
    ];
    if push_rule(t, "monitors", &rule).is_err() {
        return;
    }
    let present = wait_for_monitor(t, TEST_OUTPUT, true);
    check_eq!(t, present, true);
    let reply = t.request(&format!("output remove {TEST_OUTPUT}"));
    check_eq!(t, reply, "ok".to_string());
    let gone = wait_for_monitor(t, TEST_OUTPUT, false);
    check_eq!(t, gone, true);
    if let Err(e) = t.config().apply() {
        t.mark_failed(format!("could not reload the configuration: {e}"));
    }
}

// No crash when a pending layout refresh runs after the monitor is torn down.
fn layout_refresh_during_monitor_teardown(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();

    t.request(&format!("output remove {TEST_OUTPUT}"));
    let reply = t.request(&format!("output create headless {TEST_OUTPUT}"));
    require_ok!(t, reply);
    let present = wait_for_monitor(t, TEST_OUTPUT, true);
    require_eq!(t, present, true);

    let result = teardown_body(t, &mut keep);
    teardown_cleanup(t);
    result
}

fn teardown_body(t: &mut Test, keep: &mut Vec<Client>) -> TestResult {
    push_rule(
        t,
        "monitors",
        &[
            ("output", "HEADLESS-2"),
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", "1"),
        ],
    )?;
    push_rule(
        t,
        "monitors",
        &[
            ("output", TEST_OUTPUT),
            ("disabled", "false"),
            ("mode", "1920x1080@60"),
            ("position", "1920x0"),
            ("scale", "1"),
        ],
    )?;
    let present = wait_for_monitor(t, TEST_OUTPUT, true);
    require_eq!(t, present, true);

    dsp(t, &format!("focusmonitor {TEST_OUTPUT}"))?;
    dsp(t, "workspace 30")?;
    spawn(t, keep, "layout_teardown_a")?;
    dsp(t, "workspace 31")?;
    spawn(t, keep, "layout_teardown_b")?;

    dsp(t, "focusmonitor HEADLESS-2")?;
    dsp(t, "workspace 1")?;

    // Disable the output and switch the layout in one configuration change.
    if let Err(e) = t
        .config()
        .push_list("monitors", &[("output", TEST_OUTPUT), ("disabled", "true")])
    {
        return Err(t.fail(format!("could not disable {TEST_OUTPUT}: {e}")));
    }
    if let Err(e) = t.config().set("general:layout", "master") {
        return Err(t.fail(format!("could not set the layout: {e}")));
    }
    apply(t)?;

    std::thread::sleep(Duration::from_millis(500));

    let version = t.request("version");
    require_contains!(t, version, "HyperWM");
    let all = t.request("monitors all");
    check_contains!(t, all, TEST_OUTPUT);
    Ok(())
}

// The size and position of a floating window are preserved across a
// fullscreen round trip.
fn pos_preserve(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    spawn(t, &mut keep, "kitty")?;

    dsp(t, "setfloating class:kitty")?;
    dsp(t, "resizewindowpixel exact 1337 69,class:kitty")?;
    dsp(t, "movewindowpixel exact 420 420,class:kitty")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 420,420");
        check_contains!(t, str, "size: 1337,69");
    }

    dsp(t, "fullscreen")?;
    dsp(t, "fullscreen")?;

    {
        let str = active(t);
        check_contains!(t, str, "size: 1337,69");
    }

    dsp(t, "movewindow right")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 581,420");
        check_contains!(t, str, "size: 1337,69");
    }

    dsp(t, "fullscreen")?;
    dsp(t, "fullscreen")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 581,420");
        check_contains!(t, str, "size: 1337,69");
    }

    // The same with a pinned window that is made fullscreen on another
    // workspace.
    cfg(t, "binds:allow_pin_fullscreen", "true")?;
    dsp(t, "workspace 1")?;
    dsp(t, "pin enable,class:kitty")?;
    dsp(t, "workspace 2")?;
    dsp(t, "fullscreen")?;
    dsp(t, "fullscreen")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 581,420");
        check_contains!(t, str, "size: 1337,69");
    }
    Ok(())
}

fn focus_mru_after_close(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();

    // Testing the focus after a close, in most-recently-used order.
    apply(t)?;
    cfg(t, "dwindle:default_split_ratio", "1.25")?;
    cfg(t, "input:focus_on_close", "2")?;

    spawn(t, &mut keep, "kitty_A")?;
    spawn(t, &mut keep, "kitty_B")?;
    spawn(t, &mut keep, "kitty_C")?;

    focus_class(t, "kitty_A")?;
    focus_class(t, "kitty_B")?;
    focus_class(t, "kitty_C")?;

    dsp(t, "killactive")?;
    check_eq!(t, t.wait_until_windows(2), true);

    {
        let str = active(t);
        check_eq!(t, str.contains("class: kitty_B"), true);
    }

    dsp(t, "killactive")?;
    check_eq!(t, t.wait_until_windows(1), true);

    {
        let str = active(t);
        check_eq!(t, str.contains("class: kitty_A"), true);
    }
    Ok(())
}

fn focus_preserved_layout_change(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "general:layout", "master")?;

    spawn(t, &mut keep, "kitty_A")?;
    spawn(t, &mut keep, "kitty_B")?;
    spawn(t, &mut keep, "kitty_C")?;
    spawn(t, &mut keep, "kitty_D")?;

    focus_class(t, "kitty_C")?;

    cfg(t, "general:layout", "monocle")?;

    {
        let str = active(t);
        check_eq!(t, str.contains("class: kitty_C"), true);
    }
    Ok(())
}
