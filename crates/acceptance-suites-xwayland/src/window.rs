// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! X11 windows through the real Xwayland: managed like Wayland windows
//! (listed, focused, moved, resized, fullscreened and closed by the window
//! manager), with override-redirect windows left unmanaged.

use std::time::Duration;

use hyperwm_acceptance::{
    Need, Suite, Test, TestCase, TestResult, check, check_eq, check_ok, require,
};

use crate::support::{
    STEP, ask, dispatch_ok, options, pair, poll_until, seen_or_wait, settled_geometry, spawn_x11,
    window_json, x11_geometry,
};

pub fn suite() -> Suite {
    Suite {
        name: "x11_window",
        options,
        tests: vec![
            TestCase::new("maps_as_managed_window", maps_as_managed_window),
            TestCase::new(
                "takes_focus_and_receives_keys",
                takes_focus_and_receives_keys,
            )
            .needs(Need::Probe),
            TestCase::new("moves_and_resizes", moves_and_resizes),
            TestCase::new("fullscreen_and_back", fullscreen_and_back),
            TestCase::new(
                "killactive_sends_delete_window",
                killactive_sends_delete_window,
            ),
            TestCase::new("override_redirect_popup", override_redirect_popup),
        ],
    }
}

const CLASS: &str = "x11-alpha";

/// The X11 window is listed as an Xwayland window with its class, title and
/// process, and a new title reaches the window manager.
fn maps_as_managed_window(t: &mut Test) -> TestResult {
    let mut client = spawn_x11(t, CLASS, &["--title", "Alpha X11 Window"])?;
    let Some(window) = window_json(t, CLASS) else {
        return Err(t.fail(format!("no window with class {CLASS} in clients")));
    };
    t.log(format!("clients entry: {window}"));
    check_eq!(t, window["xwayland"].as_bool(), Some(true));
    check_eq!(t, window["mapped"].as_bool(), Some(true));
    check_eq!(t, window["title"].as_str(), Some("Alpha X11 Window"));
    check_eq!(t, window["initialClass"].as_str(), Some(CLASS));
    check_eq!(t, window["pid"].as_i64(), Some(i64::from(client.pid())));

    let text = t.request("clients");
    check!(
        t,
        text.contains("xwayland: 1") && text.contains(&format!("class: {CLASS}")),
        "the text form lists the window as xwayland with its class"
    );

    ask(t, &mut client, "title Renamed X11 Window", "ok")?;
    let renamed = poll_until(STEP, || {
        window_json(t, CLASS).and_then(|w| w["title"].as_str().map(str::to_owned))
            == Some("Renamed X11 Window".to_string())
    });
    check!(t, renamed, "the new title reaches clients");
    client.kill();
    Ok(())
}

/// The newly mapped X11 window gets the keyboard focus, and key presses of
/// the seat reach it through Xwayland.
fn takes_focus_and_receives_keys(t: &mut Test) -> TestResult {
    let mut client = spawn_x11(t, CLASS, &[])?;
    require!(
        t,
        seen_or_wait(&mut client, "focus-in"),
        "the X11 window receives FocusIn"
    );
    let active = t.request_json("activewindow");
    check_eq!(t, active["class"].as_str(), Some(CLASS));
    check_eq!(t, active["xwayland"].as_bool(), Some(true));

    // xkb key code 38 is the A key; X11 key codes are xkb key codes
    let reply = t.probe("keybind 1 0 38");
    check_ok!(t, reply);
    let pressed = client.wait_line("key 38 ", STEP);
    check_eq!(t, pressed.as_deref(), Some("key 38 pressed"));
    let reply = t.probe("keybind 0 0 38");
    check_ok!(t, reply);
    let released = client.wait_line("key 38 ", STEP);
    check_eq!(t, released.as_deref(), Some("key 38 released"));
    client.kill();
    Ok(())
}

