// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The master layout: focus and orientation messages, rolling, column
//! resizing in the centered orientation, drop at the cursor and the
//! fullscreen behaviour of the default fullscreen handler.

use std::time::Duration;

use crate::fullscreen;
use crate::support::{attr, left_and_height, options, pair, set_options};
use hyperwm_acceptance::{
    Client, Need, Suite, Test, TestCase, TestResult, check, check_eq, check_max_delta, require,
    require_contains, require_max_delta, subtest,
};

/// The master suite.
pub fn suite() -> Suite {
    Suite {
        name: "master",
        options,
        tests: vec![
            TestCase::new("master_focus_master_previous", focus_master_previous),
            TestCase::new(
                "master_focus_under_fullscreen_window",
                focus_under_fullscreen_window,
            ),
            TestCase::new(
                "master_fullscreen_maximise_dispatchers",
                fullscreen_maximise_dispatchers,
            ),
            TestCase::new(
                "master_new_window_takes_over_fullscreen",
                new_window_takes_over_fullscreen,
            ),
            TestCase::new(
                "master_exit_window_retains_fullscreen",
                exit_window_retains_fullscreen,
            ),
            TestCase::new(
                "master_fullscreen_pinned_windows",
                fullscreen_pinned_windows,
            ),
            TestCase::new(
                "master_fullscreen_non_interference",
                fullscreen_non_interference,
            ),
            TestCase::new("master_roll_focus", roll_focus),
            TestCase::new("master_focus_master_on_close", focus_master_on_close),
            TestCase::new(
                "master_center_master_column_resize",
                center_master_column_resize,
            ),
            TestCase::new("master_center_drop_at_cursor", center_drop_at_cursor).needs(Need::Probe),
            TestCase::new("master_drop_at_cursor", drop_at_cursor).needs(Need::Probe),
        ],
    }
}

/// `focusmaster previous` returns to the window the focus came from, and the
/// orientation cycle places the master window on each side in turn.
fn focus_master_previous(t: &mut Test) -> TestResult {
    set_options(t, &[("general:layout", "master")])?;

    // One master and three slaves; new windows become the master (new_status = master).
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "slave1", "slave2", "slave3", "master");
    ok!(t, "layoutmsg focusmaster master");
    let reply = t.request("activewindow");
    require_contains!(t, reply.as_str(), "class: master");

    // `previous` without a saved window falls back to `auto`.
    ok!(t, "layoutmsg focusmaster previous");
    let reply = t.request("activewindow");
    require_contains!(t, reply.as_str(), "class: slave1");

    // From a slave to the master.
    ok!(t, "layoutmsg cyclenext noloop");
    let reply = t.request("activewindow");
    require_contains!(t, reply.as_str(), "class: slave2");
    ok!(t, "layoutmsg focusmaster previous");
    let reply = t.request("activewindow");
    require_contains!(t, reply.as_str(), "class: master");

    // From the master to the previous window.
    ok!(t, "layoutmsg focusmaster previous");
    let reply = t.request("activewindow");
    require_contains!(t, reply.as_str(), "class: slave2");

    // And back to the master.
    ok!(t, "layoutmsg focusmaster previous");
    let reply = t.request("activewindow");
    require_contains!(t, reply.as_str(), "class: master");

    set_options(t, &[("master:orientation", "top")])?;

    // The orientation cycle is top, right, bottom, center, left.
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,22", "size: 1876");

    for (at, size) in [
        ("at: 873,22", "size: 1025,1036"),
        ("at: 22,495", "size: 1876"),
        ("at: 450,22", "size: 1020,1036"),
        ("at: 22,22", "size: 1025,1036"),
    ] {
        ok!(t, "layoutmsg orientationnext");
        let reply = t.request("activewindow");
        has!(t, reply, at, size);
    }
    Ok(())
}

