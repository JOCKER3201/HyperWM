// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Group binary `hyperwm-acceptance-group-scrolling-a`: runs the suites of
//! this crate under the acceptance runner.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "scrolling-a",
        hyperwm_acceptance_suites_scrolling_a::suites(),
    ));
}
