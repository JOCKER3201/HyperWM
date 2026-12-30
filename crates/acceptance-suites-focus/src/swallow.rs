// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Window swallowing: a window opened by a process that descends from the
//! process of another window replaces that window while it exists, when the
//! other window's class matches `misc:swallow_regex`. Covers plain swallowing,
//! chains, windows in groups, fullscreen state handed over with the slot,
//! layout-managed fullscreen and locked groups.
//!
//! The parent window is a `hyperwm-test-window-tree`, a test window that can
//! start child windows as child processes of its own and be told what to do
//! through its standard input, also for the children (`to <index> ...`).

use std::time::Duration;

use hyperwm_acceptance::{
    Abort, Need, Suite, Test, TestCase, TestResult, check_contains, require, require_contains,
    require_eq, subtest,
};

use crate::support::{Keep, count, dsp, probe, set_options, window_address};

/// The test window that can start child windows.
const TREE: &str = "hyperwm-test-window-tree";

/// The suite of the swallow test.
pub fn suite() -> Suite {
    Suite {
        name: "swallow",
        options: Default::default,
        tests: vec![
            TestCase::new("swallow", swallow)
                .needs(Need::Probe)
                .timeout(Duration::from_secs(240)),
        ],
    }
}

/// Starts a tree window with the given class and waits until the compositor
/// lists it.
fn spawn_tree(t: &mut Test, keep: &mut Keep, class: &str) -> Result<usize, Abort> {
    let mut client = match t.spawn_client(TREE, &["--class", class]) {
        Ok(client) => client,
        Err(e) => return Err(t.fail(format!("cannot start {TREE}: {e}"))),
    };
    let ready = client.wait_line("ready", Duration::from_secs(10));
    require!(t, ready.is_some(), "{TREE} --class {class} reports ready");
    wait_listed(t, class)?;
    keep.adopt(client);
    Ok(keep_index(keep))
}

/// The index of the client kept last.
fn keep_index(keep: &Keep) -> usize {
    keep.len() - 1
}

/// Waits until a window with the class shows up in `clients`.
fn wait_listed(t: &mut Test, class: &str) -> TestResult {
    let needle = format!("\tclass: {class}\n");
    let listed = t.wait_for(Duration::from_secs(5), || {
        t.request("clients").contains(&needle)
    });
    require!(t, listed, "a window with class {class} is listed");
    Ok(())
}

/// Opens a swallower: the window with `class` is started by the process at
/// the end of `route` (a path of child indices, starting at the tree window
/// number `parent`), so that its process descends from that window's process.
fn spawn_swallower(
    t: &mut Test,
    keep: &mut Keep,
    parent: usize,
    route: &[usize],
    class: &str,
) -> TestResult {
    let mut line = String::new();
    for index in route {
        line.push_str(&format!("to {index} "));
    }
    line.push_str(&format!("spawn --class {class}"));
    let sent = keep.send(parent, &line);
    require!(t, sent, "the command is sent to the parent window");
    wait_listed(t, class)?;
    settle(t);
    Ok(())
}

/// Gives the compositor time to finish the swallow after the window mapped.
fn settle(t: &mut Test) {
    t.sync(2);
    std::thread::sleep(Duration::from_millis(100));
}

/// How many listed windows swallow another one.
fn swallowing_count(t: &Test) -> i64 {
    let not_swallowing = count(&t.request("clients"), "swallowing: 0\n") as i64;
    t.window_count() as i64 - not_swallowing
}

/// The address of the focused window.
fn active_id(t: &mut Test) -> Result<String, Abort> {
    match window_address(&t.request("activewindow")) {
        Some(id) => Ok(id),
        None => Err(t.fail("could not get the focused window's address")),
    }
}

/// Kills a window's process through the compositor.
fn kill_class(t: &mut Test, class: &str) -> TestResult {
    dsp(t, &format!("killwindow class:{class}"))
}

/// Kills every window and waits until none is left.
fn kill_all(t: &mut Test, keep: &mut Keep) -> TestResult {
    keep.clear();
    let _ = t.kill_all_windows();
    let gone = t.wait_until_windows(0);
    require_eq!(t, gone, true);
    Ok(())
}

fn swallow(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    // Test on the workspace `swallow`.
    dsp(t, "workspace name:swallow")?;
    let windows = t.window_count();
    require_eq!(t, windows, 0);

    set_options(
        t,
        &[
            ("misc:enable_swallow", "true"),
            ("misc:swallow_regex", "^(swallow_swallowee)$"),
        ],
    )?;

    subtest!(t, "swallowing and releasing", plain(t, &mut keep));
    subtest!(t, "chained swallowing", chain(t, &mut keep));
    subtest!(t, "swallowing in a group", grouped(t, &mut keep));
    subtest!(
        t,
        "revealed target destroyed in a group",
        target_first(t, &mut keep)
    );
    subtest!(
        t,
        "layout-managed fullscreen",
        layout_fullscreen(t, &mut keep)
    );
    subtest!(t, "locked group", locked_group(t, &mut keep));
    Ok(())
}

