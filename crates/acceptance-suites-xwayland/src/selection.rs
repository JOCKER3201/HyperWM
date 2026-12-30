// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The clipboard and the primary selection between Wayland and X11 clients,
//! through the window manager's selection bridge.
//!
//! The source suite tests the bridge's guard in process: a selection whose
//! source is an X11 client must never be served back to X through the
//! window manager. Here the same guard is observed from the outside: an X11
//! client that owns a selection stays its owner (the window manager does
//! not take the ownership back for the selection it just bridged), serves
//! its own requests directly, and the Wayland side still reads its text.

use std::time::{Duration, Instant};

use hyperwm_acceptance::{Abort, Client, Suite, Test, TestCase, TestResult, check, check_eq};

use crate::support::{
    STEP, ask, ask_within, dispatch_ok, options, point_at, seen_or_wait, spawn_clipboard, spawn_x11,
};

pub fn suite() -> Suite {
    Suite {
        name: "selection",
        options,
        tests: vec![
            TestCase::new("clipboard_wayland_to_x11", clipboard_wayland_to_x11),
            TestCase::new("primary_wayland_to_x11", primary_wayland_to_x11),
            TestCase::new("clipboard_x11_to_wayland", clipboard_x11_to_wayland),
            TestCase::new("primary_x11_to_wayland", primary_x11_to_wayland),
            TestCase::new("x11_selection_source_guard", x11_selection_source_guard),
        ],
    }
}

const WAYLAND_CLASS: &str = "wl-clipboard";
const X11_CLASS: &str = "x11-clipboard";

