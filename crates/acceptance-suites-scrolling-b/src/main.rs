// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Group binary `hyperwm-acceptance-group-scrolling-b`, started by the
//! acceptance runner inside a private environment.

fn main() {
    std::process::exit(hyperwm_acceptance::group_main(
        "scrolling-b",
        hyperwm_acceptance_suites_scrolling_b::suites(),
    ));
}
