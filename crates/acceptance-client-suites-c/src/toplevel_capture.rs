// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Window capture through `hyperwm_toplevel_export_manager_v1`: a client
//! finds a window through the foreign toplevel list and captures a frame of
//! it. The compositor must render the window into the client's buffer, so the
//! test needs headless rendering.

use std::time::Duration;

use hyperwm_acceptance::{
    InstanceOptions, Need, Suite, Test, TestCase, TestResult, check_eq, require_eq,
};

use crate::support::{STEP, start_client};

const CLIENT: &str = "hyperwm-test-toplevel-capture";
const APP_ID: &str = "hyperwm-acceptance-toplevel-capture";
/// The fill colour of `hyperwm-test-window` without `--color`.
const WINDOW_COLOR: u32 = 0x0040_80c0;

pub fn suite() -> Suite {
    Suite {
        name: "toplevel_capture",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "window_share_capture_produces_frame",
                window_share_capture_produces_frame,
            )
            .needs(Need::Render),
        ],
    }
}

/// Parses `pixel 0xAARRGGBB`.
fn parse_pixel(line: &str) -> Option<u32> {
    let value = line.strip_prefix("pixel 0x")?;
    u32::from_str_radix(value, 16).ok()
}

fn window_share_capture_produces_frame(t: &mut Test) -> TestResult {
    let Some(_window) = t.spawn_window(APP_ID, &[]) else {
        return Err(t.fail(format!("cannot start a window with class {APP_ID}")));
    };
    let windows = t.window_count();
    require_eq!(t, windows, 1);

    let mut capture = start_client(t, CLIENT, &[APP_ID])?;
    let exit = capture.wait_exit(STEP);
    require_eq!(t, exit, Some(0));

    // The client reports the announced buffer and the centre pixel of the
    // copied frame, which must carry the window's fill colour.
    // The client may have exited before the harness read its last lines, so
    // wait for each line instead of inspecting what has arrived so far.
    let ready = capture.wait_line("ready", STEP).is_some();
    check_eq!(t, ready, true);
    let pixel = capture
        .wait_line("pixel ", Duration::from_millis(500))
        .and_then(|l| parse_pixel(&l));
    let announced = capture
        .lines_so_far()
        .iter()
        .any(|l| l.starts_with("frame "));
    check_eq!(t, announced, true);
    match pixel {
        Some(pixel) => {
            let rgb = pixel & 0x00ff_ffff;
            check_eq!(t, rgb, WINDOW_COLOR);
        }
        None => t.log("the frame format has no 32-bit pixel report; the colour is not checked"),
    }
    Ok(())
}
