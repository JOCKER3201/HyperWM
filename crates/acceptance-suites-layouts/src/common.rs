// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the suites of this crate: spawning test windows that
//! stay alive for the whole test, dispatcher calls that must answer `ok`,
//! and readers for the text replies of the request socket.

use hyperwm_acceptance::{Client, Test, TestResult, require_ok};

/// Starts a test window with the given class and keeps its client in `keep`,
/// so the window stays mapped until the test ends (a client is killed when it
/// is dropped). Fails the test when the window does not appear.
pub fn spawn(t: &mut Test, keep: &mut Vec<Client>, class: &str) -> TestResult {
    match t.spawn_window(class, &[]) {
        Some(client) => {
            keep.push(client);
            Ok(())
        }
        None => Err(t.fail(format!("could not spawn a window with class: {class}"))),
    }
}

/// Like [`spawn`], returning the process id of the new window's client.
pub fn spawn_pid(
    t: &mut Test,
    keep: &mut Vec<Client>,
    class: &str,
) -> Result<i32, hyperwm_acceptance::Abort> {
    spawn(t, keep, class)?;
    Ok(keep.last().map(|c| c.pid()).unwrap_or(0))
}

/// Runs a dispatcher in the classic syntax and requires the reply `ok`.
pub fn dsp(t: &mut Test, command: &str) -> TestResult {
    let reply = t.dispatch(command);
    require_ok!(t, reply);
    Ok(())
}

/// Focuses the window whose class matches.
pub fn focus_class(t: &mut Test, class: &str) -> TestResult {
    dsp(t, &format!("focuswindow class:{class}"))
}

/// The reply of the `activewindow` request.
pub fn active(t: &Test) -> String {
    t.request("activewindow")
}

/// The reply of the `clients` request.
pub fn clients(t: &Test) -> String {
    t.request("clients")
}

/// The value of a `name: value` line of a window or workspace reply, or the
/// marker `Wrong window attribute` when the line is missing, so a comparison
/// against it fails visibly.
pub fn attr(reply: &str, name: &str) -> String {
    let needle = format!("{name}: ");
    match reply.find(&needle) {
        Some(pos) => {
            let rest = &reply[pos + needle.len()..];
            rest.split('\n').next().unwrap_or("").to_string()
        }
        None => "Wrong window attribute".to_string(),
    }
}

/// The block of one window in a `clients` reply, found by its class. The
/// block starts at the `Window` line and ends at the next blank line.
pub fn window_entry(clients: &str, class: &str) -> Option<String> {
    let class_pos = clients.find(&format!("class: {class}"))?;
    let start = clients[..class_pos].rfind("Window ")?;
    let end = clients[class_pos..]
        .find("\n\n")
        .map(|e| class_pos + e)
        .unwrap_or(clients.len());
    Some(clients[start..end].to_string())
}

/// The address of the window described by an `activewindow` reply
/// (`Window <hex> -> <title>:`).
pub fn active_address(reply: &str) -> Option<u64> {
    let rest = reply.strip_prefix("Window ")?;
    let hex = rest.split(" -> ").next()?;
    u64::from_str_radix(hex.trim(), 16).ok()
}

/// Waits for an output name to appear in (`present`) or vanish from the
/// `monitors` reply, polling for up to five seconds.
pub fn wait_for_monitor(t: &Test, name: &str, present: bool) -> bool {
    t.wait_for(std::time::Duration::from_secs(5), || {
        t.request("monitors").contains(name) == present
    })
}

/// Sets one option (classic name and classic value text) and applies the
/// configuration, failing the test when the value cannot be written.
pub fn cfg(t: &mut Test, option: &str, value: &str) -> TestResult {
    if let Err(e) = t.config().set(option, value) {
        return Err(t.fail(format!("could not set {option} = {value}: {e}")));
    }
    apply(t)
}

/// Appends one entry to a list setting (window rules, workspace rules,
/// monitor rules, ...) and applies the configuration.
pub fn push_rule(t: &mut Test, list: &str, fields: &[(&str, &str)]) -> TestResult {
    if let Err(e) = t.config().push_list(list, fields) {
        return Err(t.fail(format!("could not add an entry to {list}: {e}")));
    }
    apply(t)
}

/// Makes the written configuration take effect (`reload`), failing the test
/// when the compositor does not answer `ok`.
pub fn apply(t: &mut Test) -> TestResult {
    match t.config().apply() {
        Ok(()) => Ok(()),
        Err(e) => Err(t.fail(format!("could not apply the configuration: {e}"))),
    }
}
