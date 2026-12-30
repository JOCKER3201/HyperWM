// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Monitor rules: a mirror rule applied when its target appears, and the
//! background and workspace render stages of an output.

use std::time::Duration;

use hyperwm_acceptance::{InstanceOptions, Need, Suite, Test, TestCase, TestResult, require_eq};

use crate::util::*;

const MIRROR_SOURCE: &str = "TEST-MIRROR-SOURCE";
const MIRROR_TARGET: &str = "TEST-MIRROR-TARGET";

/// The suite with the monitor rule tests.
pub fn suite() -> Suite {
    Suite {
        name: "monitor_rules",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "monitor_mirror_applied_when_target_appears",
                monitor_mirror_applied_when_target_appears,
            ),
            TestCase::new(
                "monitor_background_workspace_and_xp_mode",
                monitor_background_workspace_and_xp_mode,
            )
            .needs(Need::Probe)
            .needs(Need::Render),
        ],
    }
}

/// The monitor block of `name` in the current monitor list.
fn block(t: &Test, name: &str, all: bool) -> String {
    let reply = t.request(if all { "monitors all" } else { "monitors" });
    monitor_block(&reply, name)
}

/// The numeric id of a monitor, from its block header `Monitor <name> (ID <id>):`.
fn monitor_id(t: &Test, name: &str) -> Option<String> {
    let block = block(t, name, true);
    let begin = block.find("(ID ")? + 4;
    let end = block[begin..].find("):")? + begin;
    Some(block[begin..end].to_string())
}

/// Waits until the monitor `source` reports that it mirrors the monitor with id `target_id`.
fn wait_for_mirror(t: &Test, source: &str, target_id: &str) -> bool {
    let marker = format!("mirrorOf: {target_id}");
    t.wait_for(Duration::from_secs(5), || {
        block(t, source, true).contains(&marker)
    })
}

/// Arms the probe's render recording of an output and returns the probe's
/// verdict for one frame: `ok`, or the reason the stages are wrong.
fn expect_monitor_render_stages(
    t: &mut Test,
    name: &str,
    mirror: bool,
    workspace_probe: Option<bool>,
) -> String {
    let arm = match workspace_probe {
        Some(with_workspace) => format!("arm_monitor_render_recording {name} {with_workspace}"),
        None => format!("arm_monitor_render_recording {name}"),
    };
    let armed = t.probe(&arm);
    if armed != "ok" {
        t.probe("reset_monitor_render_recording");
        return armed;
    }

    let mut result = String::new();
    let settled = t.wait_for(Duration::from_secs(5), || {
        result = t.probe(&format!("check_monitor_render_recording {mirror}"));
        !result.contains("Monitor render pending:")
    });
    t.probe("reset_monitor_render_recording");
    if settled {
        result
    } else {
        let kind = if mirror { "mirror" } else { "normal" };
        format!("Timed out waiting for {kind} frame on '{name}': {result}")
    }
}

/// Requires the render stages of an output to be right. Without rendering or
/// the probe the check cannot run; that is logged and the test goes on with
/// the checks of the monitor list.
fn render_stages(
    t: &mut Test,
    name: &str,
    mirror: bool,
    workspace_probe: Option<bool>,
) -> TestResult {
    if !t.render_available() || !t.has_probe() {
        t.log(format!(
            "render stage check of {name} not run: rendering or the probe is unavailable"
        ));
        return Ok(());
    }
    let verdict = expect_monitor_render_stages(t, name, mirror, workspace_probe);
    require_eq!(t, verdict.as_str(), "ok");
    Ok(())
}

fn remove_mirror_test_outputs(t: &mut Test) {
    if !block(t, MIRROR_TARGET, false).is_empty() {
        t.request(&format!("output remove {MIRROR_TARGET}"));
        wait_monitor(t, MIRROR_TARGET, false, true);
        wait_monitor(t, MIRROR_SOURCE, true, false);
    }
    if !block(t, MIRROR_SOURCE, false).is_empty() {
        t.request(&format!("output remove {MIRROR_SOURCE}"));
        wait_monitor(t, MIRROR_SOURCE, false, true);
    }
    reload(t);
}

fn monitor_mirror_applied_when_target_appears(t: &mut Test) -> TestResult {
    remove_mirror_test_outputs(t);
    let result = mirror_body(t);
    remove_mirror_test_outputs(t);
    result
}

