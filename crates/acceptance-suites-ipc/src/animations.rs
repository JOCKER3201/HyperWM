// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `animations` suite: the `animations` reply lists the configured
//! bezier curves.

use hyperwm_acceptance::{InstanceOptions, Suite, Test, TestCase, TestResult, check_contains};

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "animations",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("animations_trivial", animations_trivial)],
    }
}

/// The curve `quick` of the base configuration is listed with its control
/// points. The curves are listed sorted by name, so the entry is not the
/// first one after the `beziers:` heading.
fn animations_trivial(t: &mut Test) -> TestResult {
    let reply = t.request("animations");
    check_contains!(t, reply, "beziers:\n");
    check_contains!(
        t,
        reply,
        "\n\tname: quick\n\t\tX0: 0.15\n\t\tY0: 0.00\n\t\tX1: 0.10\n\t\tY1: 1.00"
    );
    Ok(())
}
