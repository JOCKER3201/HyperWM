// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Fullscreen and maximize scenarios that every layout with the default
//! fullscreen handling must satisfy. Each function takes the layout name; the
//! dwindle and master suites register one test per layout around them.

use crate::support::{geometry, push_list, set_options, window_entry};
use hyperwm_acceptance::{Test, TestResult, check, check_eq, require_contains};

/// Fullscreen, maximize and the fullscreen-state dispatcher set, unset and toggle both states.
pub fn maximise_dispatchers(t: &mut Test, layout: &str) -> TestResult {
    set_options(t, &[("general:layout", layout)])?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "kitty_A", "kitty_B");

    ok!(t, "focuswindow class:kitty_A");
    ok!(t, "fullscreen fullscreen set");
    fs_is!(t, 2, 2);

    ok!(t, "fullscreen fullscreen unset");
    fs_is!(t, 0, 0);

    ok!(t, "fullscreen maximized toggle");
    fs_is!(t, 1, 1);

    ok!(t, "fullscreen maximized toggle");
    fs_is!(t, 0, 0);

    ok!(t, "fullscreenstate 2 2 set");
    fs_is!(t, 2, 2);

    ok!(t, "fullscreenstate 2 2 set");
    fs_is!(t, 2, 2);

    ok!(t, "fullscreenstate 2 2 toggle");
    fs_is!(t, 0, 0);

    ok!(t, "fullscreenstate 2 2 toggle");
    fs_is!(t, 2, 2);
    Ok(())
}

/// A new window must take over, or leave alone, a fullscreen window according
/// to `misc:on_focus_under_fullscreen`.
pub fn new_window_takes_over(t: &mut Test, layout: &str) -> TestResult {
    set_options(
        t,
        &[
            ("general:layout", layout),
            ("misc:on_focus_under_fullscreen", "0"),
        ],
    )?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "kitty_A");

    ok!(t, "fullscreen fullscreen");
    {
        let reply = t.request("activewindow");
        has!(t, reply, "fullscreen: 2", "fullscreenClient: 2", "kitty_A");
    }

    spawn!(t, &mut keep, "kitty_B");
    {
        let reply = t.request("activewindow");
        has!(t, reply, "fullscreen: 2", "fullscreenClient: 2", "kitty_A");
    }

    ok!(t, "focuswindow class:kitty_B");
    {
        // Ignored: on_focus_under_fullscreen is 0.
        let reply = t.request("activewindow");
        has!(t, reply, "fullscreen: 2", "fullscreenClient: 2", "kitty_A");
    }

    set_options(t, &[("misc:on_focus_under_fullscreen", "1")])?;
    spawn!(t, &mut keep, "kitty_C");
    {
        let reply = t.request("activewindow");
        has!(t, reply, "fullscreen: 2", "fullscreenClient: 2", "kitty_C");
    }

    set_options(t, &[("misc:on_focus_under_fullscreen", "2")])?;
    spawn!(t, &mut keep, "kitty_D");
    {
        let reply = t.request("activewindow");
        has!(t, reply, "fullscreen: 0", "fullscreenClient: 0", "kitty_D");
    }

    set_options(t, &[("misc:on_focus_under_fullscreen", "0")])?;
    Ok(())
}

/// Closing a fullscreen window hands its fullscreen state to the next window
/// only when `misc:exit_window_retains_fullscreen` asks for it.
pub fn exit_window_retains(t: &mut Test, layout: &str) -> TestResult {
    set_options(
        t,
        &[
            ("general:layout", layout),
            ("misc:exit_window_retains_fullscreen", "0"),
        ],
    )?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "kitty_A", "kitty_B");

    ok!(t, "fullscreen fullscreen");
    fs_is!(t, 2, 2);

    ok!(t, "forcekillactive");
    let gone = t.wait_until_windows(1);
    check!(t, gone, "one window is left after the kill");
    fs_is!(t, 0, 0);

    spawn!(t, &mut keep, "kitty_B");
    ok!(t, "fullscreen fullscreen");
    set_options(t, &[("misc:exit_window_retains_fullscreen", "1")])?;

    ok!(t, "forcekillactive");
    let gone = t.wait_until_windows(1);
    check!(t, gone, "one window is left after the second kill");
    fs_is!(t, 2, 2);
    Ok(())
}

