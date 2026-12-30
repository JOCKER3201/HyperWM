// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The group binary of the focus suites, started by the acceptance runner.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "focus",
        hyperwm_acceptance_suites_focus::suites(),
    ));
}
