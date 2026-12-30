// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Dragging windows with a mouse bind: where a tiled or fullscreen window
//! lands under the cursor once it floats, the drag lifecycle and the drag
//! threshold. Button presses are injected through the probe.

use std::time::Duration;

use hyperwm_acceptance::{
    Need, Suite, Test, TestCase, TestResult, check, check_contains, require_eq,
};

use crate::support::{Keep, active_geometry, dsp, probe, push_entry, set_options};

/// The suite of the drag tests.
pub fn suite() -> Suite {
    Suite {
        name: "drag",
        options: Default::default,
        tests: vec![
            TestCase::new("drag_tiled_centered", drag_tiled_centered).needs(Need::Probe),
            TestCase::new("drag_tiled_proportional", drag_tiled_proportional).needs(Need::Probe),
            TestCase::new("drag_fullscreen_centered", drag_fullscreen_centered).needs(Need::Probe),
            TestCase::new("drag_fullscreen_proportional", drag_fullscreen_proportional)
                .needs(Need::Probe),
            TestCase::new("drag_lifecycle_signals", drag_lifecycle_signals).needs(Need::Probe),
            TestCase::new(
                "drag_threshold_survives_scroll_events",
                drag_threshold_survives_scroll_events,
            )
            .needs(Need::Probe),
        ],
    }
}

/// The primary mouse button.
const BUTTON: u32 = 272;

/// Window geometry is subject to rounding, gaps and borders, so positions
/// are compared with a small tolerance.
fn nearly(a: i64, b: i64, tolerance: i64) -> bool {
    (a - b).abs() <= tolerance
}

/// Replaces the default modified mouse bind with a plain button bind that
/// drags the window under the cursor, and sets `binds:drag_center_window`.
fn setup_drag_bind(t: &mut Test, center_window: bool) -> TestResult {
    set_options(
        t,
        &[(
            "binds:drag_center_window",
            if center_window { "true" } else { "false" },
        )],
    )?;
    bind_plain_drag(t)
}

fn bind_plain_drag(t: &mut Test) -> TestResult {
    // The unmodified spelling of the base configuration's bind; whether it
    // existed is not of interest.
    let _ = t.config().unbind("SUPER + mouse:272");
    push_entry(
        t,
        "binds",
        &[
            ("keys", "mouse:272"),
            ("dispatcher", "mouse"),
            ("arg", "movewindow"),
            ("mouse", "true"),
        ],
    )
}

/// Releases the button whatever the body did, so a failed test cannot leave a
/// drag running.
fn release_button(t: &mut Test) {
    let _ = t.probe(&format!("click {BUTTON} 0"));
}

/// A window's position and size: ((x, y), (width, height)).
type Geometry = ((i64, i64), (i64, i64));

/// The position and size of the focused window, failing the test when the
/// reply cannot be parsed.
fn geometry(t: &mut Test) -> Result<Geometry, hyperwm_acceptance::Abort> {
    match active_geometry(t) {
        Some(g) => Ok(g),
        None => Err(t.fail("the focused window's geometry is unknown")),
    }
}

/// Grabs the focused window three quarters across and down, drags to
/// (700,500) and returns the geometry of the window while the button is still
/// held.
fn grab_and_drag(t: &mut Test) -> Result<Geometry, hyperwm_acceptance::Abort> {
    // Grab well away from the center, so centering is observable.
    let ((at_x, at_y), (size_x, size_y)) = geometry(t)?;
    let grab_x = at_x + (size_x * 3) / 4;
    let grab_y = at_y + (size_y * 3) / 4;

    dsp(t, &format!("movecursor {grab_x} {grab_y}"))?;
    probe(t, &format!("click {BUTTON} 1"))?;
    dsp(t, "movecursor 700 500")?;
    geometry(t)
}

