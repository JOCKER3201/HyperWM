// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Persistent workspaces from workspace rules, and the release of empty
//! workspaces when their output goes away.

use hyperwm_acceptance::{InstanceOptions, Need, Suite, Test, TestCase, TestResult};

use crate::util::*;

/// The suite with the persistent workspace tests.
pub fn suite() -> Suite {
    Suite {
        name: "persistent",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("persistent_workspaces", persistent_workspaces).needs(Need::Probe),
            TestCase::new(
                "workspace_lifecycle_releases_empty_workspaces",
                workspace_lifecycle_releases_empty_workspaces,
            ),
        ],
    }
}

fn persistent_workspaces(t: &mut Test) -> TestResult {
    let result = persistent_body(t);
    // leave no output and no rule behind
    if t.request("monitors all")
        .contains("HEADLESS-PERSISTENT-TEST")
    {
        t.request("output remove HEADLESS-PERSISTENT-TEST");
        wait_monitor(t, "HEADLESS-PERSISTENT-TEST", false, true);
    }
    reload(t);
    result
}

fn persistent_body(t: &mut Test) -> TestResult {
    t.log("switching to workspace 1");
    // no `ok` check: the workspace may already be the current one
    t.dispatch("workspace 1");

    workspace_rule(
        t,
        &[
            ("workspace", "5"),
            ("monitor", "HEADLESS-2"),
            ("persistent", "true"),
        ],
    )?;
    workspace_rule(
        t,
        &[
            ("workspace", "6"),
            ("monitor", "HEADLESS-PERSISTENT-TEST"),
            ("persistent", "true"),
        ],
    )?;
    workspace_rule(
        t,
        &[
            ("workspace", "name:PERSIST"),
            ("monitor", "HEADLESS-PERSISTENT-TEST"),
            ("persistent", "true"),
        ],
    )?;
    workspace_rule(
        t,
        &[
            ("workspace", "name:PERSIST-2"),
            ("monitor", "HEADLESS-PERSISTENT-TEST"),
            ("persistent", "true"),
        ],
    )?;
    workspace_rule(
        t,
        &[
            ("workspace", "special:PERSIST-SPECIAL"),
            ("persistent", "true"),
        ],
    )?;

    t.sync(3);
    const SPECIAL: &str = "workspace special:PERSIST-SPECIAL (special:PERSIST-SPECIAL)";
    e_not_contains!(t, "workspaces", SPECIAL);
    d_ok!(t, "togglespecialworkspace PERSIST-SPECIAL");
    // special workspaces are never persistent, whatever their rule says
    let listed = t.request("workspaces");
    let block = workspace_block(&listed, SPECIAL);
    a_true!(
        t,
        !block.is_empty(),
        "the special workspace is not listed while shown"
    );
    hyperwm_acceptance::require_contains!(t, &block, "ispersistent: 0");
    d_ok!(t, "togglespecialworkspace PERSIST-SPECIAL");
    t.sync(3);
    e_not_contains!(t, "workspaces", SPECIAL);

    e_contains!(t, "workspaces", "workspace 5 (5)");
    e_count!(t, "workspaces", "workspace ", 2);

    r_ok!(t, "output create headless HEADLESS-PERSISTENT-TEST");
    t.sync(3);
    p_ok!(
        t,
        "expect_workspace_lifecycle_state HEADLESS-PERSISTENT-TEST"
    );
    a_contains!(t, "monitors", "HEADLESS-PERSISTENT-TEST");

    d_ok!(t, "focusmonitor HEADLESS-PERSISTENT-TEST");

    // workspace 2 is generated for the new monitor
    e_contains!(t, "workspaces", "workspace 2 (2)");
    e_contains!(t, "workspaces", "workspace 5 (5)");
    e_contains!(t, "workspaces", "workspace 6 (6)");
    e_contains!(t, "workspaces", "(PERSIST) on monitor");
    e_contains!(t, "workspaces", "(PERSIST-2) on monitor");
    e_count!(t, "workspaces", "workspace ", 6);

    reload_ok!(t);

    e_not_contains!(t, "workspaces", "workspace 5 (5)");
    e_not_contains!(t, "workspaces", "workspace 6 (6)");
    e_not_contains!(t, "workspaces", "(PERSIST) on monitor");
    e_count!(t, "workspaces", "workspace ", 2);

    r_ok!(t, "output remove HEADLESS-PERSISTENT-TEST");
    Ok(())
}

const LIFECYCLE_MONITOR: &str = "HEADLESS-LIFECYCLE-OWNERSHIP";
const LIFECYCLE_WORKSPACE: &str = "workspace 410 (410)";

fn workspace_lifecycle_releases_empty_workspaces(t: &mut Test) -> TestResult {
    let result = lifecycle_body(t);
    if t.request("monitors all").contains(LIFECYCLE_MONITOR) {
        t.request(&format!("output remove {LIFECYCLE_MONITOR}"));
    }
    reload(t);
    result
}

fn lifecycle_body(t: &mut Test) -> TestResult {
    t.request(&format!("output remove {LIFECYCLE_MONITOR}"));
    a_true!(
        t,
        wait_monitor(t, LIFECYCLE_MONITOR, false, true),
        "{LIFECYCLE_MONITOR} is still listed"
    );
    monitor_rule(
        t,
        &[
            ("output", LIFECYCLE_MONITOR),
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
        ],
    )?;
    r_ok!(t, format!("output create headless {LIFECYCLE_MONITOR}"));
    a_true!(
        t,
        wait_monitor(t, LIFECYCLE_MONITOR, true, false),
        "{LIFECYCLE_MONITOR} did not appear"
    );
    d_ok!(t, format!("focusmonitor {LIFECYCLE_MONITOR}"));
    d_ok!(t, "workspace 410");
    a_contains!(t, "activeworkspace", LIFECYCLE_WORKSPACE);

    r_ok!(t, format!("output remove {LIFECYCLE_MONITOR}"));
    a_true!(
        t,
        wait_monitor(t, LIFECYCLE_MONITOR, false, true),
        "{LIFECYCLE_MONITOR} did not go away"
    );
    a_true!(
        t,
        wait_workspace(t, LIFECYCLE_WORKSPACE, false),
        "the empty workspace 410 outlived its output"
    );

    r_ok!(t, format!("output create headless {LIFECYCLE_MONITOR}"));
    a_true!(
        t,
        wait_monitor(t, LIFECYCLE_MONITOR, true, false),
        "{LIFECYCLE_MONITOR} did not come back"
    );
    a_true!(
        t,
        wait_workspace(t, LIFECYCLE_WORKSPACE, false),
        "workspace 410 came back with the output"
    );

    r_ok!(t, format!("output remove {LIFECYCLE_MONITOR}"));
    a_true!(
        t,
        wait_monitor(t, LIFECYCLE_MONITOR, false, true),
        "{LIFECYCLE_MONITOR} did not go away again"
    );
    Ok(())
}
