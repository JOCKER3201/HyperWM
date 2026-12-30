// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The group binary of the smoke suites.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "smoke",
        hyperwm_acceptance_suites_smoke::suites(),
    ));
}
