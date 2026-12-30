// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The monocle layout: workspace rules that match it, and the fullscreen and
//! maximize behaviour every layout shares, checked on this layout.

use crate::common::{active, attr, cfg, clients, dsp, focus_class, push_rule, spawn};
use hyperwm_acceptance::{
    Client, Suite, Test, TestCase, TestResult, check_contains, check_eq, require_contains,
};

/// The suite of the monocle layout.
pub fn suite() -> Suite {
    Suite {
        name: "monocle",
        options: Default::default,
        tests: vec![
            TestCase::new("monocle_workspace_rule", workspace_rule),
            TestCase::new(
                "monocle_fullscreen_maximise_dispatchers",
                fullscreen_maximise_dispatchers,
            ),
            TestCase::new(
                "monocle_test_fs_focus_under_fs_window",
                fs_focus_under_fs_window,
            ),
            TestCase::new(
                "monocle_new_window_takes_over_fullscreen",
                new_window_takes_over_fullscreen,
            ),
            TestCase::new(
                "monocle_exit_window_retains_fullscreen",
                exit_window_retains_fullscreen,
            ),
            TestCase::new(
                "monocle_fullscreen_pinned_windows",
                fullscreen_pinned_windows,
            ),
            TestCase::new(
                "monocle_fullscreen_non_interference",
                fullscreen_non_interference,
            ),
        ],
    }
}

/// Checks the class, size and position of the focused window.
fn check_active(t: &mut Test, class: &str, size: &str, at: &str) {
    let str = active(t);
    check_contains!(t, str, &format!("class: {class}"));
    check_contains!(t, str, &format!("size: {size}"));
    check_contains!(t, str, &format!("at: {at}"));
}

fn workspace_rule(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "general:layout", "monocle")?;

    // With monocle only having one tiled window in view at any time, the rule
    // for a workspace with exactly one visible tiled window applies to every
    // window.
    push_rule(
        t,
        "workspace-rules",
        &[("workspace", "w[tv1]"), ("gaps_out", "40")],
    )?;

    // Three windows; all are laid out inside the rule's gaps.
    spawn(t, &mut keep, "neutral_cat")?;
    check_active(t, "neutral_cat", "1836,996", "42,42");

    spawn(t, &mut keep, "happy_cat")?;
    check_active(t, "happy_cat", "1836,996", "42,42");

    spawn(t, &mut keep, "angry_cat")?;
    check_active(t, "angry_cat", "1836,996", "42,42");

    // Closing a window: the fallback window is laid out the same way.
    dsp(t, "closewindow class:angry_cat")?;
    check_eq!(t, t.wait_until_windows(2), true);

    // The focus falls back to happy_cat.
    check_active(t, "happy_cat", "1836,996", "42,42");

    // Opening a window again after the close.
    spawn(t, &mut keep, "angry_cat")?;
    check_active(t, "angry_cat", "1836,996", "42,42");

    dsp(t, "closewindow class:angry_cat")?;
    dsp(t, "closewindow class:happy_cat")?;
    check_eq!(t, t.wait_until_windows(1), true);

    // Back to a single window on the workspace.
    check_active(t, "neutral_cat", "1836,996", "42,42");
    Ok(())
}

// Fullscreen tests: the ones commented `shared` are repeated for every layout
// to test each layout's own handling.

fn fullscreen_maximise_dispatchers(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "general:layout", "monocle")?;

    spawn(t, &mut keep, "kitty_A")?;
    spawn(t, &mut keep, "kitty_B")?;

    focus_class(t, "kitty_A")?;
    dsp(t, "fullscreen fullscreen set")?;
    expect_modes(t, 2, 2);

    dsp(t, "fullscreen fullscreen unset")?;
    expect_modes(t, 0, 0);

    dsp(t, "fullscreen maximized toggle")?;
    expect_modes(t, 1, 1);

    dsp(t, "fullscreen maximized toggle")?;
    expect_modes(t, 0, 0);

    dsp(t, "fullscreenstate 2 2 set")?;
    expect_modes(t, 2, 2);

    // Setting the state that is already set changes nothing.
    dsp(t, "fullscreenstate 2 2 set")?;
    expect_modes(t, 2, 2);

    dsp(t, "fullscreenstate 2 2 toggle")?;
    expect_modes(t, 0, 0);

    dsp(t, "fullscreenstate 2 2 toggle")?;
    expect_modes(t, 2, 2);
    Ok(())
}

