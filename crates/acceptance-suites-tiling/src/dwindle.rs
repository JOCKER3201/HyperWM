// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The dwindle layout: split handling, rotation, window moves across splits
//! and the fullscreen behaviour of the default fullscreen handler.

use crate::fullscreen;
use crate::support::{attr, options, push_list, set_options};
use hyperwm_acceptance::{
    Suite, Test, TestCase, TestResult, check_eq, check_nok, check_not_contains,
};

/// The dwindle suite.
pub fn suite() -> Suite {
    Suite {
        name: "dwindle",
        options,
        tests: vec![
            TestCase::new("dwindle_float_clamp", float_clamp),
            TestCase::new("dwindle_new_window_focal_point", new_window_focal_point),
            TestCase::new("dwindle_split", split),
            TestCase::new("dwindle_rotate_split", rotate_split),
            TestCase::new(
                "dwindle_force_split_on_move_to_workspace",
                force_split_on_move_to_workspace,
            ),
            TestCase::new(
                "dwindle_move_across_toggled_split",
                move_across_toggled_split,
            ),
            TestCase::new(
                "dwindle_move_small_window_across_split",
                move_small_window_across_split,
            ),
            TestCase::new(
                "dwindle_fullscreen_maximise_dispatchers",
                fullscreen_maximise_dispatchers,
            ),
            TestCase::new(
                "dwindle_fullscreen_grouped_windows",
                fullscreen_grouped_windows,
            ),
            TestCase::new(
                "dwindle_focus_under_fullscreen_window",
                focus_under_fullscreen_window,
            ),
            TestCase::new(
                "dwindle_new_window_takes_over_fullscreen",
                new_window_takes_over_fullscreen,
            ),
            TestCase::new(
                "dwindle_exit_window_retains_fullscreen",
                exit_window_retains_fullscreen,
            ),
            TestCase::new(
                "dwindle_fullscreen_pinned_windows",
                fullscreen_pinned_windows,
            ),
            TestCase::new(
                "dwindle_fullscreen_non_interference",
                fullscreen_non_interference,
            ),
            TestCase::new(
                "dwindle_default_handled_fullscreen_focus_in_direction",
                default_handled_fullscreen_focus_in_direction,
            ),
            TestCase::new(
                "dwindle_fullscreen_center_dispatch_saves_position",
                fullscreen_center_dispatch_saves_position,
            ),
            TestCase::new(
                "dwindle_floating_on_top_of_fullscreen_workspace_focus_retention",
                floating_on_top_of_fullscreen_workspace_focus_retention,
            ),
        ],
    }
}

/// A floating window that was resized while tiled and floated again keeps its
/// size instead of being clamped to the tiled area.
fn float_clamp(t: &mut Test) -> TestResult {
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "a", "b", "c");

    set_options(t, &[("dwindle:force_split", "2")])?;
    push_list(
        t,
        "monitors",
        &[
            ("output", "HEADLESS-2"),
            ("mode", "1920x1080@60"),
            ("position", "auto-right"),
            ("scale", "1"),
            ("reserved", "0 20 0 20"),
        ],
    )?;
    ok!(t, "focuswindow class:c");
    ok!(t, "setfloating class:c");
    ok!(t, "resizewindowpixel exact 1200 900,class:c");
    ok!(t, "settiled class:c");
    ok!(t, "setfloating class:c");

    let clients = t.request("clients");
    has!(t, clients, "at:", "size: 1200,900");

    set_options(t, &[("dwindle:force_split", "0")])?;
    Ok(())
}

/// A new window is placed at the focal point of the focused window, and moving
/// it away and back restores its place.
fn new_window_focal_point(t: &mut Test) -> TestResult {
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "a", "b", "c");

    ok!(t, "focuswindow class:c");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 967,547", "size: 931,511");

    ok!(t, "movewindow left");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,547", "size: 931,511");

    ok!(t, "movewindow right");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 967,547", "size: 931,511");
    Ok(())
}