/// A pinned floating window follows workspace changes; whether it may go
/// fullscreen depends on `binds:allow_pin_fullscreen`.
pub fn pinned_windows(t: &mut Test, layout: &str) -> TestResult {
    set_options(t, &[("general:layout", layout)])?;
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "cake");

    ok!(t, "setfloating class:cake");
    // The floating size the checks below expect: 200 x 200.
    ok!(t, "resizewindowpixel exact 200 200,class:cake");

    // The workspace under test: 1.
    ok!(t, "workspace 1");

    ok!(t, "pin class:cake");

    // Pinned windows may not go fullscreen: the compositor keeps the pin.
    set_options(t, &[("binds:allow_pin_fullscreen", "false")])?;
    ok!(t, "focuswindow class:cake");

    // Fullscreen.
    ok!(t, "fullscreen fullscreen");
    {
        let reply = t.request("activewindow");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 0",
            "size: 200,200"
        );
    }

    // Maximized.
    ok!(t, "fullscreen maximized");
    {
        let reply = t.request("activewindow");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 0",
            "size: 200,200"
        );
    }

    // The pinned window follows to another workspace.
    ok!(t, "workspace 2");
    {
        let reply = t.request("clients");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 0",
            "size: 200,200",
            "workspace: 2"
        );
    }

    // Back to the workspace under test.
    ok!(t, "workspace 1");

    // Setting the states keeps the internal state at 0 and lets the client state through.
    ok!(t, "fullscreenstate 2 2 set");
    {
        let reply = t.request("clients");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 2",
            "size: 200,200",
            "workspace: 1"
        );
    }

    ok!(t, "fullscreenstate 1 1 set");
    {
        let reply = t.request("clients");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 1",
            "size: 200,200",
            "workspace: 1"
        );
    }

    // Reset both states for the next phase.
    ok!(t, "fullscreenstate 0 0 set");

    // Pinned windows may go fullscreen: the pin is suspended while it lasts.
    set_options(t, &[("binds:allow_pin_fullscreen", "true")])?;
    ok!(t, "focuswindow class:cake");

    ok!(t, "fullscreen fullscreen");
    {
        let reply = t.request("activewindow");
        has!(
            t,
            reply.clone(),
            "class: cake",
            "pinned: 0",
            "pinFullscreened: 1",
            "fullscreen: 2",
            "fullscreenClient: 2",
            "at: 0,0"
        );
        require_contains!(t, reply.as_str(), "size: 1920,1080");
    }

    ok!(t, "fullscreen maximized");
    {
        let reply = t.request("activewindow");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 0",
            "pinFullscreened: 1",
            "fullscreen: 1",
            "fullscreenClient: 1",
            "at: 2,2",
            "size: 1916,1076"
        );
    }

    // Leaving fullscreen restores the pin, and the window follows to another workspace.
    ok!(t, "fullscreenstate 0 0 set");
    ok!(t, "workspace 2");
    {
        let reply = t.request("clients");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 1",
            "pinFullscreened: 0",
            "fullscreen: 0",
            "fullscreenClient: 0",
            "size: 200,200",
            "workspace: 2"
        );
    }

    // Unpinned, the window can go fullscreen even with allow_pin_fullscreen off.
    set_options(t, &[("binds:allow_pin_fullscreen", "false")])?;
    ok!(t, "pin class:cake");

    ok!(t, "fullscreen fullscreen");
    {
        let reply = t.request("activewindow");
        has!(
            t,
            reply.clone(),
            "class: cake",
            "pinned: 0",
            "pinFullscreened: 0",
            "fullscreen: 2",
            "fullscreenClient: 2",
            "at: 0,0"
        );
        require_contains!(t, reply.as_str(), "size: 1920,1080");
    }

    ok!(t, "fullscreen maximized");
    {
        let reply = t.request("activewindow");
        has!(
            t,
            reply,
            "class: cake",
            "pinned: 0",
            "pinFullscreened: 0",
            "fullscreen: 1",
            "fullscreenClient: 1",
            "at: 2,2",
            "size: 1916,1076"
        );
    }
    Ok(())
}

