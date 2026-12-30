// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the window tests: window spawning with ownership of the
//! client processes, configuration shortcuts, and parsers for the text replies
//! of the request socket.

use std::time::Duration;

use hyperwm_acceptance::{Abort, Client, Instance, Test, TestResult, text};

/// What a configuration call may return: nothing or a `Result`.
pub trait Outcome {
    fn outcome(self) -> Result<(), String>;
}

impl Outcome for () {
    fn outcome(self) -> Result<(), String> {
        Ok(())
    }
}

impl<T, E: std::fmt::Display> Outcome for Result<T, E> {
    fn outcome(self) -> Result<(), String> {
        self.map(|_| ()).map_err(|e| e.to_string())
    }
}

/// Runs a dispatcher and requires the reply `ok`.
macro_rules! dsp {
    ($t:expr, $($arg:tt)+) => {{
        let cmd = format!($($arg)+);
        let reply = $t.dispatch(&cmd);
        $t.log(&format!("dispatch {cmd} -> {reply}"));
        hyperwm_acceptance::require_ok!($t, reply);
    }};
}

/// Runs a dispatcher and logs the reply without judging it.
macro_rules! dsp_try {
    ($t:expr, $($arg:tt)+) => {{
        let cmd = format!($($arg)+);
        let reply = $t.dispatch(&cmd);
        $t.log(&format!("dispatch {cmd} -> {reply}"));
        reply
    }};
}

/// Expects every needle to be part of the haystack.
macro_rules! check_all_contain {
    ($t:expr, $hay:expr, [$($needle:expr),+ $(,)?]) => {{
        let hay = $hay;
        $( hyperwm_acceptance::check_contains!($t, hay, $needle); )+
    }};
}

pub(crate) use {check_all_contain, dsp, dsp_try};

/// Owns the client processes of the windows a test opened: a window lives as
/// long as its client process, and the process is killed when the owner is
/// dropped.
#[derive(Default)]
pub struct Wins {
    clients: Vec<Client>,
}

impl Wins {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a window of the given class and waits until it is mapped.
    pub fn spawn(&mut self, t: &mut Test, class: &str) -> TestResult {
        self.spawn_args(t, class, &[])
    }

    /// Opens a window of the given class with extra test window arguments.
    pub fn spawn_args(&mut self, t: &mut Test, class: &str, args: &[&str]) -> TestResult {
        match t.spawn_window(class, args) {
            Some(mut client) => {
                // A close request that arrives before the client's event loop
                // runs is not acted on, so wait until the client reports
                // that it is ready.
                let ready = client.wait_line("ready", Duration::from_secs(5)).is_some();
                self.clients.push(client);
                if ready {
                    Ok(())
                } else {
                    Err(t.fail(format!("the window of class {class} never became ready")))
                }
            }
            None => Err(t.fail(format!("could not spawn a window with class: {class}"))),
        }
    }

    /// Takes over a client started elsewhere.
    pub fn adopt(&mut self, client: Client) {
        self.clients.push(client);
    }

    /// The number of clients owned.
    pub fn len(&self) -> usize {
        self.clients.len()
    }

    /// One owned client, by the order they were added in.
    pub fn get_mut(&mut self, index: usize) -> &mut Client {
        &mut self.clients[index]
    }
}

/// Applies a configuration change of the harness, failing the test with the
/// error text when it does not apply.
pub fn check_cfg<R: Outcome>(t: &mut Test, what: &str, result: R) -> TestResult {
    match result.outcome() {
        Ok(()) => {
            t.log(format!("config: {what}"));
            Ok(())
        }
        Err(e) => Err(t.fail(format!("config {what} failed: {e}"))),
    }
}

/// Sets a classic option and applies the configuration.
pub fn cfg_set(t: &mut Test, option: &str, value: &str) -> TestResult {
    let r = t.config().set(option, value);
    check_cfg(t, &format!("{option} = {value}"), r)?;
    apply(t)
}

/// Appends an entry to a list (a rule, a bind, a monitor rule) and applies the
/// configuration.
pub fn push(t: &mut Test, list: &str, fields: &[(&str, &str)]) -> TestResult {
    let r = t.config().push_list(list, fields);
    check_cfg(t, &format!("{list} += {fields:?}"), r)?;
    apply(t)
}

/// Appends a window rule without a name.
pub fn window_rule(t: &mut Test, fields: &[(&str, &str)]) -> TestResult {
    push(t, "window-rules", fields)
}

/// Appends fields to a named window rule; entries with one name merge.
pub fn named_window_rule(t: &mut Test, name: &str, fields: &[(&str, &str)]) -> TestResult {
    let mut all: Vec<(&str, &str)> = vec![("name", name)];
    all.extend_from_slice(fields);
    push(t, "window-rules", &all)
}

