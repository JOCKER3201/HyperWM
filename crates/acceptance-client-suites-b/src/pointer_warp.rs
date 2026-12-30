// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `wp_pointer_warp_v1`: a client moves the pointer to surface-local
//! coordinates; requests outside the surface are ignored.
//!
//! The compositor accepts a warp up to one pixel outside the surface on every
//! side (a margin that absorbs rounding of fractional surface positions), so
//! the scenario is split in two tests: `pointer_warp` covers targets inside
//! the surface and clearly outside it, `pointer_warp_margin` covers the
//! one-pixel margin and the first pixel beyond it.

use std::time::Duration;

use hyperwm_acceptance::{
    Client, InstanceOptions, Suite, Test, TestCase, TestResult, check, check_eq, require,
    require_eq,
};

use crate::support::{STEP, dispatch_ok, start_client};

const CLIENT: &str = "hyperwm-test-pointer-warp";

/// The border size of the base configuration: the surface starts this far
/// inside the window box that `activewindow` reports.
const BORDER_SIZE: i32 = 2;

/// A warp target in surface-local coordinates and whether the compositor
/// moves the pointer there.
type Warp = (i32, i32, bool);

/// Targets inside the surface and far outside it.
const WARPS: [Warp; 7] = [
    (100, 100, true),
    (0, 0, true),
    (200, 200, true),
    (100, -100, false),
    (234, 345, true),
    (13, 37, true),
    (-100, 100, false),
];

/// The one-pixel margin around the surface (accepted) and the first pixel
/// beyond it (ignored).
const MARGIN_WARPS: [Warp; 7] = [
    (100, 100, true),
    (-1, -1, true),
    (1, -1, true),
    (-1, 1, true),
    (-2, -2, false),
    (50, -2, false),
    (-2, 50, false),
];

pub fn suite() -> Suite {
    Suite {
        name: "pointer_warp",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("pointer_warp", pointer_warp),
            TestCase::new("pointer_warp_margin", pointer_warp_margin),
        ],
    }
}

/// Asks the client to warp and waits for its confirmation, which it sends
/// after the compositor processed the request.
fn send_warp(client: &mut Client, x: i32, y: i32) -> bool {
    client.send(&format!("warp {x} {y}"))
        && client
            .wait_line("parsed request to move to", Duration::from_millis(1500))
            .is_some()
}

/// The pointer position relative to the active window's box, from
/// `cursorpos` and `activewindow`.
fn cursor_in_window(t: &mut Test) -> Option<(i32, i32)> {
    let cursor = t.request_json("cursorpos");
    let window = t.request_json("activewindow");
    let at = window["at"].as_array()?;
    Some((
        i32::try_from(cursor["x"].as_i64()? - at.first()?.as_i64()?).ok()?,
        i32::try_from(cursor["y"].as_i64()? - at.get(1)?.as_i64()?).ok()?,
    ))
}

fn pointer_warp(t: &mut Test) -> TestResult {
    run_warps(t, &WARPS)
}

fn pointer_warp_margin(t: &mut Test) -> TestResult {
    run_warps(t, &MARGIN_WARPS)
}

/// Starts the client and plays `warps` against it.
fn run_warps(t: &mut Test, warps: &[Warp]) -> TestResult {
    let mut client = start_client(t, CLIENT, &[], true)?;
    let pid = client.pid();
    dispatch_ok(t, &format!("setprop pid:{pid} no_anim 1"))?;
    dispatch_ok(t, &format!("focuswindow pid:{pid}"))?;

    // A warp needs the serial of the pointer entering the surface. The
    // pointer rests at the centre of the output after the reset; nudge it
    // when the client has not been told about it yet.
    let entered = |client: &mut Client| {
        client
            .lines_so_far()
            .iter()
            .any(|line| line.starts_with("pointer-enter"))
    };
    if !entered(&mut client)
        && client
            .wait_line("pointer-enter", Duration::from_secs(1))
            .is_none()
    {
        t.dispatch("movecursor 961 541");
        require!(
            t,
            client.wait_line("pointer-enter", STEP).is_some(),
            "the pointer entered the client's surface"
        );
    }

    // Where the surface origin lies relative to the window box is learnt from
    // the first warp that takes effect; it must be at most the border size.
    let mut offset: Option<(i32, i32)> = None;
    let mut last = None;
    for &(x, y, inside) in warps {
        check_eq!(t, send_warp(&mut client, x, y), true);
        let position = cursor_in_window(t);
        require!(
            t,
            position.is_some(),
            "cursor position of the pointer relative to the window"
        );
        let position = position.unwrap_or_default();
        if inside {
            let found = (position.0 - x, position.1 - y);
            match offset {
                None => {
                    for axis in [found.0, found.1] {
                        check!(
                            t,
                            (0..=BORDER_SIZE).contains(&axis),
                            "surface origin lies {axis} px inside the window box (border {BORDER_SIZE})"
                        );
                    }
                    offset = Some(found);
                }
                Some(known) => {
                    check_eq!(t, found, known);
                }
            }
        } else if let Some(previous) = last {
            // A warp outside the surface leaves the pointer where it was.
            check_eq!(t, position, previous);
        }
        last = Some(position);
    }
    require_eq!(t, offset.is_some(), true);
    Ok(())
}