/// A window swallows its parent, the parent is released and swallowed again.
fn plain(t: &mut Test, keep: &mut Keep) -> TestResult {
    // The initial window that will be swallowed.
    let parent = spawn_tree(t, keep, "swallow_swallowee")?;

    let windows = t.window_count();
    require_eq!(t, windows, 1);
    let swallowing = swallowing_count(t);
    require_eq!(t, swallowing, 0);

    let swallowee_id = active_id(t)?;
    t.log(format!("swallowee id: {swallowee_id}"));

    // A child process that swallows the initial window.
    spawn_swallower(t, keep, parent, &[], "swallow_swallower")?;

    {
        // The initial window is swallowed.
        let clients = t.request("clients");
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 1);
        let swallowed = count(&clients, &format!("swallowing: {swallowee_id}\n"));
        require_eq!(t, swallowed, 1);

        let workspaces = t.request("workspaces");
        require_contains!(t, workspaces, "windows: 1\n");
    }

    // Un-swallow the initial window.
    dsp(t, "toggleswallow")?;

    {
        let clients = t.request("clients");
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 1);
        let swallowed = count(&clients, &format!("swallowing: {swallowee_id}\n"));
        require_eq!(t, swallowed, 1);

        let workspaces = t.request("workspaces");
        require_contains!(t, workspaces, "windows: 2\n");
    }

    // Another window of the swallower's process (the same process id, a class
    // that does not match the regex).
    let sent = keep.send(parent, "to 1 window --class swallow_swallower");
    require!(t, sent, "the command is sent to the parent window");
    let second = t.wait_for(Duration::from_secs(5), || t.window_count() == 3);
    require!(t, second, "the second window of the swallower appears");
    settle(t);

    {
        // The initial window has not been swallowed again.
        let clients = t.request("clients");
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 2);
        let swallowed = count(&clients, &format!("swallowing: {swallowee_id}\n"));
        require_eq!(t, swallowed, 1);

        let workspaces = t.request("workspaces");
        require_contains!(t, workspaces, "windows: 3\n");
    }

    // Swallow the initial window again.
    dsp(t, "focuswindow class:swallow_swallowee")?;
    let active = t.request("activewindow");
    require_contains!(t, active, "class: swallow_swallowee");
    dsp(t, "toggleswallow")?;
    let active = t.request("activewindow");
    require_contains!(t, active, "class: swallow_swallower");

    {
        let clients = t.request("clients");
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 2);
        let swallowed = count(&clients, &format!("swallowing: {swallowee_id}\n"));
        require_eq!(t, swallowed, 1);

        let workspaces = t.request("workspaces");
        require_contains!(t, workspaces, "windows: 2\n");
    }

    kill_all(t, keep)
}

