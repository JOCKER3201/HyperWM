// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The plain compositor of the acceptance harness: HyperWM on the headless
// backend only, without the probe or a shell.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    std::process::exit(hyperwm_acceptance_launch::run(
        args,
        hyperwm_acceptance_launch::LaunchOptions::default(),
    ));
}