/// Appends a workspace rule.
pub fn workspace_rule(t: &mut Test, fields: &[(&str, &str)]) -> TestResult {
    push(t, "workspace-rules", fields)
}

/// Makes the compositor read the configuration again.
pub fn apply(t: &mut Test) -> TestResult {
    let r = t.config().apply();
    check_cfg(t, "apply", r)
}

/// Drops every change a test made and loads the base configuration again.
pub fn reload_base(t: &mut Test) -> TestResult {
    let r = t.config().reset_to_base();
    check_cfg(t, "reset to the base configuration", r)?;
    apply(t)
}

/// The reply of `activewindow`.
pub fn active(t: &Instance) -> String {
    t.request("activewindow")
}

/// The reply of `clients`.
pub fn clients(t: &Instance) -> String {
    t.request("clients")
}

/// The block of one window in a `clients` reply.
pub fn client_block(clients: &str, class: &str) -> Option<String> {
    clients
        .split("\n\n")
        .find(|block| text::attribute(block, "class") == class)
        .map(str::to_string)
}

/// Whether the active window has the class and the fullscreen state (the last
/// digit of the `fullscreen` attribute).
pub fn is_active_window(t: &Instance, class: &str, fullscreen: char) -> bool {
    let reply = active(t);
    let window_class = text::attribute(&reply, "class");
    let window_fullscreen = text::attribute(&reply, "fullscreen")
        .chars()
        .last()
        .unwrap_or('?');
    window_class == class && window_fullscreen == fullscreen
}

/// Waits (5 s) until the active window has the class and fullscreen state.
pub fn wait_for_active_window(t: &Instance, class: &str, fullscreen: char) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        is_active_window(t, class, fullscreen)
    })
}

/// The size of the active window as `(width, height)`.
pub fn active_size(t: &Instance) -> Option<(i32, i32)> {
    let reply = active(t);
    let size = text::attribute(&reply, "size");
    let (w, h) = size.split_once(',')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

/// Starts a window that asks for its own activation when told to (the
/// `activate` command on its stdin), and waits until it is mapped.
pub fn spawn_activating(t: &mut Test, wins: &mut Wins, class: &str) -> Result<usize, Abort> {
    let before = t.window_count();
    let client = match t.spawn_client(
        "hyperwm-acceptance-group-window",
        &["--activating-client", "--class", class],
    ) {
        Ok(c) => c,
        Err(e) => {
            return Err(t.fail(format!(
                "could not start the activating client for class {class}: {e}"
            )));
        }
    };
    wins.adopt(client);
    let index = wins.len() - 1;
    if !t.wait_until_windows(before + 1) {
        return Err(t.fail(format!("window of class {class} did not appear")));
    }
    if wins
        .get_mut(index)
        .wait_line("ready", Duration::from_secs(5))
        .is_none()
    {
        return Err(t.fail(format!("window of class {class} never became ready")));
    }
    Ok(index)
}

/// Tells the activating window to request its activation and waits until the
/// request went out (its line carries the serial the request used).
pub fn request_activation(t: &mut Test, wins: &mut Wins, index: usize) -> TestResult {
    let client = wins.get_mut(index);
    client.send("activate");
    let line = client.wait_line("activate-sent", Duration::from_secs(5));
    let seen = client.lines_so_far();
    match line {
        Some(line) => {
            t.log(format!(
                "activation requested: {line}; lines so far: {seen:?}"
            ));
            Ok(())
        }
        None => Err(t.fail(format!(
            "the activating window did not report its request; lines so far: {seen:?}"
        ))),
    }
}

/// Starts a window of a client that declares its window geometry as toolkit
/// applications do, and waits until it is mapped and ready.
pub fn spawn_geometry(t: &mut Test, wins: &mut Wins, class: &str) -> TestResult {
    let before = t.window_count();
    let client = match t.spawn_client(
        "hyperwm-acceptance-group-window",
        &["--geometry-client", "--class", class],
    ) {
        Ok(c) => c,
        Err(e) => {
            return Err(t.fail(format!(
                "could not start the geometry client for class {class}: {e}"
            )));
        }
    };
    wins.adopt(client);
    let index = wins.len() - 1;
    if !t.wait_until_windows(before + 1) {
        return Err(t.fail(format!("window of class {class} did not appear")));
    }
    if wins
        .get_mut(index)
        .wait_line("ready", Duration::from_secs(5))
        .is_none()
    {
        return Err(t.fail(format!("window of class {class} never became ready")));
    }
    Ok(())
}
