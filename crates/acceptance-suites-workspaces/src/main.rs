// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Group binary of the workspace and monitor suites.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "workspaces",
        hyperwm_acceptance_suites_workspaces::suites(),
    ));
}
