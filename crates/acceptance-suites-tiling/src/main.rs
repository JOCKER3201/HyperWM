// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Group binary of the tiling layout suites; the runner starts it in a private environment.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "tiling",
        hyperwm_acceptance_suites_tiling::suites(),
    ));
}
