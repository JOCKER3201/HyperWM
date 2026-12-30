// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Start-up and main loop shared by the scenario clients.
//!
//! Every scenario client is a separate program that the harness starts inside
//! a private instance. It talks to the harness through a line protocol: the
//! test writes one command per line to standard input, the client answers on
//! standard output (the exact lines are documented in each client).

use std::rc::Rc;

use hyperwm_acceptance_wl::{Flow, Sink, StdinLines, Wl, run_loop};

/// Connects to the compositor named by the environment. A client refuses to
/// run outside an instance started by the acceptance runner: without
/// `HYPERWM_ACCEPTANCE_PRIVATE=1` it could be talking to a real session.
pub fn connect(name: &str) -> Result<Wl, i32> {
    if std::env::var_os("HYPERWM_ACCEPTANCE_PRIVATE").is_none_or(|v| v != "1") {
        eprintln!("{name}: refusing to run outside a private acceptance instance");
        return Err(2);
    }
    Wl::connect().map_err(|error| {
        eprintln!("{name}: cannot connect to the compositor: {error}");
        1
    })
}

/// A sink that drops every line, for helpers whose event lines are not part
/// of the client's own protocol.
pub fn quiet_sink() -> Sink {
    Rc::new(|_| {})
}

/// Runs the client until `on_line` or `after_events` asks to quit; returns
/// the process exit code. A hung-up compositor or a protocol error ends the
/// client with code 1.
pub fn serve(
    name: &str,
    wl: &Wl,
    on_line: impl FnMut(&str) -> Flow,
    after_events: impl FnMut() -> Flow,
) -> i32 {
    let mut stdin = StdinLines::new();
    match run_loop(wl, &mut stdin, None, on_line, after_events) {
        Ok(Some(code)) => code,
        Ok(None) => 0,
        Err(error) => {
            eprintln!("{name}: {error}");
            1
        }
    }
}

/// Turns the result of a client's `run` into the process exit code and
/// reports an error message on standard error.
pub fn finish(name: &str, result: Result<Result<i32, String>, i32>) -> i32 {
    match result {
        Ok(Ok(code)) => code,
        Ok(Err(message)) => {
            eprintln!("{name}: {message}");
            1
        }
        Err(code) => code,
    }
}
