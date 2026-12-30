// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `hyperwm-acceptance-session-shell`: the embedded shell of the session
//! group. It starts the way hyper-shell starts: HyperWM's own `main` with a
//! shell factory, so `start-hyperwm --path hyper-shell` runs it behind the
//! watchdog with the same command line, environment and backend selection as
//! the real shell. The shell is the harness's test shell, which journals what
//! it sees into `$HYPERWM_ACCEPTANCE_SCRATCH/testshell-journal-<pid>.log` and
//! registers the `testshell:*` dispatchers.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let shell: hyperwm_embed::ShellFactory = hyperwm_acceptance_test_shell::shell::factory();
    std::process::exit(hyperwm_compositor::main::main(args, Some(shell)));
}
