// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The probe compositor: HyperWM's compositor started on the headless backend
// by the acceptance launcher, with the probe installed after the server's
// initialisation (the IPC request `probe` and the test input devices).

use hyperwm_acceptance_launch::{LaunchOptions, run};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    std::process::exit(run(
        args,
        LaunchOptions {
            after_init: vec![Box::new(hyperwm_acceptance_probe::install)],
            ..Default::default()
        },
    ));
}
