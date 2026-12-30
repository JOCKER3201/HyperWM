// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `ipc` group of the HyperWM acceptance harness.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "ipc",
        hyperwm_acceptance_suites_ipc::suites(),
    ));
}
