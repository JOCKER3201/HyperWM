// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `xdg_activation_v1`: a client asks the compositor to activate one of its
//! windows with a token. A token without a valid serial only marks the window
//! urgent; a token with the serial of a real pointer button press moves the
//! focus; a serial that was already used behaves like none.
//!
//! The urgent state is observed in two ways. The `urgent>>` events of the
//! event socket name each window that is marked urgent while it is not
//! focused. No IPC request reports the mark itself, so it is also read back
//! with the `focusurgentorlast` dispatcher, which focuses the urgent window
//! when there is one and the previously focused window otherwise. A third
//! window (the bystander) makes the two outcomes distinguishable: before each
//! probe the focus history is arranged so that the previous window is the
//! bystander, the target is the only window that can be urgent, and so the
//! window that holds the focus after the dispatcher tells whether the target
//! was urgent. The probe moves the focus, and a focus change clears the mark,
//! so it is used once per situation.

use std::time::Duration;

use hyperwm_ctl::events::EventStream;

use hyperwm_acceptance::{
    Abort, Client, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check_eq, require,
    require_eq, text,
};

use crate::support::{
    STEP, active_geometry, click, dispatch_ok, focused, move_cursor, start_client,
};

const CLIENT: &str = "hyperwm-test-activation";
const SOURCE: &str = "xdg-activation-source";
const TARGET: &str = "xdg-activation-target";
/// A plain window that is neither source nor target; it is the previous
/// window in the focus history when the urgent mark is read back.
const BYSTANDER: &str = "xdg-activation-bystander";
/// `BTN_LEFT` of the evdev interface.
const BTN_LEFT: u32 = 0x110;

pub fn suite() -> Suite {
    Suite {
        name: "activation",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("xdg_activation_serial", xdg_activation_serial).needs(Need::Probe),
            TestCase::new(
                "xdg_activation_workspace_urgent",
                xdg_activation_workspace_urgent,
            )
            .needs(Need::Probe),
        ],
    }
}

/// Reads the event socket for `window` and returns the addresses (hex
/// digits) of the windows that announced themselves as urgent meanwhile.
fn drain_urgent(stream: &mut EventStream, window: Duration) -> Vec<String> {
    let mut urgent = Vec::new();
    let _ = stream.set_read_timeout(Some(window));
    // A quiet socket ends the read with a timeout error; a closed socket
    // ends it with `None`.
    while let Ok(Some(event)) = stream.read_event() {
        if event.name == "urgent" {
            urgent.push(event.data.trim_start_matches("0x").to_owned());
        }
    }
    urgent
}

/// The address of the window with `class` as the `clients` reply names it.
fn window_address(t: &Test, class: &str) -> Option<String> {
    let clients = t.request_json("clients");
    clients
        .as_array()?
        .iter()
        .find(|c| c["class"] == class)
        .and_then(|c| c["address"].as_str())
        .map(|a| a.trim_start_matches("0x").to_owned())
}

/// Focuses the window with `class` and waits until the keyboard focus is
/// there.
fn focus_class(t: &mut Test, class: &str) -> Result<(), Abort> {
    dispatch_ok(t, &format!("focuswindow class:^{class}$"))?;
    if t.wait_for(STEP, || focused(t, class)) {
        t.pass(format!("{class} has the focus"));
        Ok(())
    } else {
        Err(t.fail(format!("{class} did not get the focus")))
    }
}

/// Focuses the target, the bystander and the source in this order: the source
/// holds the focus and the bystander is the previous window of the focus
/// history. Focusing the target clears its urgent mark, so this runs only
/// while nothing is expected to be urgent.
fn arrange_history(t: &mut Test) -> Result<(), Abort> {
    for class in [TARGET, BYSTANDER, SOURCE] {
        focus_class(t, class)?;
    }
    Ok(())
}

/// Runs `focusurgentorlast` and returns the class of the window that holds
/// the focus afterwards (the target when it was urgent, the previous window
/// of the focus history otherwise).
fn focus_urgent_or_last(t: &mut Test) -> Result<String, Abort> {
    dispatch_ok(t, "focusurgentorlast")?;
    Ok(text::attribute(&t.request("activewindow"), "class"))
}

/// Moves the cursor to the middle of the active window (the source).
fn move_cursor_to_source(t: &mut Test) -> Result<(), Abort> {
    let reply = t.request("activewindow");
    let class = text::attribute(&reply, "class");
    require_eq!(t, class, SOURCE);
    let geometry = active_geometry(t);
    require!(
        t,
        geometry.w > 0 && geometry.h > 0,
        "the source window has a size ({}x{})",
        geometry.w,
        geometry.h
    );
    if move_cursor(t, geometry.x + geometry.w / 2, geometry.y + geometry.h / 2) {
        Ok(())
    } else {
        Err(t.fail("cannot move the cursor onto the source window"))
    }
}

