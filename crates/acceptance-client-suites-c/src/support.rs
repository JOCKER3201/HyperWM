// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Helpers shared by the scenario suites: starting a scenario client and
//! reading the compositor's replies.

use std::time::Duration;

use hyperwm_acceptance::{Abort, Client, Test, text};

/// How long a single step (client start, window mapping, one reply) may take.
pub const STEP: Duration = Duration::from_secs(5);

/// Starts the scenario client `binary` with `args`.
pub fn start_client(t: &mut Test, binary: &str, args: &[&str]) -> Result<Client, Abort> {
    match t.spawn_client(binary, args) {
        Ok(client) => {
            t.log(format!("{binary} started (pid {})", client.pid()));
            Ok(client)
        }
        Err(error) => Err(t.fail(format!("cannot start {binary}: {error}"))),
    }
}

/// Sends a dispatcher request and fails the test unless it answers `ok`.
pub fn dispatch_ok(t: &mut Test, request: &str) -> Result<(), Abort> {
    let reply = t.dispatch(request);
    if reply == "ok" {
        t.pass(format!("dispatch {request}: ok"));
        Ok(())
    } else {
        Err(t.fail(format!("dispatch {request} answered '{reply}'")))
    }
}

/// A window's position and size as the compositor reports them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Parses `a,b` (the format of the `at` and `size` attributes).
fn pair(text: &str) -> Option<(i32, i32)> {
    let (a, b) = text.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// The geometry of the active window; zeros when there is none.
pub fn active_geometry(t: &Test) -> Geometry {
    let reply = t.request("activewindow");
    let (x, y) = pair(&text::attribute(&reply, "at")).unwrap_or_default();
    let (w, h) = pair(&text::attribute(&reply, "size")).unwrap_or_default();
    Geometry { x, y, w, h }
}

/// Whether the window with this class is the active window and holds the
/// keyboard focus (checked by the probe).
pub fn focused(t: &Test, class: &str) -> bool {
    text::attribute(&t.request("activewindow"), "class") == class
        && t.probe(&format!("check_keyboard_focus_window {class}")) == "ok"
}

/// Moves the cursor to the layout coordinates `x`, `y`.
pub fn move_cursor(t: &Test, x: i32, y: i32) -> bool {
    t.dispatch(&format!("movecursor {x} {y}")) == "ok"
}

/// Presses (`true`) or releases the left mouse button through the probe.
pub fn click(t: &Test, button: u32, pressed: bool) -> bool {
    t.probe(&format!("click {button} {}", u8::from(pressed))) == "ok"
}
