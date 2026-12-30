// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The group binary of the `input` group.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "input",
        hyperwm_acceptance_suites_input::suites(),
    ));
}