/// Split ratio, split toggling and swapping, including invalid arguments that must not crash.
fn split(t: &mut Test) -> TestResult {
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "a");

    // These fail with one window and must not crash.
    check_nok!(t, t.dispatch("layoutmsg swapsplit"));
    check_nok!(t, t.dispatch("layoutmsg splitratio 1 exact"));

    spawn!(t, &mut keep, "b");

    ok!(t, "focuswindow class:a");
    ok!(t, "layoutmsg splitratio -0.2");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,22", "size: 743,1036");

    ok!(t, "layoutmsg splitratio 1.6 exact");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,22", "size: 1495,1036");

    check_nok!(t, t.dispatch("layoutmsg splitratio fhne exact"));
    check_nok!(t, t.dispatch("layoutmsg splitratio exact"));
    check_nok!(t, t.dispatch("layoutmsg splitratio -....9"));
    check_nok!(t, t.dispatch("layoutmsg splitratio ..9"));
    check_nok!(t, t.dispatch("layoutmsg splitratio"));

    ok!(t, "layoutmsg togglesplit");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,22", "size: 1876,823");

    ok!(t, "layoutmsg swapsplit");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,859", "size: 1876,199");
    Ok(())
}

/// Rotating a split by multiples of 90 degrees, with positive and negative angles.
fn rotate_split(t: &mut Test) -> TestResult {
    set_options(
        t,
        &[
            ("general:gaps_in", "0"),
            ("general:gaps_out", "0"),
            ("general:border_size", "0"),
        ],
    )?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "a", "b");

    let clients = t.request("clients");
    has!(t, clients, "at: 0,0", "size: 960,1080");

    // Four rotations by 90 degrees.
    for (message, at, size) in [
        ("layoutmsg rotatesplit", "at: 0,0", "size: 1920,540"),
        ("layoutmsg rotatesplit", "at: 960,0", "size: 960,1080"),
        ("layoutmsg rotatesplit", "at: 0,540", "size: 1920,540"),
        ("layoutmsg rotatesplit", "at: 0,0", "size: 960,1080"),
        // Other angles.
        ("layoutmsg rotatesplit 180", "at: 960,0", "size: 960,1080"),
        ("layoutmsg rotatesplit 270", "at: 0,540", "size: 1920,540"),
        ("layoutmsg rotatesplit 360", "at: 0,0", "size: 1920,540"),
        // Negative angles.
        ("layoutmsg rotatesplit -90", "at: 0,0", "size: 960,1080"),
        ("layoutmsg rotatesplit -180", "at: 960,0", "size: 960,1080"),
    ] {
        ok!(t, message);
        let clients = t.request("clients");
        has!(t, clients, at, size);
    }
    Ok(())
}

/// With `dwindle:force_split` set, a window moved to another workspace is
/// placed on the forced side instead of where the cursor is.
fn force_split_on_move_to_workspace(t: &mut Test) -> TestResult {
    ok!(t, "workspace 2");
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "kitty");

    ok!(t, "workspace 1");
    spawn!(t, &mut keep, "kitty");
    let reply = t.request("activewindow");
    let pos_before = format!("at: {}", attr(&reply, "at"));

    set_options(t, &[("dwindle:force_split", "2")])?;
    // The top left corner of the focused window.
    ok!(t, "movecursortocorner 3");
    ok!(t, "movetoworkspace 2");

    // The window is placed on the right, so its position changes.
    let reply = t.request("activewindow");
    check_eq!(t, reply.contains(&pos_before), false);
    Ok(())
}

/// Moving a window across a manually toggled (vertical) split must not revert
/// the split to its preferred orientation.
fn move_across_toggled_split(t: &mut Test) -> TestResult {
    set_options(t, &[("dwindle:force_split", "2")])?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "a", "b");
    ok!(t, "layoutmsg togglesplit");
    // Window a, now on top, is the one to move.

    let reply = t.request("activewindow");
    let expect_pos = format!("at: {}", attr(&reply, "at"));
    let expect_size = format!("size: {}", attr(&reply, "size"));
    ok!(t, "focuswindow class:a");

    ok!(t, "movewindow down");

    // Window a took window b's place and size.
    let reply = t.request("activewindow");
    has!(t, reply, &expect_pos, &expect_size);
    Ok(())
}

