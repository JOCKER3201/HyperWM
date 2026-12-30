// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The dispatcher `moveintoorcreategroup`: it moves a window into the group
//! in a direction, making the window there a group first when it is none.

use crate::common::{active, attr, cfg, clients, dsp, focus_class, push_rule, spawn, window_entry};
use hyperwm_acceptance::{
    Client, Suite, Test, TestCase, TestResult, check_contains, check_eq, require_eq, require_ne,
};

/// The suite of `moveintoorcreategroup`.
pub fn suite() -> Suite {
    Suite {
        name: "move_into_or_create_group",
        options: Default::default,
        tests: vec![
            TestCase::new("move_into_or_create_group", move_into_or_create_group),
            TestCase::new("cross_monitor_group_join", cross_monitor_group_join),
        ],
    }
}

/// Whether the window of a class is a member of a group of at least two
/// windows (its `grouped` line lists the addresses of the members).
fn in_group_of_many(t: &Test, class: &str) -> bool {
    let all = clients(t);
    match window_entry(&all, class) {
        Some(entry) => attr(&entry, "grouped").contains(','),
        None => false,
    }
}

fn move_into_or_create_group(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    dsp(t, "workspace name:moveintoorcreategroup")?;

    cfg(t, "group:auto_group", "false")?;

    spawn(t, &mut keep, "kitty_A")?;
    spawn(t, &mut keep, "kitty_B")?;

    require_eq!(t, t.window_count(), 2);

    {
        let str = clients(t);
        check_contains!(t, str, "grouped: 0");
    }

    focus_class(t, "kitty_A")?;

    // Move kitty_A into a group with kitty_B, which creates the group.
    dsp(t, "moveintoorcreategroup right")?;

    {
        let str = clients(t);
        check_contains!(t, str, "grouped:");
    }
    check_eq!(t, in_group_of_many(t, "kitty_A"), true);
    check_eq!(t, in_group_of_many(t, "kitty_B"), true);

    // The moved window is the active one.
    {
        let str = active(t);
        check_contains!(t, str, "kitty_A");
    }

    t.kill_all_windows();
    require_eq!(t, t.window_count(), 0);

    // Moving into an existing group.
    spawn(t, &mut keep, "kitty_C")?;
    spawn(t, &mut keep, "kitty_D")?;
    spawn(t, &mut keep, "kitty_E")?;

    require_eq!(t, t.window_count(), 3);

    focus_class(t, "kitty_D")?;
    dsp(t, "togglegroup")?;

    focus_class(t, "kitty_E")?;

    // Move kitty_E into the existing group with kitty_D.
    dsp(t, "moveintoorcreategroup left")?;

    {
        let str = clients(t);
        check_contains!(t, str, "grouped:");
    }
    // In the dwindle layout the window to the left of kitty_E is kitty_C (the
    // left half of the screen), so the group is made there.
    check_eq!(t, in_group_of_many(t, "kitty_E"), true);

    // The moved window is the active one.
    {
        let str = active(t);
        check_contains!(t, str, "kitty_E");
    }
    Ok(())
}

const DEST_OUTPUT: &str = "CROSSGROUP-TEST";

// Moving a window from a group on one monitor into a group on another monitor
// must leave the monitor of the moved window set to the destination.
fn cross_monitor_group_join(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();

    // The windows are merged by hand: no grouping on spawn, for predictability.
    cfg(t, "group:auto_group", "false")?;

    // A destination monitor to the right of the default one, and the
    // destination workspace pinned to it.
    push_rule(
        t,
        "monitors",
        &[
            ("output", DEST_OUTPUT),
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
        ],
    )?;
    let reply = t.request(&format!("output create headless {DEST_OUTPUT}"));
    hyperwm_acceptance::require_ok!(t, reply);

    let result = cross_monitor_body(t, &mut keep);

    t.kill_all_windows();
    let reply = t.request(&format!("output remove {DEST_OUTPUT}"));
    hyperwm_acceptance::check_ok!(t, reply);
    result
}

fn cross_monitor_body(t: &mut Test, keep: &mut Vec<Client>) -> TestResult {
    push_rule(
        t,
        "workspace-rules",
        &[
            ("workspace", "name:groupcross-dst"),
            ("monitor", DEST_OUTPUT),
        ],
    )?;

    // Source group: two windows on the default monitor, merged into one group.
    dsp(t, "workspace name:groupcross-src")?;
    spawn(t, keep, "groupcross_srcA")?;
    spawn(t, keep, "groupcross_srcB")?;
    focus_class(t, "groupcross_srcB")?;
    dsp(t, "moveintoorcreategroup left")?;
    let src_monitor = attr(&active(t), "monitor");

    // Destination group: two windows on the new monitor, merged into one group.
    dsp(t, "workspace name:groupcross-dst")?;
    spawn(t, keep, "groupcross_dstA")?;
    spawn(t, keep, "groupcross_dstB")?;
    focus_class(t, "groupcross_dstB")?;
    dsp(t, "moveintoorcreategroup right")?;
    let dst_monitor = attr(&active(t), "monitor");

    // Sanity check: the two groups really are on different monitors.
    require_ne!(t, src_monitor, dst_monitor);

    // Move srcA out of the source group to the right, into the destination
    // group on the other monitor.
    focus_class(t, "groupcross_srcA")?;
    dsp(t, "moveintoorcreategroup right")?;

    let current = active(t);
    // The moved window becomes the active one ...
    check_contains!(t, current, "class: groupcross_srcA");
    // ... and it now lives on the destination monitor.
    check_eq!(t, attr(&current, "monitor"), dst_monitor);
    Ok(())
}
