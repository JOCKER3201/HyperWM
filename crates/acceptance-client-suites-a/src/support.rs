// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the scenario suites: starting a scenario client and
//! talking to it over its line protocol.

use std::time::Duration;

use hyperwm_acceptance::{Abort, Client, Test};

/// How long a single step (client start, window mapping, one reply) may take.
pub const STEP: Duration = Duration::from_secs(5);

/// Starts the scenario client `binary` and waits until it prints `started`.
/// With `window` it also waits until the compositor reports one more window.
pub fn start_client(t: &mut Test, binary: &str, window: bool) -> Result<Client, Abort> {
    let before = t.window_count();
    let mut client = match t.spawn_client(binary, &[]) {
        Ok(client) => client,
        Err(error) => return Err(t.fail(format!("cannot start {binary}: {error}"))),
    };
    if client.wait_line("started", STEP).is_none() {
        return Err(t.fail(format!("{binary} did not report 'started'")));
    }
    if window && !t.wait_until_windows(before + 1) {
        return Err(t.fail(format!("{binary} did not map a window")));
    }
    t.log(format!("{binary} started (pid {})", client.pid()));
    Ok(client)
}

/// Sends one command line and returns the single reply line of the client.
pub fn command(client: &mut Client, line: &str) -> Option<String> {
    if !client.send(line) {
        return None;
    }
    client.next_line(STEP)
}

/// Sends a dispatcher request and fails the test unless it answers `ok`.
pub fn dispatch_ok(t: &mut Test, request: &str) -> Result<(), Abort> {
    let reply = t.dispatch(request);
    if reply == "ok" {
        t.pass(format!("dispatch {request}: ok"));
        Ok(())
    } else {
        Err(t.fail(format!("dispatch {request} answered '{reply}'")))
    }
}

/// Sets classic options in the instance's configuration (not yet applied).
pub fn set_options(t: &mut Test, options: &[(&str, &str)]) -> Result<(), Abort> {
    for (option, value) in options {
        if let Err(error) = t.config().set(option, value) {
            return Err(t.fail(format!("cannot set {option}: {error}")));
        }
    }
    Ok(())
}

/// Applies the pending configuration changes (a reload) and fails the test
/// when the compositor does not accept them.
pub fn apply(t: &mut Test) -> Result<(), Abort> {
    if let Err(error) = t.config().apply() {
        return Err(t.fail(format!("cannot apply the configuration: {error}")));
    }
    Ok(())
}