/// Sends `activate` and returns whether the token was empty; `None` when the
/// client did not answer.
fn activate(t: &mut Test, client: &mut Client, id: u32, serial: Option<u32>) -> Option<bool> {
    let command = match serial {
        Some(serial) => format!("activate {id} serial {serial}"),
        None => format!("activate {id} missing"),
    };
    if !client.send(&command) {
        t.mark_failed("cannot send the activate command to the client");
        return None;
    }
    // The client answers after a round trip that follows the activate
    // request, so the compositor handled it when the line arrives.
    let prefix = format!("activated {id} empty=");
    let line = client.wait_line(&prefix, STEP)?;
    match line.strip_prefix(&prefix) {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// The windows of one scenario: the activation client with its source and
/// target windows plus the bystander, all mapped, and an open event socket.
struct Scene {
    client: Client,
    events: EventStream,
    /// Address (hex digits) of the target window.
    target: String,
    /// Keeps the bystander window process alive.
    _bystander: Client,
}

/// Configures activation, starts the client and maps the three windows.
fn start_scene(t: &mut Test) -> Result<Scene, Abort> {
    for (option, value) in [
        ("misc:focus_on_activate", "true"),
        ("input:follow_mouse", "0"),
    ] {
        if let Err(error) = t.config().set(option, value) {
            return Err(t.fail(format!("cannot set {option}: {error}")));
        }
    }
    if let Err(error) = t.config().apply() {
        return Err(t.fail(format!("cannot apply the configuration: {error}")));
    }

    let events = match t.events() {
        Ok(events) => events,
        Err(error) => return Err(t.fail(format!("cannot open the event socket: {error}"))),
    };

    let mut client = start_client(t, CLIENT, &[])?;
    if client.wait_line("ready", STEP).is_none() {
        return Err(t.fail(format!("{CLIENT} did not report 'ready'")));
    }
    let mapped = t.wait_for(STEP, || {
        t.window_count() == 2
            && window_address(t, SOURCE).is_some()
            && window_address(t, TARGET).is_some()
    });
    require!(t, mapped, "both windows of {CLIENT} are mapped");
    let Some(target) = window_address(t, TARGET) else {
        return Err(t.fail("the target window has no address"));
    };

    let Some(bystander) = t.spawn_window(BYSTANDER, &[]) else {
        return Err(t.fail("cannot map the bystander window"));
    };
    let windows = t.window_count();
    require_eq!(t, windows, 3);
    Ok(Scene {
        client,
        events,
        target,
        _bystander: bystander,
    })
}

fn xdg_activation_serial(t: &mut Test) -> TestResult {
    let Scene {
        mut client,
        mut events,
        target,
        _bystander,
    } = start_scene(t)?;

    // Nothing is urgent at the start: the previous window of the focus
    // history gets the focus, not the target.
    arrange_history(t)?;
    let selected = focus_urgent_or_last(t)?;
    check_eq!(t, selected, BYSTANDER);
    arrange_history(t)?;
    // Mapping a window may announce it as urgent; only what happens from here
    // on is of interest.
    let _ = drain_urgent(&mut events, Duration::from_millis(300));

    t.log("activation without set_serial");
    let Some(empty) = activate(t, &mut client, 1, None) else {
        return Err(t.fail("the client did not answer the activation without a serial"));
    };
    check_eq!(t, empty, false);
    let source_focused = focused(t, SOURCE);
    check_eq!(t, source_focused, true);
    let urgent = drain_urgent(&mut events, Duration::from_millis(500));
    check_eq!(t, urgent, vec![target.clone()]);
    let windows = t.window_count();
    check_eq!(t, windows, 3);
    // The target is the urgent window.
    let selected = focus_urgent_or_last(t)?;
    check_eq!(t, selected, TARGET);

    t.log("activation with a real pointer button serial");
    arrange_history(t)?;
    move_cursor_to_source(t)?;
    t.sync(1);
    let pressed = click(t, BTN_LEFT, true);
    let outcome = activation_with_button_serial(t, &mut client, &mut events, &target, pressed);
    // Always release the button, whatever the outcome.
    if pressed {
        click(t, BTN_LEFT, false);
    }
    outcome
}

/// The part of the test that runs while the button is held.
fn activation_with_button_serial(
    t: &mut Test,
    client: &mut Client,
    events: &mut EventStream,
    target: &str,
    pressed: bool,
) -> TestResult {
    require!(t, pressed, "the probe pressed the left button");
    let Some(line) = client.wait_line("button ", STEP) else {
        return Err(t.fail("the client did not report the button press"));
    };
    let serial: u32 = line
        .strip_prefix("button ")
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    require!(t, serial != 0, "the button serial {serial} is not zero");
    let released = click(t, BTN_LEFT, false);
    require!(t, released, "the probe released the left button");
    let source_focused = focused(t, SOURCE);
    require_eq!(t, source_focused, true);

    let Some(empty) = activate(t, client, 2, Some(serial)) else {
        return Err(t.fail("the client did not answer the activation with a serial"));
    };
    check_eq!(t, empty, false);
    let target_focused = t.wait_for(STEP, || focused(t, TARGET));
    require_eq!(t, target_focused, true);
    // The activation marks the window urgent and the focus change clears the
    // mark: no window stays urgent. The target holds the focus, the source is
    // the previous window; were the target still marked, the dispatcher would
    // keep the focus on it.
    let _ = drain_urgent(events, Duration::from_millis(300));
    let selected = focus_urgent_or_last(t)?;
    check_eq!(t, selected, SOURCE);

    t.log("activation with an already consumed serial");
    arrange_history(t)?;
    let Some(empty) = activate(t, client, 3, Some(serial)) else {
        return Err(t.fail("the client did not answer the activation with a used serial"));
    };
    check_eq!(t, empty, false);
    let source_focused = focused(t, SOURCE);
    check_eq!(t, source_focused, true);
    let urgent = drain_urgent(events, Duration::from_millis(500));
    check_eq!(t, urgent, vec![target.to_owned()]);
    let windows = t.window_count();
    check_eq!(t, windows, 3);
    let selected = focus_urgent_or_last(t)?;
    check_eq!(t, selected, TARGET);
    Ok(())
}

/// The name of the workspace that holds the window with `class`, from the
/// `clients` reply.
fn workspace_of(t: &Test, class: &str) -> Option<String> {
    let clients = t.request_json("clients");
    clients
        .as_array()?
        .iter()
        .find(|c| c["class"] == class)
        .and_then(|c| c["workspace"]["name"].as_str())
        .map(str::to_owned)
}

/// Asks the client for the workspaces the compositor announced and returns
/// whether the workspace `name` carries the urgent state; `None` when the
/// client did not answer or the workspace is not announced.
fn workspace_urgent(client: &mut Client, id: u32, name: &str) -> Option<bool> {
    if !client.send(&format!("workspaces {id}")) {
        return None;
    }
    let prefix = format!("workspaces {id} ");
    let line = client.wait_line(&prefix, STEP)?;
    let report = line.strip_prefix(&prefix)?;
    report.split(',').find_map(|entry| {
        let (workspace, flag) = entry.split_once(":urgent=")?;
        (workspace == name).then_some(flag == "1")
    })
}

/// An activation without a valid serial marks the target window urgent, so
/// the workspace that holds it must be reported urgent through
/// `ext_workspace_v1`; focusing the window clears the report again.
fn xdg_activation_workspace_urgent(t: &mut Test) -> TestResult {
    let Scene {
        mut client,
        mut events,
        target,
        _bystander,
    } = start_scene(t)?;
    let Some(workspace) = workspace_of(t, TARGET) else {
        return Err(t.fail("the clients reply names no workspace for the target"));
    };
    t.log(format!("the target is on workspace {workspace}"));

    arrange_history(t)?;
    let urgent = workspace_urgent(&mut client, 1, &workspace);
    require!(
        t,
        urgent.is_some(),
        "the client reports workspace {workspace} through ext_workspace_v1"
    );
    check_eq!(t, urgent, Some(false));
    let _ = drain_urgent(&mut events, Duration::from_millis(300));

    let Some(empty) = activate(t, &mut client, 1, None) else {
        return Err(t.fail("the client did not answer the activation without a serial"));
    };
    check_eq!(t, empty, false);
    let source_focused = focused(t, SOURCE);
    check_eq!(t, source_focused, true);
    // The compositor marked the target urgent (the event socket says so); the
    // workspace report must follow the mark.
    let marked = drain_urgent(&mut events, Duration::from_millis(500));
    check_eq!(t, marked, vec![target]);
    let mut query = 1;
    let urgent = t.wait_for(STEP, || {
        query += 1;
        workspace_urgent(&mut client, 100 + query, &workspace) == Some(true)
    });
    check_eq!(t, urgent, true);

    // Focusing the target clears the mark and with it the report.
    focus_class(t, TARGET)?;
    let urgent = workspace_urgent(&mut client, 3, &workspace);
    check_eq!(t, urgent, Some(false));
    Ok(())
}