/// Dragging a tiled window with `binds:drag_center_window` enabled centers
/// the window on the cursor once it becomes floating.
fn drag_tiled_centered(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();
    setup_drag_bind(t, true)?;

    keep.window(t, "drag_window")?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    dsp(t, "focuswindow class:drag_window")?;

    let result = grab_and_drag(t);
    release_button(t);
    let ((new_x, new_y), (new_w, new_h)) = result?;

    // The grab point is ignored, the floating window is centered on the
    // cursor.
    check!(
        t,
        nearly(new_x + new_w / 2, 700, 4),
        "window is centered horizontally on the cursor: at {new_x},{new_y} size {new_w},{new_h}"
    );
    check!(
        t,
        nearly(new_y + new_h / 2, 500, 4),
        "window is centered vertically on the cursor: at {new_x},{new_y} size {new_w},{new_h}"
    );
    Ok(())
}

/// Dragging a tiled window with `binds:drag_center_window` disabled maps the
/// grab point proportionally onto the smaller floating window.
fn drag_tiled_proportional(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();
    setup_drag_bind(t, false)?;

    keep.window(t, "drag_window")?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    dsp(t, "focuswindow class:drag_window")?;

    let result = grab_and_drag(t);
    release_button(t);
    let ((new_x, new_y), (new_w, new_h)) = result?;

    // The window shrinks as it becomes floating, but the cursor should still
    // sit three quarters across and down.
    check!(
        t,
        nearly(new_x + (new_w * 3) / 4, 700, 4),
        "the grab point keeps its horizontal proportion: at {new_x},{new_y} size {new_w},{new_h}"
    );
    check!(
        t,
        nearly(new_y + (new_h * 3) / 4, 500, 4),
        "the grab point keeps its vertical proportion: at {new_x},{new_y} size {new_w},{new_h}"
    );
    Ok(())
}

/// Makes the window floating at a fixed place and fullscreen.
fn float_then_fullscreen(t: &mut Test, class: &str) -> TestResult {
    dsp(t, &format!("focuswindow class:{class}"))?;
    dsp(t, "setfloating")?;
    dsp(t, &format!("resizewindowpixel exact 600 400,class:{class}"))?;
    dsp(t, &format!("movewindowpixel exact 100 100,class:{class}"))?;
    dsp(t, "fullscreen fullscreen set")
}

/// Dragging a fullscreen window with `binds:drag_center_window` enabled
/// centers it on the cursor once it is restored to its floating size.
fn drag_fullscreen_centered(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();
    setup_drag_bind(t, true)?;

    keep.window(t, "drag_window")?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    float_then_fullscreen(t, "drag_window")?;

    let result = grab_and_drag(t);
    release_button(t);
    let ((new_x, new_y), (new_w, new_h)) = result?;

    let active = t.request("activewindow");
    check_contains!(t, active, "fullscreen: 0");
    // The grab point is ignored, the restored window is centered on the
    // cursor.
    check!(
        t,
        nearly(new_x + new_w / 2, 700, 4),
        "restored window is centered horizontally: at {new_x},{new_y} size {new_w},{new_h}"
    );
    check!(
        t,
        nearly(new_y + new_h / 2, 500, 4),
        "restored window is centered vertically: at {new_x},{new_y} size {new_w},{new_h}"
    );
    Ok(())
}

/// Dragging a fullscreen window with `binds:drag_center_window` disabled maps
/// the grab point proportionally onto the restored floating window.
fn drag_fullscreen_proportional(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();
    setup_drag_bind(t, false)?;

    keep.window(t, "drag_window")?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    float_then_fullscreen(t, "drag_window")?;

    // The grab is three quarters across and down the fullscreen surface, far
    // away from where the restored floating window would otherwise end up.
    let result = grab_and_drag(t);
    release_button(t);
    let ((new_x, new_y), (new_w, new_h)) = result?;

    let active = t.request("activewindow");
    check_contains!(t, active, "fullscreen: 0");
    // The window shrinks back to its floating size, but the cursor should
    // still sit three quarters across and down.
    check!(
        t,
        nearly(new_x + (new_w * 3) / 4, 700, 8),
        "the grab point keeps its horizontal proportion: at {new_x},{new_y} size {new_w},{new_h}"
    );
    check!(
        t,
        nearly(new_y + (new_h * 3) / 4, 500, 8),
        "the grab point keeps its vertical proportion: at {new_x},{new_y} size {new_w},{new_h}"
    );
    Ok(())
}

