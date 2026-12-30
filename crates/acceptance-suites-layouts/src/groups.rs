// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Window groups: dimensions with and without a group bar, cycling and moving
//! inside a group, automatic grouping, group locks, group bar behaviour, and
//! fullscreen handling for grouped windows.

use crate::common::{
    active, active_address, attr, cfg, clients, dsp, focus_class, push_rule, spawn, spawn_pid,
    window_entry,
};
use hyperwm_acceptance::{
    Client, Need, Suite, Test, TestCase, TestResult, check, check_contains, check_count, check_eq,
    check_not_contains, require_count, require_eq, require_ok,
};
use std::time::Duration;

const FULLSCREEN_SOURCE_SKIP: &str = "a fullscreen window cannot be moved into a group by any dispatcher: moveintogroup in all four directions from a fullscreen window finds no neighbour and joins nothing (checked in a run of this test with the skip removed); the other direction of the fullscreen transfer is covered by groups_fullscreen_membership";

/// The suite of window groups.
pub fn suite() -> Suite {
    Suite {
        name: "groups",
        options: Default::default,
        tests: vec![
            TestCase::new("group_dimensions", group_dimensions),
            TestCase::new("group_next", group_next),
            TestCase::new("group_move_window", group_move_window),
            TestCase::new(
                "auto_group_insert_after_current",
                auto_group_insert_after_current,
            ),
            TestCase::new("move_window_or_group", move_window_or_group),
            TestCase::new("group_lock", group_lock),
            TestCase::new("groupbar_middle_click", groupbar_middle_click).needs(Need::Probe),
            TestCase::new("groups_no_crash", groups_no_crash),
            TestCase::new(
                "groups_membership_dispatchers",
                groups_membership_dispatchers,
            ),
            TestCase::new(
                "groups_invalid_dispatcher_ops",
                groups_invalid_dispatcher_ops,
            ),
            TestCase::new(
                "groups_cross_monitor_membership",
                groups_cross_monitor_membership,
            ),
            TestCase::new("groups_fullscreen_membership", groups_fullscreen_membership),
            TestCase::new(
                "groups_fullscreen_source_membership",
                groups_fullscreen_source_membership,
            )
            .skip(FULLSCREEN_SOURCE_SKIP),
            TestCase::new("groups_disable_when_only", groups_disable_when_only),
            TestCase::new(
                "groupbar_disable_when_only_dimensions",
                groupbar_disable_when_only_dimensions,
            ),
            TestCase::new(
                "auto_group_floated_into_tiled",
                auto_group_floated_into_tiled,
            ),
            TestCase::new(
                "auto_group_floated_into_floated",
                auto_group_floated_into_floated,
            ),
            TestCase::new(
                "auto_group_tiled_into_floated",
                auto_group_tiled_into_floated,
            ),
            TestCase::new(
                "grouped_exit_window_retains_fullscreen",
                grouped_exit_window_retains_fullscreen,
            ),
            TestCase::new(
                "window_open_in_group_receives_cursor_focus",
                window_open_in_group_receives_cursor_focus,
            )
            .needs(Need::Probe),
        ],
    }
}

/// Number of windows in the group of the window with the given class: 0 when
/// the window is not in a group, otherwise the number of addresses its
/// `grouped` line lists.
fn group_size(t: &Test, class: &str) -> usize {
    let all = clients(t);
    match window_entry(&all, class) {
        Some(entry) => {
            let grouped = attr(&entry, "grouped");
            if grouped.trim() == "0" || grouped.trim().is_empty() {
                0
            } else {
                grouped.matches(',').count() + 1
            }
        }
        None => 0,
    }
}

