// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The suites of the group `embed`: HyperWM's shell embedding interface,
//! checked from outside the compositor process.
//!
//! Each suite runs against its own shell compositor
//! (`hyperwm-acceptance-shell-compositor`), whose embedded test shell
//! ([`crate::shell`]) journals what it sees; the suites read the journal and
//! the shell's state through the request `testshell` ([`crate::ipc`]) and
//! drive the shell through its `testshell:*` dispatchers. The suites that
//! panic the shell or end the compositor are suites of their own, so that
//! every one of them starts from a fresh compositor (the runner starts one
//! compositor per suite, so a test that panics the shell, exhausts the
//! restart policy or ends the compositor cannot share a suite with the
//! others):
//!
//! - `shell_embedding`: registration, dispatchers, events, input offered
//!   first, host queries, window effects, presented frames;
//! - `shell_panic_restart`: a panic in a shell dispatcher restarts the shell;
//! - `shell_restart_limit`: panics beyond the restart policy leave the shell
//!   down while the compositor keeps working;
//! - `shell_exit`: the shell is unregistered when the compositor exits;
//! - `shell_contract_1_6`: typed options agree with `getoption`, the
//!   workspace rules with `workspacerules`, and `config-reloaded` follows a
//!   reload;
//! - `shell_output_overrides`: the shell's output overrides change the
//!   layout and the windows' geometry, write nothing to the settings files and go with the
//!   shell object (it panics the shell, so it is a suite of its own);
//! - `shell_pointer_input`: the test shell has what a desktop shell has (an
//!   element over the whole output on the desktop layer, a panel strip) and
//!   keeps pointer input only over elements on or above the layer
//!   `Host::input_layer_at` names, so a press over a window reaches the
//!   window, a press on the bare desktop or on the panel is the shell's, and
//!   a press where the panel would be reaches an exclusive fullscreen client;
//! - `shell_animation`: a shell that asks for another frame with every render
//!   gets frames at a usable rate, and the frames stop when it stops asking.
//!
//! The base output HEADLESS-2 is created over IPC after the shell has been
//! registered, so the snapshot handed to `registered()` at startup is empty
//! and the shell learns the output from its `output-added` event; the
//! startup test therefore accepts either route, logs which one was taken
//! and, in both cases, requires the host's own view of the outputs to name
//! HEADLESS-2.

use std::collections::BTreeMap;
use std::time::Duration;

use hyperwm_acceptance::{
    Client, CompositorKind, InstanceOptions, Json, Need, Suite, Test, TestCase, TestResult, check,
    check_contains, check_eq, check_ne, check_not_contains, require, require_eq,
};

use crate::journal;
use crate::shell::{MAX_RESTARTS, SHELL_NAME};

/// How long the suites wait for something the compositor does
/// asynchronously.
const WAIT: Duration = Duration::from_secs(5);

/// Evdev keycode of KEY_A (consumed by the shell in the input test).
const KEY_A: u32 = 30;
/// Evdev keycode of KEY_S (passed on by the shell in the input test).
const KEY_S: u32 = 31;
/// The offset between evdev keycodes and the xkb keycodes the probe's
/// `keybind` takes.
const XKB_OFFSET: u32 = 8;

/// The suites of the group `embed`.
pub fn suites() -> Vec<Suite> {
    vec![
        Suite {
            name: "shell_embedding",
            options: shell_options,
            tests: vec![
                TestCase::new("registers_once_at_startup", registers_once_at_startup)
                    .needs(Need::Shell),
                TestCase::new("shell_dispatcher_answers", shell_dispatcher_answers)
                    .needs(Need::Shell),
                TestCase::new("window_events_reach_shell", window_events_reach_shell)
                    .needs(Need::Shell),
                TestCase::new("input_offered_to_shell_first", input_offered_to_shell_first)
                    .needs(Need::Shell)
                    .needs(Need::Probe),
                TestCase::new("host_queries_agree_with_ipc", host_queries_agree_with_ipc)
                    .needs(Need::Shell),
                TestCase::new(
                    "shell_runs_compositor_dispatcher",
                    shell_runs_compositor_dispatcher,
                )
                .needs(Need::Shell),
                TestCase::new("window_effects_offered", window_effects_offered).needs(Need::Shell),
                TestCase::new("presented_frames_reach_shell", presented_frames_reach_shell)
                    .needs(Need::Shell)
                    .needs(Need::Render),
            ],
        },
        Suite {
            name: "shell_panic_restart",
            options: shell_options,
            tests: vec![
                TestCase::new(
                    "panic_in_dispatcher_restarts_shell",
                    panic_in_dispatcher_restarts_shell,
                )
                .needs(Need::Shell),
            ],
        },
        Suite {
            name: "shell_restart_limit",
            options: shell_options,
            tests: vec![
                TestCase::new(
                    "panics_beyond_policy_leave_shell_down",
                    panics_beyond_policy_leave_shell_down,
                )
                .needs(Need::Shell),
            ],
        },
        Suite {
            name: "shell_contract_1_6",
            options: shell_options,
            tests: vec![
                TestCase::new("options_agree_with_getoption", options_agree_with_getoption)
                    .needs(Need::Shell),
                TestCase::new(
                    "workspace_rules_agree_with_ipc_after_reload",
                    workspace_rules_agree_with_ipc_after_reload,
                )
                .needs(Need::Shell),
            ],
        },
        Suite {
            name: "shell_output_overrides",
            options: shell_options,
            tests: vec![
                TestCase::new(
                    "output_overrides_apply_and_are_transient",
                    output_overrides_apply_and_are_transient,
                )
                .needs(Need::Shell),
            ],
        },
        Suite {
            name: "shell_pointer_input",
            options: shell_options,
            tests: vec![
                TestCase::new(
                    "press_over_window_reaches_window",
                    press_over_window_reaches_window,
                )
                .needs(Need::Shell)
                .needs(Need::Probe)
                .needs(Need::Render),
                TestCase::new(
                    "press_on_bare_desktop_is_shells",
                    press_on_bare_desktop_is_shells,
                )
                .needs(Need::Shell)
                .needs(Need::Probe)
                .needs(Need::Render),
                TestCase::new(
                    "press_on_panel_over_window_is_shells",
                    press_on_panel_over_window_is_shells,
                )
                .needs(Need::Shell)
                .needs(Need::Probe)
                .needs(Need::Render),
                TestCase::new(
                    "press_where_panel_would_be_reaches_fullscreen_client",
                    press_where_panel_would_be_reaches_fullscreen_client,
                )
                .needs(Need::Shell)
                .needs(Need::Probe)
                .needs(Need::Render),
            ],
        },
        Suite {
            name: "shell_animation",
            options: shell_options,
            tests: vec![
                TestCase::new(
                    "animation_gets_frames_and_stops",
                    animation_gets_frames_and_stops,
                )
                .needs(Need::Shell)
                .needs(Need::Render),
            ],
        },
        Suite {
            name: "shell_exit",
            options: shell_options,
            tests: vec![
                TestCase::new("unregistering_at_exit", unregistering_at_exit).needs(Need::Shell),
            ],
        },
    ]
}

