// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Snapping of floating windows to other windows and to the edges of a
//! monitor, with and without gaps and border overlap, and next to a reserved
//! monitor area. The snap is triggered through the probe.

use hyperwm_acceptance::{Need, Suite, Test, TestCase, TestResult, check_contains, require_eq};

use crate::support::{Keep, dsp, monitor_rule, probe, set_options};

/// The suite of the snap test.
pub fn suite() -> Suite {
    Suite {
        name: "snap",
        options: Default::default,
        tests: vec![TestCase::new("snap", snap).needs(Need::Probe)],
    }
}

/// Moves the focused window to `from`, snaps it and expects it to end up at
/// `to`.
fn expect_snap_move(t: &mut Test, from: (i64, i64), to: (i64, i64)) -> TestResult {
    if from == to {
        t.log(format!(
            "expecting no snap when the window is moved to ({},{})",
            from.0, from.1
        ));
    } else {
        t.log(format!(
            "expecting a snap to ({},{}) when the window is moved to ({},{})",
            to.0, to.1, from.0, from.1
        ));
    }

    dsp(t, &format!("moveactive exact {} {}", from.0, from.1))?;
    probe(t, "snapmove")?;
    let active = t.request("activewindow");
    let wanted = format!("at: {},{}", to.0, to.1);
    check_contains!(t, active, wanted);
    Ok(())
}

fn expect_no_snap_move(t: &mut Test, x: i64, y: i64) -> TestResult {
    expect_snap_move(t, (x, y), (x, y))
}

/// Snapping to the other window, which sits at (500,500).
fn window_snap(t: &mut Test, respect_gaps: bool) -> TestResult {
    let border_size = 2;
    let window_size = 100;

    let other = 500;
    let window_gap = 8;
    let gaps_in = 5;
    let gap = (if respect_gaps { 2 * gaps_in } else { 0 }) + 2 * border_size;
    let end = gap + window_size;

    let mut x = window_gap + end;
    expect_no_snap_move(t, other + x, other)?;
    expect_no_snap_move(t, other - x, other)?;
    expect_no_snap_move(t, other, other + x)?;
    expect_no_snap_move(t, other, other - x)?;
    x -= 1;
    expect_snap_move(t, (other + x, other), (other + end, other))?;
    expect_snap_move(t, (other - x, other), (other - end, other))?;
    expect_snap_move(t, (other, other + x), (other, other + end))?;
    expect_snap_move(t, (other, other - x), (other, other - end))
}

/// Snapping to the edges of the monitor, with a 200 pixel reserved area on
/// every side.
fn monitor_snap(t: &mut Test, respect_gaps: bool, overlap: bool) -> TestResult {
    let border_size = 2;
    let window_size = 100;

    let monitor_gap = 10;
    let gaps_out = 20;
    let resp = if respect_gaps { gaps_out } else { 0 };
    let gap = resp + if overlap { 0 } else { border_size };
    let end = gap + window_size;

    let mut x = monitor_gap + gap;
    expect_no_snap_move(t, x, x)?;
    x -= 1;
    expect_snap_move(t, (x, x), (gap, gap))?;

    x = monitor_gap + end;
    expect_no_snap_move(t, 1920 - x, 1080 - x)?;
    x -= 1;
    expect_snap_move(t, (1920 - x, 1080 - x), (1920 - end, 1080 - end))?;

    // The reserved area.
    let reserved = 200;
    let rgap = reserved + resp + border_size;
    let rend = rgap + window_size;

    x = monitor_gap + rgap;
    expect_no_snap_move(t, x, x)?;
    x -= 1;
    expect_snap_move(t, (x, x), (rgap, rgap))?;

    x = monitor_gap + rend;
    expect_no_snap_move(t, 1920 - x, 1080 - x)?;
    x -= 1;
    expect_snap_move(t, (1920 - x, 1080 - x), (1920 - rend, 1080 - rend))
}

/// Spawns a small floating window.
fn spawn_floating(t: &mut Test, keep: &mut Keep, class: &str) -> TestResult {
    keep.window(t, class)?;
    dsp(t, "setfloating")?;
    dsp(t, "resizeactive exact 100 100")
}

fn snap(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    dsp(t, "focusmonitor HEADLESS-2")?;
    monitor_rule(t, "HEADLESS-2", &[("reserved", "200 200 200 200")])?;

    // Test on the workspace `snap`.
    dsp(t, "workspace name:snap")?;

    // A floating window at (500,500).
    spawn_floating(t, &mut keep, "snap_a")?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    dsp(t, "moveactive exact 500 500")?;

    // A second floating window, the one that is moved.
    spawn_floating(t, &mut keep, "snap_b")?;
    let count = t.window_count();
    require_eq!(t, count, 2);

    hyperwm_acceptance::subtest!(t, "window snap", window_snap(t, false));
    hyperwm_acceptance::subtest!(t, "monitor snap", monitor_snap(t, false, false));

    t.log("turning on respect_gaps");
    set_options(t, &[("general:snap:respect_gaps", "true")])?;
    hyperwm_acceptance::subtest!(t, "window snap with gaps", window_snap(t, true));
    hyperwm_acceptance::subtest!(t, "monitor snap with gaps", monitor_snap(t, true, false));

    t.log("turning on border_overlap");
    set_options(
        t,
        &[
            ("general:snap:respect_gaps", "false"),
            ("general:snap:border_overlap", "true"),
        ],
    )?;
    hyperwm_acceptance::subtest!(t, "monitor snap with overlap", monitor_snap(t, false, true));

    t.log("turning on both border_overlap and respect_gaps");
    set_options(t, &[("general:snap:respect_gaps", "true")])?;
    hyperwm_acceptance::subtest!(
        t,
        "monitor snap with overlap and gaps",
        monitor_snap(t, true, true)
    );
    Ok(())
}