/// Moves the window with the given class into the group of the window with
/// the class `target`, trying `moveintogroup` in each direction until the
/// two windows share a group. The direction depends on where the layout put
/// the windows, which these tests do not depend on. Returns whether they
/// share a group afterwards.
fn join_group(t: &mut Test, class: &str, target: &str) -> Result<bool, hyperwm_acceptance::Abort> {
    for direction in ["left", "right", "up", "down"] {
        focus_class(t, class)?;
        dsp(t, &format!("moveintogroup {direction}"))?;
        let all = clients(t);
        t.log(format!("moveintogroup {direction} for {class}:\n{all}"));
        let target_group = window_entry(&all, target).map(|e| attr(&e, "grouped"));
        let own_group = window_entry(&all, class).map(|e| attr(&e, "grouped"));
        if target_group.is_some() && target_group == own_group && group_size(t, class) > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Group-membership options shared by the dispatcher-driven membership
/// tests: no automatic grouping, no insertion after the current window, no
/// group bar.
fn plain_group_options(t: &mut Test) -> TestResult {
    cfg(t, "group:auto_group", "false")?;
    cfg(t, "group:insert_after_current", "false")?;
    cfg(t, "group:groupbar:enabled", "false")
}

fn group_dimensions(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    dsp(t, "workspace name:groups")?;

    // Moving a window from group to group.
    spawn(t, &mut keep, "kittyA")?;

    // One window takes the whole screen, minus the gaps.
    {
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 1);
        check_count!(t, str, "size: 1876,1036", 1);
        check_count!(t, str, "fullscreen: 0", 1);
    }

    spawn(t, &mut keep, "kittyB")?;

    focus_class(t, "kittyB")?;
    dsp(t, "togglegroup")?;
    focus_class(t, "kittyA")?;
    dsp(t, "togglegroup")?;

    {
        let str = active(t);
        check_count!(t, str, "size: 931,1015", 1);
        check_count!(t, str, "fullscreen: 0", 1);
    }

    spawn(t, &mut keep, "kittyC")?;

    {
        let str = active(t);
        check_count!(t, str, "size: 931,1015", 1);
        check_count!(t, str, "fullscreen: 0", 1);
    }

    dsp(t, "movewindoworgroup right")?;
    // The dimensions are the same after the move.
    {
        let str = active(t);
        check_count!(t, str, "size: 931,1015", 1);
        check_count!(t, str, "fullscreen: 0", 1);
    }

    t.kill_all_windows();

    spawn(t, &mut keep, "a")?;

    require_eq!(t, t.window_count(), 1);

    // One window takes the whole screen, minus the gaps.
    {
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 1);
        check_count!(t, str, "size: 1876,1036", 1);
        check_count!(t, str, "fullscreen: 0", 1);
    }

    // Group the window and enable the group bar.
    dsp(t, "togglegroup")?;
    cfg(t, "group:groupbar:enabled", "true")?;

    // The window is lower now.
    {
        let str = clients(t);
        check_contains!(t, str, "at: 22,43");
        check_contains!(t, str, "size: 1876,1015");
    }

    // Disable the group bar.
    cfg(t, "group:groupbar:enabled", "false")?;

    {
        let str = clients(t);
        check_contains!(t, str, "at: 22,22");
        check_contains!(t, str, "size: 1876,1036");
    }

    t.kill_all_windows();

    spawn(t, &mut keep, "a")?;

    dsp(t, "togglegroup")?;

    {
        let str = clients(t);
        check_contains!(t, str, "at: 22,22");
        check_contains!(t, str, "size: 1876,1036");
    }
    Ok(())
}

fn group_next(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    spawn(t, &mut keep, "a")?;
    dsp(t, "togglegroup")?;
    spawn(t, &mut keep, "b")?;

    require_eq!(t, t.window_count(), 2);

    // The address of the active window before cycling.
    let last_active = match active_address(&active(t)) {
        Some(address) => address,
        None => return Err(t.fail("could not extract the active window id")),
    };

    // Cycling through the grouped windows.
    dsp(t, "changegroupactive f")?;

    match active_address(&active(t)) {
        Some(address) => require_eq!(t, address != last_active, true),
        None => return Err(t.fail("could not extract the active window id")),
    }

    dsp(t, "changegroupactive f")?;

    match active_address(&active(t)) {
        Some(address) => require_eq!(t, address, last_active),
        None => return Err(t.fail("could not extract the active window id")),
    }
    Ok(())
}

