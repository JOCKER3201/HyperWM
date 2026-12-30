// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The shell compositor of the acceptance harness: HyperWM's compositor on
//! the headless backend with the test shell embedded, the probe's request
//! and test devices, and the request `testshell`.

use hyperwm_acceptance_launch::{LaunchOptions, run};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // The probe's `capabilities` reply then says `shell=1`.
    hyperwm_acceptance_probe::set_shell_present(true);
    let options = LaunchOptions {
        shell: Some(hyperwm_acceptance_test_shell::shell::factory()),
        after_init: vec![
            Box::new(hyperwm_acceptance_probe::install),
            Box::new(hyperwm_acceptance_test_shell::ipc::install),
        ],
    };
    std::process::exit(run(args, options));
}