/// What happens to a maximized window when a new window opens beneath it, for
/// each value of `misc:on_focus_under_fullscreen`. The master layout re-sends
/// the geometry of fullscreen and maximized windows, which must not interfere.
fn focus_under_fullscreen_window(t: &mut Test) -> TestResult {
    set_options(t, &[("general:layout", "master")])?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "master", "slave1", "slave2");

    ok!(t, "focuswindow class:master");
    ok!(t, "fullscreen maximized");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,22", "size: 1876,1036", "class: master");

    set_options(t, &[("misc:on_focus_under_fullscreen", "1")])?;
    spawn!(t, &mut keep, "new_master");
    let reply = t.request("activewindow");
    has!(
        t,
        reply,
        "at: 22,22",
        "size: 1876,1036",
        "class: new_master",
        "fullscreen: 1"
    );

    set_options(t, &[("misc:on_focus_under_fullscreen", "0")])?;
    spawn!(t, &mut keep, "ignored");
    let reply = t.request("activewindow");
    has!(
        t,
        reply,
        "at: 22,22",
        "size: 1876,1036",
        "class: new_master",
        "fullscreen: 1"
    );

    set_options(t, &[("misc:on_focus_under_fullscreen", "2")])?;
    spawn!(t, &mut keep, "vaxwashere");
    let reply = t.request("activewindow");
    has!(t, reply, "class: vaxwashere", "fullscreen: 0");
    Ok(())
}

fn fullscreen_maximise_dispatchers(t: &mut Test) -> TestResult {
    fullscreen::maximise_dispatchers(t, "master")
}

fn new_window_takes_over_fullscreen(t: &mut Test) -> TestResult {
    fullscreen::new_window_takes_over(t, "master")?;
    t.kill_all_windows();
    Ok(())
}

fn exit_window_retains_fullscreen(t: &mut Test) -> TestResult {
    fullscreen::exit_window_retains(t, "master")?;
    t.kill_all_windows();
    Ok(())
}

fn fullscreen_pinned_windows(t: &mut Test) -> TestResult {
    fullscreen::pinned_windows(t, "master")
}

fn fullscreen_non_interference(t: &mut Test) -> TestResult {
    fullscreen::non_interference(t, "master")
}

/// `rollnext` and `rollprev` rotate the windows through the master slot and
/// move the focus along; the focused window follows `Vec::rotate_left`.
fn roll_focus(t: &mut Test) -> TestResult {
    set_options(t, &[("general:layout", "master")])?;
    let mut windows = vec!["slave1", "slave2", "slave3", "master"];
    let mut keep = Vec::new();
    for class in &windows {
        crate::support::spawn(t, &mut keep, class)?;
    }

    // Focus the master.
    ok!(t, "layoutmsg focusmaster master");
    let reply = t.request("activewindow");
    require_contains!(t, reply.as_str(), "class: master");

    // Rolls the layout once and checks that the focused window is the last
    // one of the rotated list.
    fn roll(t: &mut Test, windows: &mut [&str], direction: &str) -> TestResult {
        ok!(t, &format!("layoutmsg {direction}"));
        if direction == "rollnext" {
            windows.rotate_left(1);
        } else {
            windows.rotate_left(windows.len() - 1);
        }
        let reply = t.request("activewindow");
        let last = windows.last().copied().unwrap_or_default();
        require_contains!(t, reply.as_str(), &format!("class: {last}"));
        Ok(())
    }

    t.log("rollnext");
    for _ in 0..20 {
        roll(t, &mut windows, "rollnext")?;
    }

    t.log("rollprev");
    for _ in 0..20 {
        roll(t, &mut windows, "rollprev")?;
    }

    t.log("rollnext mixed with rollprev");
    for _ in 0..10 {
        for _ in 0..5 {
            roll(t, &mut windows, "rollnext")?;
        }
        roll(t, &mut windows, "rollprev")?;
    }

    t.log("rollnext and rollprev alternating");
    for i in 0..20 {
        roll(
            t,
            &mut windows,
            if i % 2 == 0 { "rollnext" } else { "rollprev" },
        )?;
    }

    t.log("rollnext and rollprev in bursts");
    for i in 0..20 {
        roll(
            t,
            &mut windows,
            if (i / 5) % 2 == 0 {
                "rollnext"
            } else {
                "rollprev"
            },
        )?;
    }
    Ok(())
}