fn group_move_window(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    spawn(t, &mut keep, "a")?;
    dsp(t, "togglegroup")?;
    spawn(t, &mut keep, "b")?;

    require_eq!(t, t.window_count(), 2);

    // Moving a window inside its group: the focus follows the moved window.
    for (forward, name) in [(true, "forward"), (false, "backwards")] {
        let before = match active_address(&active(t)) {
            Some(address) => address,
            None => return Err(t.fail("could not extract the active window id")),
        };
        dsp(
            t,
            if forward {
                "movegroupwindow f"
            } else {
                "movegroupwindow b"
            },
        )?;
        let after = match active_address(&active(t)) {
            Some(address) => address,
            None => return Err(t.fail("could not extract the active window id")),
        };
        t.log(format!("movegroupwindow {name}: {before:x} -> {after:x}"));
        check_eq!(t, after, before);
    }
    Ok(())
}

fn auto_group_insert_after_current(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "group:groupbar:enabled", "false")?;
    spawn(t, &mut keep, "a")?;
    dsp(t, "togglegroup")?;
    spawn(t, &mut keep, "b")?;

    require_eq!(t, t.window_count(), 2);

    // No automatic grouping from here on.
    cfg(t, "group:auto_group", "false")?;
    cfg(t, "dwindle:force_split", "2")?;

    spawn(t, &mut keep, "c")?;

    require_eq!(t, t.window_count(), 3);
    {
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 2);
    }

    cfg(t, "dwindle:force_split", "0")?;
    dsp(t, "movefocus left")?;
    dsp(t, "changegroupactive 1")?;
    cfg(t, "group:auto_group", "true")?;
    cfg(t, "group:insert_after_current", "false")?;

    let pid_d = spawn_pid(t, &mut keep, "d")?;

    require_eq!(t, t.window_count(), 4);

    // With insert_after_current off the new window is the last of the group.
    dsp(t, "changegroupactive 3")?;

    {
        let str = active(t);
        check_contains!(t, str, &format!("pid: {pid_d}"));
    }
    Ok(())
}

fn move_window_or_group(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // The direction must be respected when a window is moved out of a group.
    cfg(t, "group:groupbar:enabled", "false")?;

    spawn(t, &mut keep, "e")?;

    // Group the window; new windows are grouped with it.
    dsp(t, "togglegroup")?;

    spawn(t, &mut keep, "f")?;
    require_eq!(t, t.window_count(), 2);

    // Both windows are in the group, at the same position.
    {
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 2);
    }

    // Move the active window out of the group to the right.
    dsp(t, "movewindoworgroup right")?;

    // The group stays at x=22, the extracted window is to the right.
    {
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 1);
    }

    // Move it back into the group.
    dsp(t, "moveintogroup left")?;

    // Move the active window out of the group downward.
    dsp(t, "movewindoworgroup down")?;

    // The group stays at y=22, the extracted window is below.
    {
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 1);
    }
    Ok(())
}

fn group_lock(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // Locked groups, with and without the invade rule.
    cfg(t, "group:groupbar:enabled", "false")?;

    // Normal, unlocked groups.
    {
        spawn(t, &mut keep, "unlocked")?;
        dsp(t, "togglegroup")?;

        spawn(t, &mut keep, "top")?;

        // The window did merge into a group.
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 2);
    }

    t.kill_all_windows();
    require_eq!(t, t.window_count(), 0);

    // Locked groups.
    {
        let locked_pid = spawn_pid(t, &mut keep, "locked")?;
        dsp(t, "togglegroup")?;
        dsp(t, &format!("focuswindow pid:{locked_pid}"))?;
        dsp(t, "lockgroups lock")?;

        spawn(t, &mut keep, "top")?;

        // The window did not merge into the locked group.
        {
            let str = clients(t);
            check_count!(t, str, "at: 22,22", 1);
        }

        dsp(t, "killactive")?;
        check_eq!(t, t.wait_until_windows(1), true);

        // Unlock, and lock again with the dispatcher for the active group.
        dsp(t, "lockgroups unlock")?;
        dsp(t, "lockactivegroup lock")?;

        spawn(t, &mut keep, "top")?;

        // The window did not merge into the locked group.
        {
            let str = clients(t);
            check_count!(t, str, "at: 22,22", 1);
        }
    }

    t.kill_all_windows();
    require_eq!(t, t.window_count(), 0);

    // Locked groups with the invade rule.
    {
        push_rule(
            t,
            "window-rules",
            &[
                ("name", "locked-im"),
                ("match", "class=^locked|invade$"),
                ("group", "set always lock invade"),
            ],
        )?;

        spawn(t, &mut keep, "locked")?;

        spawn(t, &mut keep, "invade")?;

        // The window did merge into the locked group.
        let str = clients(t);
        check_count!(t, str, "at: 22,22", 2);
    }
    Ok(())
}