/// Checks the internal and the client fullscreen state of the focused window.
fn expect_modes(t: &mut Test, internal: u8, client: u8) {
    let str = active(t);
    check_contains!(t, str, &format!("fullscreen: {internal}"));
    check_contains!(t, str, &format!("fullscreenClient: {client}"));
}

fn fs_focus_under_fs_window(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "general:layout", "monocle")?;

    for class in ["one", "two", "three"] {
        spawn(t, &mut keep, class)?;
    }

    focus_class(t, "one")?;
    dsp(t, "fullscreen maximized")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 22,22");
        check_contains!(t, str, "size: 1876,1036");
        check_contains!(t, str, "class: one");
    }

    // 1: a new window takes over the fullscreen slot.
    cfg(t, "misc:on_focus_under_fullscreen", "1")?;
    spawn(t, &mut keep, "four")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 22,22");
        check_contains!(t, str, "size: 1876,1036");
        check_contains!(t, str, "class: four");
        check_contains!(t, str, "fullscreen: 1");
    }

    // 0: the request to focus under the fullscreen window is ignored.
    cfg(t, "misc:on_focus_under_fullscreen", "0")?;
    spawn(t, &mut keep, "ignored")?;

    {
        let str = active(t);
        check_contains!(t, str, "at: 22,22");
        check_contains!(t, str, "size: 1876,1036");
        check_contains!(t, str, "class: four");
        check_contains!(t, str, "fullscreen: 1");
    }

    // 2: the fullscreen state is left for the new window.
    cfg(t, "misc:on_focus_under_fullscreen", "2")?;
    spawn(t, &mut keep, "stay_put")?;

    {
        let str = active(t);
        check_contains!(t, str, "class: stay_put");
        check_contains!(t, str, "fullscreen: 0");
    }
    Ok(())
}

fn new_window_takes_over_fullscreen(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "general:layout", "monocle")?;
    cfg(t, "misc:on_focus_under_fullscreen", "0")?;

    spawn(t, &mut keep, "kitty_A")?;
    dsp(t, "fullscreen fullscreen")?;

    {
        let str = active(t);
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
        check_contains!(t, str, "kitty_A");
    }

    spawn(t, &mut keep, "kitty_B")?;

    {
        let str = active(t);
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
        check_contains!(t, str, "kitty_A");
    }

    focus_class(t, "kitty_B")?;

    {
        // Ignored as per on_focus_under_fullscreen 0.
        let str = active(t);
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
        check_contains!(t, str, "kitty_A");
    }

    cfg(t, "misc:on_focus_under_fullscreen", "1")?;
    spawn(t, &mut keep, "kitty_C")?;

    {
        let str = active(t);
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
        check_contains!(t, str, "kitty_C");
    }

    cfg(t, "misc:on_focus_under_fullscreen", "2")?;
    spawn(t, &mut keep, "kitty_D")?;

    {
        let str = active(t);
        check_contains!(t, str, "fullscreen: 0");
        check_contains!(t, str, "fullscreenClient: 0");
        check_contains!(t, str, "kitty_D");
    }

    cfg(t, "misc:on_focus_under_fullscreen", "0")?;
    t.kill_all_windows();
    Ok(())
}

fn exit_window_retains_fullscreen(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();
    cfg(t, "general:layout", "monocle")?;
    cfg(t, "misc:exit_window_retains_fullscreen", "0")?;

    spawn(t, &mut keep, "kitty_A")?;
    spawn(t, &mut keep, "kitty_B")?;

    dsp(t, "fullscreen fullscreen")?;
    expect_modes(t, 2, 2);

    dsp(t, "killactive")?;
    check_eq!(t, t.wait_until_windows(1), true);
    expect_modes(t, 0, 0);

    spawn(t, &mut keep, "kitty_B")?;
    dsp(t, "fullscreen fullscreen")?;
    cfg(t, "misc:exit_window_retains_fullscreen", "1")?;

    dsp(t, "killactive")?;
    check_eq!(t, t.wait_until_windows(1), true);
    expect_modes(t, 2, 2);

    t.kill_all_windows();
    Ok(())
}

