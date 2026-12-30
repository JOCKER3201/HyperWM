// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Interactive move and resize requested by a client
//! (`xdg_toplevel.move` and `xdg_toplevel.resize`): they need the serial of a
//! real button press, follow the pointer until the button is released, are
//! ignored for a stale serial, and an invalid resize edge is a protocol error
//! that disconnects the client.

use std::time::Duration;

use hyperwm_acceptance::{
    Abort, Client, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check, check_eq,
    check_max_delta, require, require_contains, subtest,
};

use crate::support::{
    Geometry, STEP, active_geometry, click, dispatch_ok, move_cursor, start_client,
};

const CLIENT: &str = "hyperwm-test-interactive";
/// `BTN_LEFT` of the evdev interface.
const BTN_LEFT: u32 = 0x110;

pub fn suite() -> Suite {
    Suite {
        name: "interactive",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("xdg_interactive", xdg_interactive).needs(Need::Probe)],
    }
}

/// What the client's `status` line reports.
struct Status {
    leave: i64,
    motion_after_request: i64,
    button_presses: i64,
    resizing: bool,
}

/// The value of `key=<number>` in a status line.
fn status_value(line: &str, key: &str) -> Option<i64> {
    let pattern = format!("{key}=");
    let rest = &line[line.find(&pattern)? + pattern.len()..];
    rest.split(' ').next()?.parse().ok()
}

/// The running client and the way the tests talk to it.
struct Interactive {
    client: Client,
    pid: i32,
}

impl Interactive {
    fn send_and_wait(&mut self, command: &str, reply_prefix: &str) -> bool {
        self.client.send(command) && self.client.wait_line(reply_prefix, STEP).is_some()
    }

    fn wait_button_serial(&mut self) -> Option<u32> {
        let line = self.client.wait_line("button ", STEP)?;
        line.strip_prefix("button ")?.trim().parse().ok()
    }

    fn status(&mut self) -> Option<Status> {
        if !self.client.send("status") {
            return None;
        }
        let line = self.client.wait_line("status ", STEP)?;
        Some(Status {
            leave: status_value(&line, "leave")?,
            motion_after_request: status_value(&line, "motion_after_request")?,
            button_presses: status_value(&line, "button_presses")?,
            resizing: status_value(&line, "resizing")? == 1,
        })
    }

    fn request_move(&mut self) -> bool {
        self.send_and_wait("move", "requested move")
    }

    fn request_resize(&mut self, edge: &str) -> bool {
        self.send_and_wait(&format!("resize {edge}"), "requested resize")
    }

    fn request_resize_with_serial(&mut self, serial: u32, edge: &str) -> bool {
        self.send_and_wait(
            &format!("resize-serial {serial} {edge}"),
            "requested resize",
        )
    }

    fn request_raw_resize(&mut self, edge: u32) -> bool {
        self.send_and_wait(&format!("resize-raw {edge}"), "requested resize")
    }

    fn wait_resizing(&mut self, resizing: bool) -> bool {
        self.client
            .wait_line(&format!("configure resizing={}", u8::from(resizing)), STEP)
            .is_some()
    }
}

/// Focuses the client's window.
fn focus_client(t: &Test, pid: i32) -> bool {
    t.dispatch(&format!("focuswindow pid:{pid}")) == "ok"
}

/// Floats the client's window and places it at `geometry`; waits until the
/// compositor reports exactly that geometry for the active window.
fn set_client_geometry(t: &mut Test, pid: i32, geometry: Geometry) -> Result<(), Abort> {
    if !focus_client(t, pid) {
        return Err(t.fail(format!("cannot focus the window of pid {pid}")));
    }
    dispatch_ok(t, &format!("setfloating pid:{pid}"))?;
    dispatch_ok(
        t,
        &format!(
            "resizewindowpixel exact {} {},pid:{pid}",
            geometry.w, geometry.h
        ),
    )?;
    dispatch_ok(
        t,
        &format!(
            "movewindowpixel exact {} {},pid:{pid}",
            geometry.x, geometry.y
        ),
    )?;
    let reached = t.wait_for(Duration::from_millis(2500), || {
        focus_client(t, pid) && active_geometry(t) == geometry
    });
    if reached {
        t.pass(format!(
            "the window of pid {pid} has the geometry {geometry:?}"
        ));
        Ok(())
    } else {
        let current = active_geometry(t);
        Err(t.fail(format!(
            "timed out waiting for the geometry {geometry:?} of pid {pid}, got {current:?}"
        )))
    }
}