/// With `master:focus_master_on_close`, closing a slave focuses the master.
fn focus_master_on_close(t: &mut Test) -> TestResult {
    set_options(
        t,
        &[
            ("general:layout", "master"),
            ("master:focus_master_on_close", "true"),
        ],
    )?;
    let mut keep: Vec<Client> = Vec::new();
    spawn!(t, &mut keep, "slave1", "slave2", "slave3", "master");

    for (index, class) in ["slave1", "slave2", "slave3"].into_iter().enumerate() {
        ok!(t, &format!("focuswindow class:{class}"));
        ok!(t, &format!("closewindow class:{class}"));
        let exited = keep[index].wait_exit(Duration::from_secs(5));
        require!(
            t,
            exited.is_some(),
            "the window {class} did not exit after it was closed"
        );
        let reply = t.request("activewindow");
        require_contains!(t, reply.as_str(), "class: master");
    }
    Ok(())
}

/// Resizes the window `class` by `dy` pixels vertically and checks the reply.
fn resize_y(t: &mut Test, class: &str, dy: i32) {
    ok!(t, &format!("resizewindowpixel 0 {dy},class:{class}"));
}

/// In the centered orientation with an odd slave count, the column on the
/// fallback side holds the extra slave. `top` and `bottom` share one column
/// and must resize vertically against each other while `single`, alone in the
/// other column, stays untouched.
fn expect_column_resizes(t: &mut Test, top: &str, bottom: &str, single: &str) -> TestResult {
    let (tx, t0) = left_and_height(t, top);
    let (bx, b0) = left_and_height(t, bottom);
    let (sx, s0) = left_and_height(t, single);
    // Top and bottom share a column (same left edge); single sits in the other one.
    require_max_delta!(t, bx, tx, 1.0);
    require!(
        t,
        (sx - tx).abs() > 100.0,
        "the single window sits in the other column"
    );

    // Grow the upper window of the pair.
    resize_y(t, top, 80);

    let (_, t1) = left_and_height(t, top);
    let (_, b1) = left_and_height(t, bottom);
    let (_, s1) = left_and_height(t, single);
    check!(t, t1 > t0, "the upper window grew ({t0} -> {t1})");
    check!(t, b1 < b0, "the lower window shrank ({b0} -> {b1})");
    // The column height is preserved and the other column is untouched.
    check_max_delta!(t, t1 + b1, t0 + b0, 4.0);
    check_max_delta!(t, s1, s0, 2.0);

    // Restore the split for later phases.
    resize_y(t, top, -80);
    Ok(())
}

/// Vertical resizing in the centered orientation, with the fallback column on
/// either side and with three, four and two slaves.
fn center_master_column_resize(t: &mut Test) -> TestResult {
    // One master and three slaves: slave1, slave2, slave3 in stack order.
    set_options(
        t,
        &[
            ("general:layout", "master"),
            ("master:orientation", "center"),
            ("master:center_master_fallback", "left"),
            ("master:slave_count_for_center_master", "2"),
        ],
    )?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "slave1", "slave2", "slave3", "master");

    // Left fallback: slave1 (top) and slave3 (bottom) on the left, slave2 alone on the right.
    t.log("center master, left fallback, 3 slaves: the left column resizes (smart resizing on)");
    expect_column_resizes(t, "slave1", "slave3", "slave2")?;

    t.log("center master, left fallback, 3 slaves: the left column resizes (smart resizing off)");
    set_options(t, &[("master:smart_resizing", "false")])?;
    expect_column_resizes(t, "slave1", "slave3", "slave2")?;
    set_options(t, &[("master:smart_resizing", "true")])?;

    // Right fallback puts the pair (slave1, slave3) on the right and slave2 alone on the left.
    t.log("center master, right fallback, 3 slaves: the right column resizes");
    set_options(t, &[("master:center_master_fallback", "right")])?;
    expect_column_resizes(t, "slave1", "slave3", "slave2")?;

    // An even count: a fourth slave makes two on each side and the left pair still resizes.
    // With new_status = master, `extra` becomes the master and `master` the fourth slave.
    t.log("center master, left fallback, 4 slaves: the columns still resize");
    set_options(t, &[("master:center_master_fallback", "left")])?;
    spawn!(t, &mut keep, "extra");
    expect_column_resizes(t, "slave1", "slave3", "slave2")?;

    // Two slaves: one per column, so a vertical resize does nothing.
    t.log("center master, 2 slaves: single-window columns do not resize");
    let cleared = t.kill_all_windows();
    require!(
        t,
        cleared,
        "could not kill all windows before the 2-slave phase"
    );
    spawn!(t, &mut keep, "slave1", "slave2", "master");
    let (_, h0) = left_and_height(t, "slave1");
    resize_y(t, "slave1", 80);
    let (_, h1) = left_and_height(t, "slave1");
    check_max_delta!(t, h1, h0, 2.0);
    Ok(())
}

