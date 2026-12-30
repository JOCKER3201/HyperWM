// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `xwayland` group of the HyperWM acceptance harness. Every compositor
//! this group starts runs the real Xwayland (see the crate documentation).

fn main() {
    // SAFETY: the process is still single-threaded; every compositor the
    // group starts inherits the variable.
    unsafe {
        std::env::set_var(
            hyperwm_acceptance_suites_xwayland::support::XWAYLAND_VAR,
            "1",
        );
    }
    std::process::exit(hyperwm_acceptance::group_main(
        "xwayland",
        hyperwm_acceptance_suites_xwayland::suites(),
    ));
}