/// Checks the pin and fullscreen state and the size of the window "cake" in a
/// reply that lists it (`activewindow` or `clients`).
fn expect_cake(
    t: &mut Test,
    str: &str,
    pinned: u8,
    pin_fullscreened: u8,
    fullscreen: u8,
    client: u8,
    size: &str,
) {
    check_contains!(t, str, "class: cake");
    check_contains!(t, str, &format!("pinned: {pinned}"));
    check_contains!(t, str, &format!("pinFullscreened: {pin_fullscreened}"));
    check_contains!(t, str, &format!("fullscreen: {fullscreen}"));
    check_contains!(t, str, &format!("fullscreenClient: {client}"));
    check_contains!(t, str, &format!("size: {size}"));
}

fn fullscreen_pinned_windows(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();

    // binds:allow_pin_fullscreen decides whether a pinned window can be made
    // fullscreen at all. When true, a fullscreen pinned window stops behaving
    // as pinned while it is fullscreen and is pinned again when it is not.
    // When false, the internal state cannot be set (the client state can, by
    // separating the internal and the client state).

    cfg(t, "general:layout", "monocle")?;

    spawn(t, &mut keep, "cake")?;

    dsp(t, "setfloating class:cake")?;

    // Resize to the expected floating size, 200 x 200.
    dsp(t, "resizewindowpixel exact 200 200,class:cake")?;

    // The workspace under test is 1.
    dsp(t, "workspace 1")?;

    // Pin the window.
    dsp(t, "pin enable,class:cake")?;

    // Not allowed: trying to fullscreen it does nothing.
    cfg(t, "binds:allow_pin_fullscreen", "false")?;
    focus_class(t, "cake")?;

    dsp(t, "fullscreen fullscreen")?;
    {
        let str = active(t);
        expect_cake(t, &str, 1, 0, 0, 0, "200,200");
    }

    // Try with maximized.
    dsp(t, "fullscreen maximized")?;
    {
        let str = active(t);
        expect_cake(t, &str, 1, 0, 0, 0, "200,200");
    }

    // Move to another workspace: the pinned window follows.
    dsp(t, "workspace 2")?;
    {
        let str = clients(t);
        expect_cake(t, &str, 1, 0, 0, 0, "200,200");
        check_contains!(t, str, "workspace: 2");
    }

    // Back to the primary workspace; it followed, as the previous check shows.
    dsp(t, "workspace 1")?;

    // Setting the states by hand: when the internal and the client states are
    // separated, the client state goes through.
    dsp(t, "fullscreenstate 2 2 set")?;
    {
        let str = clients(t);
        expect_cake(t, &str, 1, 0, 0, 2, "200,200");
        check_contains!(t, str, "workspace: 1");
    }

    dsp(t, "fullscreenstate 1 1 set")?;
    {
        let str = clients(t);
        expect_cake(t, &str, 1, 0, 0, 1, "200,200");
        check_contains!(t, str, "workspace: 1");
    }

    // Reset the states for the next part.
    dsp(t, "fullscreenstate 0 0 set")?;

    // Allowed: trying to fullscreen it works.
    cfg(t, "binds:allow_pin_fullscreen", "true")?;
    focus_class(t, "cake")?;

    dsp(t, "fullscreen fullscreen")?;
    {
        let str = active(t);
        check_contains!(t, str, "class: cake");
        check_contains!(t, str, "pinned: 0");
        check_contains!(t, str, "pinFullscreened: 1");
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
        check_contains!(t, str, "at: 0,0");
        require_contains!(t, str, "size: 1920,1080");
    }

    dsp(t, "fullscreen maximized")?;
    {
        let str = active(t);
        check_contains!(t, str, "class: cake");
        check_contains!(t, str, "pinned: 0");
        check_contains!(t, str, "pinFullscreened: 1");
        check_contains!(t, str, "fullscreen: 1");
        check_contains!(t, str, "fullscreenClient: 1");
        check_contains!(t, str, "at: 2,2");
        check_contains!(t, str, "size: 1916,1076");
    }

    // Leave fullscreen and change the workspace: the window follows again.
    dsp(t, "fullscreenstate 0 0 set")?;
    dsp(t, "workspace 2")?;
    {
        let str = clients(t);
        check_contains!(t, str, "class: cake");
        // Once it is not fullscreen any more, its pinned state is back.
        check_contains!(t, str, "pinned: 1");
        check_contains!(t, str, "pinFullscreened: 0");
        check_contains!(t, str, "fullscreen: 0");
        check_contains!(t, str, "fullscreenClient: 0");
        check_contains!(t, str, "size: 200,200");
        check_contains!(t, str, "workspace: 2");
    }

    // Unpinned, the window can be made fullscreen whatever the option says.
    cfg(t, "binds:allow_pin_fullscreen", "false")?;
    dsp(t, "pin disable,class:cake")?;

    dsp(t, "fullscreen fullscreen")?;
    {
        let str = active(t);
        check_contains!(t, str, "class: cake");
        check_contains!(t, str, "pinned: 0");
        check_contains!(t, str, "pinFullscreened: 0");
        check_contains!(t, str, "fullscreen: 2");
        check_contains!(t, str, "fullscreenClient: 2");
        check_contains!(t, str, "at: 0,0");
        require_contains!(t, str, "size: 1920,1080");
    }

    dsp(t, "fullscreen maximized")?;
    {
        let str = active(t);
        check_contains!(t, str, "class: cake");
        check_contains!(t, str, "pinned: 0");
        check_contains!(t, str, "pinFullscreened: 0");
        check_contains!(t, str, "fullscreen: 1");
        check_contains!(t, str, "fullscreenClient: 1");
        check_contains!(t, str, "at: 2,2");
        check_contains!(t, str, "size: 1916,1076");
    }
    Ok(())
}

