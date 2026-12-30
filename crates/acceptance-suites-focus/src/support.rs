// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the focus, layer, drag, snap, placement and swallow
//! suites: client lifetime management, dispatcher and probe calls that must
//! answer `ok`, readers for the text replies of the request socket, output
//! creation and a few polling waits.

use std::time::Duration;

use hyperwm_acceptance::{Abort, Client, Json, Test, TestResult, require_ok};

/// The clients a test started. A client is killed when it is dropped, so a
/// window or layer stays mapped for as long as its handle is kept here; the
/// handles are dropped when the test function returns.
#[derive(Default)]
pub struct Keep {
    clients: Vec<Client>,
}

impl Keep {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a test window with the given class and keeps its client.
    pub fn window(&mut self, t: &mut Test, class: &str) -> TestResult {
        self.window_with(t, class, &[])
    }

    /// Starts a test window with extra command line arguments.
    pub fn window_with(&mut self, t: &mut Test, class: &str, args: &[&str]) -> TestResult {
        match t.spawn_window(class, args) {
            Some(client) => {
                self.clients.push(client);
                Ok(())
            }
            None => Err(t.fail(format!("window with class {class} did not spawn"))),
        }
    }

    /// Starts a test layer surface and keeps its client.
    pub fn layer(&mut self, t: &mut Test, namespace: &str, args: &[&str]) -> TestResult {
        match t.spawn_layer(namespace, args) {
            Some(client) => {
                self.clients.push(client);
                Ok(())
            }
            None => Err(t.fail(format!("layer {namespace} did not spawn"))),
        }
    }

    /// How many clients are kept.
    pub fn len(&self) -> usize {
        self.clients.len()
    }

    /// Whether no client is kept.
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }

    /// Sends a command line to the kept client at `index`; false when there
    /// is no such client or its input is closed.
    pub fn send(&mut self, index: usize, line: &str) -> bool {
        self.clients
            .get_mut(index)
            .is_some_and(|client| client.send(line))
    }

    /// Keeps a client the test started itself.
    pub fn adopt(&mut self, client: Client) {
        self.clients.push(client);
    }

    /// Drops (and so kills) every kept client.
    pub fn clear(&mut self) {
        self.clients.clear();
    }
}

/// Runs a dispatcher in the classic syntax and requires the reply `ok`.
pub fn dsp(t: &mut Test, command: &str) -> TestResult {
    let reply = t.dispatch(command);
    require_ok!(t, reply);
    Ok(())
}

/// Runs a probe command and requires the reply `ok`.
pub fn probe(t: &mut Test, command: &str) -> TestResult {
    let reply = t.probe(command);
    require_ok!(t, reply);
    Ok(())
}

/// Sets classic-named options, then applies them.
pub fn set_options(t: &mut Test, options: &[(&str, &str)]) -> TestResult {
    for (option, value) in options {
        if let Err(e) = t.config().set(option, value) {
            return Err(t.fail(format!("setting {option} = {value} failed: {e}")));
        }
    }
    apply(t)
}

/// Sends the reload request that puts the written settings into effect.
pub fn apply(t: &mut Test) -> TestResult {
    if let Err(e) = t.config().apply() {
        return Err(t.fail(format!("applying the configuration failed: {e}")));
    }
    Ok(())
}

/// Appends one entry to a list setting (window rules, monitor rules, ...) and
/// applies the configuration.
pub fn push_entry(t: &mut Test, list: &str, fields: &[(&str, &str)]) -> TestResult {
    if let Err(e) = t.config().push_list(list, fields) {
        return Err(t.fail(format!("adding an entry to {list} failed: {e}")));
    }
    apply(t)
}

/// Adds a rule for a monitor and applies it. A later rule for the same output
/// updates the fields it names and keeps the others.
pub fn monitor_rule(t: &mut Test, output: &str, extra: &[(&str, &str)]) -> TestResult {
    let mut fields: Vec<(&str, &str)> = vec![("output", output)];
    fields.extend_from_slice(extra);
    push_entry(t, "monitors", &fields)
}

/// The value of a tab-indented `name: value` line in a window, monitor or
/// workspace reply; the empty string when the line is missing.
pub fn attr(reply: &str, name: &str) -> String {
    let needle = format!("\t{name}: ");
    match reply.find(&needle) {
        Some(pos) => reply[pos + needle.len()..]
            .split('\n')
            .next()
            .unwrap_or("")
            .to_string(),
        None => String::new(),
    }
}

/// How many times `needle` occurs in `hay`.
pub fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

/// The address of the window an `activewindow` reply describes (the text
/// between `Window ` and ` ->`); `None` for any other reply.
pub fn window_address(reply: &str) -> Option<String> {
    let rest = reply.strip_prefix("Window ")?;
    let end = rest.find(" ->")?;
    Some(rest[..end].to_string())
}

/// The block of one window in a `clients` reply, found by its class.
pub fn window_block(clients: &str, class: &str) -> Option<String> {
    let class_pos = clients.find(&format!("\tclass: {class}\n"))?;
    let start = clients[..class_pos].rfind("Window ").unwrap_or(0);
    let end = clients[class_pos..]
        .find("\n\n")
        .map(|e| class_pos + e)
        .unwrap_or(clients.len());
    Some(clients[start..end].to_string())
}

