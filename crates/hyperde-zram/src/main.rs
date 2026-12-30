// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The `hyperde-zram` binary, run as root:
// sets zram up at boot and serves org.hyperde.Memory1 on the system bus
// (docs/BACKGROUND.md section 3.9). The code is in hyperde_zram::cli.
//
// Owner (fleet Picture and tools): unit hyperde-zram; docs/PICTURE.md.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    ExitCode::from(hyperde_zram::cli::run(&args, &mut out, &mut err))
}