/// Floating, the window follows `resizeactive` and `moveactive`: the X11
/// client sees the geometry the window manager reports.
fn moves_and_resizes(t: &mut Test) -> TestResult {
    let mut client = spawn_x11(t, CLASS, &[])?;
    dispatch_ok(t, &format!("setfloating class:{CLASS}"))?;
    dispatch_ok(t, &format!("focuswindow class:{CLASS}"))?;

    dispatch_ok(t, "resizeactive exact 500 350")?;
    dispatch_ok(t, "moveactive exact 200 150")?;
    let (x, managed) = settled_geometry(t, &mut client, CLASS)?;
    check_eq!(t, x, managed);
    check_eq!(t, (managed.2, managed.3), (500, 350));

    // a floating window keeps its centre when resized: resize first, then
    // move to a known position
    dispatch_ok(t, "resizeactive exact 420 260")?;
    dispatch_ok(t, "moveactive exact 300 200")?;
    let (x2, managed2) = settled_geometry(t, &mut client, CLASS)?;
    check_eq!(t, x2, managed2);
    check_eq!(
        t,
        (managed2.0 - managed.0, managed2.1 - managed.1),
        (100, 50)
    );
    check_eq!(t, (managed2.2, managed2.3), (420, 260));
    client.kill();
    Ok(())
}

/// The size of the monitor the window is on.
fn monitor_size(t: &Test, monitor_id: i64) -> Option<(i64, i64)> {
    let monitors = t.request_json("monitors");
    let m = monitors
        .as_array()?
        .iter()
        .find(|m| m["id"].as_i64() == Some(monitor_id))?
        .clone();
    let scale = m["scale"].as_f64().unwrap_or(1.0);
    let (w, h) = (m["width"].as_f64()?, m["height"].as_f64()?);
    Some(((w / scale).round() as i64, (h / scale).round() as i64))
}

/// The dispatcher and the client's own `_NET_WM_STATE` request both make
/// the window fullscreen on its monitor and back to its former geometry.
fn fullscreen_and_back(t: &mut Test) -> TestResult {
    let mut client = spawn_x11(t, CLASS, &[])?;
    dispatch_ok(t, &format!("focuswindow class:{CLASS}"))?;
    let (before, _) = settled_geometry(t, &mut client, CLASS)?;
    let Some(window) = window_json(t, CLASS) else {
        return Err(t.fail("the window left clients"));
    };
    let monitor = window["monitor"].as_i64().unwrap_or(-1);
    let Some(full) = monitor_size(t, monitor) else {
        return Err(t.fail(format!("no monitor with id {monitor}")));
    };
    t.log(format!(
        "before: {before:?}, monitor {monitor} size {full:?}"
    ));

    // the window manager's dispatcher
    dispatch_ok(t, "fullscreen fullscreen set")?;
    check!(
        t,
        client.wait_line("net-wm-state fullscreen", STEP).is_some(),
        "the client sees _NET_WM_STATE_FULLSCREEN"
    );
    let reached = poll_until(STEP, || x11_size(&mut client) == Some(full));
    check!(t, reached, "the X11 window covers the monitor ({full:?})");
    let active = t.request_json("activewindow");
    check_eq!(t, active["fullscreen"].as_i64(), Some(2));

    dispatch_ok(t, "fullscreen fullscreen unset")?;
    check!(
        t,
        wait_state_without_fullscreen(&mut client),
        "the client sees _NET_WM_STATE_FULLSCREEN removed"
    );
    let back = poll_until(STEP, || x11_size(&mut client) == Some((before.2, before.3)));
    check!(t, back, "the X11 window gets its former size back");
    check_eq!(
        t,
        t.request_json("activewindow")["fullscreen"].as_i64(),
        Some(0)
    );

    // the client's own request (_NET_WM_STATE client message)
    ask(t, &mut client, "fullscreen", "ok")?;
    let requested = poll_until(STEP, || {
        t.request_json("activewindow")["fullscreen"].as_i64() == Some(2)
    });
    check!(t, requested, "the client's fullscreen request is granted");
    check!(
        t,
        poll_until(STEP, || x11_size(&mut client) == Some(full)),
        "the X11 window covers the monitor after its own request"
    );
    ask(t, &mut client, "unfullscreen", "ok")?;
    let left = poll_until(STEP, || {
        t.request_json("activewindow")["fullscreen"].as_i64() == Some(0)
    });
    check!(
        t,
        left,
        "the client's request to leave fullscreen is granted"
    );
    check!(
        t,
        poll_until(STEP, || x11_size(&mut client) == Some((before.2, before.3))),
        "the X11 window gets its former size back after its own request"
    );
    client.kill();
    Ok(())
}

/// Waits up to `STEP` for a `net-wm-state` line without `fullscreen`.
fn wait_state_without_fullscreen(client: &mut hyperwm_acceptance::Client) -> bool {
    let deadline = std::time::Instant::now() + STEP;
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        match client.wait_line("net-wm-state ", left) {
            Some(line) if !line.split([' ', ',']).any(|s| s == "fullscreen") => return true,
            Some(_) => continue,
            None => return false,
        }
    }
}

