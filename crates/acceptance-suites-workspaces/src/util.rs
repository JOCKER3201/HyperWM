// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the workspace, monitor and persistence suites.
//!
//! The macros bind a reply to a local variable first, so that the harness
//! check macros never borrow the test twice. `a_*` macros are fatal checks
//! (the test stops at the first failure), `e_*` macros record a failure and
//! let the test continue.

use std::cell::RefCell;
use std::time::Duration;

use hyperwm_acceptance::{Abort, Client, Test, TestResult};

thread_local! {
    /// Window clients started by the running test. They live as long as the
    /// test thread, so a spawned window stays mapped until the test ends or
    /// the test closes it through the compositor.
    static KEPT: RefCell<Vec<Client>> = const { RefCell::new(Vec::new()) };
}

/// Marks the running test as failed with `msg` and returns the abort marker.
pub fn fail(t: &mut Test, msg: String) -> Abort {
    t.fail(&msg)
}

/// Starts a test window with the given class and waits until it is mapped.
pub fn spawn(t: &mut Test, class: &str) -> TestResult {
    spawn_with(t, class, &[])
}

/// Starts a test window with extra command line arguments.
pub fn spawn_with(t: &mut Test, class: &str, args: &[&str]) -> TestResult {
    match t.spawn_window(class, args) {
        Some(client) => {
            KEPT.with(|k| k.borrow_mut().push(client));
            Ok(())
        }
        None => Err(fail(
            t,
            format!("could not spawn a window with class {class}"),
        )),
    }
}

/// Sets classic-named options, then applies them.
pub fn set_options(t: &mut Test, options: &[(&str, &str)]) -> TestResult {
    for (option, value) in options {
        if let Err(e) = t.config().set(option, value) {
            return Err(fail(t, format!("setting {option} = {value} failed: {e}")));
        }
    }
    let _ = t.config().apply();
    Ok(())
}

/// Appends one entry to a list setting and applies it.
pub fn push_entry(t: &mut Test, list: &str, fields: &[(&str, &str)]) -> TestResult {
    if let Err(e) = t.config().push_list(list, fields) {
        return Err(fail(t, format!("adding an entry to {list} failed: {e}")));
    }
    let _ = t.config().apply();
    Ok(())
}

/// Appends a monitor rule and applies it.
pub fn monitor_rule(t: &mut Test, fields: &[(&str, &str)]) -> TestResult {
    push_entry(t, "monitors", fields)
}

/// Appends a workspace rule and applies it.
pub fn workspace_rule(t: &mut Test, fields: &[(&str, &str)]) -> TestResult {
    push_entry(t, "workspace-rules", fields)
}

/// Throws away every setting a test changed and reloads: the equivalent of a
/// configuration reload that drops runtime rules.
pub fn reload(t: &mut Test) -> String {
    if let Err(e) = t.config().reset_to_base() {
        t.log(format!("resetting the configuration failed: {e}"));
    }
    t.request("reload")
}

/// Pauses the test thread.
pub fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Waits (up to 5 s, scaled) until `name` is, or is not, part of the monitor
/// list; `all` also lists disabled monitors.
pub fn wait_monitor(t: &Test, name: &str, present: bool, all: bool) -> bool {
    let request = if all { "monitors all" } else { "monitors" };
    t.wait_for(Duration::from_secs(5), || {
        t.request(request).contains(name) == present
    })
}

/// Waits until `text` is, or is not, part of the workspace list.
pub fn wait_workspace(t: &Test, text: &str, present: bool) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        t.request("workspaces").contains(text) == present
    })
}

/// The block of a monitor in a `monitors` reply (from its header up to the
/// blank line), or an empty string.
pub fn monitor_block(reply: &str, name: &str) -> String {
    let header = format!("Monitor {name} (ID ");
    let Some(begin) = reply.find(&header) else {
        return String::new();
    };
    let end = reply[begin..]
        .find("\n\n")
        .map_or(reply.len(), |e| begin + e);
    reply[begin..end].to_string()
}

/// The block of one workspace in a `workspaces` reply (header line up to the
/// blank line), looked up by the text of its header, such as
/// `workspace special:a (special:a)`.
pub fn workspace_block(reply: &str, header: &str) -> String {
    let Some(begin) = reply.find(header) else {
        return String::new();
    };
    let end = reply[begin..]
        .find("\n\n")
        .map_or(reply.len(), |e| begin + e);
    reply[begin..end].to_string()
}

/// The address printed after `Window ` in an `activewindow` or `clients`
/// reply, or an empty string.
pub fn window_address(reply: &str) -> String {
    reply
        .strip_prefix("Window ")
        .and_then(|rest| rest.split(" -> ").next())
        .unwrap_or("")
        .to_string()
}