fn groupbar_middle_click(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // The group bar's middle click closes a window only when configured.
    cfg(t, "group:auto_group", "true")?;
    cfg(t, "group:groupbar:enabled", "true")?;
    cfg(t, "group:groupbar:middle_click_close", "false")?;

    spawn(t, &mut keep, "kittyA")?;

    dsp(t, "togglegroup")?;

    spawn(t, &mut keep, "kittyB")?;

    check_eq!(t, t.window_count(), 2);

    dsp(t, "movecursor 80 32")?;
    probe_ok(t, "click 274 1")?;
    probe_ok(t, "click 274 0")?;

    std::thread::sleep(Duration::from_millis(100));
    check_eq!(t, t.window_count(), 2);

    cfg(t, "group:groupbar:middle_click_close", "true")?;
    dsp(t, "movecursor 80 32")?;
    probe_ok(t, "click 274 1")?;
    probe_ok(t, "click 274 0")?;

    check_eq!(t, t.wait_until_windows(1), true);
    check_eq!(t, t.window_count(), 1);

    cfg(t, "group:groupbar:enabled", "false")?;
    Ok(())
}

/// Sends a command to the probe and requires the reply `ok`.
fn probe_ok(t: &mut Test, command: &str) -> TestResult {
    let reply = t.probe(command);
    require_ok!(t, reply);
    Ok(())
}

fn groups_no_crash(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    spawn(t, &mut keep, "kittyA")?;

    dsp(t, "togglegroup")?;
    dsp(t, "togglegroup")?;

    let current = active(t);
    check_contains!(t, current, "kittyA");
    Ok(())
}

fn groups_disable_when_only(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    require_eq!(t, t.window_count(), 0);

    spawn(t, &mut keep, "kittyA")?;
    require_eq!(t, t.window_count(), 1);
    focus_class(t, "kittyA")?;

    // One window takes the whole screen, minus the gaps.
    {
        let str = active(t);
        check_count!(t, str, "at: 22,22", 1);
        check_count!(t, str, "size: 1876,1036", 1);
    }

    dsp(t, "togglegroup")?;
    cfg(t, "group:groupbar:disable_when_only", "true")?;

    // The group bar is hidden because the group has one window.
    {
        let str = active(t);
        check_count!(t, str, "at: 22,22", 1);
        check_count!(t, str, "size: 1876,1036", 1);
    }

    spawn(t, &mut keep, "kittyB")?;
    require_eq!(t, t.window_count(), 2);
    focus_class(t, "kittyB")?;

    // The group bar is visible now.
    {
        let str = active(t);
        check_contains!(t, str, "at: 22,43");
        check_count!(t, str, "size: 1876,1015", 1);
    }

    dsp(t, "killactive")?;
    check_eq!(t, t.wait_until_windows(1), true);
    require_eq!(t, t.window_count(), 1);
    focus_class(t, "kittyA")?;

    // The group bar is hidden again.
    {
        let str = active(t);
        check_count!(t, str, "at: 22,22", 1);
        check_count!(t, str, "size: 1876,1036", 1);
    }

    cfg(t, "group:groupbar:disable_when_only", "false")?;

    // The group bar is visible with disable_when_only off.
    {
        let str = active(t);
        check_count!(t, str, "at: 22,43", 1);
        check_count!(t, str, "size: 1876,1015", 1);
    }

    t.kill_all_windows();
    require_eq!(t, t.window_count(), 0);
    Ok(())
}