/// A chain of swallowers: closing the last window reveals the one before it.
fn chain(t: &mut Test, keep: &mut Keep) -> TestResult {
    set_options(
        t,
        &[(
            "misc:swallow_regex",
            "^(swallow_swallowee|swallow_chain_middle|swallow_chain_removed_middle)$",
        )],
    )?;

    let first = spawn_tree(t, keep, "swallow_swallowee")?;
    let first_id = active_id(t)?;

    spawn_swallower(t, keep, first, &[], "swallow_chain_middle")?;
    let middle_id = active_id(t)?;

    spawn_swallower(t, keep, first, &[1], "swallow_chain_last")?;
    {
        let clients = t.request("clients");
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 1);
        let first_swallowed = count(&clients, &format!("swallowing: {first_id}\n"));
        require_eq!(t, first_swallowed, 1);
        let middle_swallowed = count(&clients, &format!("swallowing: {middle_id}\n"));
        require_eq!(t, middle_swallowed, 1);
        let active = t.request("activewindow");
        require_contains!(t, active, "class: swallow_chain_last");
        let workspaces = t.request("workspaces");
        require_contains!(t, workspaces, "windows: 1\n");
    }

    kill_class(t, "swallow_chain_last")?;
    let two = t.wait_until_windows(2);
    require_eq!(t, two, true);
    {
        let clients = t.request("clients");
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 1);
        let first_swallowed = count(&clients, &format!("swallowing: {first_id}\n"));
        require_eq!(t, first_swallowed, 1);
        let active = t.request("activewindow");
        require_contains!(t, active, "class: swallow_chain_middle");
        let workspaces = t.request("workspaces");
        require_contains!(t, workspaces, "windows: 1\n");
    }

    kill_class(t, "swallow_chain_middle")?;
    let one = t.wait_until_windows(1);
    require_eq!(t, one, true);
    let clients = t.request("clients");
    let unswallowed = count(&clients, "swallowing: 0\n");
    require_eq!(t, unswallowed, 1);
    let active = t.request("activewindow");
    require_contains!(t, active, "class: swallow_swallowee");
    let workspaces = t.request("workspaces");
    require_contains!(t, workspaces, "windows: 1\n");

    kill_all(t, keep)?;

    // Removing a window from the middle of a chain.
    let first = spawn_tree(t, keep, "swallow_swallowee")?;
    spawn_swallower(t, keep, first, &[], "swallow_chain_removed_middle")?;
    spawn_swallower(t, keep, first, &[1], "swallow_chain_removed_last")?;
    kill_class(t, "swallow_chain_removed_middle")?;
    let two = t.wait_until_windows(2);
    require_eq!(t, two, true);
    let clients = t.request("clients");
    let unswallowed = count(&clients, "swallowing: 0\n");
    require_eq!(t, unswallowed, 2);
    let active = t.request("activewindow");
    require_contains!(t, active, "class: swallow_chain_removed_last");
    let workspaces = t.request("workspaces");
    require_contains!(t, workspaces, "windows: 2\n");

    kill_all(t, keep)?;
    set_options(t, &[("misc:swallow_regex", "^(swallow_swallowee)$")])
}

/// Swallowing inside a group: the swallower takes the group slot, fullscreen
/// state follows the slot and each endpoint keeps its own client mode.
fn grouped(t: &mut Test, keep: &mut Keep) -> TestResult {
    set_options(t, &[("group:auto_group", "true")])?;

    let parent = spawn_tree(t, keep, "swallow_swallowee")?;
    let swallowee_id = active_id(t)?;
    dsp(t, "togglegroup")?;
    keep.window(t, "swallow_group_peer")?;
    dsp(t, "focuswindow class:swallow_swallowee")?;

    {
        let clients = t.request("clients");
        let ungrouped = count(&clients, "grouped: 0\n");
        require_eq!(t, ungrouped, 0);
    }

    spawn_swallower(t, keep, parent, &[], "swallow_grouped_swallower")?;

    {
        let clients = t.request("clients");
        let ungrouped = count(&clients, "grouped: 0\n");
        require_eq!(t, ungrouped, 1);
        let swallowed = count(&clients, &format!("swallowing: {swallowee_id}\n"));
        require_eq!(t, swallowed, 1);
    }

    // Only internal fullscreen follows the group slot; each endpoint keeps its
    // own client mode.
    dsp(t, "fullscreenstate 2 1 set layout_aware=false")?;
    let active = t.request("activewindow");
    require_contains!(t, active, "fullscreen: 2");
    require_contains!(t, active, "fullscreenClient: 1");

    dsp(t, "toggleswallow")?;
    {
        let active = t.request("activewindow");
        require_contains!(t, active, "class: swallow_swallowee");
        require_contains!(t, active, "fullscreen: 2");
        require_contains!(t, active, "fullscreenClient: 0");
    }
    let clients = t.request("clients");
    let swallowed = count(&clients, &format!("swallowing: {swallowee_id}\n"));
    require_eq!(t, swallowed, 1);
    let client_fullscreen = count(&clients, "fullscreenClient: 1\n");
    require_eq!(t, client_fullscreen, 1);

    dsp(t, "toggleswallow")?;
    {
        let active = t.request("activewindow");
        require_contains!(t, active, "class: swallow_grouped_swallower");
        require_contains!(t, active, "fullscreen: 2");
        require_contains!(t, active, "fullscreenClient: 1");
    }

    // Internal-only slot transfers preserve the endpoint's client maximize
    // restoration state.
    dsp(t, "fullscreenstate 1 1 set layout_aware=false")?;
    dsp(t, "fullscreenstate 2 2 set layout_aware=false")?;
    dsp(t, "toggleswallow")?;
    dsp(t, "toggleswallow")?;

    // A transfer must not carry an old echo suppression into a later genuine
    // client request.
    probe(t, "expect_no_maximize_echo")?;

    dsp(t, "fullscreenstate 2 2 set layout_aware=false")?;
    dsp(t, "fullscreenstate 0 0 set layout_aware=false")?;
    {
        let active = t.request("activewindow");
        require_contains!(t, active, "class: swallow_grouped_swallower");
        require_contains!(t, active, "fullscreen: 0");
        require_contains!(t, active, "fullscreenClient: 1");
    }

    // Clear the restored client mode before resetting the state used by the
    // close test.
    dsp(t, "fullscreenstate 0 0 set layout_aware=false")?;
    let active = t.request("activewindow");
    require_contains!(t, active, "fullscreenClient: 0");

    dsp(t, "fullscreenstate 2 1 set layout_aware=false")?;

    // Closing the source restores the swallowee and the default-handled
    // internal fullscreen state.
    kill_class(t, "swallow_grouped_swallower")?;
    let two = t.wait_until_windows(2);
    require_eq!(t, two, true);
    {
        let clients = t.request("clients");
        let ungrouped = count(&clients, "grouped: 0\n");
        require_eq!(t, ungrouped, 0);
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 2);
    }
    {
        let active = t.request("activewindow");
        require_contains!(t, active, "class: swallow_swallowee");
        require_contains!(t, active, "fullscreen: 2");
        require_contains!(t, active, "fullscreenClient: 0");
        require_contains!(t, active, "fullscreenHandler: default");
    }

    kill_all(t, keep)
}

