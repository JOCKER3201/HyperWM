// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `xdg_toplevel.set_fullscreen` with an explicit `wl_output`: the client
//! parses the fullscreen state out of the configure event, and the
//! compositor's fullscreen handler follows `binds:client_requested_fs_uses_layout_handler`.

use hyperwm_acceptance::{
    Client, InstanceOptions, Suite, Test, TestCase, TestResult, check_contains, check_eq,
};

use crate::support::{STEP, apply, dispatch_ok, set_options, start_client};

const CLIENT: &str = "hyperwm-test-fullscreen-output";

pub fn suite() -> Suite {
    Suite {
        name: "fullscreen_output",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "fullscreen_with_explicit_output",
                fullscreen_with_explicit_output,
            ),
            TestCase::new(
                "client_fullscreen_request_layout_handled",
                client_fullscreen_request_layout_handled,
            ),
            TestCase::new(
                "client_fullscreen_request_default_handled",
                client_fullscreen_request_default_handled,
            ),
        ],
    }
}

/// Asks the client whether its last configure carried the fullscreen state.
fn query(client: &mut Client) -> Option<bool> {
    if !client.send("get") {
        return None;
    }
    match client.next_line(STEP)?.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Polls the client until it reports `wanted` (the request travels from the
/// client to the compositor and back as a configure event, so the answer may
/// lag behind) and returns the last answer.
fn settle(t: &mut Test, client: &mut Client, wanted: bool) -> Option<bool> {
    let mut last = None;
    t.wait_for(STEP, || {
        last = query(client);
        last == Some(wanted)
    });
    last
}

fn request_fullscreen(t: &mut Test, client: &mut Client, on: bool) -> Option<bool> {
    client.send(if on { "fullscreen" } else { "unfullscreen" });
    settle(t, client, on)
}

fn set_layout_handler(t: &mut Test, uses_layout_handler: bool) -> TestResult {
    let value = if uses_layout_handler { "true" } else { "false" };
    set_options(
        t,
        &[
            ("general:layout", "scrolling"),
            ("binds:client_requested_fs_uses_layout_handler", value),
        ],
    )?;
    apply(t)
}

fn fullscreen_with_explicit_output(t: &mut Test) -> TestResult {
    t.log("xdg_toplevel.set_fullscreen with an explicit wl_output");

    // Work on a special workspace.
    dispatch_ok(t, "togglespecialworkspace A")?;

    let mut client = start_client(t, CLIENT, true)?;

    // Sanity: the window is not fullscreen before it asks.
    let state = query(&mut client);
    check_eq!(t, state, Some(false));

    // The client reads the state out of the configure event's state array.
    let state = request_fullscreen(t, &mut client, true);
    check_eq!(t, state, Some(true));

    let state = request_fullscreen(t, &mut client, false);
    check_eq!(t, state, Some(false));

    // The window must still be on the special workspace.
    let clients = t.request("clients");
    check_contains!(t, clients, "workspace: special:A (special:A)");
    Ok(())
}

/// A client's fullscreen request with the given handler setting; `handler` is
/// the `fullscreenHandler` the compositor reports for the window.
fn client_fullscreen_request(t: &mut Test, uses_layout_handler: bool, handler: &str) -> TestResult {
    set_layout_handler(t, uses_layout_handler)?;
    let mut client = start_client(t, CLIENT, true)?;

    let state = request_fullscreen(t, &mut client, true);
    check_eq!(t, state, Some(true));

    let active = t.request("activewindow");
    check_contains!(t, active, "class: fullscreen-with-monitor");
    check_contains!(t, active, "fullscreen: 2");
    check_contains!(t, active, "fullscreenClient: 2");
    check_contains!(t, active, format!("fullscreenHandler: {handler}"));

    let state = request_fullscreen(t, &mut client, false);
    check_eq!(t, state, Some(false));

    let active = t.request("activewindow");
    check_contains!(t, active, "fullscreen: 0");
    check_contains!(t, active, "fullscreenClient: 0");
    Ok(())
}

fn client_fullscreen_request_layout_handled(t: &mut Test) -> TestResult {
    t.log("client fullscreen request, binds:client_requested_fs_uses_layout_handler = true");
    client_fullscreen_request(t, true, "scrolling")
}

fn client_fullscreen_request_default_handled(t: &mut Test) -> TestResult {
    t.log("client fullscreen request, binds:client_requested_fs_uses_layout_handler = false");
    client_fullscreen_request(t, false, "default")
}