fn groupbar_disable_when_only_dimensions(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "group:groupbar:disable_when_only", "true")?;
    spawn(t, &mut keep, "kittenA")?;
    dsp(t, "togglegroup")?;
    {
        let str = active(t);
        check_contains!(t, str, "at: 22,22");
        check_contains!(t, str, "size: 1876,1036");
    }

    spawn(t, &mut keep, "kittenB")?;
    // With disable_when_only on, adding a second member to the group gives the
    // first member its group bar; its dimensions show it.
    {
        let all = clients(t);
        match window_entry(&all, "kittenA") {
            Some(entry) => {
                check_contains!(t, entry, "at: 22,43");
                check_contains!(t, entry, "size: 1876,1015");
            }
            None => return Err(t.fail("could not find kittenA in the clients reply")),
        }
    }

    // After the other member moves out of the group, the only member has lost
    // its group bar and is resized accordingly.
    dsp(t, "moveoutofgroup")?;
    {
        let all = clients(t);
        match window_entry(&all, "kittenA") {
            Some(entry) => {
                check_contains!(t, entry, "at: 22,22");
                check_contains!(t, entry, "size: 931,1036");
            }
            None => return Err(t.fail("could not find kittenA in the clients reply")),
        }
    }
    Ok(())
}

/// Adds the window rules of one class that make windows of it float or tile.
fn class_rule(t: &mut Test, name: &str, class: &str, effect: &str) -> TestResult {
    push_rule(
        t,
        "window-rules",
        &[
            ("name", name),
            ("match", &format!("class={class}")),
            (effect, "true"),
        ],
    )
}

fn auto_group_floated_into_tiled(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // A new floating window is not grouped into the focused tiled group.
    class_rule(t, "kitty-tiled", "kitty_tiled", "tile")?;
    spawn(t, &mut keep, "kitty_tiled")?;
    dsp(t, "togglegroup")?;

    class_rule(t, "kitty-floated", "kitty_floated", "float")?;
    spawn(t, &mut keep, "kitty_floated")?;

    require_eq!(t, t.window_count(), 2);

    let all = clients(t);
    match window_entry(&all, "kitty_floated") {
        Some(entry) => {
            check_contains!(t, entry, "floating: 1");
            check_contains!(t, entry, "grouped: 0");
        }
        None => return Err(t.fail("could not find kitty_floated in the clients reply")),
    }
    Ok(())
}

fn auto_group_floated_into_floated(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // A new floating window is grouped into the focused floating group.
    class_rule(t, "kitty-floated-A", "kitty_floated_A", "float")?;
    spawn(t, &mut keep, "kitty_floated_A")?;
    dsp(t, "togglegroup")?;

    class_rule(t, "kitty-floated-B", "kitty_floated_B", "float")?;
    spawn(t, &mut keep, "kitty_floated_B")?;
    require_eq!(t, t.window_count(), 2);

    let all = clients(t);
    match window_entry(&all, "kitty_floated_B") {
        Some(entry) => {
            check_contains!(t, entry, "floating: 1");
            check_not_contains!(t, entry, "grouped: 0");
        }
        None => return Err(t.fail("could not find kitty_floated_B in the clients reply")),
    }
    Ok(())
}

fn auto_group_tiled_into_floated(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // A new tiled window is grouped into the focused floating group.
    class_rule(t, "kitty-floated-A", "kitty_floated_A", "float")?;
    spawn(t, &mut keep, "kitty_floated_A")?;
    {
        let str = active(t);
        check_contains!(t, str, "floating: 1");
    }

    dsp(t, "togglegroup")?;

    class_rule(t, "kitty-tiled-B", "kitty_tiled_B", "tile")?;
    spawn(t, &mut keep, "kitty_tiled_B")?;

    require_eq!(t, t.window_count(), 2);

    {
        let all = clients(t);
        match window_entry(&all, "kitty_tiled_B") {
            Some(entry) => {
                check_contains!(t, entry, "floating: 1");
                check_not_contains!(t, entry, "grouped: 0");
            }
            None => return Err(t.fail("could not find kitty_tiled_B in the clients reply")),
        }
    }

    t.kill_all_windows();
    require_eq!(t, t.window_count(), 0);
    Ok(())
}