/// Windows smaller than half of their split must still be movable across it.
fn move_small_window_across_split(t: &mut Test) -> TestResult {
    set_options(
        t,
        &[
            ("dwindle:force_split", "1"),
            ("dwindle:default_split_ratio", "1.2"),
        ],
    )?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "a", "b");
    // Window b, on the left, is the smaller one.

    let reply = t.request("activewindow");
    let pos_before = format!("at: {}", attr(&reply, "at"));

    ok!(t, "movewindow right");

    // Window b moved right, so its position changed.
    let reply = t.request("activewindow");
    check_not_contains!(t, reply.as_str(), pos_before.as_str());
    Ok(())
}

fn fullscreen_maximise_dispatchers(t: &mut Test) -> TestResult {
    fullscreen::maximise_dispatchers(t, "dwindle")
}

fn fullscreen_grouped_windows(t: &mut Test) -> TestResult {
    fullscreen::grouped_windows(t, "dwindle")
}

/// What happens to a fullscreen or maximized window when another window opens
/// beneath it, for each value of `misc:on_focus_under_fullscreen`.
fn focus_under_fullscreen_window(t: &mut Test) -> TestResult {
    set_options(t, &[("general:layout", "dwindle")])?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "one", "two", "three");

    ok!(t, "focuswindow class:one");
    ok!(t, "fullscreen maximized");
    let reply = t.request("activewindow");
    has!(t, reply, "at: 22,22", "size: 1876,1036", "class: one");

    set_options(t, &[("misc:on_focus_under_fullscreen", "1")])?;
    spawn!(t, &mut keep, "four");
    let reply = t.request("activewindow");
    has!(
        t,
        reply,
        "at: 22,22",
        "size: 1876,1036",
        "class: four",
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
        "class: four",
        "fullscreen: 1"
    );

    set_options(t, &[("misc:on_focus_under_fullscreen", "2")])?;
    spawn!(t, &mut keep, "erstarrwashere");
    let reply = t.request("activewindow");
    has!(t, reply, "class: erstarrwashere", "fullscreen: 0");
    Ok(())
}

fn new_window_takes_over_fullscreen(t: &mut Test) -> TestResult {
    fullscreen::new_window_takes_over(t, "dwindle")
}

fn exit_window_retains_fullscreen(t: &mut Test) -> TestResult {
    fullscreen::exit_window_retains(t, "dwindle")
}

fn fullscreen_pinned_windows(t: &mut Test) -> TestResult {
    fullscreen::pinned_windows(t, "dwindle")
}

fn fullscreen_non_interference(t: &mut Test) -> TestResult {
    fullscreen::non_interference(t, "dwindle")
}

/// Focus changes by direction away from a fullscreen window, for every value
/// of `misc:on_focus_under_fullscreen` and `binds:movefocus_cycles_fullscreen`.
/// The scenario holds for every layout that uses the default fullscreen handling.
fn default_handled_fullscreen_focus_in_direction(t: &mut Test) -> TestResult {
    set_options(t, &[("general:layout", "dwindle")])?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "normal1", "fs", "normal2");

    // With movefocus_cycles_fullscreen off, directional focus may not leave a fullscreen window.
    set_options(t, &[("binds:movefocus_cycles_fullscreen", "false")])?;

    ok!(t, "focuswindow class:fs");
    ok!(t, "fullscreen fullscreen set,class:fs");

    // on_focus_under_fullscreen = 0
    set_options(t, &[("misc:on_focus_under_fullscreen", "0")])?;
    active_is!(t, "fs", 2, 2);
    for direction in ["right", "left", "up", "down"] {
        ok!(t, &format!("movefocus {direction}"));
        active_is!(t, "fs", 2, 2);
    }

    // on_focus_under_fullscreen = 1
    set_options(t, &[("misc:on_focus_under_fullscreen", "1")])?;
    for direction in ["left", "right"] {
        ok!(t, &format!("movefocus {direction}"));
        active_is!(t, "fs", 2, 2);
    }

    // on_focus_under_fullscreen = 2
    set_options(t, &[("misc:on_focus_under_fullscreen", "2")])?;
    ok!(t, "movefocus left");
    active_is!(t, "fs", 2, 2);

    // With movefocus_cycles_fullscreen on.
    set_options(t, &[("binds:movefocus_cycles_fullscreen", "true")])?;

    ok!(t, "focuswindow class:fs");
    ok!(t, "fullscreen fullscreen set,class:fs");

    // on_focus_under_fullscreen = 0
    set_options(t, &[("misc:on_focus_under_fullscreen", "0")])?;
    active_is!(t, "fs", 2, 2);
    for direction in ["right", "left", "up", "down"] {
        ok!(t, &format!("movefocus {direction}"));
        active_is!(t, "fs", 2, 2);
    }

    // on_focus_under_fullscreen = 1: focus moves to the neighbour, the fullscreen state stays.
    set_options(t, &[("misc:on_focus_under_fullscreen", "1")])?;
    ok!(t, "movefocus left");
    active_is!(t, "normal1", 2, 2);
    ok!(t, "movefocus right");
    active_is!(t, "fs", 2, 2);

    // on_focus_under_fullscreen = 2: focus moves to the neighbour and the fullscreen ends.
    set_options(t, &[("misc:on_focus_under_fullscreen", "2")])?;
    ok!(t, "movefocus left");
    active_is!(t, "normal1", 0, 0);
    Ok(())
}

