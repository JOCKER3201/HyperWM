// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the scenario suites: starting a scenario client and
//! talking to it over its line protocol.

use std::path::Path;
use std::time::Duration;

use hyperwm_acceptance::{Abort, Client, Test};

/// How long a single step (client start, window mapping, one reply) may take.
pub const STEP: Duration = Duration::from_secs(5);

/// Starts the scenario client `binary` with `args` and waits until it prints
/// `started`. With `window` it also waits until the compositor reports one
/// more window.
pub fn start_client(
    t: &mut Test,
    binary: &str,
    args: &[&str],
    window: bool,
) -> Result<Client, Abort> {
    let before = t.window_count();
    let mut client = match t.spawn_client(binary, args) {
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

/// Fails the test when a configuration step returned an error.
pub fn config_ok(t: &mut Test, what: &str, result: Result<(), String>) -> Result<(), Abort> {
    match result {
        Ok(()) => Ok(()),
        Err(error) => Err(t.fail(format!("{what}: {error}"))),
    }
}

/// The address (`0x...`) of the mapped window owned by process `pid`, from
/// the JSON `clients` reply.
pub fn window_address(t: &mut Test, pid: i32) -> Option<String> {
    let clients = t.request_json("clients");
    clients
        .as_array()?
        .iter()
        .find(|window| window["pid"].as_i64() == Some(i64::from(pid)))
        .and_then(|window| window["address"].as_str().map(str::to_owned))
}

/// Removes the flag file at `path` and tells whether it existed.
///
/// The removal itself is the check: checking for the file first and removing it
/// afterwards would lose a flag written between the two calls.
pub fn take_flag(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        // Not removable (never expected in the scratch directory): report
        // whether it is there without consuming it.
        Err(_) => path.exists(),
    }
}

/// Polls for the flag file at `path` up to `attempts` times, `interval`
/// apart, and consumes it when it appears.
pub fn wait_flag(path: &Path, attempts: u32, interval: Duration) -> bool {
    for _ in 0..attempts {
        if take_flag(path) {
            return true;
        }
        std::thread::sleep(interval);
    }
    false
}

/// Calls `condition` every 50 ms until it returns true or `timeout` passed.
/// Unlike [`hyperwm_acceptance::Instance::wait_for`] the closure may use the
/// test itself.
pub fn poll_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
