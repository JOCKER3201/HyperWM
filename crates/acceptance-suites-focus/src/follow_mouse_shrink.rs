// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `input:follow_mouse_shrink` option: the hit box of a window that is
//! not focused shrinks on every side, so the cursor has to go deeper into an
//! unfocused window before focus follows it.

use std::time::Duration;

use hyperwm_acceptance::{Suite, Test, TestCase, TestResult, require_eq, subtest};

use crate::support::{Keep, dsp, is_active_window, set_options, wait_active_window};

/// The suite of the follow-mouse shrink test.
pub fn suite() -> Suite {
    Suite {
        name: "follow_mouse_shrink",
        options: Default::default,
        tests: vec![TestCase::new("follow_mouse_shrink", follow_mouse_shrink)],
    }
}

/// Requires the focused window to have the given class (not fullscreen).
fn require_active(t: &mut Test, class: &str) -> TestResult {
    let ok = wait_active_window(t, class, '0');
    require_eq!(t, ok, true);
    Ok(())
}

/// Moves the cursor to a position with the `movecursor` dispatcher.
fn move_cursor(t: &mut Test, x: i64, y: i64) -> TestResult {
    dsp(t, &format!("movecursor {x} {y}"))
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Baseline with shrink 0: the cursor at the left edge of B focuses B.
fn baseline_edge_focus(t: &mut Test) -> TestResult {
    set_options(t, &[("input:follow_mouse_shrink", "0")])?;
    // Focus A explicitly, then move the cursor inside A so follow_mouse
    // tracks it.
    dsp(t, "focuswindow class:fms_a")?;
    require_active(t, "fms_a")?;
    move_cursor(t, 300, 300)?;
    pause(200);
    // Just inside B's left edge.
    move_cursor(t, 521, 300)?;
    require_active(t, "fms_b")
}

/// Shrink 20: the cursor in B's dead zone does not change the focus.
fn dead_zone_keeps_focus(t: &mut Test) -> TestResult {
    set_options(t, &[("input:follow_mouse_shrink", "20")])?;
    dsp(t, "focuswindow class:fms_a")?;
    require_active(t, "fms_a")?;
    move_cursor(t, 300, 300)?;
    pause(200);
    // 10 pixels inside B, within the 20 pixel shrink zone (B's shrunk hit box
    // starts at 540).
    move_cursor(t, 530, 300)?;
    pause(500);
    let still = is_active_window(t, "fms_a", '0');
    require_eq!(t, still, true);
    Ok(())
}

/// Shrink 20: the cursor well inside the unfocused window focuses it.
fn deep_inside_focuses(t: &mut Test) -> TestResult {
    // Still focused on A from the previous step.
    move_cursor(t, 720, 300)?;
    require_active(t, "fms_b")
}

/// The focused window's hit box is not shrunk.
fn focused_window_not_shrunk(t: &mut Test) -> TestResult {
    // Focus A explicitly, move the cursor inside A, then near A's right edge.
    dsp(t, "focuswindow class:fms_a")?;
    require_active(t, "fms_a")?;
    move_cursor(t, 300, 300)?;
    pause(200);
    move_cursor(t, 490, 300)?;
    pause(500);
    let still = is_active_window(t, "fms_a", '0');
    require_eq!(t, still, true);
    Ok(())
}

/// The unfocused window's hit box is shrunk at the same position.
fn unfocused_window_shrunk(t: &mut Test) -> TestResult {
    // Focus B explicitly, then move to (490,300). A is inactive now with a
    // shrunk box ending at 479, so 490 is outside A.
    dsp(t, "focuswindow class:fms_b")?;
    require_active(t, "fms_b")?;
    move_cursor(t, 720, 300)?;
    pause(200);
    move_cursor(t, 490, 300)?;
    pause(500);
    let still = is_active_window(t, "fms_b", '0');
    require_eq!(t, still, true);
    Ok(())
}

fn follow_mouse_shrink(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    // Ignore the reply: the workspace may not exist yet.
    let _ = t.dispatch("workspace name:follow_mouse_shrink");

    // follow_mouse 2 so the cursor position determines focus (mode 1's delta
    // threshold is unreliable with cursor moves from the compositor itself).
    // float_switch_override_focus 2 enables focus switching between floating
    // windows.
    set_options(
        t,
        &[
            ("input:follow_mouse", "2"),
            ("input:float_switch_override_focus", "2"),
        ],
    )?;

    // Two floating windows with a 20 pixel gap.
    // fms_a: position (100,100), size 400x400, hit box [100,499] x [100,499].
    keep.window(t, "fms_a")?;
    dsp(t, "setfloating")?;
    dsp(t, "resizeactive exact 400 400")?;
    dsp(t, "moveactive exact 100 100")?;

    // fms_b: position (520,100), size 400x400, hit box [520,919] x [100,499].
    keep.window(t, "fms_b")?;
    dsp(t, "setfloating")?;
    dsp(t, "resizeactive exact 400 400")?;
    dsp(t, "moveactive exact 520 100")?;

    subtest!(
        t,
        "shrink 0: the cursor at B's left edge focuses B",
        baseline_edge_focus(t)
    );
    subtest!(
        t,
        "shrink 20: the cursor in B's dead zone stays on A",
        dead_zone_keeps_focus(t)
    );
    subtest!(
        t,
        "shrink 20: the cursor at B's center focuses B",
        deep_inside_focuses(t)
    );
    subtest!(
        t,
        "the focused window's hit box is not shrunk",
        focused_window_not_shrunk(t)
    );
    subtest!(
        t,
        "an unfocused window's hit box is shrunk",
        unfocused_window_shrunk(t)
    );
    Ok(())
}