/// The X11 client's current size, `None` when it does not answer.
fn x11_size(client: &mut hyperwm_acceptance::Client) -> Option<(i64, i64)> {
    if !client.send("geometry") {
        return None;
    }
    let line = client.wait_line("geometry ", STEP)?;
    crate::support::parse_geometry(&line).map(|g| (g.2, g.3))
}

/// `killactive` closes the X11 window through WM_DELETE_WINDOW: the client
/// receives the message and exits by itself.
fn killactive_sends_delete_window(t: &mut Test) -> TestResult {
    let mut client = spawn_x11(t, CLASS, &[])?;
    dispatch_ok(t, &format!("focuswindow class:{CLASS}"))?;
    dispatch_ok(t, "killactive")?;
    check!(
        t,
        client.wait_line("close", STEP).is_some(),
        "the client receives WM_DELETE_WINDOW"
    );
    check_eq!(t, client.wait_exit(STEP), Some(0));
    let closed = poll_until(STEP, || window_json(t, CLASS).is_none());
    check!(t, closed, "the window is gone from clients");
    Ok(())
}

/// An override-redirect popup menu appears where the client put it, above
/// its parent window, without taking the focus or a place in the layout.
fn override_redirect_popup(t: &mut Test) -> TestResult {
    let mut client = spawn_x11(t, CLASS, &[])?;
    dispatch_ok(t, &format!("setfloating class:{CLASS}"))?;
    dispatch_ok(t, &format!("focuswindow class:{CLASS}"))?;
    dispatch_ok(t, "resizeactive exact 400 300")?;
    dispatch_ok(t, "moveactive exact 100 100")?;
    let (parent, _) = settled_geometry(t, &mut client, CLASS)?;
    let Some(parent_window) = window_json(t, CLASS) else {
        return Err(t.fail("the parent left clients"));
    };
    let parent_address = parent_window["address"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let focus_out_before = count_focus_out(&mut client);

    let (px, py) = (parent.0 + 50, parent.1 + 50);
    let reply = ask(
        t,
        &mut client,
        &format!("popup {px} {py} 150x100"),
        "popup ",
    )?;
    let popup_id = reply.trim_start_matches("popup ").to_string();
    t.log(format!("popup {popup_id} at {px},{py}"));
    let popup_class = format!("{CLASS}-popup");
    let listed = poll_until(STEP, || window_json(t, &popup_class).is_some());
    require!(t, listed, "the popup appears as a window");
    let Some(popup) = window_json(t, &popup_class) else {
        return Err(t.fail("the popup left clients"));
    };
    t.log(format!("popup entry: {popup}"));
    check_eq!(t, popup["xwayland"].as_bool(), Some(true));
    check_eq!(t, popup["floating"].as_bool(), Some(true));
    // not laid out: exactly where and as large as the client put it
    check_eq!(t, pair(&popup, "at"), Some((px, py)));
    check_eq!(t, pair(&popup, "size"), Some((150, 100)));

    // the parent keeps the focus, its place and its size
    std::thread::sleep(Duration::from_millis(200));
    let active = t.request_json("activewindow");
    check_eq!(
        t,
        active["address"].as_str().unwrap_or_default(),
        parent_address.as_str()
    );
    check_eq!(t, count_focus_out(&mut client), focus_out_before);
    let parent_after =
        window_json(t, CLASS).and_then(|w| Some((pair(&w, "at")?, pair(&w, "size")?)));
    check_eq!(
        t,
        parent_after,
        Some(((parent.0, parent.1), (parent.2, parent.3)))
    );
    let geometry = x11_geometry(t, &mut client)?;
    check_eq!(t, geometry, parent);

    // the popup is stacked above its parent
    let stacking = ask(t, &mut client, "stacking", "stacking ")?;
    t.log(format!("X stacking (bottom to top): {stacking}"));
    check!(
        t,
        stacking
            .trim_start_matches("stacking ")
            .split(' ')
            .next_back()
            == Some(popup_id.as_str()),
        "the popup is the topmost of the client's windows ({stacking})"
    );
    client.kill();
    Ok(())
}

fn count_focus_out(client: &mut hyperwm_acceptance::Client) -> usize {
    client
        .lines_so_far()
        .iter()
        .filter(|l| l.as_str() == "focus-out")
        .count()
}
