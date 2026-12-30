// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the dwindle and master suites: window spawning, option
//! changes, text extraction from IPC replies and a few call-site macros that
//! keep the failing line of a check visible in the test log.

use hyperwm_acceptance::{Client, InstanceOptions, Test, TestResult, text};

/// Instance options of both suites: the base configuration, the probe
/// compositor when it is built.
pub fn options() -> InstanceOptions {
    InstanceOptions::default()
}

/// Runs a dispatcher through the request socket and checks that it answers `ok`.
macro_rules! ok {
    ($t:expr, $arg:expr) => {{
        let reply: String = $t.dispatch($arg);
        hyperwm_acceptance::check_ok!($t, reply.as_str());
    }};
}

/// Checks that a text contains every needle (each needle is its own check).
macro_rules! has {
    ($t:expr, $hay:expr, $($needle:expr),+ $(,)?) => {{
        let hay: String = $hay;
        $( hyperwm_acceptance::check_contains!($t, hay.as_str(), $needle); )+
    }};
}

/// Checks the focused window's class and its internal and client fullscreen states.
macro_rules! active_is {
    ($t:expr, $class:expr, $fs:expr, $client:expr) => {{
        let reply: String = $t.request("activewindow");
        has!(
            $t,
            reply,
            &format!("class: {}", $class),
            &format!("fullscreen: {}", $fs),
            &format!("fullscreenClient: {}", $client)
        );
    }};
}

/// Checks the focused window's internal and client fullscreen states only.
macro_rules! fs_is {
    ($t:expr, $fs:expr, $client:expr) => {{
        let reply: String = $t.request("activewindow");
        has!(
            $t,
            reply,
            &format!("fullscreen: {}", $fs),
            &format!("fullscreenClient: {}", $client)
        );
    }};
}

/// Spawns one test window per class and keeps the clients alive in `keep`.
macro_rules! spawn {
    ($t:expr, $keep:expr, $($class:expr),+ $(,)?) => {{
        $( $crate::support::spawn($t, $keep, $class)?; )+
    }};
}

/// Spawns a test window with the given class; the test fails when it does not map.
pub fn spawn(t: &mut Test, keep: &mut Vec<Client>, class: &str) -> TestResult {
    match t.spawn_window(class, &[]) {
        Some(client) => {
            keep.push(client);
            Ok(())
        }
        None => Err(t.fail(format!("could not spawn a window with class {class}"))),
    }
}

/// Sets classic options and applies them to the running compositor.
pub fn set_options(t: &mut Test, options: &[(&str, &str)]) -> TestResult {
    for (option, value) in options {
        if let Err(error) = t.config().set(option, value) {
            return Err(t.fail(format!("setting {option} = {value} failed: {error}")));
        }
    }
    apply(t)
}

/// Makes the written configuration take effect.
fn apply(t: &mut Test) -> TestResult {
    match t.config().apply() {
        Ok(()) => Ok(()),
        Err(error) => Err(t.fail(format!("applying the configuration failed: {error}"))),
    }
}

/// Appends one entry to a configuration list (monitors, window-rules, ...) and applies it.
pub fn push_list(t: &mut Test, list: &str, fields: &[(&str, &str)]) -> TestResult {
    if let Err(error) = t.config().push_list(list, fields) {
        return Err(t.fail(format!("adding an entry to {list} failed: {error}")));
    }
    apply(t)
}

/// The value of a `name: value` line of an IPC reply.
pub fn attr(reply: &str, name: &str) -> String {
    text::attribute(reply, name)
}

/// The entry of the window with the given class in a `clients` reply: from its
/// `Window ` header up to the blank line that ends it.
pub fn window_entry(clients: &str, class: &str) -> Option<String> {
    let class_at = clients.find(&format!("class: {class}"))?;
    let start = clients[..class_at].rfind("Window ")?;
    let end = clients[class_at..]
        .find("\n\n")
        .map_or(clients.len(), |e| class_at + e);
    Some(clients[start..end].to_string())
}

/// Parses the `x,y` pair of an `at` or `size` attribute.
pub fn pair(value: &str) -> (f64, f64) {
    let mut parts = value.split(',').map(|p| p.trim().parse::<f64>());
    let x = parts.next().and_then(Result::ok).unwrap_or(f64::NAN);
    let y = parts.next().and_then(Result::ok).unwrap_or(f64::NAN);
    (x, y)
}

/// Focuses a window by class and returns its position and size attributes as
/// the compositor prints them.
pub fn geometry(t: &mut Test, class: &str) -> (String, String) {
    ok!(t, &format!("focuswindow class:{class}"));
    let reply = t.request("activewindow");
    (attr(&reply, "at"), attr(&reply, "size"))
}

/// Focuses a window by class without checking the reply and returns its
/// numeric position and size.
pub fn numeric_geometry(t: &mut Test, class: &str) -> ((f64, f64), (f64, f64)) {
    let _ = t.dispatch(&format!("focuswindow class:{class}"));
    let reply = t.request("activewindow");
    (pair(&attr(&reply, "at")), pair(&attr(&reply, "size")))
}

/// Focuses a window by class and returns the x of its left edge and its height.
pub fn left_and_height(t: &mut Test, class: &str) -> (f64, f64) {
    let ((x, _), (_, height)) = numeric_geometry(t, class);
    (x, height)
}