fn mirror_body(t: &mut Test) -> TestResult {
    monitor_rule(
        t,
        &[
            ("output", MIRROR_SOURCE),
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
            ("mirror", MIRROR_TARGET),
        ],
    )?;
    monitor_rule(
        t,
        &[
            ("output", MIRROR_TARGET),
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
        ],
    )?;

    r_ok!(t, format!("output create headless {MIRROR_SOURCE}"));
    a_true!(
        t,
        wait_monitor(t, MIRROR_SOURCE, true, true),
        "{MIRROR_SOURCE} was not listed"
    );
    let source = block(t, MIRROR_SOURCE, true);
    hyperwm_acceptance::check_contains!(t, &source, "mirrorOf: none");
    let listed = !block(t, MIRROR_SOURCE, false).is_empty();
    e_true!(t, listed, "{MIRROR_SOURCE} is not in the monitor list");
    render_stages(t, MIRROR_SOURCE, false, None)?;

    r_ok!(t, format!("output create headless {MIRROR_TARGET}"));
    a_true!(
        t,
        wait_monitor(t, MIRROR_TARGET, true, true),
        "{MIRROR_TARGET} was not listed"
    );

    let Some(target_id) = monitor_id(t, MIRROR_TARGET) else {
        return Err(fail(t, format!("{MIRROR_TARGET} has no id")));
    };
    a_true!(
        t,
        wait_for_mirror(t, MIRROR_SOURCE, &target_id),
        "{MIRROR_SOURCE} does not mirror {MIRROR_TARGET}"
    );
    let source_listed = !block(t, MIRROR_SOURCE, false).is_empty();
    e_true!(
        t,
        !source_listed,
        "{MIRROR_SOURCE} is still a normal monitor"
    );
    let target_listed = !block(t, MIRROR_TARGET, false).is_empty();
    e_true!(t, target_listed, "{MIRROR_TARGET} is not a normal monitor");
    render_stages(t, MIRROR_SOURCE, true, None)?;
    render_stages(t, MIRROR_TARGET, false, None)?;

    // exercise resource isolation with an existing monitor-owned mirror cache
    set_options(t, &[("misc:disable_default_wallpaper", "true")])?;
    render_stages(t, MIRROR_TARGET, false, Some(false))?;
    a_contains!(t, "version", "HyperWM");

    r_ok!(t, format!("output remove {MIRROR_TARGET}"));
    a_true!(
        t,
        wait_monitor(t, MIRROR_TARGET, false, true),
        "{MIRROR_TARGET} did not go away"
    );
    a_true!(
        t,
        wait_monitor(t, MIRROR_SOURCE, true, false),
        "{MIRROR_SOURCE} did not become a normal monitor"
    );
    let source = block(t, MIRROR_SOURCE, true);
    hyperwm_acceptance::check_contains!(t, &source, "mirrorOf: none");
    render_stages(t, MIRROR_SOURCE, false, None)?;

    r_ok!(t, format!("output create headless {MIRROR_TARGET}"));
    a_true!(
        t,
        wait_monitor(t, MIRROR_TARGET, true, true),
        "{MIRROR_TARGET} was not listed again"
    );
    let Some(recreated_id) = monitor_id(t, MIRROR_TARGET) else {
        return Err(fail(t, format!("the recreated {MIRROR_TARGET} has no id")));
    };
    a_true!(
        t,
        wait_for_mirror(t, MIRROR_SOURCE, &recreated_id),
        "{MIRROR_SOURCE} does not mirror the recreated {MIRROR_TARGET}"
    );
    let source_listed = !block(t, MIRROR_SOURCE, false).is_empty();
    e_true!(
        t,
        !source_listed,
        "{MIRROR_SOURCE} is still a normal monitor"
    );
    render_stages(t, MIRROR_SOURCE, true, None)?;
    Ok(())
}

fn monitor_background_workspace_and_xp_mode(t: &mut Test) -> TestResult {
    remove_mirror_test_outputs(t);
    let result = background_body(t);
    remove_mirror_test_outputs(t);
    result
}

fn background_body(t: &mut Test) -> TestResult {
    monitor_rule(
        t,
        &[
            ("output", MIRROR_SOURCE),
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
        ],
    )?;
    set_options(t, &[("misc:disable_default_wallpaper", "true")])?;
    r_ok!(t, format!("output create headless {MIRROR_SOURCE}"));
    a_true!(
        t,
        wait_monitor(t, MIRROR_SOURCE, true, false),
        "{MIRROR_SOURCE} was not listed"
    );
    d_ok!(t, format!("focusmonitor {MIRROR_SOURCE}"));
    for xp_mode in [false, true] {
        set_options(
            t,
            &[("render:xp_mode", if xp_mode { "true" } else { "false" })],
        )?;
        for with_workspace in [true, false] {
            t.log(format!(
                "checking the background: workspace {with_workspace}, xp_mode {xp_mode}"
            ));
            let verdict =
                expect_monitor_render_stages(t, MIRROR_SOURCE, false, Some(with_workspace));
            hyperwm_acceptance::check_eq!(t, verdict.as_str(), "ok");
        }
    }
    Ok(())
}
