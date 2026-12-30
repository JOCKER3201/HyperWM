// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Group binary `protocols-c`: runs the suites of this crate in a private
//! instance (started by the acceptance runner).

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "protocols-c",
        hyperwm_acceptance_client_suites_c::suites(),
    ));
}