/// The classes of the windows `w1`, `w2` and `w3` of a centered master layout,
/// ordered by their left edge: the left slave, the master, the right slave.
fn detect_center_arrangement(t: &mut Test) -> [String; 3] {
    let mut windows: Vec<(f64, String)> = Vec::new();
    for class in ["w1", "w2", "w3"] {
        let _ = t.dispatch(&format!("focuswindow class:{class}"));
        let reply = t.request("activewindow");
        windows.push((pair(&attr(&reply, "at")).0, class.to_string()));
    }
    windows.sort_by(|a, b| a.0.total_cmp(&b.0));
    [
        windows[0].1.clone(),
        windows[1].1.clone(),
        windows[2].1.clone(),
    ]
}

/// Drags the window in role `pick` (`L` left slave, `M` master, `R` right
/// slave) of a fresh centered layout of three windows to the left or right
/// side of the screen and checks which window ends up in each role.
fn expect_center_drop(
    t: &mut Test,
    pick: &str,
    drop_right: bool,
    exp_left: &str,
    exp_center: &str,
    exp_right: &str,
) -> TestResult {
    // Start from a fresh set of three windows.
    let cleared = t.kill_all_windows();
    require!(t, cleared, "could not clear the windows");

    let mut keep = Vec::new();
    spawn!(t, &mut keep, "w1", "w2", "w3");
    let _ = t.wait_until_windows(3);

    let initial = detect_center_arrangement(t);
    let role = |name: &str| -> String {
        match name {
            "L" => initial[0].clone(),
            "M" => initial[1].clone(),
            _ => initial[2].clone(),
        }
    };

    let drop_x = if drop_right { 1800 } else { 100 };
    t.log(format!(
        "picking up {pick} ({}) and dropping it on the {} side",
        role(pick),
        if drop_right { "right" } else { "left" }
    ));

    let reply = t.probe(&format!("drag_window {} {drop_x} 540", role(pick)));
    hyperwm_acceptance::check_ok!(t, reply.as_str());

    let last = detect_center_arrangement(t);
    check_eq!(t, last[0], role(exp_left));
    check_eq!(t, last[1], role(exp_center));
    check_eq!(t, last[2], role(exp_right));
    Ok(())
}

/// With `master:drop_at_cursor`, dropping a window of the centered layout on
/// either side of the screen rearranges the left, center and right roles.
fn center_drop_at_cursor(t: &mut Test) -> TestResult {
    set_options(
        t,
        &[
            ("general:layout", "master"),
            ("master:orientation", "center"),
            ("master:new_status", "slave"),
            ("master:drop_at_cursor", "true"),
            ("master:slave_count_for_center_master", "0"),
            ("master:center_master_fallback", "left"),
        ],
    )?;
    t.log("center master drop_at_cursor rearrangement");

    subtest!(
        t,
        "expect_center_drop L left",
        expect_center_drop(t, "L", false, "L", "M", "R")
    );
    subtest!(
        t,
        "expect_center_drop L right",
        expect_center_drop(t, "L", true, "R", "M", "L")
    );
    subtest!(
        t,
        "expect_center_drop M left",
        expect_center_drop(t, "M", false, "M", "L", "R")
    );
    subtest!(
        t,
        "expect_center_drop M right",
        expect_center_drop(t, "M", true, "R", "L", "M")
    );
    subtest!(
        t,
        "expect_center_drop R left",
        expect_center_drop(t, "R", false, "R", "M", "L")
    );
    subtest!(
        t,
        "expect_center_drop R right",
        expect_center_drop(t, "R", true, "L", "M", "R")
    );
    Ok(())
}

