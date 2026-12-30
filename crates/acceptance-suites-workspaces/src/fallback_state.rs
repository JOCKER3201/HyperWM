// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The fallback monitor that takes over when every output is disabled, and
//! the hand-back of its workspaces when an output returns.

use std::time::Duration;

use hyperwm_acceptance::{InstanceOptions, Need, Suite, Test, TestCase, TestResult};

use crate::util::*;

/// The suite with the fallback state test.
pub fn suite() -> Suite {
    Suite {
        name: "fallback_state",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("fallback_state", fallback_state).needs(Need::Probe)],
    }
}

fn fallback_state(t: &mut Test) -> TestResult {
    let result = fallback_body(t);
    t.kill_all_windows();
    reload(t);
    result
}

fn fallback_body(t: &mut Test) -> TestResult {
    t.log("testing the fallback state");

    d_ok!(t, "focusmonitor HEADLESS-2");
    d_ok!(t, "workspace 9");
    spawn(t, "fallback-workspace-a")?;

    for output in ["HEADLESS-1", "HEADLESS-2", "HEADLESS-3", "HEADLESS-4"] {
        monitor_rule(t, &[("output", output), ("disabled", "true")])?;
    }
    t.sync(3);

    // wait for the fallback monitor to appear
    let appeared = t.wait_for(Duration::from_secs(5), || {
        t.sync(3);
        t.request("monitors").contains("FALLBACK")
    });
    a_true!(t, appeared, "the fallback monitor did not appear");
    a_contains!(t, "monitors", "FALLBACK");

    a_contains!(t, "workspaces", "workspace 9 (9) on monitor FALLBACK:");
    p_ok!(t, "expect_workspace_lifecycle_state FALLBACK");

    d_ok!(t, "workspace 9");
    spawn(t, "fallback-workspace-b")?;

    reload_ok!(t);
    t.sync(3);

    a_contains!(t, "workspaces", "workspace 9 (9) on monitor HEADLESS-2:");
    p_ok!(t, "expect_workspace_lifecycle_state HEADLESS-2");
    Ok(())
}
