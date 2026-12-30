// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The acceptance runner: builds the harness, lists and runs the groups in
// private environments and sweeps left-over processes.

fn main() {
    std::process::exit(hyperwm_acceptance::runner::main());
}
