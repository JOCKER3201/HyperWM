// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The command line, the exit codes and the interactive mode are `hyperwm_ctl::run` (src/cli.rs); this file only hands the process's arguments, environment and standard streams to it.
// The Rust runtime ignores SIGPIPE; a command-line client has to die of it when its output is a pipe whose reader left (`hyperctl rollinglog -f | head`), so the default action is restored first.

use std::process::ExitCode;

fn main() -> ExitCode {
    // SAFETY: restoring the default action of SIGPIPE, before any thread or
    // handler exists.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    // The exit status is the low byte: -1 gives 255.
    ExitCode::from((hyperwm_ctl::run_process() & 0xff) as u8)
}