/// Parses an `x,y` value.
pub fn parse_pair(value: &str) -> Option<(i64, i64)> {
    let (x, y) = value.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// The position and size of the focused window.
pub fn active_geometry(t: &Test) -> Option<((i64, i64), (i64, i64))> {
    let reply = t.request("activewindow");
    Some((
        parse_pair(&attr(&reply, "at"))?,
        parse_pair(&attr(&reply, "size"))?,
    ))
}

/// The position and size of the window with the given class.
pub fn window_geometry(t: &Test, class: &str) -> Option<((i64, i64), (i64, i64))> {
    let block = window_block(&t.request("clients"), class)?;
    Some((
        parse_pair(&attr(&block, "at"))?,
        parse_pair(&attr(&block, "size"))?,
    ))
}

/// The cursor position as reported by the `cursorpos` request.
pub fn cursor_pos(t: &Test) -> Option<(i64, i64)> {
    parse_pair(&t.request("cursorpos"))
}

/// The JSON entry of a monitor (disabled ones included), by name.
pub fn monitor_json(t: &Test, name: &str) -> Option<Json> {
    let monitors = t.request_json("monitors all");
    monitors
        .as_array()?
        .iter()
        .find(|m| m["name"].as_str() == Some(name))
        .cloned()
}

/// The name of the monitor with the given numeric id.
pub fn monitor_name_by_id(t: &Test, id: i64) -> Option<String> {
    let monitors = t.request_json("monitors all");
    monitors
        .as_array()?
        .iter()
        .find(|m| m["id"].as_i64() == Some(id))
        .and_then(|m| m["name"].as_str().map(str::to_string))
}

/// The name of the monitor the window with the given class sits on.
pub fn window_monitor_name(t: &Test, class: &str) -> Option<String> {
    let block = window_block(&t.request("clients"), class)?;
    let id: i64 = attr(&block, "monitor").parse().ok()?;
    monitor_name_by_id(t, id)
}

/// Creates a headless output and waits until it is listed.
pub fn create_output(t: &mut Test, name: &str) -> TestResult {
    let reply = t.request(&format!("output create headless {name}"));
    require_ok!(t, reply);
    let listed = t.wait_for(Duration::from_secs(5), || {
        t.request("monitors all").contains(name)
    });
    if !listed {
        return Err(t.fail(format!("output {name} was not listed after it was created")));
    }
    Ok(())
}

/// Removes a headless output if it exists; the reply is ignored because this
/// runs as cleanup.
pub fn remove_output(t: &Test, name: &str) {
    if t.request("monitors all").contains(name) {
        let _ = t.request(&format!("output remove {name}"));
        t.wait_for(Duration::from_secs(5), || {
            !t.request("monitors all").contains(name)
        });
    }
}

/// Waits until a monitor is listed as enabled (the plain `monitors` request
/// lists enabled outputs only).
pub fn wait_monitor_enabled(t: &Test, name: &str) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        t.request("monitors").contains(name)
    })
}

/// Polls the probe commands until they all answer `ok` (or five seconds
/// pass) and returns the last reply: `ok` or the text of the failing check.
/// Only observes: nothing is refocused or moved while waiting.
pub fn wait_probes(t: &Test, checks: &[String]) -> String {
    let mut last = String::new();
    t.wait_for(Duration::from_secs(5), || {
        for check in checks {
            let reply = t.probe(check);
            if reply != "ok" {
                last = reply;
                return false;
            }
        }
        last = "ok".to_string();
        true
    });
    last
}

/// Waits until a window has both keyboard and pointer focus.
pub fn wait_window_focus(t: &Test, class: &str) -> String {
    wait_probes(
        t,
        &[
            format!("check_keyboard_focus_window {class}"),
            format!("check_pointer_focus_window {class}"),
        ],
    )
}

/// Waits until a layer surface has both keyboard and pointer focus.
pub fn wait_layer_focus(t: &Test, namespace: &str) -> String {
    wait_probes(
        t,
        &[
            format!("check_keyboard_focus_layer {namespace}"),
            format!("check_pointer_focus_layer {namespace}"),
        ],
    )
}

/// Waits until the focused window has the given class and fullscreen state
/// (the digit of the `fullscreen` line of the `activewindow` reply).
pub fn wait_active_window(t: &Test, class: &str, fullscreen: char) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        is_active_window(t, class, fullscreen)
    })
}

/// Whether the focused window has the given class and fullscreen state.
pub fn is_active_window(t: &Test, class: &str, fullscreen: char) -> bool {
    let reply = t.request("activewindow");
    attr(&reply, "class") == class && attr(&reply, "fullscreen").ends_with(fullscreen)
}

/// Fails the test with `message` unless `ok` is true; the abort marker is
/// returned so callers can write `return Err(...)`.
pub fn fail_unless(t: &mut Test, ok: bool, message: &str) -> Result<(), Abort> {
    if ok { Ok(()) } else { Err(t.fail(message)) }
}