/// Destroying the revealed target restores the source to the group slot and
/// clears both reservations.
fn target_first(t: &mut Test, keep: &mut Keep) -> TestResult {
    let parent = spawn_tree(t, keep, "swallow_swallowee")?;
    dsp(t, "togglegroup")?;
    keep.window(t, "target_first_group_peer")?;
    dsp(t, "focuswindow class:swallow_swallowee")?;
    spawn_swallower(t, keep, parent, &[], "swallow_target_first_swallower")?;
    dsp(t, "toggleswallow")?;
    kill_class(t, "swallow_swallowee")?;
    let two = t.wait_until_windows(2);
    require_eq!(t, two, true);
    let windows = t.window_count();
    require_eq!(t, windows, 2);
    {
        let clients = t.request("clients");
        let ungrouped = count(&clients, "grouped: 0\n");
        require_eq!(t, ungrouped, 0);
        let unswallowed = count(&clients, "swallowing: 0\n");
        require_eq!(t, unswallowed, 2);
    }

    kill_all(t, keep)
}

/// Layout-managed fullscreen follows the group slot and survives closing the
/// active swallower too.
fn layout_fullscreen(t: &mut Test, keep: &mut Keep) -> TestResult {
    set_options(t, &[("general:layout", "scrolling")])?;
    let parent = spawn_tree(t, keep, "swallow_swallowee")?;
    dsp(t, "togglegroup")?;
    keep.window(t, "layout_swallow_group_peer")?;
    dsp(t, "focuswindow class:swallow_swallowee")?;
    spawn_swallower(t, keep, parent, &[], "swallow_layout_swallower")?;
    dsp(t, "fullscreenstate 2 1 set layout_aware=true")?;

    dsp(t, "toggleswallow")?;
    {
        let active = t.request("activewindow");
        require_contains!(t, active, "class: swallow_swallowee");
        require_contains!(t, active, "fullscreen: 2");
        require_contains!(t, active, "fullscreenClient: 0");
        require_contains!(t, active, "fullscreenHandler: scrolling");
    }

    dsp(t, "toggleswallow")?;
    kill_class(t, "swallow_layout_swallower")?;
    let two = t.wait_until_windows(2);
    require_eq!(t, two, true);
    let windows = t.window_count();
    require_eq!(t, windows, 2);
    {
        let active = t.request("activewindow");
        check_contains!(t, active, "class: swallow_swallowee");
        check_contains!(t, active, "fullscreen: 2");
        check_contains!(t, active, "fullscreenClient: 0");
        check_contains!(t, active, "fullscreenHandler: scrolling");
    }

    kill_all(t, keep)?;
    set_options(t, &[("general:layout", "dwindle")])
}

/// A locked candidate group must remain intact and must not be swallowed.
fn locked_group(t: &mut Test, keep: &mut Keep) -> TestResult {
    let parent = spawn_tree(t, keep, "swallow_swallowee")?;
    dsp(t, "togglegroup")?;
    dsp(t, "lockactivegroup lock")?;
    spawn_swallower(t, keep, parent, &[], "swallow_locked_swallower")?;
    let swallowing = swallowing_count(t);
    require_eq!(t, swallowing, 0);
    let clients = t.request("clients");
    let ungrouped = count(&clients, "grouped: 0\n");
    require_eq!(t, ungrouped, 1);

    set_options(t, &[("group:auto_group", "false")])?;
    kill_all(t, keep)
}