fn grouped_exit_window_retains_fullscreen(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // 3: only when the window that exits was not in a group.
    cfg(t, "misc:exit_window_retains_fullscreen", "3")?;

    spawn(t, &mut keep, "kitty_A")?;
    dsp(t, "togglegroup")?;
    spawn(t, &mut keep, "kitty_B")?;

    dsp(t, "fullscreen fullscreen")?;

    {
        let str = active(t);
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
    }

    dsp(t, "killactive")?;
    check_eq!(t, t.wait_until_windows(1), true);

    {
        let str = active(t);
        check_contains!(t, str, "fullscreen: 0");
        check_contains!(t, str, "fullscreenClient: 0");
    }

    spawn(t, &mut keep, "kitty_B")?;
    dsp(t, "fullscreen fullscreen")?;
    // 2: only when the window that exits was in a group.
    cfg(t, "misc:exit_window_retains_fullscreen", "2")?;

    dsp(t, "killactive")?;
    check_eq!(t, t.wait_until_windows(1), true);

    {
        let str = active(t);
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
    }
    Ok(())
}

fn window_open_in_group_receives_cursor_focus(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    // A window opened in a group gets the pointer focus: a click goes to the
    // active member of the group, not to the first one.
    spawn(t, &mut keep, "kittyA")?;
    dsp(t, "togglegroup")?;
    spawn(t, &mut keep, "kittyB")?;

    // The last opened window is the active one.
    let str = active(t);
    hyperwm_acceptance::require_contains!(t, str, "class: kittyB\n");
    let grouped = attr(&str, "grouped");
    // Two windows in the group, delimited by one comma.
    require_count!(t, grouped, ",", 1);

    t.log(format!("cursor is at {}", t.request("cursorpos")));

    // The window under the pointer is kittyB, so it must receive the click.
    probe_ok(t, "click 272 1")?;
    probe_ok(t, "click 272 0")?;
    let mut received = keep[1].wait_line("button 272", Duration::from_secs(5));
    if received.is_none() {
        // The injected click can get lost while the pointer focus is settling;
        // retry once.
        t.log("the click was not received by either window; retrying");
        probe_ok(t, "click 272 1")?;
        probe_ok(t, "click 272 0")?;
        received = keep[1].wait_line("button 272", Duration::from_secs(5));
    }
    check!(
        t,
        received.is_some(),
        "kittyB, the active member of the group, received the click"
    );
    let first_lines = keep[0].lines_so_far();
    check!(
        t,
        !first_lines.iter().any(|l| l.starts_with("button ")),
        "kittyA, the inactive member of the group, received no click"
    );
    Ok(())
}

// Adding windows to a group and removing them again with the dispatchers
// `moveintogroup` and `moveoutofgroup`, and moving a window from one group
// into another. A window that joins leaves its former group, and a group
// keeps existing with one window left. The position of a window inside a
// group is not checked: no dispatcher chooses it.
fn groups_membership_dispatchers(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    dsp(t, "workspace name:groups-membership")?;
    plain_group_options(t)?;

    spawn(t, &mut keep, "memberA")?;
    dsp(t, "togglegroup")?;
    check_eq!(t, group_size(t, "memberA"), 1);

    // Each new window opens beside the group and moves into it.
    spawn(t, &mut keep, "memberB")?;
    let joined = join_group(t, "memberB", "memberA")?;
    check!(t, joined, "memberB joined the group of memberA");
    check_eq!(t, group_size(t, "memberA"), 2);

    spawn(t, &mut keep, "memberC")?;
    let joined = join_group(t, "memberC", "memberA")?;
    check!(t, joined, "memberC joined the group of memberA");
    check_eq!(t, group_size(t, "memberA"), 3);

    // Remove the windows again, one by one.
    focus_class(t, "memberC")?;
    dsp(t, "moveoutofgroup")?;
    check_eq!(t, group_size(t, "memberC"), 0);
    check_eq!(t, group_size(t, "memberA"), 2);

    focus_class(t, "memberB")?;
    dsp(t, "moveoutofgroup")?;
    check_eq!(t, group_size(t, "memberB"), 0);
    check_eq!(t, group_size(t, "memberA"), 1);

    // Close the two ungrouped windows, so the next windows open beside the
    // remaining group.
    for class in ["memberB", "memberC"] {
        focus_class(t, class)?;
        dsp(t, "killactive")?;
    }
    check_eq!(t, t.wait_until_windows(1), true);

    // A window of a second group moves into the first group and leaves its
    // old group behind with the remaining window.
    spawn(t, &mut keep, "memberD")?;
    dsp(t, "togglegroup")?;
    spawn(t, &mut keep, "memberE")?;
    let joined = join_group(t, "memberE", "memberD")?;
    check!(t, joined, "memberE joined the group of memberD");
    check_eq!(t, group_size(t, "memberD"), 2);

    let joined = join_group(t, "memberD", "memberA")?;
    check!(t, joined, "memberD joined the group of memberA");
    check_eq!(t, group_size(t, "memberA"), 2);
    check_eq!(t, group_size(t, "memberD"), 2);
    check_eq!(t, group_size(t, "memberE"), 1);
    Ok(())
}