/// Every suite runs on the shell compositor with the base configuration.
fn shell_options() -> InstanceOptions {
    InstanceOptions {
        compositor: CompositorKind::Shell,
        ..InstanceOptions::default()
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// The journal lines that start with `prefix`, or `None` when the reply is
/// not a journal (no shell compositor, IPC failure).
fn journal_lines(t: &Test, prefix: &str) -> Option<Vec<String>> {
    let reply = t.request(&format!("testshell journal {prefix}"));
    let mut lines = reply.lines();
    let header = lines.next()?;
    let count: usize = header.strip_prefix("journal ")?.parse().ok()?;
    let lines: Vec<String> = lines.map(str::to_string).collect();
    (lines.len() == count).then_some(lines)
}

/// The journal lines that start with `prefix`; logs and returns an empty
/// list when the journal cannot be read.
fn journal(t: &Test, prefix: &str) -> Vec<String> {
    match journal_lines(t, prefix) {
        Some(lines) => lines,
        None => {
            t.log("the testshell journal could not be read");
            Vec::new()
        }
    }
}

/// Waits until a journal line starting with `prefix` contains every one of
/// `needles`; returns that line.
fn wait_journal(t: &Test, prefix: &str, needles: &[&str]) -> Option<String> {
    let mut found = None;
    t.wait_for(WAIT, || {
        found = journal_lines(t, prefix).and_then(|lines| {
            lines
                .into_iter()
                .find(|line| needles.iter().all(|n| line.contains(n)))
        });
        found.is_some()
    });
    found
}

/// The `testshell state` reply as a map.
fn shell_state(t: &Test) -> BTreeMap<String, String> {
    t.request("testshell state")
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// One value of the shell state (`""` when absent).
fn state_value(t: &Test, key: &str) -> String {
    shell_state(t).get(key).cloned().unwrap_or_default()
}

/// The value of `key=` in a journal line (`""` when absent).
fn field(line: &str, key: &str) -> String {
    let prefix = format!("{key}=");
    line.split(' ')
        .find_map(|part| part.strip_prefix(prefix.as_str()))
        .unwrap_or_default()
        .to_string()
}

/// The JSON a `host <n> <query> <json>` journal line carries.
fn host_answer(line: &str) -> Json {
    let json = line.splitn(4, ' ').nth(3).unwrap_or_default();
    serde_json::from_str(json).unwrap_or(Json::Null)
}

/// Runs `testshell:host <query>` and returns the answer the newest journal
/// line carries.
fn host_query(t: &mut Test, query: &str) -> Json {
    let reply = t.dispatch(&format!("testshell:host {query}"));
    if reply != "ok" {
        t.log(format!("testshell:host {query} replied: {reply}"));
        return Json::Null;
    }
    let lines = journal(t, "host ");
    lines
        .iter()
        .rev()
        .find(|line| line.split(' ').nth(2) == Some(query))
        .map(|line| host_answer(line))
        .unwrap_or(Json::Null)
}

/// The window address (`0x...`) of the client whose class is `class`.
fn client_address(t: &Test, class: &str) -> Option<String> {
    let clients = t.request_json("clients");
    clients.as_array()?.iter().find_map(|c| {
        (c["class"].as_str() == Some(class)).then(|| c["address"].as_str().map(str::to_string))?
    })
}

/// A JSON number as `f64` (`NaN` when it is none, so comparisons fail).
fn num(value: &Json) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

// ---------------------------------------------------------------------------
// shell_embedding
// ---------------------------------------------------------------------------

/// The shell registers once when the compositor starts: one shell object,
/// built against a contract the host serves, with no restarts; it knows the
/// output HEADLESS-2 (from its snapshot, or from the output-added event when
/// the output was created after the registration).
fn registers_once_at_startup(t: &mut Test) -> TestResult {
    let registered = journal(t, "registered ");
    require_eq!(t, registered.len(), 1);
    let line = registered[0].clone();
    t.log(format!("registration: {line}"));
    check!(
        t,
        line.starts_with("registered 0 "),
        "the first shell object registered"
    );
    check_eq!(t, field(&line, "name"), SHELL_NAME.to_string());
    check_eq!(t, field(&line, "restarts"), "0".to_string());

    let contract = field(&line, "contract");
    let host_contract = field(&line, "host_contract");
    check_eq!(
        t,
        contract,
        format!(
            "{}.{}",
            hyperwm_embed::CONTRACT_VERSION.major,
            hyperwm_embed::CONTRACT_VERSION.minor
        )
    );
    let parse = |v: &str| -> Option<(u32, u32)> {
        let (a, b) = v.split_once('.')?;
        Some((a.parse().ok()?, b.parse().ok()?))
    };
    let shell = parse(&contract);
    let host = parse(&host_contract);
    require!(
        t,
        shell.is_some() && host.is_some(),
        "contract versions parse: {contract} {host_contract}"
    );
    let (shell, host) = (shell.unwrap_or_default(), host.unwrap_or_default());
    check!(
        t,
        host.0 == shell.0 && host.1 >= shell.1,
        "the host contract {host_contract} serves the shell's {contract}"
    );

    let info = host_query(t, "info");
    check_eq!(
        t,
        info["contract"].as_str().unwrap_or_default().to_string(),
        host_contract
    );
    check_eq!(
        t,
        info["signature"].as_str().unwrap_or_default().to_string(),
        t.signature().to_string()
    );
    check_eq!(
        t,
        info["socket"].as_str().unwrap_or_default().to_string(),
        t.wayland_display().to_string()
    );

    let in_snapshot = field(&line, "outputs")
        .split(',')
        .any(|o| o == "HEADLESS-2");
    let added = wait_journal(t, "event 0 output-added", &["name=HEADLESS-2"]).is_some();
    check!(
        t,
        in_snapshot || added,
        "the shell knows HEADLESS-2 (snapshot outputs: {}, output-added event: {added})",
        field(&line, "outputs")
    );
    check_contains!(t, t.request("monitors"), "HEADLESS-2");
    let outputs = host_query(t, "outputs").to_string();
    check_contains!(t, outputs, "HEADLESS-2");

    let state = shell_state(t);
    check_eq!(
        t,
        state.get("active").cloned().unwrap_or_default(),
        "1".to_string()
    );
    check_eq!(
        t,
        state.get("restarts").cloned().unwrap_or_default(),
        "0".to_string()
    );
    check_eq!(
        t,
        state.get("created").cloned().unwrap_or_default(),
        "1".to_string()
    );
    check_eq!(
        t,
        state.get("registered").cloned().unwrap_or_default(),
        "1".to_string()
    );
    check_eq!(
        t,
        state.get("name").cloned().unwrap_or_default(),
        SHELL_NAME.to_string()
    );
    Ok(())
}

/// A dispatcher the shell registered answers through the `dispatch`
/// request (and through hyperctl): success replies `ok`, the shell's error
/// text comes back as the reply, an unknown dispatcher does not succeed.
fn shell_dispatcher_answers(t: &mut Test) -> TestResult {
    check_eq!(
        t,
        t.dispatch("testshell:echo hello shell"),
        "ok".to_string()
    );
    let echoed = wait_journal(t, "dispatch ", &["testshell:echo hello shell"]);
    check!(t, echoed.is_some(), "the shell journaled the echo");

    check_eq!(
        t,
        t.dispatch("testshell:fail the shell says no"),
        "the shell says no".to_string()
    );

    let out = t.hyperctl(&["dispatch", "testshell:echo", "from-hyperctl"]);
    t.log(format!(
        "hyperctl: status {:?} stdout {:?} stderr {:?}",
        out.status, out.stdout, out.stderr
    ));
    check_contains!(t, out.stdout, "ok");
    check!(
        t,
        wait_journal(t, "dispatch ", &["testshell:echo from-hyperctl"]).is_some(),
        "the shell journaled the echo sent by hyperctl"
    );

    check_ne!(
        t,
        t.dispatch("testshell:no-such-dispatcher x"),
        "ok".to_string()
    );
    check_ne!(
        t,
        t.dispatch("testshell:consume-key not-a-number"),
        "ok".to_string()
    );
    Ok(())
}

/// Window open and close events reach the shell with the window's class and
/// the address `clients` shows.
fn window_events_reach_shell(t: &mut Test) -> TestResult {
    let window = t.spawn_window("embed-events", &[]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());

    let opened = wait_journal(t, "event ", &["window-opened", "class=embed-events"]);
    require!(
        t,
        opened.is_some(),
        "the shell received window-opened for embed-events"
    );
    let opened = opened.unwrap_or_default();
    let id = field(&opened, "id");
    check_eq!(t, Some(id.clone()), client_address(t, "embed-events"));

    check!(
        t,
        window.send("quit"),
        "the test window takes the quit command"
    );
    let closed = wait_journal(t, "event ", &["window-closed", &format!("id={id}")]);
    require!(
        t,
        closed.is_some(),
        "the shell received window-closed for {id}"
    );
    check_eq!(
        t,
        field(&closed.unwrap_or_default(), "class"),
        "embed-events".to_string()
    );
    check!(t, t.wait_until_windows(0), "no window is left");
    Ok(())
}

/// Input is offered to the shell before clients: a key the shell consumes
/// never reaches the focused test window, a key it passes on does; the
/// shell is offered both.
fn input_offered_to_shell_first(t: &mut Test) -> TestResult {
    let window = t.spawn_window("embed-keys", &[]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());
    require!(
        t,
        window.wait_line("keyboard-enter", WAIT).is_some(),
        "the test window has the keyboard focus"
    );

    check_contains!(t, t.probe("capabilities"), "shell=1");
    check_eq!(
        t,
        t.dispatch(&format!("testshell:consume-key {KEY_A}")),
        "ok".to_string()
    );
    check_eq!(t, state_value(t, "consume"), KEY_A.to_string());

    for (key, press) in [(KEY_A, 1), (KEY_A, 0), (KEY_S, 1), (KEY_S, 0)] {
        let reply = t.probe(&format!("keybind {press} 0 {}", key + XKB_OFFSET));
        check_eq!(t, reply, "ok".to_string());
    }

    check!(
        t,
        window
            .wait_line(&format!("key {KEY_S} pressed"), WAIT)
            .is_some(),
        "the passed key reached the window (press)"
    );
    check!(
        t,
        window
            .wait_line(&format!("key {KEY_S} released"), WAIT)
            .is_some(),
        "the passed key reached the window (release)"
    );
    t.sync(2);
    let lines = window.lines_so_far().join("\n");
    check_not_contains!(t, lines, format!("key {KEY_A} "));

    for (key, state, answer) in [
        (KEY_A, "pressed", "consumed"),
        (KEY_A, "released", "consumed"),
        (KEY_S, "pressed", "passed"),
        (KEY_S, "released", "passed"),
    ] {
        let wanted = format!("key {key} {state} {answer}");
        check!(
            t,
            wait_journal(t, "input ", &[wanted.as_str()]).is_some(),
            "the shell was offered: {wanted}"
        );
    }

    check_eq!(
        t,
        t.dispatch("testshell:consume-key clear"),
        "ok".to_string()
    );
    Ok(())
}

/// What the shell's host queries answer (outputs, windows, workspaces)
/// agrees with `j/monitors`, `j/clients` and `j/workspaces`.
fn host_queries_agree_with_ipc(t: &mut Test) -> TestResult {
    let window = t.spawn_window("embed-host", &["--title", "host query window"]);
    require!(t, window.is_some(), "the test window maps");
    let _window = window;

    // outputs
    let outputs = host_query(t, "outputs");
    let monitors = t.request_json("monitors");
    require!(
        t,
        outputs.is_array() && monitors.is_array(),
        "both output lists are JSON arrays"
    );
    let enabled: Vec<&Json> = outputs
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["enabled"].as_bool() == Some(true))
        .collect();
    let monitors = monitors.as_array().cloned().unwrap_or_default();
    check_eq!(t, enabled.len(), monitors.len());
    for m in &monitors {
        let name = m["name"].as_str().unwrap_or_default();
        let Some(o) = enabled.iter().find(|o| o["name"].as_str() == Some(name)) else {
            t.mark_failed(format!("the shell does not see the enabled output {name}"));
            continue;
        };
        check_eq!(t, o["id"].as_i64(), m["id"].as_i64());
        check_eq!(t, num(&o["x"]).round(), num(&m["x"]));
        check_eq!(t, num(&o["y"]).round(), num(&m["y"]));
        check_eq!(t, o["width"].as_i64(), m["width"].as_i64());
        check_eq!(t, o["height"].as_i64(), m["height"].as_i64());
        check_eq!(
            t,
            o["active_workspace"].as_i64(),
            m["activeWorkspace"]["id"].as_i64()
        );
    }

    // windows
    let windows = host_query(t, "windows");
    let clients = t.request_json("clients");
    let clients: Vec<Json> = clients
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c["mapped"].as_bool() != Some(false))
        .collect();
    let windows = windows.as_array().cloned().unwrap_or_default();
    check_eq!(t, windows.len(), clients.len());
    for c in &clients {
        let address = c["address"].as_str().unwrap_or_default();
        let Some(w) = windows
            .iter()
            .find(|w| w["address"].as_str() == Some(address))
        else {
            t.mark_failed(format!("the shell does not see the window {address}"));
            continue;
        };
        check_eq!(t, w["class"].as_str(), c["class"].as_str());
        check_eq!(t, w["title"].as_str(), c["title"].as_str());
        check_eq!(t, w["pid"].as_i64(), c["pid"].as_i64());
        check_eq!(t, w["workspace"].as_i64(), c["workspace"]["id"].as_i64());
        check_eq!(t, num(&w["x"]).round(), num(&c["at"][0]));
        check_eq!(t, num(&w["y"]).round(), num(&c["at"][1]));
        check_eq!(t, num(&w["width"]).round(), num(&c["size"][0]));
        check_eq!(t, num(&w["height"]).round(), num(&c["size"][1]));
        check_eq!(t, w["floating"].as_bool(), c["floating"].as_bool());
    }
    check!(
        t,
        windows
            .iter()
            .any(|w| w["class"].as_str() == Some("embed-host")
                && w["title"].as_str() == Some("host query window")),
        "the shell sees the test window with its class and title"
    );

    // workspaces
    let workspaces = host_query(t, "workspaces");
    let ipc_workspaces = t.request_json("workspaces");
    let workspaces = workspaces.as_array().cloned().unwrap_or_default();
    let ipc_workspaces = ipc_workspaces.as_array().cloned().unwrap_or_default();
    require!(
        t,
        !ipc_workspaces.is_empty(),
        "j/workspaces lists workspaces"
    );
    for ws in &ipc_workspaces {
        let name = ws["name"].as_str().unwrap_or_default();
        let Some(w) = workspaces.iter().find(|w| w["name"].as_str() == Some(name)) else {
            t.mark_failed(format!("the shell does not see the workspace {name}"));
            continue;
        };
        if let Some(id) = ws["id"].as_i64() {
            check_eq!(t, w["id"].as_i64(), Some(id));
        }
        check_eq!(t, w["windows"].as_i64(), ws["windows"].as_i64());
        check_eq!(t, w["output"].as_i64(), ws["monitorID"].as_i64());
    }
    check_eq!(t, workspaces.len(), ipc_workspaces.len());

    // the cursor
    let cursor = host_query(t, "cursor");
    let ipc_cursor = t.request_json("cursorpos");
    check_eq!(t, num(&cursor["x"]).round(), num(&ipc_cursor["x"]));
    check_eq!(t, num(&cursor["y"]).round(), num(&ipc_cursor["y"]));
    Ok(())
}

/// The shell runs a compositor dispatcher through the host, and the change
/// shows over IPC.
fn shell_runs_compositor_dispatcher(t: &mut Test) -> TestResult {
    check_eq!(
        t,
        t.dispatch("testshell:dispatch workspace 3"),
        "ok".to_string()
    );
    let active = t.request_json("activeworkspace");
    check_eq!(t, active["id"].as_i64(), Some(3));
    check!(
        t,
        wait_journal(t, "host ", &["dispatch workspace 3 -> ok"]).is_some(),
        "the shell journaled the result of its dispatch"
    );
    let changed = wait_journal(t, "event ", &["workspace-activated", "id=3"]);
    check!(
        t,
        changed.is_some(),
        "the shell received the workspace activation"
    );

    // a compositor dispatcher's error comes back to the shell and to the caller
    let reply = t.dispatch("testshell:dispatch no-such-compositor-dispatcher x");
    check_ne!(t, reply, "ok".to_string());
    check!(
        t,
        wait_journal(
            t,
            "host ",
            &["dispatch no-such-compositor-dispatcher x -> "]
        )
        .is_some_and(|l| !l.ends_with("-> ok")),
        "the shell journaled the failed dispatch"
    );
    Ok(())
}

/// Mapping a window offers the map effect to the shell (it takes window
/// effects and answers Default).
fn window_effects_offered(t: &mut Test) -> TestResult {
    let window = t.spawn_window("embed-effects", &[]);
    require!(t, window.is_some(), "the test window maps");
    let _window = window;
    let address = client_address(t, "embed-effects");
    require!(t, address.is_some(), "clients lists the window");
    let address = address.unwrap_or_default();
    check!(
        t,
        wait_journal(t, "effect ", &["map", &address]).is_some(),
        "the map effect of {address} was offered to the shell"
    );
    Ok(())
}

/// The shell, which takes the scene, is asked to render the frames of the
/// outputs, and their presentation is reported to it (needs headless outputs
/// that render).
fn presented_frames_reach_shell(t: &mut Test) -> TestResult {
    let window = t.spawn_window("embed-frames", &[]);
    require!(t, window.is_some(), "the test window maps");
    let _window = window;
    let count = |t: &Test, key: &str| state_value(t, key).parse::<u64>().unwrap_or(0);
    let rendered = t.wait_for(WAIT, || count(t, "rendered") > 0);
    check!(t, rendered, "the shell was asked to render frames");
    let presented = t.wait_for(WAIT, || count(t, "presented") > 0);
    check!(t, presented, "the shell received presented frames");
    // One `state` reply carries both counters, so they belong to the same
    // instant while frames keep arriving.
    let state = shell_state(t);
    let read = |key: &str| {
        state
            .get(key)
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let (rendered, presented) = (read("rendered"), read("presented"));
    check!(
        t,
        presented <= rendered,
        "only frames the shell rendered are presented to it: rendered {rendered}, presented {presented}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// shell_panic_restart
// ---------------------------------------------------------------------------

/// A panic inside a shell dispatcher leaves the compositor and the client
/// windows running; the shell object is dropped without `unregistering`, a
/// new one is created and registered with `restarts = 1` and a snapshot that
/// names HEADLESS-2 and the running window, and its dispatchers work.
fn panic_in_dispatcher_restarts_shell(t: &mut Test) -> TestResult {
    let window = t.spawn_window("embed-survivor", &[]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());
    let address = client_address(t, "embed-survivor");
    require!(t, address.is_some(), "clients lists the window");
    let address = address.unwrap_or_default();

    let reply = t.dispatch("testshell:panic first");
    t.log(format!("dispatch testshell:panic replied: {reply}"));
    check_ne!(t, reply, "ok".to_string());

    check!(t, t.alive(), "the compositor still runs");
    check!(t, window.alive(), "the test window's process still runs");
    check_eq!(
        t,
        client_address(t, "embed-survivor"),
        Some(address.clone())
    );

    let registered = wait_journal(t, "registered 1 ", &["restarts=1"]);
    require!(
        t,
        registered.is_some(),
        "a second shell object registered with restarts=1"
    );
    let registered = registered.unwrap_or_default();
    t.log(format!("registration after the panic: {registered}"));
    check!(
        t,
        field(&registered, "outputs")
            .split(',')
            .any(|o| o == "HEADLESS-2"),
        "the snapshot after the restart names HEADLESS-2"
    );
    check!(
        t,
        field(&registered, "windows")
            .split(',')
            .any(|w| w == "embed-survivor"),
        "the snapshot after the restart names the running window"
    );

    let all = journal(t, "");
    check!(
        t,
        all.iter().any(|l| l == "dropped 0"),
        "the panicked shell object was dropped"
    );
    check!(
        t,
        !all.iter().any(|l| l == "unregistering 0"),
        "unregistering is not called after a panic"
    );
    let state = shell_state(t);
    check_eq!(
        t,
        state.get("active").cloned().unwrap_or_default(),
        "1".to_string()
    );
    check_eq!(
        t,
        state.get("restarts").cloned().unwrap_or_default(),
        "1".to_string()
    );
    check_eq!(
        t,
        state.get("created").cloned().unwrap_or_default(),
        "2".to_string()
    );
    check_eq!(
        t,
        state.get("registered").cloned().unwrap_or_default(),
        "2".to_string()
    );

    check_eq!(
        t,
        t.dispatch("testshell:echo after the restart"),
        "ok".to_string()
    );
    check!(
        t,
        wait_journal(t, "dispatch 1 ", &["testshell:echo after the restart"]).is_some(),
        "the restarted shell's dispatcher ran"
    );

    // events reach the new shell object
    let second = t.spawn_window("embed-after-restart", &[]);
    require!(t, second.is_some(), "a window maps after the restart");
    let _second = second;
    check!(
        t,
        wait_journal(
            t,
            "event 1 ",
            &["window-opened", "class=embed-after-restart"]
        )
        .is_some(),
        "the restarted shell receives window events"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// shell_restart_limit
// ---------------------------------------------------------------------------

/// The test shell allows [`MAX_RESTARTS`] restarts; one more panic leaves it
/// down. The compositor keeps answering IPC, the windows keep running, new
/// windows map, and the shell's dispatchers are gone.
fn panics_beyond_policy_leave_shell_down(t: &mut Test) -> TestResult {
    let window = t.spawn_window("embed-limit", &[]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());
    let address = client_address(t, "embed-limit");

    for restart in 1..=MAX_RESTARTS {
        let reply = t.dispatch(&format!("testshell:panic {restart}"));
        check_ne!(t, reply, "ok".to_string());
        let registered = wait_journal(
            t,
            &format!("registered {restart} "),
            &[&format!("restarts={restart}")],
        );
        require!(
            t,
            registered.is_some(),
            "restart {restart} registered a new shell object"
        );
        check_eq!(t, state_value(t, "active"), "1".to_string());
        check_eq!(t, state_value(t, "restarts"), restart.to_string());
    }

    let reply = t.dispatch("testshell:panic beyond the policy");
    check_ne!(t, reply, "ok".to_string());
    let down = t.wait_for(WAIT, || state_value(t, "active") == "0");
    check!(
        t,
        down,
        "the shell stays down after a panic beyond its restart policy"
    );
    let state = shell_state(t);
    check_eq!(
        t,
        state.get("restarts").cloned().unwrap_or_default(),
        MAX_RESTARTS.to_string()
    );
    check_eq!(
        t,
        state.get("created").cloned().unwrap_or_default(),
        (MAX_RESTARTS + 1).to_string()
    );
    check_eq!(
        t,
        state.get("name").cloned().unwrap_or_default(),
        "-".to_string()
    );
    let all = journal(t, "");
    check!(
        t,
        all.iter().any(|l| *l == format!("dropped {MAX_RESTARTS}")),
        "the last shell object was dropped"
    );
    check!(
        t,
        !all.iter()
            .any(|l| l.starts_with(&format!("registered {} ", MAX_RESTARTS + 1))),
        "no further shell object registered"
    );

    // the compositor keeps working without its shell
    check!(t, t.alive(), "the compositor still runs");
    check_contains!(t, t.request("version"), "HyperWM");
    check!(t, window.alive(), "the test window's process still runs");
    check_eq!(t, client_address(t, "embed-limit"), address);
    check_ne!(
        t,
        t.dispatch("testshell:echo nobody listens"),
        "ok".to_string()
    );
    check!(
        t,
        !journal(t, "dispatch ")
            .iter()
            .any(|l| l.contains("nobody listens")),
        "no shell code ran for the echo"
    );
    let second = t.spawn_window("embed-limit-second", &[]);
    check!(
        t,
        second.is_some(),
        "a new window maps while the shell is down"
    );
    check_eq!(t, t.window_count(), 2);
    check_eq!(t, t.dispatch("workspace 2"), "ok".to_string());
    check_eq!(t, t.request_json("activeworkspace")["id"].as_i64(), Some(2));
    Ok(())
}

// ---------------------------------------------------------------------------
// shell_exit
// ---------------------------------------------------------------------------

/// When the compositor exits, the shell receives the exit event, then
/// `unregistering`, then its object is dropped (read from the journal file
/// the shell writes into the instance's scratch directory).
fn unregistering_at_exit(t: &mut Test) -> TestResult {
    let file_name = state_value(t, "journal_file");
    require_eq!(t, file_name, journal::file_name(t.pid() as u32));
    let path = t.scratch_dir().join(&file_name);
    check!(
        t,
        path.is_file(),
        "the journal file {} exists",
        path.display()
    );

    let reply = t.dispatch("exit");
    t.log(format!("dispatch exit replied: {reply:?}"));
    let exited = t.wait_for(WAIT, || !t.alive());
    require!(t, exited, "the compositor exits after the exit dispatcher");

    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let position = |wanted: &str| lines.iter().position(|l| *l == wanted);
    let exit = position("event 0 exit");
    let unregistering = position("unregistering 0");
    let dropped = position("dropped 0");
    check!(t, exit.is_some(), "the shell received the exit event");
    check!(
        t,
        unregistering.is_some(),
        "unregistering was called at exit"
    );
    check!(t, dropped.is_some(), "the shell object was dropped at exit");
    check!(
        t,
        exit < unregistering && unregistering < dropped,
        "order exit < unregistering < dropped: {exit:?} {unregistering:?} {dropped:?}"
    );
    check!(
        t,
        !lines
            .iter()
            .skip(unregistering.unwrap_or(0) + 1)
            .any(|l| l.starts_with("event 0 ")),
        "no event reached the shell after unregistering"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// shell_contract_1_6 and shell_output_overrides (contract 1.6)
// ---------------------------------------------------------------------------

/// The value `j/getoption <name>` reports, as the shell's typed value would
/// print it, with its type key (`int`, `float`, `bool`, `str`, `css`,
/// `gradient`, `vec2`, `font_weight`).
fn getoption(t: &Test, name: &str) -> Json {
    t.request_json(&format!("getoption {name}"))
}

/// The typed options agree with `getoption` (the same effective values),
/// colour options come as colours, and an unknown name has no value.
fn options_agree_with_getoption(t: &mut Test) -> TestResult {
    // integers
    for name in ["general:border_size", "decoration:rounding"] {
        let typed = host_query(t, &format!("option:{name}"));
        let ipc = getoption(t, name);
        check_eq!(t, typed["type"].as_str(), Some("int"));
        check_eq!(t, typed["value"].as_i64(), ipc["int"].as_i64());
    }
    // a boolean
    let typed = host_query(t, "option:decoration:blur:enabled");
    check_eq!(t, typed["type"].as_str(), Some("bool"));
    check_eq!(
        t,
        typed["value"].as_bool(),
        getoption(t, "decoration:blur:enabled")["bool"].as_bool()
    );
    // a float (getoption prints six decimals)
    let typed = host_query(t, "option:decoration:dim_strength");
    check_eq!(t, typed["type"].as_str(), Some("float"));
    let ipc = num(&getoption(t, "decoration:dim_strength")["float"]);
    check!(
        t,
        (num(&typed["value"]) - ipc).abs() < 1e-6,
        "the float agrees with getoption"
    );
    // a string
    let typed = host_query(t, "option:general:layout");
    check_eq!(t, typed["type"].as_str(), Some("str"));
    let ipc = getoption(t, "general:layout");
    check_eq!(t, typed["value"].as_str(), ipc["str"].as_str());
    // gaps (getoption: "top right bottom left")
    let typed = host_query(t, "option:general:gaps_out");
    check_eq!(t, typed["type"].as_str(), Some("gaps"));
    let sides: Vec<String> = typed["value"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| v.as_i64().map_or("?".to_string(), |v| v.to_string()))
        .collect();
    check_eq!(
        t,
        Some(sides.join(" ")),
        getoption(t, "general:gaps_out")["css"]
            .as_str()
            .map(str::to_string)
    );
    // a gradient (getoption: "aarrggbb ... <angle>deg")
    let typed = host_query(t, "option:general:col.active_border");
    check_eq!(t, typed["type"].as_str(), Some("gradient"));
    let ipc = getoption(t, "general:col.active_border")["gradient"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let colors: Vec<String> = typed["value"]["colors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let hex = c.as_str().unwrap_or_default().trim_start_matches("0x");
            hex.trim_start_matches('0').to_string()
        })
        .collect();
    let ipc_colors: Vec<String> = ipc
        .split(' ')
        .filter(|w| !w.ends_with("deg"))
        .map(|w| w.trim_start_matches('0').to_string())
        .collect();
    check_eq!(t, colors, ipc_colors);
    let degrees = (num(&typed["value"]["angle"]).to_degrees()) as i64;
    check!(
        t,
        ipc.ends_with(&format!("{degrees}deg")),
        "the gradient's angle agrees with getoption"
    );
    // a colour option: getoption prints its integer (0xAARRGGBB)
    let typed = host_query(t, "option:decoration:blur:acrylic:tint");
    check_eq!(t, typed["type"].as_str(), Some("color"));
    let ipc = getoption(t, "decoration:blur:acrylic:tint")["int"].as_i64();
    check_eq!(
        t,
        typed["value"].as_str().map(str::to_string),
        ipc.map(|v| format!("0x{:08x}", v as u32))
    );
    // no such option
    check_eq!(t, host_query(t, "option:no:such:option"), Json::Null);
    check_eq!(
        t,
        t.request("getoption no:such:option"),
        "no such option".to_string()
    );
    Ok(())
}

/// A workspace rule added to the settings file takes effect with a reload: the shell
/// gets `config-reloaded`, and its rules agree with `workspacerules` field
/// by field, in order.
fn workspace_rules_agree_with_ipc_after_reload(t: &mut Test) -> TestResult {
    let reloads_before = journal(t, "event ")
        .iter()
        .filter(|l| l.ends_with(" config-reloaded"))
        .count();
    let pushed = t.config().push_list(
        "workspace-rules",
        &[
            ("workspace", "7"),
            ("persistent", "true"),
            ("gaps_out", "9"),
            ("layout", "master"),
        ],
    );
    require!(
        t,
        pushed.is_ok(),
        "the workspace rule is written: {pushed:?}"
    );
    let applied = t.config().apply();
    require!(t, applied.is_ok(), "the configuration reloads: {applied:?}");
    let reloaded = t.wait_for(WAIT, || {
        journal_lines(t, "event ").is_some_and(|lines| {
            lines
                .iter()
                .filter(|l| l.ends_with(" config-reloaded"))
                .count()
                > reloads_before
        })
    });
    check!(
        t,
        reloaded,
        "the shell got config-reloaded after the reload"
    );

    let rules = host_query(t, "workspacerules");
    let ipc = t.request_json("workspacerules");
    let rules = rules.as_array().cloned().unwrap_or_default();
    let ipc = ipc.as_array().cloned().unwrap_or_default();
    check_eq!(t, rules.len(), ipc.len());
    require!(
        t,
        ipc.iter()
            .any(|r| r["workspaceString"].as_str() == Some("7")),
        "workspacerules lists the new rule"
    );
    for (r, i) in rules.iter().zip(&ipc) {
        check_eq!(t, r["selector"].as_str(), i["workspaceString"].as_str());
        check_eq!(t, r["monitor"].as_str(), i["monitor"].as_str());
        check_eq!(t, r["enabled"].as_bool(), i["enabled"].as_bool());
        check_eq!(t, r["default"].as_bool(), i["default"].as_bool());
        check_eq!(t, r["persistent"].as_bool(), i["persistent"].as_bool());
        check_eq!(
            t,
            r["gaps_in"],
            i.get("gapsIn").cloned().unwrap_or(Json::Null)
        );
        check_eq!(
            t,
            r["gaps_out"],
            i.get("gapsOut").cloned().unwrap_or(Json::Null)
        );
        check_eq!(t, r["border_size"].as_i64(), i["borderSize"].as_i64());
        check_eq!(t, r["border"].as_bool(), i["border"].as_bool());
        check_eq!(t, r["rounding"].as_bool(), i["rounding"].as_bool());
        check_eq!(t, r["decorate"].as_bool(), i["decorate"].as_bool());
        check_eq!(t, r["shadow"].as_bool(), i["shadow"].as_bool());
        check_eq!(t, r["default_name"].as_str(), i["defaultName"].as_str());
        check_eq!(
            t,
            r["on_created_empty"].as_str(),
            i["onCreatedEmpty"].as_str()
        );
    }
    let new_rule = rules
        .iter()
        .find(|r| r["selector"].as_str() == Some("7"))
        .cloned()
        .unwrap_or(Json::Null);
    // `workspacerules` does not print the layout; the shell sees it.
    check_eq!(t, new_rule["layout"].as_str(), Some("master"));
    check_eq!(t, new_rule["persistent"].as_bool(), Some(true));
    Ok(())
}

/// The `tiledLayout` of the workspace with id `id` in `j/workspaces`.
fn tiled_layout(t: &Test, id: i64) -> Option<String> {
    let workspaces = t.request_json("workspaces");
    workspaces.as_array()?.iter().find_map(|w| {
        (w["id"].as_i64() == Some(id)).then(|| w["tiledLayout"].as_str().map(str::to_string))?
    })
}

/// The `at` and `size` of the client whose class is `class`.
fn client_box(t: &Test, class: &str) -> Option<[f64; 4]> {
    let clients = t.request_json("clients");
    clients.as_array()?.iter().find_map(|c| {
        (c["class"].as_str() == Some(class)).then(|| {
            [
                num(&c["at"][0]),
                num(&c["at"][1]),
                num(&c["size"][0]),
                num(&c["size"][1]),
            ]
        })
    })
}

/// The shell's overrides of HEADLESS-2 (monocle without gaps) put every
/// window on the whole output (less its border) and the workspace on monocle; nothing reaches
/// the settings files (the option and rule entries stay) or the options and rules over IPC;
/// clearing goes back, and so does a restart of the shell.
fn output_overrides_apply_and_are_transient(t: &mut Test) -> TestResult {
    let monitors = t.request_json("monitors");
    let monitor = monitors
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| m["name"].as_str() == Some("HEADLESS-2"))
        .cloned();
    require!(t, monitor.is_some(), "monitors lists HEADLESS-2");
    let monitor = monitor.unwrap_or(Json::Null);
    let output = monitor["id"].as_i64().unwrap_or(-1);
    let workspace = monitor["activeWorkspace"]["id"].as_i64().unwrap_or(-1);
    // The whole output less the window's border on every side (the layout
    // gives the border's room out of the target's box).
    let border = num(&getoption(t, "general:border_size")["int"]);
    let full = [
        num(&monitor["x"]) + border,
        num(&monitor["y"]) + border,
        num(&monitor["width"]) / num(&monitor["scale"]) - 2.0 * border,
        num(&monitor["height"]) / num(&monitor["scale"]) - 2.0 * border,
    ];

    let one = t.spawn_window("embed-override-a", &[]);
    require!(t, one.is_some(), "the first test window maps");
    let two = t.spawn_window("embed-override-b", &[]);
    require!(t, two.is_some(), "the second test window maps");
    let (_one, _two) = (one, two);
    let settled = t.wait_for(WAIT, || {
        client_box(t, "embed-override-a").is_some() && client_box(t, "embed-override-b").is_some()
    });
    require!(t, settled, "clients lists both windows");
    let layout_before = tiled_layout(t, workspace);
    let before_a = client_box(t, "embed-override-a");
    check_ne!(t, layout_before.as_deref(), Some("monocle"));

    // the settings files: the override writes nothing to them
    let files_before = t.config().main_text();
    let option_before = t.request("getoption general:gaps_out");
    let rules_before = t.request("j/workspacerules");

    check_eq!(
        t,
        t.dispatch(&format!("testshell:overrides {output} monocle 0 0")),
        "ok".to_string()
    );
    let applied = t.wait_for(WAIT, || {
        tiled_layout(t, workspace).as_deref() == Some("monocle")
            && client_box(t, "embed-override-a") == Some(full)
            && client_box(t, "embed-override-b") == Some(full)
    });
    check!(
        t,
        applied,
        "monocle without gaps: both windows on the whole output {full:?} (a: {:?}, b: {:?}, layout {:?})",
        client_box(t, "embed-override-a"),
        client_box(t, "embed-override-b"),
        tiled_layout(t, workspace)
    );
    check_eq!(t, t.config().main_text(), files_before);
    check_eq!(t, t.request("getoption general:gaps_out"), option_before);
    check_eq!(t, t.request("j/workspacerules"), rules_before);

    // An unknown layout is refused and changes nothing.
    check_ne!(
        t,
        t.dispatch(&format!("testshell:overrides {output} no-such-layout - -")),
        "ok".to_string()
    );
    let layout = tiled_layout(t, workspace);
    check_eq!(t, layout.as_deref(), Some("monocle"));

    // Clearing goes back to the options.
    check_eq!(
        t,
        t.dispatch(&format!("testshell:overrides {output} clear")),
        "ok".to_string()
    );
    let cleared = t.wait_for(WAIT, || {
        tiled_layout(t, workspace) == layout_before && client_box(t, "embed-override-a") == before_a
    });
    check!(t, cleared, "cleared: the layout and the windows are back");

    // The overrides go with the shell object.
    check_eq!(
        t,
        t.dispatch(&format!("testshell:overrides {output} monocle 0 0")),
        "ok".to_string()
    );
    check!(
        t,
        t.wait_for(WAIT, || tiled_layout(t, workspace).as_deref()
            == Some("monocle")),
        "monocle again"
    );
    let reply = t.dispatch("testshell:panic overrides");
    t.log(format!("dispatch testshell:panic replied: {reply}"));
    let registered = wait_journal(t, "registered 1 ", &["restarts=1"]);
    require!(t, registered.is_some(), "the shell restarted");
    let restored = t.wait_for(WAIT, || {
        tiled_layout(t, workspace) == layout_before && client_box(t, "embed-override-a") == before_a
    });
    check!(
        t,
        restored,
        "after the restart the layout and the windows are back (layout {:?}, a {:?})",
        tiled_layout(t, workspace),
        client_box(t, "embed-override-a")
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// shell_pointer_input
// ---------------------------------------------------------------------------

/// The button the tests press: BTN_LEFT.
const BTN_LEFT: u32 = 0x110;

/// A rectangle as `[x, y, width, height]`.
type Box4 = [f64; 4];

/// The box of the monitor HEADLESS-2 (global logical coordinates).
fn monitor_box(t: &Test) -> Option<Box4> {
    let monitors = t.request_json("monitors");
    monitors.as_array()?.iter().find_map(|m| {
        (m["name"].as_str() == Some("HEADLESS-2")).then(|| {
            [
                num(&m["x"]),
                num(&m["y"]),
                num(&m["width"]),
                num(&m["height"]),
            ]
        })
    })
}

/// Whether the point lies in the box (edges inclusive on the top and left).
fn box_contains(b: Box4, x: f64, y: f64) -> bool {
    x >= b[0] && y >= b[1] && x < b[0] + b[2] && y < b[1] + b[3]
}

/// Waits until the shell has committed its scene (its first render after a
/// window mapped) and forgets the journal, so that the lines that follow are
/// the test's own.
fn scene_ready(t: &Test) -> bool {
    let ready = t.wait_for(WAIT, || state_value(t, "scenes") != "0");
    t.request("testshell clear");
    ready
}

/// Makes the active window floating and places it; returns the box it got.
fn place_floating(t: &Test, class: &str, wanted: Box4) -> Option<Box4> {
    t.dispatch(&format!("focuswindow class:{class}"));
    t.dispatch("setfloating");
    t.dispatch(&format!(
        "resizeactive exact {} {}",
        wanted[2] as i64, wanted[3] as i64
    ));
    t.dispatch(&format!(
        "moveactive exact {} {}",
        wanted[0] as i64, wanted[1] as i64
    ));
    t.sync(2);
    let placed = client_box(t, class)?;
    t.log(format!("{class} placed at {placed:?} (wanted {wanted:?})"));
    Some(placed)
}

/// Moves the cursor to a global position.
fn move_cursor(t: &Test, x: f64, y: f64) -> bool {
    let reply = t.dispatch(&format!("movecursor {} {}", x as i64, y as i64));
    t.sync(2);
    reply == "ok"
}

/// The layer name `Host::input_layer_at` gives the test shell at a global
/// position (`none` for no layer), or `None` when the query failed.
fn input_layer_at(t: &Test, x: f64, y: f64) -> Option<String> {
    let query = format!("input-layer:{x},{y}");
    if t.dispatch(&format!("testshell:host {query}")) != "ok" {
        return None;
    }
    let line = journal(t, "host ")
        .into_iter()
        .rev()
        .find(|line| line.split(' ').nth(2) == Some(query.as_str()))?;
    host_answer(&line)["layer"].as_str().map(str::to_string)
}

/// Waits until `Host::input_layer_at` names `layer` at the position. The
/// compositor places a window's input a moment after the IPC says the window
/// moved, so a press made at once could still meet the old placement; the
/// wait makes the press the test's own act. Logs the last answer when the
/// layer never comes.
fn wait_input_layer(t: &Test, x: f64, y: f64, layer: &str) -> bool {
    let mut last = None;
    let reached = t.wait_for(WAIT, || {
        last = input_layer_at(t, x, y);
        last.as_deref() == Some(layer)
    });
    if !reached {
        t.log(format!(
            "input_layer_at({x}, {y}) answered {last:?}, {layer:?} was wanted"
        ));
    }
    reached
}

/// Presses and releases BTN_LEFT on the probe's mouse.
fn click(t: &Test) -> bool {
    t.probe(&format!("click {BTN_LEFT} 1")) == "ok"
        && t.probe(&format!("click {BTN_LEFT} 0")) == "ok"
}

/// The `input` journal lines about a button press or release.
fn button_lines(t: &Test) -> Vec<String> {
    journal(t, "input ")
        .into_iter()
        .filter(|l| l.contains(&format!(" button {BTN_LEFT} ")))
        .collect()
}

/// Whether the window client has been told about a button press or release.
fn saw_button(window: &mut Client) -> bool {
    window
        .lines_so_far()
        .iter()
        .any(|l| l.starts_with(&format!("button {BTN_LEFT} ")))
}

/// A window over the shell's desktop element receives a press: the shell is
/// offered it, passes it on (the window lies over the desktop element, which
/// is below `Host::input_layer_at` there) and the window's client gets the
/// pointer button.
fn press_over_window_reaches_window(t: &mut Test) -> TestResult {
    let monitor = monitor_box(t);
    require!(t, monitor.is_some(), "monitors lists HEADLESS-2");
    let monitor = monitor.unwrap_or_default();
    let window = t.spawn_window("embed-press", &[]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());
    require!(t, scene_ready(t), "the shell committed its scene");

    let placed = place_floating(
        t,
        "embed-press",
        [monitor[0] + 700.0, monitor[1] + 400.0, 500.0, 300.0],
    );
    require!(t, placed.is_some(), "clients lists the window");
    let placed = placed.unwrap_or_default();
    let (x, y) = (placed[0] + placed[2] / 2.0, placed[1] + placed[3] / 2.0);
    check!(
        t,
        box_contains(monitor, x, y) && placed[1] > monitor[1] + 60.0,
        "the window's centre lies on the output, below the panel strip"
    );

    check!(
        t,
        wait_input_layer(t, x, y, "panel"),
        "the shell's lowest input layer over the window is the panel layer"
    );
    check!(t, move_cursor(t, x, y), "the cursor moves into the window");
    check!(
        t,
        t.wait_for(WAIT, || t.probe("check_pointer_focus_window embed-press")
            == "ok"),
        "the window has the pointer focus under the cursor"
    );
    check!(t, click(t), "the probe's mouse presses and releases");
    check!(
        t,
        window
            .wait_line(&format!("button {BTN_LEFT} pressed"), WAIT)
            .is_some(),
        "the window's client received the press"
    );
    check!(
        t,
        window
            .wait_line(&format!("button {BTN_LEFT} released"), WAIT)
            .is_some(),
        "the window's client received the release"
    );
    let offered = wait_journal(t, "input ", &[&format!("button {BTN_LEFT} pressed")]);
    check!(t, offered.is_some(), "the shell was offered the press");
    let offered = offered.unwrap_or_default();
    t.log(format!("the shell's journal: {offered}"));
    check_contains!(t, offered, "passed");
    check_not_contains!(t, offered, "consumed");
    // Over a window the desktop layer is covered: the lowest layer that takes
    // input is the panel layer (the order is in `hyperwm_embed::scene`).
    check_contains!(t, offered, "floor=panel");
    Ok(())
}

/// A press on the bare desktop (no window under the cursor) is the shell's:
/// the element on the desktop layer keeps it and no client gets it.
fn press_on_bare_desktop_is_shells(t: &mut Test) -> TestResult {
    let monitor = monitor_box(t);
    require!(t, monitor.is_some(), "monitors lists HEADLESS-2");
    let monitor = monitor.unwrap_or_default();
    let window = t.spawn_window("embed-bare", &[]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());
    require!(t, scene_ready(t), "the shell committed its scene");

    let placed = place_floating(
        t,
        "embed-bare",
        [monitor[0] + 700.0, monitor[1] + 400.0, 500.0, 300.0],
    );
    require!(t, placed.is_some(), "clients lists the window");
    let placed = placed.unwrap_or_default();
    // Far from the window, below the panel strip.
    let (x, y) = (monitor[0] + 150.0, monitor[1] + monitor[3] - 150.0);
    require!(
        t,
        box_contains(monitor, x, y) && !box_contains(placed, x, y),
        "the bare spot lies on the output and outside the window"
    );

    check!(
        t,
        wait_input_layer(t, x, y, "desktop"),
        "the shell's lowest input layer on the bare desktop is the desktop layer"
    );
    check!(
        t,
        move_cursor(t, x, y),
        "the cursor moves onto the bare desktop"
    );
    check!(t, click(t), "the probe's mouse presses and releases");
    let press = wait_journal(
        t,
        "input ",
        &[&format!("button {BTN_LEFT} pressed"), "consumed"],
    );
    check!(t, press.is_some(), "the shell kept the press");
    let press = press.unwrap_or_default();
    t.log(format!("the shell's journal: {press}"));
    check_contains!(t, press, "element=desktop");
    check_contains!(t, press, "floor=desktop");
    check!(
        t,
        wait_journal(
            t,
            "input ",
            &[&format!("button {BTN_LEFT} released"), "consumed"]
        )
        .is_some(),
        "the shell kept the release too"
    );
    t.sync(2);
    check!(
        t,
        !saw_button(&mut window),
        "the window's client received no button (lines: {:?})",
        window.lines_so_far()
    );
    Ok(())
}

/// A press on the panel strip over a window is the shell's too: the panel
/// element lies over the window (the panel layer is above it), so the layer
/// `Host::input_layer_at` names there still reaches it.
fn press_on_panel_over_window_is_shells(t: &mut Test) -> TestResult {
    let monitor = monitor_box(t);
    require!(t, monitor.is_some(), "monitors lists HEADLESS-2");
    let monitor = monitor.unwrap_or_default();
    let window = t.spawn_window("embed-panel", &[]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());
    require!(t, scene_ready(t), "the shell committed its scene");

    // The window starts above the output's top edge, under the panel strip.
    let placed = place_floating(
        t,
        "embed-panel",
        [monitor[0] + 700.0, monitor[1] + 4.0, 500.0, 300.0],
    );
    require!(t, placed.is_some(), "clients lists the window");
    let placed = placed.unwrap_or_default();
    let (x, y) = (
        placed[0] + placed[2] / 2.0,
        monitor[1] + crate::desktop::PANEL_HEIGHT / 2.0,
    );
    require!(
        t,
        box_contains(placed, x, y),
        "the point on the panel strip lies inside the window"
    );

    check!(
        t,
        wait_input_layer(t, x, y, "panel"),
        "the shell's lowest input layer over the window on the panel strip is the panel layer"
    );
    check!(
        t,
        move_cursor(t, x, y),
        "the cursor moves onto the panel strip"
    );
    check!(t, click(t), "the probe's mouse presses and releases");
    let press = wait_journal(
        t,
        "input ",
        &[&format!("button {BTN_LEFT} pressed"), "consumed"],
    );
    check!(t, press.is_some(), "the shell kept the press");
    let press = press.unwrap_or_default();
    t.log(format!("the shell's journal: {press}"));
    check_contains!(t, press, "element=panel");
    check_contains!(t, press, "floor=panel");
    t.sync(2);
    check!(
        t,
        !saw_button(&mut window),
        "the window's client received no button (lines: {:?})",
        window.lines_so_far()
    );
    Ok(())
}

/// With an exclusive fullscreen client on the output, a press where the
/// shell's panel strip would be reaches the client: the fullscreen window
/// covers the panel layer, so the shell passes the press on.
fn press_where_panel_would_be_reaches_fullscreen_client(t: &mut Test) -> TestResult {
    let monitor = monitor_box(t);
    require!(t, monitor.is_some(), "monitors lists HEADLESS-2");
    let monitor = monitor.unwrap_or_default();
    let window = t.spawn_window("embed-fullscreen", &["--fullscreen"]);
    require!(t, window.is_some(), "the test window maps");
    let mut window = window.unwrap_or_else(|| unreachable!());
    require!(t, scene_ready(t), "the shell committed its scene");
    check!(
        t,
        t.wait_for(WAIT, || client_box(t, "embed-fullscreen") == Some(monitor)),
        "the client covers the whole output (clients: {:?})",
        client_box(t, "embed-fullscreen")
    );

    let (x, y) = (
        monitor[0] + monitor[2] / 2.0,
        monitor[1] + crate::desktop::PANEL_HEIGHT / 2.0,
    );
    check!(
        t,
        wait_input_layer(t, x, y, "raised"),
        "the shell's lowest input layer under the fullscreen client is the raised layer"
    );
    check!(
        t,
        move_cursor(t, x, y),
        "the cursor moves to where the panel would be"
    );
    check!(
        t,
        t.wait_for(WAIT, || t
            .probe("check_pointer_focus_window embed-fullscreen")
            == "ok"),
        "the fullscreen client has the pointer focus"
    );
    check!(t, click(t), "the probe's mouse presses and releases");
    check!(
        t,
        window
            .wait_line(&format!("button {BTN_LEFT} pressed"), WAIT)
            .is_some(),
        "the fullscreen client received the press"
    );
    check!(
        t,
        window
            .wait_line(&format!("button {BTN_LEFT} released"), WAIT)
            .is_some(),
        "the fullscreen client received the release"
    );
    let offered = wait_journal(t, "input ", &[&format!("button {BTN_LEFT} pressed")]);
    check!(t, offered.is_some(), "the shell was offered the press");
    let offered = offered.unwrap_or_default();
    t.log(format!("the shell's journal: {offered}"));
    check_contains!(t, offered, "passed");
    // The fullscreen window covers the panel layer: the raised layer is the
    // lowest one that takes input.
    check_contains!(t, offered, "floor=raised");
    let lines = button_lines(t);
    check!(
        t,
        lines.iter().all(|l| l.contains("passed")),
        "the shell kept no button: {lines:?}"
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// shell_animation
// ---------------------------------------------------------------------------

/// How long the shell asks for frames.
const ANIMATION_MS: u64 = 1000;

/// The renders per second the animation must reach on a headless output.
const MIN_RENDERS_PER_SECOND: u64 = 30;

/// A shell that asks for another frame with every render, and changes
/// nothing else, is rendered at least [`MIN_RENDERS_PER_SECOND`] times a
/// second on a headless output; when it stops asking, the renders stop.
fn animation_gets_frames_and_stops(t: &mut Test) -> TestResult {
    let count = |t: &Test, key: &str| state_value(t, key).parse::<u64>().unwrap_or(0);
    // The compositor's own startup notifications (no session desktop name, no
    // dialog helper, no watchdog in this environment) animate for 15 s and
    // keep the output rendering every frame; this test measures the shell's
    // frames alone, so they are dismissed first.
    let dismissed = t.request("dismissnotify");
    t.log(format!("dismissnotify: {dismissed}"));
    // Let the frames of the output's creation settle.
    std::thread::sleep(Duration::from_millis(500));
    let idle_start = count(t, "rendered");
    std::thread::sleep(Duration::from_millis(300));
    t.log(format!(
        "renders before the animation: {idle_start}, 300 ms later: {} (presented: {})",
        count(t, "rendered"),
        count(t, "presented")
    ));

    let started = std::time::Instant::now();
    check_eq!(
        t,
        t.dispatch(&format!("testshell:animate {ANIMATION_MS}")),
        "ok".to_string()
    );
    check!(
        t,
        t.wait_for(
            Duration::from_secs(5) + Duration::from_millis(ANIMATION_MS),
            || { state_value(t, "animating") == "0" }
        ),
        "the animation's time runs out"
    );
    let elapsed = started.elapsed();
    let renders = count(t, "animation_renders");
    t.log(format!(
        "{renders} renders asked for another frame within {ANIMATION_MS} ms (waited {elapsed:?})"
    ));
    check!(
        t,
        renders * 1000 >= MIN_RENDERS_PER_SECOND * ANIMATION_MS,
        "the shell was rendered {renders} times in {ANIMATION_MS} ms, at least {MIN_RENDERS_PER_SECOND} per second are wanted"
    );

    // The shell asks no more: after the last frame it asked for, nothing
    // renders.
    std::thread::sleep(Duration::from_millis(300));
    let settled = count(t, "rendered");
    std::thread::sleep(Duration::from_millis(500));
    let later = count(t, "rendered");
    t.log(format!(
        "renders after the animation: {settled}, 500 ms later: {later}"
    ));
    check_eq!(t, later, settled);
    Ok(())
}
