// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Parent and child toplevels (`xdg_toplevel.set_parent`): a child inherits
//! the pin state of its parent and is never grouped automatically.

use hyperwm_acceptance::{
    Client, InstanceOptions, Suite, Test, TestCase, TestResult, check_count, check_eq, require_ok,
};

use crate::support::{STEP, apply, dispatch_ok, set_options, start_client};

const CLIENT: &str = "hyperwm-test-child-window";

pub fn suite() -> Suite {
    Suite {
        name: "child_window",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("child_window", child_window)],
    }
}

/// Asks the client for its child window, waits for it to map and focuses it.
fn create_child(t: &mut Test, client: &mut Client) -> TestResult {
    let before = t.window_count();
    if !client.send("toplevel") {
        return Err(t.fail("cannot send 'toplevel' to the client"));
    }
    if client.wait_line("child started", STEP).is_none() {
        return Err(t.fail("the client did not report 'child started'"));
    }
    if !t.wait_until_windows(before + 1) {
        return Err(t.fail("the child window did not map"));
    }
    dispatch_ok(t, "focuswindow class:child-test-child")
}

fn child_window(t: &mut Test) -> TestResult {
    {
        let mut client = start_client(t, CLIENT, true)?;

        dispatch_ok(t, "setfloating class:child-test-parent")?;
        dispatch_ok(t, "pin enable,class:child-test-parent")?;

        create_child(t, &mut client)?;
        let count = t.window_count();
        check_eq!(t, count, 2);
        // The child shares the pin state of its parent.
        let clients = t.request("clients");
        check_count!(t, clients, "pinned: 1", 2);
    }

    t.log("reloading the configuration");
    let reply = t.request("reload");
    require_ok!(t, reply);
    if !t.kill_all_windows() {
        return Err(t.fail("cannot close the windows"));
    }
    let count = t.window_count();
    check_eq!(t, count, 0);

    // A child window (it has a parent, so it is floated) is not grouped
    // automatically.
    t.log("a child window is not auto-grouped");
    let Some(_first) = t.spawn_window("a", &[]) else {
        return Err(t.fail("cannot start the first window"));
    };

    // Make a group and enable auto-grouping.
    dispatch_ok(t, "togglegroup")?;
    set_options(t, &[("group:auto_group", "true")])?;
    apply(t)?;

    {
        let mut client = start_client(t, CLIENT, true)?;
        let count = t.window_count();
        check_eq!(t, count, 2);
        create_child(t, &mut client)?;
        let count = t.window_count();
        check_eq!(t, count, 3);

        // The child has a parent, so it is floated and must not be grouped.
        let clients = t.request("clients");
        check_count!(t, clients, "grouped: 0", 1);
    }

    if !t.kill_all_windows() {
        return Err(t.fail("cannot close the windows"));
    }
    let count = t.window_count();
    check_eq!(t, count, 0);
    Ok(())
}