fn press(t: &mut Test) -> Result<(), Abort> {
    if click(t, BTN_LEFT, true) {
        Ok(())
    } else {
        Err(t.fail("the probe could not press the left button"))
    }
}

fn release(t: &mut Test) -> Result<(), Abort> {
    if click(t, BTN_LEFT, false) {
        Ok(())
    } else {
        Err(t.fail("the probe could not release the left button"))
    }
}

fn move_to(t: &mut Test, x: i32, y: i32) -> Result<(), Abort> {
    if move_cursor(t, x, y) {
        Ok(())
    } else {
        Err(t.fail(format!("cannot move the cursor to {x},{y}")))
    }
}

/// `xdg_toplevel.move`: the pointer focus is cleared (a leave event, no more
/// motion) and the window follows the pointer.
fn move_follows_pointer(t: &mut Test, c: &mut Interactive) -> TestResult {
    set_client_geometry(
        t,
        c.pid,
        Geometry {
            x: 300,
            y: 300,
            w: 500,
            h: 400,
        },
    )?;
    let start = active_geometry(t);
    move_to(t, start.x + 100, start.y + 100)?;
    t.sync(1);
    press(t)?;
    let serial = c.wait_button_serial();
    require!(t, serial.is_some(), "the client reported the button press");
    let requested = c.request_move();
    require!(t, requested, "the client requested a move");
    move_to(t, start.x + 220, start.y + 180)?;

    let Some(status) = c.status() else {
        return Err(t.fail("the client did not answer the status request"));
    };
    if status.leave < 1 {
        t.mark_failed(format!(
            "xdg move should clear pointer focus and send leave, got {} leave events",
            status.leave
        ));
    } else {
        t.pass(format!("xdg move sent {} leave events", status.leave));
    }
    let motion = status.motion_after_request;
    check_eq!(t, motion, 0);
    check!(
        t,
        status.button_presses >= 1,
        "the client counted {} button presses",
        status.button_presses
    );
    check!(
        t,
        !status.resizing,
        "a move does not set the resizing state"
    );

    release(t)?;
    let end = active_geometry(t);
    check_max_delta!(t, end.x, start.x + 120, 5);
    check_max_delta!(t, end.y, start.y + 80, 5);
    check_max_delta!(t, end.w, start.w, 2);
    check_max_delta!(t, end.h, start.h, 2);
    Ok(())
}

/// `xdg_toplevel.resize` with the right edge: the resizing state is set
/// while the button is held and the width follows the pointer.
fn resize_right(t: &mut Test, c: &mut Interactive) -> TestResult {
    set_client_geometry(
        t,
        c.pid,
        Geometry {
            x: 400,
            y: 300,
            w: 500,
            h: 400,
        },
    )?;
    let floating = t.request("activewindow");
    require_contains!(t, floating, "floating: 1");
    let start = active_geometry(t);
    move_to(t, start.x + 250, start.y + 200)?;
    t.sync(1);
    press(t)?;
    let serial = c.wait_button_serial();
    require!(t, serial.is_some(), "the client reported the button press");
    let requested = c.request_resize("right");
    require!(t, requested, "the client requested a resize");
    let resizing = c.wait_resizing(true);
    require!(t, resizing, "the client was configured as resizing");
    move_to(t, start.x + 410, start.y + 200)?;

    let resized = t.wait_for(Duration::from_millis(2500), || {
        move_cursor(t, start.x + 410, start.y + 200);
        active_geometry(t).w >= start.w + 150
    });
    if !resized {
        t.mark_failed("xdg resize did not update the geometry before the release");
    }
    release(t)?;
    let stopped = c.wait_resizing(false);
    require!(t, stopped, "the client left the resizing state");

    let end = active_geometry(t);
    check_max_delta!(t, end.x, start.x, 2);
    check_max_delta!(t, end.y, start.y, 2);
    check_max_delta!(t, end.w, start.w + 160, 5);
    check_max_delta!(t, end.h, start.h, 2);
    Ok(())
}

