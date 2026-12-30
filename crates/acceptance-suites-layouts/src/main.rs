// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `layouts` group binary of the HyperWM acceptance harness.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "layouts",
        hyperwm_acceptance_suites_layouts::suites(),
    ));
}