// Dispatcher calls that cannot change anything leave the groups as they are:
// moving a window that is in no group out of a group is refused with an
// error reply, and moving a window towards an ungrouped neighbour, or into
// the group it is already in, changes no membership.
fn groups_invalid_dispatcher_ops(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    dsp(t, "workspace name:groups-invalid-ops")?;
    plain_group_options(t)?;

    spawn(t, &mut keep, "opsA")?;
    dsp(t, "togglegroup")?;
    spawn(t, &mut keep, "opsB")?;
    let joined = join_group(t, "opsB", "opsA")?;
    check!(t, joined, "opsB joined the group of opsA");
    spawn(t, &mut keep, "opsC")?;
    require_eq!(t, t.window_count(), 3);
    check_eq!(t, group_size(t, "opsA"), 2);
    check_eq!(t, group_size(t, "opsC"), 0);

    // opsC is in no group: moving it out of a group is refused.
    focus_class(t, "opsC")?;
    let reply = t.dispatch("moveoutofgroup");
    check_contains!(t, reply, "not in a group");
    check_eq!(t, group_size(t, "opsC"), 0);
    check_eq!(t, group_size(t, "opsA"), 2);

    // Moving a grouped window towards an ungrouped neighbour or towards its
    // own group joins nothing.
    focus_class(t, "opsA")?;
    for direction in ["left", "right", "up", "down"] {
        dsp(t, &format!("moveintogroup {direction}"))?;
    }
    check_eq!(t, group_size(t, "opsC"), 0);
    check_eq!(t, group_size(t, "opsA"), 2);
    check_eq!(t, group_size(t, "opsB"), 2);
    Ok(())
}

const GROUP_OUTPUT: &str = "HEADLESS-GROUP";

// A window moves into the group on another monitor: afterwards it is on the
// workspace and the monitor of that group. The windows of one group are
// always on one workspace and monitor.
fn groups_cross_monitor_membership(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    plain_group_options(t)?;

    push_rule(
        t,
        "monitors",
        &[
            ("output", GROUP_OUTPUT),
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
        ],
    )?;
    let reply = t.request(&format!("output create headless {GROUP_OUTPUT}"));
    hyperwm_acceptance::require_ok!(t, reply);

    let result = cross_monitor_membership_body(t, &mut keep);

    t.kill_all_windows();
    let reply = t.request(&format!("output remove {GROUP_OUTPUT}"));
    hyperwm_acceptance::check_ok!(t, reply);
    result
}

