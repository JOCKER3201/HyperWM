// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The command line, the signal handling and the restart loop are `hyperwm_start::run_process` (src/lib.rs); this file only turns its status into the process's.

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from((hyperwm_start::run_process() & 0xff) as u8)
}
