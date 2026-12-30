// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The group binary `embed`: the shell embedding suites.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "embed",
        hyperwm_acceptance_test_shell::suites(),
    ));
}