/// A resize request with the serial of a button press that was already
/// released is ignored.
fn stale_serial_is_ignored(t: &mut Test, c: &mut Interactive) -> TestResult {
    set_client_geometry(
        t,
        c.pid,
        Geometry {
            x: 500,
            y: 300,
            w: 500,
            h: 400,
        },
    )?;
    let start = active_geometry(t);
    move_to(t, start.x + 250, start.y + 200)?;
    t.sync(1);
    press(t)?;
    let serial = c.wait_button_serial();
    require!(t, serial.is_some(), "the client reported the button press");
    release(t)?;
    let requested = c.request_resize_with_serial(serial.unwrap_or(0), "right");
    require!(
        t,
        requested,
        "the client requested a resize with the stale serial"
    );
    move_to(t, start.x + 380, start.y + 200)?;

    let after = active_geometry(t);
    check_max_delta!(t, after.x, start.x, 2);
    check_max_delta!(t, after.y, start.y, 2);
    check_max_delta!(t, after.w, start.w, 2);
    check_max_delta!(t, after.h, start.h, 2);
    Ok(())
}

/// An invalid resize edge is a protocol error: the compositor disconnects
/// the client, and keeps running.
fn invalid_edge_disconnects(t: &mut Test, c: &mut Interactive) -> TestResult {
    let at = active_geometry(t);
    move_to(t, at.x + 250, at.y + 200)?;
    t.sync(1);
    press(t)?;
    let serial = c.wait_button_serial();
    require!(t, serial.is_some(), "the client reported the button press");
    // The request is sent; the client may or may not manage to print its
    // line before the compositor disconnects it.
    let _ = c.request_raw_resize(123);
    let exit = c.client.wait_exit(STEP);
    check!(
        t,
        exit.is_some(),
        "the compositor disconnected the client ({exit:?})"
    );
    release(t)?;
    let clients = t.request("clients");
    check!(t, !clients.is_empty(), "the compositor still answers");
    Ok(())
}

fn xdg_interactive(t: &mut Test) -> TestResult {
    t.kill_all_windows();
    let client = start_client(t, CLIENT, &[])?;
    let mut interactive = Interactive {
        pid: client.pid(),
        client,
    };
    if interactive.client.wait_line("started", STEP).is_none() {
        return Err(t.fail(format!("{CLIENT} did not report 'started'")));
    }
    let mapped = t.wait_for(STEP, || t.window_count() == 1);
    require!(t, mapped, "the window of {CLIENT} is mapped");
    // The window animations only add noise to the geometry checks.
    dispatch_ok(t, &format!("setprop pid:{} no_anim 1", interactive.pid))?;
    if !focus_client(t, interactive.pid) {
        return Err(t.fail("cannot focus the window of the client"));
    }

    t.log("xdg_toplevel.move");
    subtest!(t, "move", move_follows_pointer(t, &mut interactive));
    t.log("xdg_toplevel.resize right");
    subtest!(t, "resize_right", resize_right(t, &mut interactive));
    t.log("a stale xdg resize serial is ignored");
    subtest!(
        t,
        "stale_serial",
        stale_serial_is_ignored(t, &mut interactive)
    );
    t.log("an invalid xdg resize edge disconnects the client");
    subtest!(
        t,
        "invalid_edge",
        invalid_edge_disconnects(t, &mut interactive)
    );

    drop(interactive);
    t.kill_all_windows();
    Ok(())
}
