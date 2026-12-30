// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the IPC suites: configuration changes with error
//! reporting, the `hyperctl` binary's output and JSON comparison.

use hyperwm_acceptance::{Abort, Client, Json, Test, TestResult};

/// Sets one option by its classic name and fails the test when the harness
/// cannot convert or write it.
pub fn set_option(t: &mut Test, option: &str, value: &str) -> TestResult {
    match t.config().set(option, value) {
        Ok(()) => Ok(()),
        Err(error) => Err(t.fail(format!("cannot set {option} = {value}: {error}"))),
    }
}

/// Makes the compositor load what the configuration writes changed.
pub fn apply(t: &mut Test) -> TestResult {
    match t.config().apply() {
        Ok(()) => Ok(()),
        Err(error) => Err(t.fail(format!("cannot apply the configuration: {error}"))),
    }
}

/// Returns the configuration to the base configuration and applies it.
pub fn reset_config(t: &mut Test) -> TestResult {
    if let Err(error) = t.config().reset_to_base() {
        return Err(t.fail(format!("cannot reset the configuration: {error}")));
    }
    apply(t)
}

/// Runs the `hyperctl` binary against the instance and returns its standard
/// output without the one newline the program appends to every reply.
pub fn ctl(t: &Test, args: &[&str]) -> String {
    let output = t.hyperctl(args);
    let text = output.stdout;
    text.strip_suffix('\n').unwrap_or(&text).to_string()
}

/// Parses a reply as JSON.
pub fn parse_json(text: &str) -> Option<Json> {
    serde_json::from_str(text).ok()
}

/// Equality of two JSON values where numbers are compared by value, so an
/// integer and a float with the same value match.
pub fn json_eq(a: &Json, b: &Json) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// The scheduling state letter of a process (`R`, `S`, `Z` for a zombie, ...),
/// or `None` when no process with that id exists.
pub fn process_state(pid: i64) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // the name is in parentheses and may contain anything: cut after the last ')'
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.trim_start().chars().next()
}

/// The parent of a process, or `None` when it does not exist.
pub fn process_parent(pid: i64) -> Option<i64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_name = &stat[stat.rfind(')')? + 1..];
    // fields after the name: state, then the parent's id
    after_name.split_whitespace().nth(1)?.parse().ok()
}

/// Whether `ancestor` is among the parents of `pid`, following at most
/// `depth` links.
pub fn descends_from(pid: i64, ancestor: i64, depth: usize) -> bool {
    let mut current = pid;
    for _ in 0..depth {
        match process_parent(current) {
            Some(parent) if parent == ancestor => return true,
            Some(parent) if parent > 1 => current = parent,
            _ => return false,
        }
    }
    false
}

/// Opens a test window of the given class and keeps the test going only when
/// it appears. The window closes when the returned client is dropped.
pub fn spawn_window(t: &mut Test, class: &str) -> Result<Client, Abort> {
    match t.spawn_window(class, &[]) {
        Some(client) => Ok(client),
        None => Err(t.fail(format!("the window of class {class} did not appear"))),
    }
}