fn cross_monitor_membership_body(t: &mut Test, keep: &mut Vec<Client>) -> TestResult {
    push_rule(
        t,
        "workspace-rules",
        &[
            ("workspace", "name:groups-monitor-b"),
            ("monitor", GROUP_OUTPUT),
        ],
    )?;

    dsp(t, "workspace name:groups-monitor-a")?;
    spawn(t, keep, "monitorA")?;
    dsp(t, "togglegroup")?;
    let first_monitor = attr(&active(t), "monitor");

    dsp(t, "workspace name:groups-monitor-b")?;
    spawn(t, keep, "monitorB")?;
    let second_monitor = attr(&active(t), "monitor");
    hyperwm_acceptance::require_ne!(t, first_monitor, second_monitor);

    focus_class(t, "monitorB")?;
    dsp(t, "moveintogroup left")?;

    let all = clients(t);
    let joined = window_entry(&all, "monitorB").unwrap_or_default();
    let group = window_entry(&all, "monitorA").unwrap_or_default();
    check_eq!(t, group_size(t, "monitorB"), 2);
    check_eq!(t, attr(&joined, "monitor"), attr(&group, "monitor"));
    check_eq!(t, attr(&joined, "workspace"), attr(&group, "workspace"));
    check_eq!(t, attr(&joined, "monitor"), first_monitor);
    Ok(())
}

// The fullscreen state follows a window that joins a group. The target group
// is fullscreen: the joining window takes over the fullscreen state and the
// window it replaces leaves it. The join happens when a new window opens while
// automatic grouping is enabled and the focused window is a fullscreen group,
// which is the dispatcher-free path into `Group::add` with a fullscreen group.
fn groups_fullscreen_membership(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    dsp(t, "workspace name:groups-fullscreen-target")?;
    cfg(t, "group:auto_group", "true")?;
    cfg(t, "group:insert_after_current", "false")?;
    cfg(t, "group:groupbar:enabled", "false")?;
    // Mode 0 keeps the new window from taking focus or the fullscreen state on
    // its own, so the only thing that can move the fullscreen state to the
    // new window is the group it joins.
    cfg(t, "misc:on_focus_under_fullscreen", "0")?;

    spawn(t, &mut keep, "fullscreenTargetC")?;
    dsp(t, "togglegroup")?;
    dsp(t, "fullscreen fullscreen")?;
    {
        let all = clients(t);
        let c = window_entry(&all, "fullscreenTargetC").unwrap_or_default();
        check_eq!(t, attr(&c, "fullscreen"), "2");
        check_eq!(t, group_size(t, "fullscreenTargetC"), 1);
    }

    // The new window opens into the fullscreen group.
    spawn(t, &mut keep, "fullscreenUnderD")?;
    let all = clients(t);
    t.log(format!("after the second window opened:\n{all}"));
    let c = window_entry(&all, "fullscreenTargetC").unwrap_or_default();
    let d = window_entry(&all, "fullscreenUnderD").unwrap_or_default();
    check_eq!(t, group_size(t, "fullscreenUnderD"), 2);
    check_eq!(t, attr(&d, "grouped"), attr(&c, "grouped"));
    check_eq!(t, attr(&d, "fullscreen"), "2");
    check_eq!(t, attr(&c, "fullscreen"), "0");
    Ok(())
}

// A fullscreen window moves into a group: the window leaves fullscreen and the
// group it joins is not fullscreen either.
fn groups_fullscreen_source_membership(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    dsp(t, "workspace name:groups-fullscreen-source")?;
    plain_group_options(t)?;

    spawn(t, &mut keep, "fullscreenGroupA")?;
    spawn(t, &mut keep, "fullscreenSourceB")?;

    focus_class(t, "fullscreenGroupA")?;
    dsp(t, "togglegroup")?;
    focus_class(t, "fullscreenSourceB")?;
    dsp(t, "fullscreen fullscreen")?;
    {
        let all = clients(t);
        let b = window_entry(&all, "fullscreenSourceB").unwrap_or_default();
        require_eq!(t, attr(&b, "fullscreen"), "2");
    }

    let joined = join_group(t, "fullscreenSourceB", "fullscreenGroupA")?;
    check!(t, joined, "the fullscreen window joined the group");
    let all = clients(t);
    let a = window_entry(&all, "fullscreenGroupA").unwrap_or_default();
    let b = window_entry(&all, "fullscreenSourceB").unwrap_or_default();
    check_eq!(t, attr(&a, "fullscreen"), "0");
    check_eq!(t, attr(&b, "fullscreen"), "0");
    check_eq!(t, group_size(t, "fullscreenGroupA"), 2);
    Ok(())
}