/// The `at` attribute of a window reply as `(x, y)`.
pub fn window_at(reply: &str) -> Option<(i64, i64)> {
    let value = hyperwm_acceptance::text::attribute(reply, "at");
    let (x, y) = value.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// The top-left corner of the window of a class, from the JSON client list.
pub fn client_position(t: &Test, class: &str) -> Option<(i64, i64)> {
    let clients = t.request_json("clients");
    let list = clients.as_array()?;
    let window = list
        .iter()
        .find(|w| w.get("class").and_then(|c| c.as_str()) == Some(class))?;
    let at = window.get("at")?.as_array()?;
    Some((at.first()?.as_i64()?, at.get(1)?.as_i64()?))
}

/// Dispatches and requires the reply `ok`.
macro_rules! d_ok {
    ($t:ident, $arg:expr) => {{
        let __reply = $t.dispatch(::std::convert::AsRef::<str>::as_ref(&$arg));
        ::hyperwm_acceptance::require_ok!($t, &__reply);
    }};
}

/// Requires the reply to a request to be `ok`.
macro_rules! r_ok {
    ($t:ident, $req:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::require_ok!($t, &__reply);
    }};
}

/// Resets the settings, reloads and requires the reply `ok`.
macro_rules! reload_ok {
    ($t:ident) => {{
        let __reply = reload($t);
        ::hyperwm_acceptance::require_ok!($t, &__reply);
    }};
}

/// Requires a probe call to reply `ok`.
macro_rules! p_ok {
    ($t:ident, $arg:expr) => {{
        let __reply = $t.probe(::std::convert::AsRef::<str>::as_ref(&$arg));
        ::hyperwm_acceptance::require_ok!($t, &__reply);
    }};
}

/// Requires a dispatch to be refused (any reply but `ok`).
macro_rules! d_nok {
    ($t:ident, $arg:expr) => {{
        let __reply = $t.dispatch(::std::convert::AsRef::<str>::as_ref(&$arg));
        ::hyperwm_acceptance::require_nok!($t, &__reply);
    }};
}

/// Fatal: the reply to a request contains the text.
macro_rules! a_contains {
    ($t:ident, $req:expr, $needle:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::require_contains!($t, &__reply, $needle);
    }};
}

/// Fatal: the reply to a request does not contain the text.
macro_rules! a_not_contains {
    ($t:ident, $req:expr, $needle:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::require_not_contains!($t, &__reply, $needle);
    }};
}

/// Fatal: the reply to a request starts with the text.
macro_rules! a_starts {
    ($t:ident, $req:expr, $prefix:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::require_starts_with!($t, &__reply, $prefix);
    }};
}

/// Fatal: the text occurs `n` times in the reply to a request.
macro_rules! a_count {
    ($t:ident, $req:expr, $needle:expr, $n:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::require_count!($t, &__reply, $needle, $n);
    }};
}

/// Non-fatal: the reply to a request contains the text.
macro_rules! e_contains {
    ($t:ident, $req:expr, $needle:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::check_contains!($t, &__reply, $needle);
    }};
}

/// Non-fatal: the reply to a request does not contain the text.
macro_rules! e_not_contains {
    ($t:ident, $req:expr, $needle:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::check_not_contains!($t, &__reply, $needle);
    }};
}

/// Non-fatal: the text occurs `n` times in the reply to a request.
macro_rules! e_count {
    ($t:ident, $req:expr, $needle:expr, $n:expr) => {{
        let __reply = $t.request(::std::convert::AsRef::<str>::as_ref(&$req));
        ::hyperwm_acceptance::check_count!($t, &__reply, $needle, $n);
    }};
}

/// Fatal: a boolean condition. The message describes the failure; a passed
/// check is logged with the condition's text.
macro_rules! a_true {
    ($t:ident, $cond:expr, $($msg:tt)+) => {{
        let __cond: bool = $cond;
        if __cond {
            $t.pass(format!("condition held: {}", stringify!($cond)));
        } else {
            let __msg = format!($($msg)+);
            return Err($t.fail(format!("{} at {}:{}", __msg, file!(), line!())));
        }
    }};
}

/// Non-fatal: a boolean condition. The message describes the failure; a
/// passed check is logged with the condition's text.
macro_rules! e_true {
    ($t:ident, $cond:expr, $($msg:tt)+) => {{
        let __cond: bool = $cond;
        if __cond {
            $t.pass(format!("condition held: {}", stringify!($cond)));
        } else {
            let __msg = format!($($msg)+);
            $t.mark_failed(format!("{} at {}:{}", __msg, file!(), line!()));
        }
    }};
}

pub(crate) use {
    a_contains, a_count, a_not_contains, a_starts, a_true, d_nok, d_ok, e_contains, e_count,
    e_not_contains, e_true, p_ok, r_ok, reload_ok,
};