/// The classes `w1` to `w3` of a master layout ordered by position: the
/// master, the top slave, the bottom slave.
fn detect_triple_arrangement(t: &mut Test, classes: &[&str; 3]) -> [String; 3] {
    let mut windows: Vec<((f64, f64), String)> = Vec::new();
    for class in classes {
        let _ = t.dispatch(&format!("focuswindow class:{class}"));
        let reply = t.request("activewindow");
        windows.push((pair(&attr(&reply, "at")), class.to_string()));
    }
    windows.sort_by(|a, b| a.0.0.total_cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)));
    [
        windows[0].1.clone(),
        windows[1].1.clone(),
        windows[2].1.clone(),
    ]
}

/// Creates three windows and drags window `pick` to where window `place` was
/// before the drag, then checks the final order. Windows are numbered 1 to 3:
/// 1 is the master, 2 and 3 are the upper and lower slave.
fn expect_triple_drag_swap(
    t: &mut Test,
    pick: usize,
    place: usize,
    exp1: usize,
    exp2: usize,
    exp3: usize,
) -> TestResult {
    // Start from a fresh set of three windows.
    let cleared = t.kill_all_windows();
    require!(t, cleared, "could not clear the windows");

    let classes = ["w1", "w2", "w3"];
    let mut keep = Vec::new();
    for class in classes {
        crate::support::spawn(t, &mut keep, class)?;
    }
    let _ = t.wait_until_windows(3);

    let initial = detect_triple_arrangement(t, &classes);
    let _ = t.dispatch(&format!("focuswindow class:{}", initial[place - 1]));
    let reply = t.request("activewindow");
    let (drop_x, drop_y) = pair(&attr(&reply, "at"));
    let (drop_x, drop_y) = (drop_x as i64, drop_y as i64);

    t.log(format!(
        "dragging window {pick} and dropping it in position {place} ({drop_x},{drop_y})"
    ));
    let reply = t.probe(&format!(
        "drag_window {} {drop_x} {drop_y}",
        initial[pick - 1]
    ));
    hyperwm_acceptance::check_ok!(t, reply.as_str());

    let last = detect_triple_arrangement(t, &classes);
    check_eq!(t, last[0], initial[exp1 - 1]);
    check_eq!(t, last[1], initial[exp2 - 1]);
    check_eq!(t, last[2], initial[exp3 - 1]);
    Ok(())
}

/// Runs the four drag-and-swap combinations of the master layout. Only the
/// result of dragging the lower slave onto the master depends on the settings;
/// `lower_to_master` is its expected order.
fn drag_swaps(t: &mut Test, lower_to_master: (usize, usize, usize)) -> TestResult {
    let (e1, e2, e3) = lower_to_master;
    subtest!(t, "drag 1 to 2", expect_triple_drag_swap(t, 1, 2, 2, 1, 3));
    subtest!(t, "drag 1 to 3", expect_triple_drag_swap(t, 1, 3, 2, 3, 1));
    subtest!(
        t,
        "drag 3 to 1",
        expect_triple_drag_swap(t, 3, 1, e1, e2, e3)
    );
    subtest!(t, "drag 3 to 2", expect_triple_drag_swap(t, 3, 2, 1, 3, 2));
    Ok(())
}

/// Window drag with `master:drop_at_cursor` for each `master:new_status`, with
/// and without `master:new_on_top`.
fn drop_at_cursor(t: &mut Test) -> TestResult {
    set_options(
        t,
        &[
            ("general:layout", "master"),
            ("master:drop_at_cursor", "true"),
        ],
    )?;

    // (new_status, order after dragging window 3 onto window 1 without and with new_on_top)
    let cases = [
        ("slave", (3, 1, 2), (3, 2, 1)),
        ("master", (3, 2, 1), (3, 1, 2)),
        ("inherit", (3, 2, 1), (3, 1, 2)),
    ];
    for (status, without_top, with_top) in cases {
        t.log(format!("master window drag with new_status={status}"));
        set_options(t, &[("master:new_status", status)])?;
        drag_swaps(t, without_top)?;
        t.log("...and again with new_on_top");
        set_options(t, &[("master:new_on_top", "true")])?;
        drag_swaps(t, with_top)?;
        set_options(t, &[("master:new_on_top", "false")])?;
    }
    Ok(())
}