/// The position and size of the focused window.
fn geometry(t: &Test) -> (String, String) {
    let str = active(t);
    (attr(&str, "at"), attr(&str, "size"))
}

/// The position and size of every window of `classes`, found by focusing it.
fn geometries(
    t: &mut Test,
    classes: &[&str],
) -> Result<Vec<(String, String)>, hyperwm_acceptance::Abort> {
    let mut out = Vec::new();
    for class in classes {
        focus_class(t, class)?;
        out.push(geometry(t));
    }
    Ok(out)
}

/// Makes the first window fullscreen-maximized and back, then checks every
/// window against the geometry saved before.
fn check_unchanged(t: &mut Test, classes: &[&str], saved: &[(String, String)]) -> TestResult {
    // Maximize and restore the first window.
    focus_class(t, classes[0])?;
    dsp(t, "fullscreen maximized")?;
    dsp(t, "fullscreen maximized")?;

    for (class, (at, size)) in classes.iter().zip(saved) {
        focus_class(t, class)?;
        let (now_at, now_size) = geometry(t);
        check_eq!(t, now_at, at.clone());
        check_eq!(t, now_size, size.clone());
    }
    Ok(())
}

fn fullscreen_non_interference(t: &mut Test) -> TestResult {
    let mut keep: Vec<Client> = Vec::new();

    // When a tiled or floating window is made fullscreen by the default
    // handler, the windows under it must not be moved or resized after it
    // leaves fullscreen; a floating window's position and size must be
    // restored as well.

    cfg(t, "general:layout", "monocle")?;

    let classes = ["red", "crimson", "blue", "cyan", "azure", "green"];
    for class in classes {
        spawn(t, &mut keep, class)?;
    }

    focus_class(t, "red")?;

    // Tiled first: save the geometry of every window, including red's.
    {
        let saved = geometries(t, &classes)?;
        check_unchanged(t, &classes, &saved)?;
    }

    // Then floating: float red, whose size is now its floating size.
    dsp(t, "setfloating class:red")?;
    {
        let saved = geometries(t, &classes)?;
        check_unchanged(t, &classes, &saved)?;
    }
    Ok(())
}