/// Centering a floating window, then entering and leaving fullscreen, keeps
/// its centered position.
fn fullscreen_center_dispatch_saves_position(t: &mut Test) -> TestResult {
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "kot");
    ok!(t, "setfloating class:kot");

    ok!(t, "movewindowpixel exact 100 100,class:kot");
    let reply = t.request("activewindow");
    has!(
        t,
        reply,
        "class: kot",
        "at: 100,100",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    ok!(t, "centerwindow class:kot");
    let reply = t.request("activewindow");
    has!(
        t,
        reply,
        "class: kot",
        "at: 0,0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );

    ok!(t, "fullscreen fullscreen set,class:kot");
    ok!(t, "fullscreen fullscreen unset,class:kot");
    let reply = t.request("activewindow");
    has!(
        t,
        reply,
        "class: kot",
        "at: 0,0",
        "fullscreen: 0",
        "fullscreenClient: 0"
    );
    Ok(())
}

/// A floating window opened on top of a fullscreen or maximized tiled window
/// keeps the focus when the workspace is left and entered again.
fn floating_on_top_of_fullscreen_workspace_focus_retention(t: &mut Test) -> TestResult {
    set_options(t, &[("general:layout", "dwindle")])?;
    ok!(t, "workspace 1");
    push_list(
        t,
        "window-rules",
        &[
            ("name", "floated-test-window"),
            ("match", "class=kitty_floated"),
            ("float", "true"),
        ],
    )?;

    for fullscreen in [true, false] {
        let mode = if fullscreen {
            "fullscreen"
        } else {
            "maximized"
        };
        let state = if fullscreen { "2" } else { "1" };
        let mut keep = Vec::new();
        spawn!(t, &mut keep, "kitty_tiled");

        ok!(
            t,
            &format!("fullscreen {mode} set layout_aware=false,class:kitty_tiled")
        );
        let reply = t.request("activewindow");
        has!(
            t,
            reply,
            "class: kitty_tiled",
            "floating: 0",
            &format!("fullscreen: {state}"),
            &format!("fullscreenClient: {state}")
        );

        spawn!(t, &mut keep, "kitty_floated");
        let reply = t.request("activewindow");
        has!(
            t,
            reply,
            "class: kitty_floated",
            "floating: 1",
            "fullscreen: 0",
            "fullscreenClient: 0"
        );

        ok!(t, "workspace 2");
        ok!(t, "workspace 1");

        // The focus stays on the floating window above the covering window.
        let reply = t.request("activewindow");
        has!(
            t,
            reply,
            "class: kitty_floated",
            "floating: 1",
            "fullscreen: 0",
            "fullscreenClient: 0"
        );

        // Start the second round from an empty workspace.
        if fullscreen {
            drop(keep);
            let _ = t.kill_all_windows();
            let _ = t.wait_until_windows(0);
        }
    }
    Ok(())
}