/// Maximizing and un-maximizing a window must leave the geometry of every
/// other window, and its own floating geometry, unchanged.
pub fn non_interference(t: &mut Test, layout: &str) -> TestResult {
    set_options(t, &[("general:layout", layout)])?;
    let classes = ["red", "crimson", "blue", "cyan", "azure", "green"];
    let mut keep = Vec::new();
    for class in classes {
        crate::support::spawn(t, &mut keep, class)?;
    }
    ok!(t, "focuswindow class:red");

    // Tiled first, then floating (red's size is then its floating size).
    for phase in ["tiled", "floating"] {
        if phase == "floating" {
            ok!(t, "setfloating class:red");
        }

        // Remember every window's position and size.
        let mut before = Vec::new();
        for class in classes {
            before.push(geometry(t, class));
        }

        // Maximize and un-maximize red.
        ok!(t, "focuswindow class:red");
        ok!(t, "fullscreen maximized");
        ok!(t, "fullscreen maximized");

        // Nothing moved.
        for (class, (at, size)) in classes.iter().zip(before) {
            let (now_at, now_size) = geometry(t, class);
            check_eq!(t, now_at, at);
            check_eq!(t, now_size, size);
        }
    }
    Ok(())
}

/// With a group fullscreened or maximized, every member of the group covers
/// the same area, tiled or floating, and switching the active member keeps it.
pub fn grouped_windows(t: &mut Test, layout: &str) -> TestResult {
    set_options(
        t,
        &[("general:layout", layout), ("group:auto_group", "true")],
    )?;
    // Outer gaps and borders that a workspace rule removes from maximized
    // windows, to check that maximizing honours the rule.
    set_options(
        t,
        &[("general:gaps_out", "10"), ("general:border_size", "10")],
    )?;
    push_list(
        t,
        "workspace-rules",
        &[
            ("workspace", "f[1]"),
            ("gaps_out", "0 0 0 0"),
            ("border_size", "0"),
        ],
    )?;

    let count = t.window_count();
    hyperwm_acceptance::require_eq!(t, count, 0);
    let mut keep = Vec::new();
    spawn!(t, &mut keep, "kitten1");
    ok!(t, "togglegroup");
    spawn!(t, &mut keep, "kitten2");
    let count = t.window_count();
    hyperwm_acceptance::require_eq!(t, count, 2);

    // (mode, area the focused and the hidden member must cover)
    for (mode, at, size) in [
        ("fullscreen", "at: 0,0", "size: 1920,1080"),
        ("maximized", "at: 0,21", "size: 1920,1059"),
    ] {
        // Tiled, then floating.
        for floating in [false, true] {
            if floating {
                ok!(t, "setfloating");
            }
            ok!(t, &format!("fullscreen {mode} set layout_aware=false"));

            let reply = t.request("activewindow");
            has!(t, reply, "class: kitten2", at, size);
            hidden_member_covers(t, "kitten1", at, size);

            // The next window of the group covers the same area.
            ok!(t, "changegroupactive next");
            let reply = t.request("activewindow");
            has!(t, reply, "class: kitten1", at, size);
            hidden_member_covers(t, "kitten2", at, size);

            // Back to the first member.
            ok!(t, "changegroupactive prev");
            if !floating {
                ok!(t, &format!("fullscreen {mode} unset layout_aware=false"));
            }
        }
        if mode == "fullscreen" {
            // Prepare the maximized phase: tiled, not fullscreen.
            ok!(t, "settiled");
            ok!(t, "fullscreen fullscreen unset layout_aware=false");
        }
    }
    Ok(())
}

/// Checks that the window with the given class, which is a hidden member of
/// a group, still has the expected position and size.
fn hidden_member_covers(t: &mut Test, class: &str, at: &str, size: &str) {
    let clients = t.request("clients");
    match window_entry(&clients, class) {
        Some(entry) => has!(t, entry, at, size),
        None => t.mark_failed(format!("window {class} not found in the clients reply")),
    }
}