/// The drag lifecycle events (start, move and end of a window drag) fire in
/// order.
fn drag_lifecycle_signals(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();
    set_options(t, &[("binds:drag_threshold", "0")])?;
    dsp(t, "workspace 5301")?;
    keep.window(t, "drag_lifecycle")?;
    dsp(t, "setfloating class:drag_lifecycle")?;
    dsp(t, "resizewindowpixel exact 300 200,class:drag_lifecycle")?;
    dsp(t, "movewindowpixel exact 200 200,class:drag_lifecycle")?;

    probe(t, "test_drag_lifecycle drag_lifecycle")
}

/// Expects the drag state the probe reports: whether a drag is active and
/// whether the drag threshold has been passed.
fn expect_drag_state(t: &mut Test, active: bool, threshold_passed: bool) {
    let reply = t.probe(&format!("expect_drag_state {active} {threshold_passed}"));
    hyperwm_acceptance::check_ok!(t, reply);
}

/// The drag threshold is kept while scroll events arrive, and each drag
/// starts with its own threshold.
fn drag_threshold_survives_scroll_events(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();
    set_options(
        t,
        &[
            ("general:snap:enabled", "false"),
            ("binds:scroll_event_delay", "0"),
        ],
    )?;
    bind_plain_drag(t)?;
    keep.window(t, "drag_threshold")?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    dsp(t, "focuswindow class:drag_threshold")?;
    dsp(t, "setfloating")?;
    dsp(t, "resizewindowpixel exact 300 200,class:drag_threshold")?;

    let result = threshold_rounds(t);
    release_button(t);
    result
}

fn threshold_rounds(t: &mut Test) -> TestResult {
    for threshold in [0, 40] {
        set_options(t, &[("binds:drag_threshold", &threshold.to_string())])?;
        dsp(t, "movewindowpixel exact 200 200,class:drag_threshold")?;
        // Let the client configure and animated geometry settle before the
        // hit-tested grab.
        std::thread::sleep(Duration::from_millis(100));
        dsp(t, "movecursor 350 300")?;
        probe(t, &format!("click {BUTTON} 1"))?;
        expect_drag_state(t, true, threshold == 0);

        if threshold > 0 {
            // Motion below the threshold must not pick up the window.
            dsp(t, "movecursor 360 300")?;
            expect_drag_state(t, true, false);
            let ((x, _), _) = geometry(t)?;
            check!(
                t,
                nearly(x, 200, 4),
                "the window stays below the threshold: x = {x}"
            );
        }

        dsp(t, "movecursor 410 300")?;
        expect_drag_state(t, true, true);
        let ((before_x, before_y), _) = geometry(t)?;

        // Scroll events run through the input handling without ending the
        // mouse drag.
        probe(t, "scroll 120")?;
        expect_drag_state(t, true, true);
        probe(t, "scroll -120")?;
        expect_drag_state(t, true, true);

        // A small move must follow immediately, without requiring the
        // threshold again.
        dsp(t, "movecursor 420 300")?;
        let ((after_x, after_y), _) = geometry(t)?;
        check!(
            t,
            nearly(after_x, before_x + 10, 4),
            "the window follows a small move: {before_x} -> {after_x}"
        );
        check!(
            t,
            nearly(after_y, before_y, 4),
            "the window keeps its vertical position: {before_y} -> {after_y}"
        );

        probe(t, &format!("click {BUTTON} 0"))?;
        expect_drag_state(t, false, false);

        // A new drag starts with its own threshold, not the previous drag's
        // latch.
        probe(t, &format!("click {BUTTON} 1"))?;
        expect_drag_state(t, true, threshold == 0);
        probe(t, &format!("click {BUTTON} 0"))?;
        expect_drag_state(t, false, false);
    }
    Ok(())
}
