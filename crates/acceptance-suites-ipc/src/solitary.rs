// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `solitary` suite: the `monitors` reply says why a monitor does not
//! use the solitary-client, direct scanout and tearing fast paths.

use hyperwm_acceptance::{
    InstanceOptions, Suite, Test, TestCase, TestResult, check_contains, subtest, text,
};

use crate::support::{apply, set_option};

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "solitary",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("solitary_clients", solitary_clients)],
    }
}

/// Every reason in `expected` appears in the comma separated list `line`.
fn expect_blocked_by_all(t: &mut Test, line: &str, expected: &[&str]) -> TestResult {
    let blocked_by: Vec<&str> = line.split(',').collect();
    t.log(format!("blocked by = {blocked_by:?}"));
    t.log(format!("expected blocked by = {expected:?}"));
    let missing: Vec<&&str> = expected
        .iter()
        .filter(|reason| !blocked_by.contains(reason))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(t.fail(format!("reasons missing from {line:?}: {missing:?}")))
    }
}

/// With tearing, direct scanout and hardware cursors switched off and no
/// window open, the first monitor reports why each fast path is blocked.
fn solitary_clients(t: &mut Test) -> TestResult {
    set_option(t, "general:allow_tearing", "false")?;
    set_option(t, "render:direct_scanout", "0")?;
    set_option(t, "cursor:no_hardware_cursors", "1")?;
    apply(t)?;

    let monitors = t.request("monitors");
    check_contains!(t, monitors, "solitary: 0\n");
    subtest!(
        t,
        "solitary blocked by",
        expect_blocked_by_all(
            t,
            &text::attribute(&monitors, "solitaryBlockedBy"),
            &["windowed mode", "missing candidate"]
        )
    );
    check_contains!(t, monitors, "activelyTearing: false");
    subtest!(
        t,
        "tearing blocked by",
        expect_blocked_by_all(
            t,
            &text::attribute(&monitors, "tearingBlockedBy"),
            &[
                "next frame is not torn",
                "user settings",
                "not supported by monitor",
                "missing candidate"
            ]
        )
    );
    check_contains!(t, monitors, "directScanoutTo: 0\n");
    subtest!(
        t,
        "direct scanout blocked by",
        expect_blocked_by_all(
            t,
            &text::attribute(&monitors, "directScanoutBlockedBy"),
            &[
                "user settings",
                "software renders/cursors",
                "missing candidate"
            ]
        )
    );
    Ok(())
}
