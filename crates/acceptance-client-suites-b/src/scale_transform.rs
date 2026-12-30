// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Preferred buffer scale, preferred buffer transform and fractional scale
//! events of a window and its subsurface: they follow the output's scale and
//! transform, also across unmapping, role destruction and re-creation.

use std::time::Duration;

use hyperwm_acceptance::{
    Client, InstanceOptions, Suite, Test, TestCase, TestResult, check_contains, check_ne,
    require_contains, require_eq,
};

use crate::support::{command, config_ok, dispatch_ok, poll_until, start_client, window_address};

const CLIENT: &str = "hyperwm-test-scale-transform";
const OUTPUT: &str = "HEADLESS-2";

/// How long a state change may take to show up in the client's report.
const SETTLE: Duration = Duration::from_secs(10);

pub fn suite() -> Suite {
    Suite {
        name: "scale_transform",
        options: InstanceOptions::default,
        tests: vec![TestCase::new(
            "surface_scale_transform",
            surface_scale_transform,
        )],
    }
}

/// The monitor rule of the test output: 1920x1080@60 at 0x0 with `scale` and
/// `transform`.
fn set_monitor(t: &mut Test, scale: &str, transform: &str) -> TestResult {
    let result = t.config().push_list(
        "monitors",
        &[
            ("output", OUTPUT),
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", scale),
            ("transform", transform),
        ],
    );
    config_ok(t, "monitor rule", result)?;
    let result = t.config().apply();
    config_ok(t, "apply", result)
}

/// Asks the client for `report` until the reply contains `needle`; returns
/// the last reply.
fn wait_report_contains(t: &mut Test, client: &mut Client, needle: &str) -> String {
    let mut last = String::new();
    poll_until(SETTLE, || {
        last = command(client, "report").unwrap_or_default();
        if last.contains(needle) {
            return true;
        }
        t.request("version");
        false
    });
    last
}

/// Asks the client for `report` until the reply differs from `previous`.
fn wait_report_differs(t: &mut Test, client: &mut Client, previous: &str) -> String {
    let mut last = String::new();
    poll_until(SETTLE, || {
        last = command(client, "report").unwrap_or_default();
        if last != previous {
            return true;
        }
        t.request("version");
        false
    });
    last
}

/// Sends a command and requires the reply `ok`.
fn command_ok(t: &mut Test, client: &mut Client, line: &str) -> TestResult {
    let reply = command(client, line);
    require_eq!(t, reply.as_deref(), Some("ok"));
    Ok(())
}

/// Waits until the client's window is mapped (`true`) or gone (`false`).
fn wait_window(t: &mut Test, pid: i32, mapped: bool) -> bool {
    poll_until(SETTLE, || window_address(t, pid).is_some() == mapped)
}

fn surface_scale_transform(t: &mut Test) -> TestResult {
    let result = run(t);
    // Restore the output and remove the client, as the next test expects.
    let _ = set_monitor(t, "1", "0");
    t.kill_all_windows();
    result
}

fn run(t: &mut Test) -> TestResult {
    set_monitor(t, "1.5", "0")?;
    dispatch_ok(t, &format!("focusmonitor {OUTPUT}"))?;
    dispatch_ok(t, "workspace 260")?;

    let mut client = start_client(t, CLIENT, &[], true)?;
    let pid = client.pid();

    // A scale of 1.5 means buffer scale 2 and fractional scale 180/120.
    let report = command(&mut client, "report").unwrap_or_default();
    require_contains!(t, report, "root_scale=2");
    let report = command(&mut client, "report").unwrap_or_default();
    require_contains!(t, report, "root_fraction=180");
    let report = command(&mut client, "report").unwrap_or_default();
    require_contains!(t, report, "root_transform=0");

    // Rotating the output changes the preferred transform.
    set_monitor(t, "1.5", "1")?;
    let report = wait_report_contains(t, &mut client, "root_transform=1");
    require_contains!(t, report, "root_transform=1");

    let before_unmap = command(&mut client, "report").unwrap_or_default();
    require_contains!(t, before_unmap, "root_scale_count=");

    // Unmapping and mapping the surface again re-sends the preferred values.
    command_ok(t, &mut client, "unmap")?;
    command_ok(t, &mut client, "remap")?;
    let after_remap = wait_report_differs(t, &mut client, &before_unmap);
    check_contains!(t, after_remap, "root_scale=2");
    check_contains!(t, after_remap, "root_fraction=180");
    check_ne!(t, after_remap, before_unmap);

    // Destroying the toplevel role and creating it again on the same surface.
    for _ in 0..2 {
        command_ok(t, &mut client, "hide")?;
        require_eq!(t, wait_window(t, pid, false), true);
        command_ok(t, &mut client, "reopen")?;
        require_eq!(t, wait_window(t, pid, true), true);
    }

    // A subsurface gets the same values.
    command_ok(t, &mut client, "subsurface")?;
    let with_child = command(&mut client, "report").unwrap_or_default();
    check_contains!(t, with_child, "child_scale=2");
    check_contains!(t, with_child, "child_fraction=180");
    check_contains!(t, with_child, "child_transform=1");
    Ok(())
}