/// Asks `client` with `command` until the reply equals `expected` or `STEP`
/// passed (the window manager bridges the selection asynchronously);
/// returns the last reply.
fn ask_until(
    t: &mut Test,
    client: &mut Client,
    command: &str,
    prefix: &str,
    expected: &str,
) -> Result<String, Abort> {
    let deadline = Instant::now() + STEP;
    loop {
        // the clipboard client itself waits up to STEP for an offer
        let reply = ask_within(t, client, command, prefix, STEP * 2)?;
        if reply == expected || Instant::now() >= deadline {
            return Ok(reply);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The Wayland client sets the selection, then the X11 client (focused)
/// reads it.
fn wayland_to_x11(t: &mut Test, kind: &str, text: &str) -> TestResult {
    let mut wayland = spawn_clipboard(t, WAYLAND_CLASS)?;
    dispatch_ok(t, &format!("focuswindow class:{WAYLAND_CLASS}"))?;
    check!(
        t,
        seen_or_wait(&mut wayland, "keyboard-enter"),
        "the Wayland client has the keyboard focus"
    );
    let reply = ask(t, &mut wayland, &format!("set {kind} {text}"), "set ")?;
    check_eq!(t, reply, format!("set {kind}"));

    let mut x11 = spawn_x11(t, X11_CLASS, &[])?;
    dispatch_ok(t, &format!("focuswindow class:{X11_CLASS}"))?;
    check!(
        t,
        seen_or_wait(&mut x11, "focus-in"),
        "the X11 client has the keyboard focus"
    );
    let expected = format!("selection {kind} {text}");
    let reply = ask_until(
        t,
        &mut x11,
        &format!("get-selection {kind}"),
        "selection",
        &expected,
    )?;
    check_eq!(t, reply, expected);
    check!(
        t,
        wayland
            .lines_so_far()
            .iter()
            .any(|l| l.starts_with(&format!("sent {kind} "))),
        "the Wayland source was read"
    );
    x11.kill();
    wayland.kill();
    Ok(())
}

/// The X11 client (focused) sets the selection, then the Wayland client
/// (focused) reads it.
fn x11_to_wayland(t: &mut Test, kind: &str, text: &str) -> TestResult {
    let mut x11 = spawn_x11(t, X11_CLASS, &[])?;
    dispatch_ok(t, &format!("focuswindow class:{X11_CLASS}"))?;
    check!(
        t,
        seen_or_wait(&mut x11, "focus-in"),
        "the X11 client has the keyboard focus"
    );
    // as when text is selected with the mouse: the pointer is over the X11
    // window when it takes the selection
    point_at(t, X11_CLASS)?;
    let reply = ask(
        t,
        &mut x11,
        &format!("set-selection {kind} {text}"),
        "owner ",
    )?;
    check_eq!(t, reply, format!("owner {kind} self"));

    let mut wayland = spawn_clipboard(t, WAYLAND_CLASS)?;
    dispatch_ok(t, &format!("focuswindow class:{WAYLAND_CLASS}"))?;
    check!(
        t,
        seen_or_wait(&mut wayland, "keyboard-enter"),
        "the Wayland client has the keyboard focus"
    );
    // the primary selection is offered to the client under the pointer
    point_at(t, WAYLAND_CLASS)?;
    let expected = format!("selection {kind} {text}");
    let reply = ask_until(
        t,
        &mut wayland,
        &format!("get {kind}"),
        "selection",
        &expected,
    )?;
    check_eq!(t, reply, expected);
    x11.kill();
    wayland.kill();
    Ok(())
}

fn clipboard_wayland_to_x11(t: &mut Test) -> TestResult {
    wayland_to_x11(t, "clipboard", "clipboard text from Wayland")
}

fn primary_wayland_to_x11(t: &mut Test) -> TestResult {
    wayland_to_x11(t, "primary", "primary text from Wayland")
}

fn clipboard_x11_to_wayland(t: &mut Test) -> TestResult {
    x11_to_wayland(t, "clipboard", "clipboard text from X11")
}

fn primary_x11_to_wayland(t: &mut Test) -> TestResult {
    x11_to_wayland(t, "primary", "primary text from X11")
}

/// A selection owned by an X11 client is bridged to Wayland without the
/// window manager taking it back on the X side.
fn x11_selection_source_guard(t: &mut Test) -> TestResult {
    let mut x11 = spawn_x11(t, X11_CLASS, &[])?;
    dispatch_ok(t, &format!("focuswindow class:{X11_CLASS}"))?;
    check!(
        t,
        seen_or_wait(&mut x11, "focus-in"),
        "the X11 client has the keyboard focus"
    );
    point_at(t, X11_CLASS)?;
    for (kind, text) in [
        ("clipboard", "guarded clipboard"),
        ("primary", "guarded primary"),
    ] {
        let reply = ask(
            t,
            &mut x11,
            &format!("set-selection {kind} {text}"),
            "owner ",
        )?;
        check_eq!(t, reply, format!("owner {kind} self"));
    }

    // the Wayland side receives both selections from the X11 source
    let mut wayland = spawn_clipboard(t, WAYLAND_CLASS)?;
    dispatch_ok(t, &format!("focuswindow class:{WAYLAND_CLASS}"))?;
    check!(
        t,
        seen_or_wait(&mut wayland, "keyboard-enter"),
        "the Wayland client has the keyboard focus"
    );
    point_at(t, WAYLAND_CLASS)?;
    for (kind, text) in [
        ("clipboard", "guarded clipboard"),
        ("primary", "guarded primary"),
    ] {
        let expected = format!("selection {kind} {text}");
        let reply = ask_until(
            t,
            &mut wayland,
            &format!("get {kind}"),
            "selection",
            &expected,
        )?;
        check_eq!(t, reply, expected);
    }

    // back on X11: the client still owns both selections and serves them
    // itself; the window manager never claimed them back
    dispatch_ok(t, &format!("focuswindow class:{X11_CLASS}"))?;
    point_at(t, X11_CLASS)?;
    check!(
        t,
        x11.wait_line("focus-in", STEP).is_some(),
        "the X11 client has the keyboard focus again"
    );
    std::thread::sleep(Duration::from_millis(300));
    for (kind, text) in [
        ("clipboard", "guarded clipboard"),
        ("primary", "guarded primary"),
    ] {
        let reply = ask(t, &mut x11, &format!("owner {kind}"), "owner ")?;
        check_eq!(t, reply, format!("owner {kind} self"));
        let reply = ask(t, &mut x11, &format!("get-selection {kind}"), "selection")?;
        check_eq!(t, reply, format!("selection {kind} {text}"));
    }
    let cleared: Vec<String> = x11
        .lines_so_far()
        .into_iter()
        .filter(|l| l.starts_with("selection-clear"))
        .collect();
    check!(
        t,
        cleared.is_empty(),
        "the X11 client never lost a selection ({cleared:?})"
    );
    let cancelled: Vec<String> = wayland
        .lines_so_far()
        .into_iter()
        .filter(|l| l.starts_with("sent "))
        .collect();
    check!(
        t,
        cancelled.is_empty(),
        "nothing asked the Wayland client for data it never offered ({cancelled:?})"
    );
    x11.kill();
    wayland.kill();
    Ok(())
}
