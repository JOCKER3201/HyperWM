// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The window management suite: swapping, groups, fullscreen and maximize
//! rules, pinning, window rules and exec rules, monitor rules, mouse resizing,
//! fullscreen hand-over between workspaces, and forced on-screen placement of
//! floating windows.
//!
//! Every test runs on a fresh base configuration (the group's per-test
//! cleanup); the windows are test windows (`hyperwm-test-window`), which open
//! with a class and a size of 640x480 unless a test asks for another size.

use std::time::Duration;

use hyperwm_acceptance::{
    InstanceOptions, Need, Suite, Test, TestCase, TestResult, check, check_contains, check_eq,
    check_max_delta, check_not_contains, require, require_contains, require_eq, text,
};

use crate::helpers::{
    Wins, active, active_size, apply, cfg_set, check_all_contain, check_cfg, client_block, clients,
    dsp, dsp_try, is_active_window, named_window_rule, push, reload_base, request_activation,
    spawn_activating, spawn_geometry, wait_for_active_window, window_rule, workspace_rule,
};

/// The options of every instance of this suite: the probe compositor, which
/// the input tests (clicks, cursor focus) need.
fn options() -> InstanceOptions {
    InstanceOptions::default()
}

/// The skip reason of the two tests that make a window fullscreen while another
/// window has the focus. The reference skips both as well ("This functionality
/// seems broken"): the covered window is input-blocked and loses the focus, and
/// nothing focuses the new fullscreen window until the pointer moves. HyperWM
/// keeps that behaviour; the compositor test
/// `the_fullscreen_action_on_an_unfocused_window_clears_the_focus_below_it`
/// (crates/compositor/tests/fullscreen.rs) pins it.
const UNFOCUSED_FULLSCREEN_SKIP: &str = "the reference skips this test as well (\"This functionality seems broken\"): a window made fullscreen while another window has the focus does not take the focus until the pointer moves, and HyperWM keeps that behaviour, which crates/compositor/tests/fullscreen.rs pins";

/// The window suite.
pub fn suite() -> Suite {
    let timeout = Duration::from_secs(120);
    Suite {
        name: "window",
        options,
        tests: vec![
            TestCase::new("swap_window", swap_window),
            TestCase::new("window_group_rules", window_group_rules),
            TestCase::new(
                "window_focus_on_fullscreen_conflict",
                window_focus_on_fullscreen_conflict,
            ),
            TestCase::new(
                "focus_floating_or_tiling_under_fullscreen",
                focus_floating_or_tiling_under_fullscreen,
            ),
            TestCase::new("window_maximize_size", window_maximize_size),
            TestCase::new("floating_focus_on_fullscreen", floating_focus_on_fullscreen)
                .needs(Need::Probe),
            TestCase::new("group_fallback_focus", group_fallback_focus),
            TestCase::new(
                "bring_active_to_top_mouse_movement",
                bring_active_to_top_mouse_movement,
            )
            .needs(Need::Probe),
            TestCase::new("initial_float_size", initial_float_size),
            TestCase::new(
                "window_rule_focus_on_activate",
                window_rule_focus_on_activate,
            ),
            TestCase::new("pinned_workspaces_valid", pinned_workspaces_valid),
            TestCase::new("unpin_onto_special_workspace", unpin_onto_special_workspace),
            TestCase::new("window_update_state_deltas", window_update_state_deltas),
            TestCase::new(
                "window_update_state_callback_mutation",
                window_update_state_callback_mutation,
            ),
            TestCase::new(
                "window_update_state_fullscreen_pin",
                window_update_state_fullscreen_pin,
            ),
            TestCase::new(
                "window_update_state_lifecycle",
                window_update_state_lifecycle,
            ),
            TestCase::new("windowrule_workspace_empty", windowrule_workspace_empty),
            TestCase::new("content_window_rules", content_window_rules),
            TestCase::new("issue_14038", issue_14038),
            TestCase::new("issue_14134", issue_14134),
            TestCase::new("special_float_recenters", special_float_recenters),
            TestCase::new("exact_window_selectors", exact_window_selectors),
            TestCase::new("windows", windows).timeout(timeout),
            TestCase::new("cycle_next_tiled", cycle_next_tiled),
            TestCase::new("cycle_next_floating", cycle_next_floating),
            TestCase::new("discussion_14233", discussion_14233),
            TestCase::new(
                "exec_rules_workspace_override",
                exec_rules_workspace_override,
            ),
            TestCase::new("exec_rules_tag_mutation", exec_rules_tag_mutation),
            TestCase::new(
                "exec_rules_descendant_process",
                exec_rules_descendant_process,
            ),
            TestCase::new("exec_rules_pending_isolation", exec_rules_pending_isolation),
            TestCase::new(
                "pinned_retains_position_on_workspace_change",
                pinned_retains_position_on_workspace_change,
            ),
            TestCase::new("monitor_rule", monitor_rule),
            TestCase::new("mouse_resize", mouse_resize)
                .needs(Need::Probe)
                .timeout(timeout),
            TestCase::new("get_fullscreen_handler", get_fullscreen_handler),
            TestCase::new(
                "send_fs_window_to_another_workspace",
                send_fs_window_to_another_workspace,
            )
            .timeout(timeout),
            TestCase::new("floating_force_onscreen", floating_force_onscreen),
            TestCase::new(
                "special_workspace_pinned_window_unmap_fallback",
                special_workspace_pinned_window_unmap_fallback,
            ),
            TestCase::new("window_rule_border_colors", window_rule_border_colors),
            TestCase::new(
                "window_rule_border_colors_focus",
                window_rule_border_colors_focus,
            ),
            TestCase::new("floating_move_expression", floating_move_expression),
            TestCase::new(
                "new_fullscreen_window_receives_cursor_focus",
                new_fullscreen_window_receives_cursor_focus,
            )
            .needs(Need::Probe),
            TestCase::new(
                "window_goes_fullscreen_and_receives_cursor_focus",
                window_goes_fullscreen_and_receives_cursor_focus,
            )
            .needs(Need::Probe)
            .skip(UNFOCUSED_FULLSCREEN_SKIP),
            TestCase::new(
                "window_that_goes_fullscreen_becomes_active",
                window_that_goes_fullscreen_becomes_active,
            )
            .skip(UNFOCUSED_FULLSCREEN_SKIP),
        ],
    }
}

/// Swapping windows by direction, class and address, with fullscreen and
/// across workspaces.
fn swap_window(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    dsp_try!(t, "workspace name:swapwindow");

    wins.spawn(t, "kitty_A")?;
    wins.spawn(t, "kitty_B")?;

    let count = t.window_count();
    require_eq!(t, count, 2);

    // by direction
    {
        dsp_try!(t, "focuswindow class:kitty_A");
        let pos = format!("at: {}", text::attribute(&active(t), "at"));
        t.log(format!(
            "testing kitty_A {pos}, swapwindow with direction 'right'"
        ));

        dsp!(t, "swapwindow right");
        dsp!(t, "focuswindow class:kitty_B");

        check_contains!(t, active(t), pos);
    }

    // by class
    {
        dsp_try!(t, "focuswindow class:kitty_A");
        let pos = format!("at: {}", text::attribute(&active(t), "at"));
        t.log(format!(
            "testing kitty_A {pos}, swapwindow with class:kitty_B"
        ));

        dsp!(t, "swapwindow class:kitty_B");
        dsp!(t, "focuswindow class:kitty_B");

        check_contains!(t, active(t), pos);
    }

    // by address
    {
        dsp_try!(t, "focuswindow class:kitty_B");
        let addr = text::window_address(&active(t));
        dsp_try!(t, "focuswindow class:kitty_A");
        let pos = format!("at: {}", text::attribute(&active(t), "at"));
        t.log(format!(
            "testing kitty_A {pos}, swapwindow with address:0x{addr} (kitty_B)"
        ));

        dsp!(t, "swapwindow address:0x{addr}");
        dsp!(t, "focuswindow address:0x{addr}");

        check_contains!(t, active(t), pos);
    }

    // a fullscreen window cannot be swapped
    {
        dsp!(t, "fullscreen");

        let reply = dsp_try!(t, "swapwindow left");
        check_contains!(t, reply, "Can't swap fullscreen window");

        dsp!(t, "fullscreen");
    }

    // swapping with a window of another workspace
    {
        dsp_try!(t, "focuswindow class:kitty_B");
        let addr = text::window_address(&active(t));
        let ws = format!("workspace: {}", text::attribute(&active(t), "workspace"));
        t.log(format!(
            "sending address:0x{addr} (kitty_B) to workspace \"swapwindow2\""
        ));

        dsp!(t, "movetoworkspacesilent name:swapwindow2");
        dsp!(t, "swapwindow address:0x{addr}");
        dsp_try!(t, "focuswindow class:kitty_B");
        check_contains!(t, active(t), ws);
    }
    Ok(())
}

/// Border size rules that depend on the number of tiled windows of the
/// workspace, with windows grouped and ungrouped.
fn window_group_rules(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    cfg_set(t, "general:border_size", "8")?;
    workspace_rule(t, &[("workspace", "w[tv1]"), ("border_size", "0")])?;
    workspace_rule(t, &[("workspace", "f[1]"), ("border_size", "0")])?;
    window_rule(t, &[("match", "workspace=w[tv1]"), ("border_size", "0")])?;
    window_rule(t, &[("match", "workspace=f[1]"), ("border_size", "0")])?;

    wins.spawn(t, "kitty_A")?;
    {
        let reply = t.request("getprop active border_size");
        check_contains!(t, reply, "0");
    }

    wins.spawn(t, "kitty_B")?;
    {
        let reply = t.request("getprop active border_size");
        check_contains!(t, reply, "8");
    }

    dsp!(t, "focuswindow class:kitty_A");
    dsp!(t, "togglegroup");
    dsp!(t, "focuswindow class:kitty_B");
    dsp!(t, "moveintogroup left");

    {
        let reply = t.request("getprop active border_size");
        check_contains!(t, reply, "0");
    }

    dsp!(t, "changegroupactive next");

    {
        let reply = t.request("getprop active border_size");
        check_contains!(t, reply, "0");
    }

    wins.spawn(t, "kitty_C")?;

    dsp!(t, "moveoutofgroup right");

    {
        let reply = t.request("getprop active border_size");
        check_contains!(t, reply, "8");
    }
    Ok(())
}

/// What happens when a window requests focus while a fullscreen window of the
/// same workspace exists, for each `misc:on_focus_under_fullscreen` mode.
fn window_focus_on_fullscreen_conflict(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_A")?;
    wins.spawn(t, "kitty_B")?;

    cfg_set(t, "misc:focus_on_activate", "true")?;

    // unfullscreen on conflict
    {
        cfg_set(t, "misc:on_focus_under_fullscreen", "2")?;

        dsp!(t, "focuswindow class:kitty_A");
        dsp!(t, "fullscreen fullscreen set");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);

        // dispatch-focus the same window
        dsp!(t, "focuswindow class:kitty_A");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);

        // dispatch-focus a different window
        dsp!(t, "focuswindow class:kitty_B");
        let ok = is_active_window(t, "kitty_B", '0');
        check_eq!(t, ok, true);

        // a window that requests focus
        let idx = spawn_activating(t, &mut wins, "kitty_activating")?;
        dsp!(t, "focuswindow class:kitty_A");
        dsp!(t, "fullscreen fullscreen set");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);
        request_activation(t, &mut wins, idx)?;
        let ok = wait_for_active_window(t, "kitty_activating", '0');
        check_eq!(t, ok, true);
        dsp!(t, "killactive");
        let ok = t.wait_until_windows(2);
        check_eq!(t, ok, true);
    }

    // take over on conflict
    {
        cfg_set(t, "misc:on_focus_under_fullscreen", "1")?;

        dsp!(t, "focuswindow class:kitty_A");
        dsp!(t, "fullscreen fullscreen set");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);

        dsp!(t, "focuswindow class:kitty_A");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);

        // the focused window takes over the fullscreen state
        dsp!(t, "focuswindow class:kitty_B");
        let ok = is_active_window(t, "kitty_B", '2');
        check_eq!(t, ok, true);
        dsp!(t, "fullscreenstate 0 0 set");

        let idx = spawn_activating(t, &mut wins, "kitty_activating")?;
        dsp!(t, "focuswindow class:kitty_A");
        dsp!(t, "fullscreen fullscreen set");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);
        request_activation(t, &mut wins, idx)?;
        let ok = wait_for_active_window(t, "kitty_activating", '2');
        check_eq!(t, ok, true);
        dsp!(t, "killactive");
        let ok = t.wait_until_windows(2);
        check_eq!(t, ok, true);
    }

    // keep the old focus on conflict
    {
        cfg_set(t, "misc:on_focus_under_fullscreen", "0")?;

        dsp!(t, "focuswindow class:kitty_A");
        dsp!(t, "fullscreen fullscreen set");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);

        dsp!(t, "focuswindow class:kitty_A");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);

        // a window that requests focus: the setting is treated normally
        let idx = spawn_activating(t, &mut wins, "kitty_activating")?;
        dsp!(t, "focuswindow class:kitty_A");
        dsp!(t, "fullscreen fullscreen set");
        let ok = is_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);
        request_activation(t, &mut wins, idx)?;
        let ok = wait_for_active_window(t, "kitty_A", '2');
        check_eq!(t, ok, true);
    }
    Ok(())
}

/// Focusing a floating window over a fullscreen tiled one keeps the tiled one
/// fullscreen; focusing a tiled one under a fullscreen floating one exits the
/// fullscreen state.
fn focus_floating_or_tiling_under_fullscreen(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    cfg_set(t, "misc:focus_on_activate", "true")?;
    cfg_set(t, "misc:on_focus_under_fullscreen", "2")?;

    wins.spawn(t, "kitty_a")?;
    wins.spawn(t, "kitty_b")?;

    let ok = is_active_window(t, "kitty_b", '0');
    require_eq!(t, ok, true);
    dsp!(t, "setfloating");

    // test 1: focus floating from fullscreen tiled
    dsp!(t, "focuswindow class:kitty_a");
    dsp!(t, "fullscreen fullscreen set");
    let ok = is_active_window(t, "kitty_a", '2');
    require_eq!(t, ok, true);

    dsp!(t, "focuswindow floating");
    let reply = active(t);
    check_contains!(t, text::attribute(&reply, "class"), "kitty_b");
    let all = clients(t);
    let block = client_block(&all, "kitty_a");
    require_eq!(t, block.is_some(), true);
    let kitty_a = block.unwrap_or_default();
    // it remains fullscreen, since a floating window was only focused over it
    check_eq!(t, text::attribute(&kitty_a, "fullscreen"), "2");
    check_eq!(t, text::attribute(&kitty_a, "fullscreenClient"), "2");

    // test 2: focus tiled from fullscreen floating
    dsp!(t, "fullscreen fullscreen set");
    dsp!(t, "focuswindow tiled");
    let reply = active(t);
    check_contains!(t, text::attribute(&reply, "class"), "kitty_a");
    let all = clients(t);
    let block = client_block(&all, "kitty_b");
    require_eq!(t, block.is_some(), true);
    let kitty_b = block.unwrap_or_default();
    // it left fullscreen, since the focus moved to a window under it
    check_eq!(t, text::attribute(&kitty_b, "fullscreen"), "0");
    Ok(())
}

/// Maximizing a window keeps its geometry (the maximized area equals the
/// tiled area of a single window).
fn window_maximize_size(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_A")?;

    check_all_contain!(
        t,
        clients(t),
        ["at: 22,22", "size: 1876,1036", "fullscreen: 0"]
    );

    dsp!(t, "fullscreen maximized");

    check_all_contain!(
        t,
        clients(t),
        ["at: 22,22", "size: 1876,1036", "fullscreen: 1"]
    );
    Ok(())
}

/// A floating window is focusable over a maximized tiled window (checked
/// inside the compositor through the probe).
fn floating_focus_on_fullscreen(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_A")?;
    dsp!(t, "togglefloating");

    wins.spawn(t, "kitty_B")?;
    dsp!(t, "fullscreen maximized");

    dsp!(t, "cyclenext");

    let reply = t.probe("floating_focus_on_fullscreen");
    check_eq!(t, reply, "ok");
    Ok(())
}

/// When the active window of a group closes, the focus returns to the group
/// member focused before it.
fn group_fallback_focus(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_A")?;

    dsp!(t, "togglegroup");

    wins.spawn(t, "kitty_B")?;
    wins.spawn(t, "kitty_C")?;
    wins.spawn(t, "kitty_D")?;

    check_contains!(t, active(t), "class: kitty_D");

    dsp!(t, "focuswindow class:kitty_B");
    dsp!(t, "focuswindow class:kitty_D");
    dsp!(t, "killactive");

    let ok = t.wait_until_windows(3);
    require_eq!(t, ok, true);

    // the focus must return to the last focus, in this case B
    check_contains!(t, active(t), "class: kitty_B");
    Ok(())
}

/// Which of two overlapping windows is on top: the one listed last.
fn top_window(t: &Test) -> &'static str {
    let all = clients(t);
    let a = all.rfind("class: a");
    let b = all.rfind("class: b");
    if a > b { "a" } else { "b" }
}

/// With `input:follow_mouse = 2`, clicking a window that is already focused
/// raises it.
fn bring_active_to_top_mouse_movement(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    cfg_set(t, "input:follow_mouse", "2")?;
    cfg_set(t, "input:float_switch_override_focus", "0")?;

    wins.spawn(t, "a")?;
    dsp!(t, "setfloating");
    dsp!(t, "moveactive exact 500 300");
    dsp!(t, "resizeactive exact 400 400");

    wins.spawn(t, "b")?;
    dsp!(t, "setfloating");
    dsp!(t, "moveactive exact 500 300");
    dsp!(t, "resizeactive exact 400 400");

    let top = top_window(t);
    require_eq!(t, top, "b");
    dsp!(t, "movecursor 700 500");

    dsp!(t, "focuswindow class:a");
    require_contains!(t, active(t), "class: a");

    dsp!(t, "bringactivetotop");
    let top = top_window(t);
    require_eq!(t, top, "a");

    let reply = t.probe("click 272 1");
    require_eq!(t, reply, "ok");
    let reply = t.probe("click 272 0");
    require_eq!(t, reply, "ok");

    let top = top_window(t);
    require_eq!(t, top, "a");
    Ok(())
}

/// A window opened by a rule keeps the size its client chose, floating or not.
fn initial_float_size(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    window_rule(t, &[("match", "class=kitty"), ("float", "true")])?;
    cfg_set(t, "input:float_switch_override_focus", "0")?;

    wins.spawn_args(t, "kitty", &["--size", "640x400"])?;

    // the client opens at 640x400; a rule that floats it must not change that
    check_contains!(t, clients(t), "size: 640,400");

    // without the rule, a window started with the float exec rule behaves the same
    reload_base(t)?;
    let ok = t.kill_all_windows();
    check_eq!(t, ok, true);

    dsp!(
        t,
        "exec [float] hyperwm-test-window --class kitty --size 640x400"
    );

    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    let reply = clients(t);
    check_contains!(t, reply, "size: 640,400");
    check_contains!(t, reply, "floating: 1");
    Ok(())
}

/// The `focus_on_activate` effect of a window rule overrides the
/// `misc:focus_on_activate` option.
fn window_rule_focus_on_activate(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_default")?;

    // `focus_on_activate` off takes over
    {
        cfg_set(t, "misc:focus_on_activate", "true")?;
        window_rule(
            t,
            &[
                ("match", "class=kitty_antifocus"),
                ("focus_on_activate", "false"),
            ],
        )?;

        let idx = spawn_activating(t, &mut wins, "kitty_antifocus")?;
        let ok = wait_for_active_window(t, "kitty_antifocus", '0');
        require_eq!(t, ok, true);
        dsp!(t, "focuswindow class:kitty_default");
        let ok = is_active_window(t, "kitty_default", '0');
        require_eq!(t, ok, true);

        request_activation(t, &mut wins, idx)?;
        // the focus must not move, since the window rule forbids that
        let moved = wait_for_active_window(t, "kitty_antifocus", '0');
        require_eq!(t, moved, false);
    }

    // `focus_on_activate` on takes over
    {
        cfg_set(t, "misc:focus_on_activate", "false")?;
        window_rule(
            t,
            &[
                ("match", "class=kitty_superfocus"),
                ("focus_on_activate", "true"),
            ],
        )?;

        let idx = spawn_activating(t, &mut wins, "kitty_superfocus")?;
        let ok = wait_for_active_window(t, "kitty_superfocus", '0');
        require_eq!(t, ok, true);
        dsp!(t, "focuswindow class:kitty_default");
        let ok = is_active_window(t, "kitty_default", '0');
        require_eq!(t, ok, true);

        request_activation(t, &mut wins, idx)?;
        // now the focus moves to kitty_superfocus, as the window rule says
        let ok = wait_for_active_window(t, "kitty_superfocus", '0');
        require_eq!(t, ok, true);
    }
    Ok(())
}

/// A pinned window keeps a valid workspace while the active workspace changes.
fn pinned_workspaces_valid(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    dsp_try!(t, "workspace 1337");

    wins.spawn(t, "kitty")?;

    dsp!(t, "setfloating class:kitty");
    dsp!(t, "pin toggle,class:kitty");

    check_all_contain!(t, active(t), ["workspace: 1337", "pinned: 1"]);

    dsp_try!(t, "workspace 1338");

    check_all_contain!(t, active(t), ["workspace: 1338", "pinned: 1"]);

    dsp!(t, "settiled class:kitty");

    check_all_contain!(t, active(t), ["workspace: 1338", "pinned: 0"]);
    Ok(())
}

/// Unpinning a window while a special workspace is shown moves it to that
/// special workspace.
fn unpin_onto_special_workspace(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    dsp_try!(t, "workspace 1339");

    wins.spawn(t, "kitty")?;

    dsp!(t, "setfloating class:kitty");
    dsp!(t, "pin enable,class:kitty");
    dsp!(t, "togglespecialworkspace pinspecial");
    dsp!(t, "pin disable,class:kitty");

    check_all_contain!(t, clients(t), ["special:pinspecial", "pinned: 0"]);

    dsp!(t, "togglespecialworkspace pinspecial");
    Ok(())
}

/// Fullscreen clears the pin of a floating window and unfullscreen restores
/// it, without changing the floating state. Only the state visible through
/// the request socket is checked: the scripting events of the original
/// scenario do not exist.
fn window_update_state_fullscreen_pin(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    cfg_set(t, "binds:allow_pin_fullscreen", "true")?;

    wins.spawn(t, "acceptance_window_state")?;
    dsp!(t, "setfloating class:acceptance_window_state");
    dsp!(t, "pin enable,class:acceptance_window_state");
    check_all_contain!(t, active(t), ["floating: 1", "pinned: 1"]);

    // fullscreen implicitly clears the pin and keeps the floating state
    dsp!(t, "fullscreen fullscreen set,class:acceptance_window_state");
    check_all_contain!(t, active(t), ["floating: 1", "pinned: 0", "fullscreen: 2"]);

    // leaving fullscreen restores the pin
    dsp!(
        t,
        "fullscreen fullscreen unset,class:acceptance_window_state"
    );
    check_all_contain!(t, active(t), ["floating: 1", "pinned: 1", "fullscreen: 0"]);
    Ok(())
}

/// A window opened by a rule that floats and pins it starts in that state and
/// disappears from the client list when killed. Only the state visible through
/// the request socket is checked: the scripting events of the original
/// scenario do not exist.
fn window_update_state_lifecycle(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    window_rule(
        t,
        &[
            ("match", "class=^acceptance_window_state$"),
            ("float", "true"),
            ("pin", "true"),
        ],
    )?;

    for round in 0..2 {
        t.log(format!("round {round}"));
        wins.spawn(t, "acceptance_window_state")?;
        // the state a rule applies at map time is the baseline
        check_all_contain!(t, active(t), ["floating: 1", "pinned: 1"]);

        dsp!(t, "closewindow class:acceptance_window_state");
        let ok = t.wait_until_windows(0);
        require_eq!(t, ok, true);
        let count = t.window_count();
        require_eq!(t, count, 0);
    }
    Ok(())
}

/// The `empty` and `emptyn` workspace selectors of a window rule.
fn windowrule_workspace_empty(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    window_rule(t, &[("match", "class=kitty_A"), ("workspace", "empty")])?;
    window_rule(t, &[("match", "class=kitty_B"), ("workspace", "emptyn")])?;

    dsp_try!(t, "workspace 3");

    wins.spawn(t, "kitty")?;
    check_contains!(t, active(t), "workspace: 3");

    wins.spawn(t, "kitty_A")?;
    check_contains!(t, active(t), "workspace: 1");

    dsp_try!(t, "workspace 3");
    wins.spawn(t, "kitty_B")?;
    check_contains!(t, active(t), "workspace: 4");
    Ok(())
}

/// Window rules that match the content type set by another rule.
fn content_window_rules(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    window_rule(
        t,
        &[("match", "class=kitty_content_string"), ("content", "game")],
    )?;
    window_rule(
        t,
        &[("match", "class=kitty_content_numbers"), ("content", "3")],
    )?;
    window_rule(t, &[("match", "content=game"), ("border_size", "10")])?;
    window_rule(t, &[("match", "content=3"), ("opacity", "0.5")])?;

    wins.spawn(t, "kitty_content_string")?;
    wait_for_active_window(t, "kitty_content_string", '0');
    check_contains!(t, t.request("getprop active border_size"), "10");
    check_contains!(t, t.request("getprop active opacity"), "0.5");

    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let count = t.window_count();
    require_eq!(t, count, 0);

    wins.spawn(t, "kitty_content_numbers")?;
    wait_for_active_window(t, "kitty_content_numbers", '0');
    check_contains!(t, t.request("getprop active border_size"), "10");
    check_contains!(t, t.request("getprop active opacity"), "0.5");

    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let count = t.window_count();
    require_eq!(t, count, 0);
    Ok(())
}

/// Floating and pinning a window on a special workspace must not crash the
/// compositor.
fn issue_14038(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_14038")?;

    dsp!(t, "movetoworkspacesilent special:a,class:kitty_14038");
    dsp!(t, "togglefloating class:kitty_14038");
    dsp!(t, "pin toggle,class:kitty_14038");
    dsp!(t, "togglefloating class:kitty_14038");

    // this must not crash the compositor: being alive is the check
    let alive = t.alive();
    check_eq!(t, alive, true);
    let version = t.request("version");
    check!(
        t,
        !version.is_empty(),
        "the compositor answers after the toggles"
    );
    Ok(())
}

/// Pinning a window on an output that was disabled must fail cleanly and not
/// crash the compositor.
fn issue_14134(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    let reply = t.request("output create headless HEADLESS-4");
    require_eq!(t, reply, "ok");

    let result = issue_14134_body(t, &mut wins);

    // the output is removed whatever happened
    drop(wins);
    let _ = t.kill_all_windows();
    let reply = t.request("output remove HEADLESS-4");
    t.log(format!("output remove HEADLESS-4 -> {reply}"));
    result
}

fn issue_14134_body(t: &mut Test, wins: &mut Wins) -> TestResult {
    dsp!(t, "focusmonitor HEADLESS-4");

    wins.spawn(t, "kitty_14134")?;

    dsp!(t, "togglefloating class:kitty_14134");
    dsp!(t, "pin toggle,class:kitty_14134");

    push(
        t,
        "monitors",
        &[("output", "HEADLESS-4"), ("disabled", "true")],
    )?;

    // this returns an error, it must not be ok
    dsp_try!(t, "pin toggle,class:kitty_14134");

    reload_base(t)?;
    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let count = t.window_count();
    require_eq!(t, count, 0);
    Ok(())
}

/// A floating window moved far off screen on a special workspace is centered
/// again when the special workspace is shown.
fn special_float_recenters(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_special_float_recenter")?;

    dsp!(t, "setfloating class:kitty_special_float_recenter");
    dsp!(
        t,
        "resizewindowpixel exact 10 10,class:kitty_special_float_recenter"
    );
    dsp!(
        t,
        "movetoworkspacesilent special:recenter,class:kitty_special_float_recenter"
    );
    dsp!(
        t,
        "movewindowpixel exact 50000 50000,class:kitty_special_float_recenter"
    );

    dsp!(t, "togglespecialworkspace recenter");
    dsp!(t, "focuswindow class:kitty_special_float_recenter");

    let reply = active(t);
    check_all_contain!(
        t,
        reply,
        [
            "class: kitty_special_float_recenter",
            "size: 10,10",
            "at: 955,535"
        ]
    );

    dsp!(t, "togglespecialworkspace recenter");
    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let count = t.window_count();
    require_eq!(t, count, 0);
    Ok(())
}

/// Window selectors by address, process id and stable id.
fn exact_window_selectors(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kitty_A")?;
    wins.spawn(t, "kitty_B")?;

    dsp_try!(t, "focuswindow class:kitty_B");
    let target = active(t);
    let addr = text::window_address(&target);
    let pid = text::attribute(&target, "pid");
    let stable_id = text::attribute(&target, "stableID");

    dsp_try!(t, "focuswindow class:kitty_A");
    // by address
    dsp!(t, "focuswindow address:0x{addr}");
    check_contains!(t, active(t), "class: kitty_B");

    dsp_try!(t, "focuswindow class:kitty_A");
    // by process id
    dsp!(t, "focuswindow pid:{pid}");
    check_contains!(t, active(t), "class: kitty_B");

    dsp_try!(t, "focuswindow class:kitty_A");
    // by stable id
    dsp!(t, "focuswindow stableid:{stable_id}");
    check_contains!(t, active(t), "class: kitty_B");
    Ok(())
}

/// Reads the size of the active window and requires it to be within `delta`
/// of the wanted size.
fn expect_active_size_near(t: &mut Test, width: i32, height: i32, delta: i32) -> TestResult {
    let size = active_size(t);
    require_eq!(t, size.is_some(), true);
    let (w, h) = size.unwrap_or((0, 0));
    check_max_delta!(t, w, width, delta);
    check_max_delta!(t, h, height, delta);
    Ok(())
}

/// The big window scenario: smart gaps, split ratios, floating, fullscreen
/// with a floating window opened over it, size limits, window rules, expression
/// rules, persistent sizes and the probe's rule effect.
fn windows(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();

    // test on workspace "window"
    dsp!(t, "focusmonitor HEADLESS-2");
    t.log("switching to workspace `window`");
    dsp!(t, "workspace name:window");

    wins.spawn(t, "kitty_A")?;

    // one window takes the entire screen, as this is smart gaps
    t.log("expecting kitty_A to take up the whole screen");
    check_all_contain!(
        t,
        clients(t),
        ["at: 0,0", "size: 1920,1080", "fullscreen: 0"]
    );

    windows_split_ratios(t, &mut wins)?;
    windows_float_flag(t, &mut wins)?;
    windows_float_over_fullscreen(t, &mut wins)?;
    windows_size_limits(t, &mut wins)?;
    windows_rules(t, &mut wins)?;
    windows_rule_probe(t)?;
    Ok(())
}

/// The split ratio of the dwindle layout, in both directions.
fn windows_split_ratios(t: &mut Test, wins: &mut Wins) -> TestResult {
    t.log("testing window split ratios");
    let initial_ratio = 1.25_f64;
    let gaps_in = 5.0_f64;
    let gaps_out = 20.0_f64;
    let borders = 2.0_f64 * 2.0;
    let monitor_w = 1920.0_f64;
    let monitor_h = 1080.0_f64;

    let total_available_height = monitor_h - gaps_out * 2.0;
    let height = total_available_height.floor() as i32 - borders as i32;
    let available_width_for_split = monitor_w - gaps_out * 2.0 - gaps_in;

    let final_width = |box_width: f64, is_left: bool| -> i32 {
        let gap_left = if is_left { gaps_out } else { gaps_in };
        let gap_right = if is_left { gaps_in } else { gaps_out };
        (box_width - gap_left - gap_right - borders).floor() as i32
    };

    let geom_a_r1 = available_width_for_split * initial_ratio / 2.0 + gaps_out + gaps_in / 2.0;
    let geom_b_r1 = monitor_w - geom_a_r1;
    let width1 = final_width(geom_b_r1, false);

    let inverted_ratio = 0.75_f64;
    let geom_a_r2 = available_width_for_split * inverted_ratio / 2.0 + gaps_out + gaps_in / 2.0;
    let geom_b_r2 = monitor_w - geom_a_r2;
    let width2 = final_width(geom_b_r2, false);
    let width_a_final = final_width(geom_a_r2, true);

    cfg_set(t, "dwindle:default_split_ratio", "1.25")?;

    wins.spawn(t, "kitty_B")?;

    t.log(format!("expecting kitty_B size: {width1},{height}"));
    check_contains!(t, active(t), format!("size: {width1},{height}"));

    dsp!(t, "closewindow active");
    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    t.log("inverting the split ratio");
    cfg_set(t, "dwindle:default_split_ratio", "0.75")?;

    wins.spawn(t, "kitty_B")?;

    t.log(format!("expecting kitty_B size: {width2},{height}"));
    expect_active_size_near(t, width2, height, 2)?;

    dsp!(t, "focuswindow class:kitty_A");
    t.log(format!("expecting kitty_A size: {width_a_final},{height}"));
    expect_active_size_near(t, width_a_final, height, 2)?;

    cfg_set(t, "dwindle:default_split_ratio", "1")?;
    Ok(())
}

/// A window of a third class, started by the compositor's `exec` dispatcher,
/// floats on request. The original scenario starts an X11 client here. This
/// harness runs without an X server (Xwayland is disabled in the base
/// configuration and the system's X socket directory must stay untouched), so
/// a native test window of the same class name stands in for it: what is
/// checked is the floating dispatcher on a window that `exec` started, not the
/// X11 window path, which HyperWM's in-process Xwayland tests cover.
fn windows_float_flag(t: &mut Test, _wins: &mut Wins) -> TestResult {
    t.log("starting a third window (class XEyes) through exec; native stand-in for the X11 client");
    dsp!(t, "exec hyperwm-test-window --class XEyes");
    let ok = t.wait_until_windows(3);
    require_eq!(t, ok, true);

    t.log("expecting 3 windows");
    let count = t.window_count();
    require_eq!(t, count, 3);

    t.log("checking props of the third window, floating it");
    {
        let reply = clients(t);
        check_not_contains!(t, reply, "floating: 1");
        dsp_try!(t, "setfloating class:XEyes");
        let floating = t.wait_for(Duration::from_secs(5), || {
            clients(t).contains("floating: 1")
        });
        check_eq!(t, floating, true);
        check_contains!(t, clients(t), "floating: 1");
    }

    t.log("killing all windows");
    let ok = t.kill_all_windows();
    check_eq!(t, ok, true);

    t.log("expecting 0 windows");
    let count = t.window_count();
    require_eq!(t, count, 0);

    dsp_try!(t, "workspace 1");
    Ok(())
}

/// A floating window opened over a fullscreen window; closing it returns the
/// focus to the fullscreen one.
fn windows_float_over_fullscreen(t: &mut Test, wins: &mut Wins) -> TestResult {
    t.log("testing spawning a floating window over a fullscreen window");
    wins.spawn(t, "kitty_A")?;
    dsp!(t, "fullscreen fullscreen set");
    let count = t.window_count();
    require_eq!(t, count, 1);

    dsp!(
        t,
        "exec [float] hyperwm-test-window --class kitty --size 640x400"
    );
    let ok = t.wait_until_windows(2);
    require_eq!(t, ok, true);

    dsp!(t, "focuswindow class:^kitty$");
    check_contains!(t, active(t), "class: kitty\n");

    dsp!(t, "closewindow active");
    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    // the old window is focused again
    check_contains!(t, active(t), "class: kitty_A\n");

    t.log("killing all windows");
    let ok = t.kill_all_windows();
    check_eq!(t, ok, true);
    Ok(())
}

/// Minimum and maximum size rules, with and without `misc:size_limits_tiled`.
fn windows_size_limits(t: &mut Test, wins: &mut Wins) -> TestResult {
    t.log("testing minsize/maxsize rules for tiled windows");
    {
        // enable the option for testing, check max/minsize for tiled windows and centering
        cfg_set(t, "misc:size_limits_tiled", "1")?;
        named_window_rule(t, "kitty-max-rule", &[("match", "class=kitty_maxsize")])?;
        named_window_rule(t, "kitty-max-rule", &[("max_size", "1500 500")])?;
        named_window_rule(t, "kitty-max-rule", &[("min_size", "1200 500")])?;
        wins.spawn(t, "kitty_maxsize")?;

        let dwindle = active(t);
        check_contains!(t, dwindle, "size: 1500,500");
        check_contains!(t, dwindle, "at: 210,290");

        let ok = t.kill_all_windows();
        require_eq!(t, ok, true);
        let count = t.window_count();
        require_eq!(t, count, 0);

        cfg_set(t, "general:layout", "master")?;

        wins.spawn(t, "kitty_maxsize")?;

        let master = active(t);
        check_contains!(t, master, "size: 1500,500");
        check_contains!(t, master, "at: 210,290");

        wins.spawn(t, "kitty_maxsize")?;

        dsp!(t, "focuswindow class:kitty_maxsize");

        t.log("reloading the configuration");
        reload_base(t)?;
        let ok = t.kill_all_windows();
        require_eq!(t, ok, true);
        let count = t.window_count();
        require_eq!(t, count, 0);
    }

    t.log("testing minsize/maxsize rules");
    {
        // size limits for tiled windows off: the properties must still be set
        cfg_set(t, "misc:size_limits_tiled", "0")?;
        named_window_rule(t, "kitty-max-rule", &[("match", "class=kitty_maxsize")])?;
        named_window_rule(t, "kitty-max-rule", &[("max_size", "1500 500")])?;
        named_window_rule(t, "kitty-max-rule", &[("min_size", "1200 500")])?;
        wins.spawn(t, "kitty_maxsize")?;

        check_all_contain!(t, t.request("getprop active max_size"), ["1500", "500"]);
        check_all_contain!(t, t.request("getprop active min_size"), ["1200", "500"]);

        t.log("reloading the configuration");
        reload_base(t)?;
        let ok = t.kill_all_windows();
        require_eq!(t, ok, true);
        let count = t.window_count();
        require_eq!(t, count, 0);
    }

    {
        // floating
        named_window_rule(t, "kitty-max-rule", &[("match", "class=kitty_maxsize")])?;
        named_window_rule(t, "kitty-max-rule", &[("max_size", "1200 500")])?;
        named_window_rule(t, "kitty-max-rule", &[("min_size", "1200 500")])?;
        named_window_rule(t, "kitty-max-rule", &[("float", "true")])?;
        wins.spawn(t, "kitty_maxsize")?;

        check_all_contain!(t, t.request("getprop active max_size"), ["1200", "500"]);
        check_all_contain!(t, t.request("getprop active min_size"), ["1200", "500"]);
        check_contains!(t, active(t), "size: 1200,500");

        t.log("reloading the configuration");
        reload_base(t)?;
        let ok = t.kill_all_windows();
        require_eq!(t, ok, true);
        let count = t.window_count();
        require_eq!(t, count, 0);
    }
    Ok(())
}

/// Window rules: the base configuration's rules, opacity, workspaces, tags,
/// overlapping effects, persistent sizes, border sizes and expressions.
fn windows_rules(t: &mut Test, wins: &mut Wins) -> TestResult {
    t.log("testing window rules");
    wins.spawn(t, "wr_kitty")?;
    {
        let reply = active(t);
        check_contains!(t, reply, "floating: 1");
        check_contains!(t, reply, "size: 200,200");
        check_not_contains!(t, reply, "pinned: 1");
    }

    named_window_rule(t, "wr-kitty-stuff", &[("opacity", "0.5 0.5 override")])?;

    check_contains!(t, t.request("getprop active opacity"), "0.5");

    named_window_rule(t, "special-magic-kitty", &[("match", "class=magic_kitty")])?;
    named_window_rule(t, "special-magic-kitty", &[("workspace", "special:magic")])?;

    wins.spawn(t, "magic_kitty")?;

    {
        let reply = active(t);
        check_contains!(t, reply, "special:magic");
        check_not_contains!(t, reply, "workspace: 9");
    }

    if t.request("monitors").contains("magic)") {
        dsp!(t, "togglespecialworkspace magic");
    }

    let _ = t.kill_all_windows();

    wins.spawn(t, "tag_kitty")?;

    check_contains!(t, active(t), "floating: 1");

    reload_base(t)?;
    let _ = t.kill_all_windows();

    // rules that overlap in their effects but not in their properties
    window_rule(t, &[("match", "class=overlap_kitty"), ("border_size", "0")])?;
    window_rule(t, &[("match", "fullscreen=false"), ("border_size", "10")])?;

    wins.spawn(t, "overlap_kitty")?;

    check_contains!(t, t.request("getprop active border_size"), "10");

    reload_base(t)?;
    let _ = t.kill_all_windows();

    // persistent_size between launches of floating windows
    window_rule(
        t,
        &[
            ("match", "class=persistent_size_kitty"),
            ("persistent_size", "true"),
            ("float", "true"),
        ],
    )?;

    spawn_geometry(t, wins, "persistent_size_kitty")?;

    dsp!(t, "resizeactive exact 600 400");

    {
        let reply = active(t);
        check_contains!(t, reply, "size: 600,400");
        check_contains!(t, reply, "floating: 1");
    }

    let _ = t.kill_all_windows();

    spawn_geometry(t, wins, "persistent_size_kitty")?;

    {
        let reply = active(t);
        check_contains!(t, reply, "size: 600,400");
        check_contains!(t, reply, "floating: 1");
    }

    reload_base(t)?;
    let _ = t.kill_all_windows();

    cfg_set(t, "general:border_size", "0")?;
    window_rule(t, &[("match", "float=true"), ("border_size", "10")])?;

    wins.spawn(t, "border_kitty")?;

    check_contains!(t, t.request("getprop active border_size"), "0");

    dsp!(t, "togglefloating");

    check_contains!(t, t.request("getprop active border_size"), "10");

    dsp!(t, "togglefloating");

    check_contains!(t, t.request("getprop active border_size"), "0");

    reload_base(t)?;
    let _ = t.kill_all_windows();

    // expression rules
    window_rule(
        t,
        &[
            ("match", "class=expr_kitty"),
            ("float", "true"),
            ("size", "monitor_w*0.5 monitor_h*0.5"),
            ("min_size", "monitor_w*0.25 monitor_h*0.25"),
            ("max_size", "monitor_w*0.75 monitor_h*0.75"),
            ("move", "20+(monitor_w*0.1) monitor_h*0.5"),
        ],
    )?;

    wins.spawn(t, "expr_kitty")?;

    {
        let reply = active(t);
        check_contains!(t, reply, "floating: 1");
        check_contains!(t, reply, "at: 212,540");
        check_contains!(t, reply, "size: 960,540");

        check_all_contain!(t, t.request("getprop active min_size"), ["480", "270"]);
        check_all_contain!(t, t.request("getprop active max_size"), ["1440", "810"]);
    }

    reload_base(t)?;
    let _ = t.kill_all_windows();
    Ok(())
}

/// A window rule effect the compositor learns at run time: the probe registers
/// the effect, the rule names it, and the probe checks it was applied. Both
/// ways of writing the rule (one entry, and a named entry in two parts) are
/// exercised.
fn windows_rule_probe(t: &mut Test) -> TestResult {
    if !t.has_probe() {
        t.log("no probe in this compositor: skipping the run-time rule effect");
        return Ok(());
    }
    let mut wins = Wins::new();

    let reply = t.probe("add_window_rule");
    if reply.starts_with("not supported") {
        t.log(format!("run-time rule effects: {reply}"));
        return Ok(());
    }
    check_eq!(t, reply, "ok");
    apply(t)?;

    window_rule(
        t,
        &[("match", "class=plugin_kitty"), ("plugin_rule", "effect")],
    )?;

    wins.spawn(t, "plugin_kitty")?;

    let reply = t.probe("check_window_rule");
    check_eq!(t, reply, "ok");

    reload_base(t)?;
    let _ = t.kill_all_windows();

    let reply = t.probe("add_window_rule");
    check_eq!(t, reply, "ok");
    apply(t)?;

    named_window_rule(t, "test-plugin-rule", &[("match", "class=plugin_kitty")])?;
    named_window_rule(t, "test-plugin-rule", &[("plugin_rule", "effect")])?;

    wins.spawn(t, "plugin_kitty")?;

    let reply = t.probe("check_window_rule");
    check_eq!(t, reply, "ok");
    Ok(())
}

/// Opens the windows a, b, c and d.
fn spawn_abcd(t: &mut Test, wins: &mut Wins) -> TestResult {
    for class in ["a", "b", "c", "d"] {
        wins.spawn(t, class)?;
    }
    Ok(())
}

/// When a tiled window is asked for, a tiled window is given.
fn cycle_next_tiled(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    spawn_abcd(t, &mut wins)?;

    // float the windows a, c and d
    dsp!(t, "setfloating class:a");
    dsp!(t, "setfloating class:c");
    dsp!(t, "setfloating class:d");

    // establish the focus history
    dsp!(t, "focuswindow class:a"); // floating
    dsp!(t, "focuswindow class:b"); // tiled: the one to be focused
    dsp!(t, "focuswindow class:c"); // floating
    dsp!(t, "focuswindow class:d"); // floating

    // request a tiled window
    dsp!(t, "cyclenext next tiled=true floating=false");

    require_contains!(t, active(t), "class: b");
    Ok(())
}

/// When a floating window is asked for, a floating window is given.
fn cycle_next_floating(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    spawn_abcd(t, &mut wins)?;

    // float the window b
    dsp!(t, "setfloating class:b");

    // establish the focus history
    dsp!(t, "focuswindow class:a"); // tiled
    dsp!(t, "focuswindow class:b"); // floating: the one to be focused
    dsp!(t, "focuswindow class:c"); // tiled
    dsp!(t, "focuswindow class:d"); // tiled

    // request a floating window
    dsp!(t, "cyclenext next tiled=false floating=true");

    require_contains!(t, active(t), "class: b");
    Ok(())
}

/// Toggling fullscreen must not disturb the workspace state of a two window
/// workspace with smart gaps.
fn discussion_14233(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    workspace_rule(
        t,
        &[("workspace", "w[tv1]"), ("gaps_out", "0"), ("gaps_in", "0")],
    )?;
    workspace_rule(
        t,
        &[("workspace", "f[1]"), ("gaps_out", "0"), ("gaps_in", "0")],
    )?;
    named_window_rule(
        t,
        "no-gaps-wtv1",
        &[
            ("match", "float=false;workspace=w[tv1]"),
            ("border_size", "0"),
            ("rounding", "0"),
        ],
    )?;
    named_window_rule(
        t,
        "no-gaps-f1",
        &[
            ("match", "float=false;workspace=f[1]"),
            ("border_size", "0"),
            ("rounding", "0"),
        ],
    )?;

    wins.spawn(t, "a")?;

    // smart gaps work
    {
        let reply = clients(t);
        require_contains!(t, reply, "size: 1920,1080");
        require_contains!(t, reply, "at: 0,0");
    }

    wins.spawn(t, "a")?;

    for step in 0..2 {
        if step == 1 {
            dsp!(t, "fullscreen");
            dsp!(t, "fullscreen");
        }
        let reply = clients(t);
        let n = text::count(&reply, "size: 931,1036");
        require_eq!(t, n, 2);
        require_contains!(t, reply, "at: 22,22");
        require_contains!(t, reply, "at: 967,22");
    }
    Ok(())
}

/// A workspace given in the exec rules wins over the one of a window rule.
fn exec_rules_workspace_override(t: &mut Test) -> TestResult {
    window_rule(
        t,
        &[("match", "class=kitty_exec_override"), ("workspace", "2")],
    )?;

    dsp!(
        t,
        "exec [workspace 3] hyperwm-test-window --class kitty_exec_override"
    );

    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    let reply = active(t);
    check_contains!(t, reply, "class: kitty_exec_override");
    check_contains!(t, reply, "workspace: 3");

    let _ = t.kill_all_windows();
    Ok(())
}

/// Exec rules and the tag effect of a window rule apply together.
fn exec_rules_tag_mutation(t: &mut Test) -> TestResult {
    window_rule(
        t,
        &[("match", "class=kitty_tag_mutate"), ("workspace", "2")],
    )?;
    window_rule(
        t,
        &[("match", "class=kitty_tag_mutate"), ("tag", "test_tag")],
    )?;

    dsp!(
        t,
        "exec [workspace 3] hyperwm-test-window --class kitty_tag_mutate"
    );

    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    let reply = active(t);
    check_contains!(t, reply, "class: kitty_tag_mutate");
    check_contains!(t, reply, "workspace: 3");

    let _ = t.kill_all_windows();
    Ok(())
}

/// Exec rules reach windows opened by descendant processes of the command, and
/// rules given as options of the exec entry take precedence over rules in the
/// command text.
fn exec_rules_descendant_process(t: &mut Test) -> TestResult {
    dsp!(
        t,
        "exec [workspace 2 silent] hyperwm-test-window --class kitty_exec_workspace & wait"
    );

    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    check_contains!(
        t,
        t.request("getprop class:kitty_exec_workspace no_focus"),
        "false"
    );
    dsp!(t, "focuswindow class:kitty_exec_workspace");

    {
        let reply = active(t);
        check_contains!(t, reply, "class: kitty_exec_workspace");
        check_contains!(t, reply, "workspace: 2");
    }

    // The command carries rules in its text (`workspace 3`, `border_size 7`)
    // and the exec entry carries rules as options (`workspace
    // special:exec_rules silent`, no focus). Where both set the workspace, the
    // options win; the text's other rules stay. The entry runs at every
    // configuration load, so the window starts when the entry is applied.
    // Written without an explicit reload: the compositor reloads on the change
    // notification, and a second reload would start the command a second time.
    let written = t.config().push_list(
        "exec",
        &[
            (
                "command",
                "[workspace 3; border_size 7] hyperwm-test-window --class kitty_exec_special & wait",
            ),
            ("when", "reload"),
            (
                "rules",
                "workspace=special:exec_rules silent;no_initial_focus=true;no_focus=true",
            ),
        ],
    );
    check_cfg(t, "exec entry with rules", written)?;

    let ok = t.wait_until_windows(2);
    require_eq!(t, ok, true);

    check_contains!(
        t,
        t.request("getprop class:kitty_exec_special no_focus"),
        "true"
    );
    check_contains!(
        t,
        t.request("getprop class:kitty_exec_special border_size"),
        "7"
    );

    {
        let reply = active(t);
        check_contains!(t, reply, "class: kitty_exec_workspace");
        check_contains!(t, reply, "workspace: 2");
    }

    dsp!(t, "setprop class:kitty_exec_special no_focus false");
    dsp!(t, "focuswindow class:kitty_exec_special");

    {
        let reply = active(t);
        check_contains!(t, reply, "class: kitty_exec_special");
        check_contains!(t, reply, "special:exec_rules");
        // the workspace from the command text lost against the entry's options
        check_not_contains!(t, reply, "workspace: 3");
    }

    // the entry started the command once, not once per configuration load
    let count = t.window_count();
    check_eq!(t, count, 2);

    let _ = t.kill_all_windows();
    Ok(())
}

/// Two exec commands pending at once keep their own rules.
fn exec_rules_pending_isolation(t: &mut Test) -> TestResult {
    dsp!(
        t,
        "exec [workspace 2 silent] sleep 1 && hyperwm-test-window --class kitty_exec_first"
    );
    dsp!(
        t,
        "exec [workspace special:exec_rules_pending silent; no_initial_focus; no_focus] sleep 2 && hyperwm-test-window --class kitty_exec_second"
    );

    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    check_contains!(
        t,
        t.request("getprop class:kitty_exec_first no_focus"),
        "false"
    );
    dsp!(t, "focuswindow class:kitty_exec_first");

    {
        let reply = active(t);
        check_contains!(t, reply, "class: kitty_exec_first");
        check_contains!(t, reply, "workspace: 2");
    }

    let ok = t.wait_until_windows(2);
    require_eq!(t, ok, true);

    check_contains!(
        t,
        t.request("getprop class:kitty_exec_first no_focus"),
        "false"
    );
    check_contains!(
        t,
        t.request("getprop class:kitty_exec_second no_focus"),
        "true"
    );

    dsp!(t, "setprop class:kitty_exec_second no_focus false");
    dsp!(t, "focuswindow class:kitty_exec_second");

    {
        let reply = active(t);
        check_contains!(t, reply, "class: kitty_exec_second");
        check_contains!(t, reply, "special:exec_rules_pending");
    }

    let _ = t.kill_all_windows();
    Ok(())
}

/// A pinned floating window keeps its position when the workspace changes.
fn pinned_retains_position_on_workspace_change(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "a")?;

    dsp!(t, "workspace 1");

    dsp!(t, "setfloating");
    dsp!(t, "pin");

    {
        let reply = clients(t);
        require_contains!(t, reply, "pinned: 1");
    }

    dsp!(t, "moveactive exact 1900 1000");

    dsp!(t, "workspace 2");

    {
        let reply = t.request("workspaces");
        require_contains!(t, reply, "workspace 2");
    }

    dsp!(t, "workspace 1");

    {
        let reply = t.request("workspaces");
        require_contains!(t, reply, "workspace 1");
    }

    {
        let reply = clients(t);
        require_contains!(t, reply, "pinned: 1");
        require_contains!(t, reply, "at: 1900,1000");
    }
    Ok(())
}

/// The `monitor` effect of a window rule, with and without `silent`.
fn monitor_rule(t: &mut Test) -> TestResult {
    if t.request("monitors all").contains("HEADLESS-3") {
        let reply = t.request("output remove HEADLESS-3");
        require_eq!(t, reply, "ok");
    }

    let reply = t.request("output create headless HEADLESS-3");
    require_eq!(t, reply, "ok");

    let result = monitor_rule_body(t);

    // the output is removed whatever happened
    let _ = t.kill_all_windows();
    let reply = t.request("output remove HEADLESS-3");
    t.log(format!("output remove HEADLESS-3 -> {reply}"));
    result
}

fn monitor_rule_body(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    let mon_all = t.request("monitors all");

    dsp!(t, "focusmonitor HEADLESS-2");
    named_window_rule(
        t,
        "monitorrule",
        &[("match", "class=monitor_kitty"), ("monitor", "HEADLESS-3")],
    )?;

    wins.spawn(t, "monitor_kitty")?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    let mon_src_id = text::attribute(&active(t), "monitor");
    require_contains!(t, mon_all, format!("HEADLESS-3 (ID {mon_src_id}"));
    check_contains!(t, t.request("activeworkspace"), "HEADLESS-3");

    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    reload_base(t)?;

    dsp!(t, "focusmonitor HEADLESS-2");
    named_window_rule(
        t,
        "monitorrule",
        &[
            ("match", "class=silent_kitty"),
            ("monitor", "HEADLESS-3 silent"),
        ],
    )?;

    wins.spawn(t, "silent_kitty")?;
    let silent_src_id = text::attribute(&clients(t), "monitor");
    require_contains!(t, mon_all, format!("HEADLESS-3 (ID {silent_src_id}"));
    check_contains!(t, t.request("activeworkspace"), "HEADLESS-2");
    Ok(())
}

/// Resets the mouse resize scenario: base configuration, a floating window of
/// 640x400 at the origin, the cursor in its corner.
fn mouse_resize_reset(t: &mut Test) -> TestResult {
    reload_base(t)?;
    dsp!(t, "resizewindowpixel exact 640 400,class:kitty");
    dsp!(t, "movewindowpixel exact 0 0,class:kitty");
    dsp!(t, "movecursor 640 400");
    check_contains!(t, clients(t), "size: 640,400");
    check_contains!(t, clients(t), "at: 0,0");
    Ok(())
}

/// Resizing with the mouse, free, with the aspect ratio kept by the bind, and
/// with the aspect ratio kept by a window rule but not by the bind.
fn mouse_resize(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    window_rule(t, &[("match", "class=kitty"), ("float", "true")])?;
    wins.spawn_args(t, "kitty", &["--size", "640x400"])?;
    let count = t.window_count();
    require_eq!(t, count, 1);
    dsp!(t, "focuswindow class:kitty");

    mouse_resize_reset(t)?;
    push(
        t,
        "binds",
        &[
            ("keys", "mouse:273"),
            ("dispatcher", "mouse"),
            ("arg", "resizewindow"),
            ("mouse", "true"),
        ],
    )?;
    let reply = t.probe("click 273 1");
    require_eq!(t, reply, "ok");

    // positions apply immediately, but interactive size updates take a moment
    for _ in 0..50 {
        dsp!(t, "movecursor 700 200");
        if clients(t).contains("size: 700,200") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let reply = t.probe("click 273 0");
    require_eq!(t, reply, "ok");
    check_contains!(t, clients(t), "size: 700,200");

    mouse_resize_reset(t)?;
    push(
        t,
        "binds",
        &[
            ("keys", "mouse:273"),
            ("dispatcher", "mouse"),
            ("arg", "resizewindow 1"),
            ("mouse", "true"),
        ],
    )?;
    let reply = t.probe("click 273 1");
    require_eq!(t, reply, "ok");
    dsp!(t, "movecursor 1280 100");
    let reply = t.probe("click 273 0");
    require_eq!(t, reply, "ok");
    check_contains!(t, clients(t), "size: 1280,800");

    mouse_resize_reset(t)?;
    window_rule(
        t,
        &[("match", "class=kitty"), ("keep_aspect_ratio", "true")],
    )?;
    push(
        t,
        "binds",
        &[
            ("keys", "mouse:273"),
            ("dispatcher", "mouse"),
            ("arg", "resizewindow 2"),
            ("mouse", "true"),
        ],
    )?;
    let reply = t.probe("click 273 1");
    require_eq!(t, reply, "ok");
    dsp!(t, "movecursor 700 200");
    let reply = t.probe("click 273 0");
    require_eq!(t, reply, "ok");
    check_contains!(t, clients(t), "size: 700,200");
    Ok(())
}

/// Which handler (the default one, or the layout) is responsible for the
/// fullscreen state of a window.
fn get_fullscreen_handler(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();

    // first a layout that has no handler of its own: dwindle
    cfg_set(t, "general:layout", "dwindle")?;

    // tiled
    wins.spawn(t, "cat")?;

    // fullscreen, check, unfullscreen
    dsp!(t, "fullscreen");
    check_eq!(
        t,
        text::attribute(&active(t), "fullscreenHandler"),
        "default"
    );
    dsp!(t, "fullscreen");

    // floating
    dsp!(t, "setfloating");

    dsp!(t, "fullscreen");
    check_eq!(
        t,
        text::attribute(&active(t), "fullscreenHandler"),
        "default"
    );
    dsp!(t, "fullscreen");

    // the scrolling layout handles fullscreen itself
    cfg_set(t, "general:layout", "scrolling")?;

    // the window is still floating; there is no layout handled floating
    // fullscreen
    dsp!(t, "fullscreen");
    check_eq!(
        t,
        text::attribute(&active(t), "fullscreenHandler"),
        "default"
    );
    dsp!(t, "fullscreen");

    // tile the window, and ask for the default handler explicitly
    dsp!(t, "settiled");

    dsp!(t, "fullscreen layout_aware=false");
    check_eq!(
        t,
        text::attribute(&active(t), "fullscreenHandler"),
        "default"
    );
    dsp!(t, "fullscreen layout_aware=false");

    // the layout's handler is obtained when it is allowed
    dsp!(t, "fullscreen");
    check_eq!(
        t,
        text::attribute(&active(t), "fullscreenHandler"),
        "scrolling"
    );
    dsp!(t, "fullscreen");
    Ok(())
}

/// The fields every step of the fullscreen hand-over checks on the active
/// window.
struct Expected<'a> {
    at: &'a str,
    size: &'a str,
    workspace: &'a str,
    /// The fullscreen state: 1 maximized, 2 fullscreen.
    fullscreen: &'a str,
    handler: &'a str,
    floating: bool,
}

/// Requires the active window to match the expected fields.
fn expect_active(t: &mut Test, label: &str, e: &Expected) -> TestResult {
    t.log(label);
    let reply = active(t);
    require_contains!(t, reply, format!("at: {}", e.at));
    require_contains!(t, reply, format!("size: {}", e.size));
    require_contains!(t, reply, format!("workspace: {}", e.workspace));
    require_contains!(t, reply, format!("fullscreen: {}", e.fullscreen));
    require_contains!(t, reply, format!("fullscreenClient: {}", e.fullscreen));
    require_contains!(t, reply, format!("fullscreenHandler: {}", e.handler));
    if e.floating {
        require_contains!(t, reply, "floating: 1");
    }
    Ok(())
}

const FS_AT: &str = "0,0";
const FS_SIZE: &str = "1920,1080";
const MAX_AT: &str = "2,2";
const MAX_SIZE: &str = "1916,1076";

/// Fullscreen windows sent to another workspace: a default handled window
/// stays default handled, a layout handled one is handled again by the target
/// workspace's layout when it has one.
fn send_fs_window_to_another_workspace(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();

    // five workspaces with their own layouts
    for (ws, layout) in [
        ("1", "dwindle"),
        ("2", "master"),
        ("3", "monocle"),
        ("4", "scrolling"),
        ("5", "scrolling"),
    ] {
        workspace_rule(t, &[("workspace", ws), ("layout", layout)])?;
    }

    // large outer gaps and a rule for a single fullscreen window catch a
    // maximized window that gets the wrong work area
    cfg_set(t, "general:gaps_out", "20")?;
    workspace_rule(t, &[("workspace", "f[1]"), ("gaps_out", "0")])?;

    dsp!(t, "workspace 1");

    wins.spawn(t, "traveller_1")?;

    // a tiled window with the default handled fullscreen state: fullscreen
    dsp!(t, "fullscreen fullscreen");

    let fs_default = |ws: &'static str| Expected {
        at: FS_AT,
        size: FS_SIZE,
        workspace: ws,
        fullscreen: "2",
        handler: "default",
        floating: false,
    };
    let max_default = |ws: &'static str| Expected {
        at: MAX_AT,
        size: MAX_SIZE,
        workspace: ws,
        fullscreen: "1",
        handler: "default",
        floating: false,
    };

    // dwindle
    expect_active(t, "fullscreen on 1 (dwindle)", &fs_default("1"))?;

    // master, without following
    dsp!(t, "movetoworkspacesilent 2");
    // go to that workspace afterwards: the fullscreen window is the focus
    dsp!(t, "workspace 2");
    expect_active(t, "fullscreen on 2 (master)", &fs_default("2"))?;

    // monocle
    dsp!(t, "movetoworkspace 3");
    expect_active(t, "fullscreen on 3 (monocle)", &fs_default("3"))?;

    // scrolling
    dsp!(t, "movetoworkspace 4");
    expect_active(t, "fullscreen on 4 (scrolling)", &fs_default("4"))?;

    // back to monocle
    dsp!(t, "movetoworkspace 3");
    expect_active(t, "fullscreen on 3 (monocle), again", &fs_default("3"))?;

    // scrolling, without following
    dsp!(t, "movetoworkspacesilent 4");
    dsp!(t, "workspace 4");
    expect_active(t, "fullscreen on 4 (scrolling), silent", &fs_default("4"))?;

    // a fresh window on workspace 1 for the maximized part
    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let ok = t.wait_until_windows(0);
    require_eq!(t, ok, true);

    dsp!(t, "workspace 1");
    wins.spawn(t, "traveller_2")?;

    dsp!(t, "fullscreen maximized");

    expect_active(t, "maximized on 1 (dwindle)", &max_default("1"))?;

    dsp!(t, "movetoworkspacesilent 2");
    dsp!(t, "workspace 2");
    expect_active(t, "maximized on 2 (master)", &max_default("2"))?;

    dsp!(t, "movetoworkspace 3");
    expect_active(t, "maximized on 3 (monocle)", &max_default("3"))?;

    dsp!(t, "movetoworkspace 4");
    expect_active(t, "maximized on 4 (scrolling)", &max_default("4"))?;

    dsp!(t, "movetoworkspace 3");
    expect_active(t, "maximized on 3 (monocle), again", &max_default("3"))?;

    dsp!(t, "movetoworkspacesilent 4");
    dsp!(t, "workspace 4");
    expect_active(t, "maximized on 4 (scrolling), silent", &max_default("4"))?;

    // a fresh window on workspace 1 for the layout handled part
    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let ok = t.wait_until_windows(0);
    require_eq!(t, ok, true);

    dsp!(t, "workspace 1");
    wins.spawn(t, "traveller_3")?;

    // layout handled fullscreen: moves between two scrolling workspaces, and
    // between scrolling and dwindle
    dsp!(t, "movetoworkspace 4");

    dsp!(t, "fullscreen fullscreen");

    let fs_scrolling = |ws: &'static str| Expected {
        at: FS_AT,
        size: FS_SIZE,
        workspace: ws,
        fullscreen: "2",
        handler: "scrolling",
        floating: false,
    };
    expect_active(t, "layout handled fullscreen on 4", &fs_scrolling("4"))?;

    // to another scrolling workspace: both have layout handlers, which is used
    dsp!(t, "movetoworkspace 5");
    expect_active(t, "layout handled fullscreen on 5", &fs_scrolling("5"))?;

    // dwindle has no layout handler: the default one is the only one left
    dsp!(t, "movetoworkspace 1");
    expect_active(
        t,
        "fullscreen on 1 (dwindle) from scrolling",
        &fs_default("1"),
    )?;

    // scrolling, without following: it did not come from a layout handler, so
    // it stays default handled
    dsp!(t, "movetoworkspacesilent 4");
    dsp!(t, "workspace 4");
    expect_active(
        t,
        "fullscreen on 4 (scrolling), from a default handler",
        &fs_default("4"),
    )?;

    // maximized
    dsp!(t, "fullscreen maximized");

    let max_scrolling = Expected {
        at: "7,2",
        size: "1906,1076",
        workspace: "4",
        fullscreen: "1",
        handler: "scrolling",
        floating: false,
    };
    expect_active(t, "maximized on 4 (scrolling)", &max_scrolling)?;

    dsp!(t, "movetoworkspace 5");
    expect_active(
        t,
        "maximized on 5 (scrolling)",
        &Expected {
            workspace: "5",
            ..max_scrolling
        },
    )?;

    dsp!(t, "movetoworkspace 1");
    expect_active(
        t,
        "maximized on 1 (dwindle) from scrolling",
        &max_default("1"),
    )?;

    dsp!(t, "movetoworkspacesilent 4");
    dsp!(t, "workspace 4");
    expect_active(
        t,
        "maximized on 4 (scrolling), from a default handler",
        &max_default("4"),
    )?;

    // the same with a floating window: no layout handles floating fullscreen,
    // so only the fullscreen and maximized values change between the moves
    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let ok = t.wait_until_windows(0);
    require_eq!(t, ok, true);

    dsp!(t, "workspace 1");
    wins.spawn(t, "traveller_float")?;
    dsp!(t, "setfloating class:traveller_float");

    dsp!(t, "fullscreen fullscreen");

    let float_fs = |ws: &'static str| Expected {
        floating: true,
        ..fs_default(ws)
    };
    let float_max = |ws: &'static str| Expected {
        floating: true,
        ..max_default(ws)
    };

    expect_active(t, "floating fullscreen on 1 (dwindle)", &float_fs("1"))?;

    // workspace 2 (master): still fullscreen, then maximized
    dsp!(t, "movetoworkspace 2");
    expect_active(t, "floating fullscreen on 2 (master)", &float_fs("2"))?;

    dsp!(t, "fullscreen maximized");
    expect_active(t, "floating maximized on 2 (master)", &float_max("2"))?;

    // workspace 3 (monocle): still maximized, then fullscreen
    dsp!(t, "movetoworkspace 3");
    expect_active(t, "floating maximized on 3 (monocle)", &float_max("3"))?;

    dsp!(t, "fullscreen fullscreen");
    expect_active(t, "floating fullscreen on 3 (monocle)", &float_fs("3"))?;

    // workspace 4 (scrolling): still fullscreen, then maximized
    dsp!(t, "movetoworkspace 4");
    expect_active(t, "floating fullscreen on 4 (scrolling)", &float_fs("4"))?;

    dsp!(t, "fullscreen maximized");
    expect_active(t, "floating maximized on 4 (scrolling)", &float_max("4"))?;

    // workspace 5 (scrolling), without following: still maximized, then fullscreen
    dsp!(t, "movetoworkspacesilent 5");
    dsp!(t, "workspace 5");
    expect_active(t, "floating maximized on 5 (scrolling)", &float_max("5"))?;

    dsp!(t, "fullscreen fullscreen");
    expect_active(t, "floating fullscreen on 5 (scrolling)", &float_fs("5"))?;

    // back to workspace 1 (dwindle), without following: still fullscreen
    dsp!(t, "movetoworkspacesilent 1");
    dsp!(t, "workspace 1");
    expect_active(
        t,
        "floating fullscreen on 1 (dwindle), again",
        &float_fs("1"),
    )?;
    Ok(())
}

/// Floating windows are forced on screen, for existing windows and for new
/// ones, according to `misc:float_force_onscreen` and
/// `misc:new_float_force_onscreen`.
fn floating_force_onscreen(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    // moving an existing floating window around
    t.log("testing force-onscreen for existing floating windows");
    wins.spawn(t, "a")?;
    dsp!(t, "setfloating");
    dsp!(t, "resizeactive exact 100 100");

    // no constraints
    cfg_set(t, "misc:float_force_onscreen", "0")?;
    dsp!(t, "moveactive exact -110 0");
    require_contains!(t, active(t), "at: -110,0");

    // partially on screen
    cfg_set(t, "misc:float_force_onscreen", "1")?;
    dsp!(t, "moveactive exact -110 0");
    require_contains!(t, active(t), "at: -50,0");

    // fully on screen
    cfg_set(t, "misc:float_force_onscreen", "2")?;
    dsp!(t, "moveactive exact -10 0");
    require_contains!(t, active(t), "at: 2,2");

    dsp!(t, "killactive");
    let ok = t.wait_until_windows(0);
    require_eq!(t, ok, true);

    // new floating windows opened off screen. These run with
    // float_force_onscreen = 2: that must not limit where new windows open.
    t.log("testing force-onscreen for new floating windows");

    let spawn_float = |t: &mut Test| -> TestResult {
        dsp!(
            t,
            "exec [float; size 100 100; move -110 0] hyperwm-test-window --class kitty"
        );
        let ok = t.wait_until_windows(1);
        require_eq!(t, ok, true);
        Ok(())
    };

    // no constraints
    cfg_set(t, "misc:new_float_force_onscreen", "0")?;
    spawn_float(t)?;
    require_contains!(t, active(t), "at: -110,0");
    dsp!(t, "killactive");
    let ok = t.wait_until_windows(0);
    require_eq!(t, ok, true);

    // partially on screen
    cfg_set(t, "misc:new_float_force_onscreen", "1")?;
    dsp!(
        t,
        "exec [float; size 100 100; move -110 0] hyperwm-test-window --class kitty"
    );
    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);
    require_contains!(t, active(t), "at: -50,0");
    dsp!(t, "killactive");
    let ok = t.wait_until_windows(0);
    require_eq!(t, ok, true);

    // fully on screen
    cfg_set(t, "misc:new_float_force_onscreen", "2")?;
    dsp!(
        t,
        "exec [float; size 100 100; move -10 0] hyperwm-test-window --class kitty"
    );
    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);
    // a window opened with rules does not know its border size yet, so it is
    // placed at the origin rather than at 2,2
    require_contains!(t, active(t), "at: 0,0");
    dsp!(t, "killactive");
    let ok = t.wait_until_windows(0);
    require_eq!(t, ok, true);
    Ok(())
}

/// When the pinned active window closes while a special workspace is shown,
/// the focus falls back to the special workspace.
fn special_workspace_pinned_window_unmap_fallback(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    t.log("testing special workspace focus fallback on unmap for pinned windows");

    let ok = t.kill_all_windows();
    require_eq!(t, ok, true);
    let count = t.window_count();
    require_eq!(t, count, 0);

    // a window in a workspace
    dsp!(t, "workspace 1");
    wins.spawn(t, "kitty_normal")?;

    // another window, made a pinned one
    wins.spawn(t, "kitty_pinned")?;
    dsp!(t, "setfloating class:kitty_pinned");
    dsp!(t, "pin enable,class:kitty_pinned");

    // the special workspace
    dsp!(t, "togglespecialworkspace fallback");

    // a window in the special workspace
    wins.spawn(t, "kitty_sp_normal")?;

    let ok = t.wait_until_windows(3);
    require_eq!(t, ok, true);

    // close the pinned window
    dsp!(t, "focuswindow class:kitty_pinned");
    dsp!(t, "closewindow active");
    let ok = t.wait_until_windows(2);
    require_eq!(t, ok, true);

    // the special workspace is still the active one
    check_contains!(t, active(t), "(special:fallback)");

    dsp!(t, "togglespecialworkspace fallback");
    let _ = t.kill_all_windows();
    Ok(())
}

/// Border colours from window rules: both colours, only the active one, only
/// the inactive one, both with their own gradient angles.
fn window_rule_border_colors(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    // global border colours to check against
    cfg_set(
        t,
        "general:col.active_border",
        "rgba(00ff00ff) rgba(ffffffff) 45deg",
    )?;
    cfg_set(
        t,
        "general:col.inactive_border",
        "rgba(ff0000ff) rgba(ffffffff) 45deg",
    )?;

    // both colours, without a gradient
    named_window_rule(
        t,
        "border-kitty",
        &[
            ("match", "class=border_color_kitty"),
            ("border_color", "rgba(ffff00ff) rgba(000000ff)"),
        ],
    )?;

    wins.spawn(t, "border_color_kitty")?;

    dsp!(t, "focuswindow class:border_color_kitty");

    check_contains!(
        t,
        t.request("getprop active active_border_color"),
        "ffffff00"
    );
    check_contains!(
        t,
        t.request("getprop active inactive_border_color"),
        "ff000000"
    );

    let _ = t.kill_all_windows();

    // only the active border
    named_window_rule(
        t,
        "active-border-kitty",
        &[
            ("match", "class=active_border_kitty;focus=true"),
            ("border_color", "rgba(ffff00ff) rgba(000000ff) 90deg"),
        ],
    )?;

    wins.spawn(t, "active_border_kitty")?;

    dsp!(t, "focuswindow class:active_border_kitty");

    check_all_contain!(
        t,
        t.request("getprop active active_border_color"),
        ["ffffff00", "ff000000", "90deg"]
    );

    // the inactive colour is the global one
    check_all_contain!(
        t,
        t.request("getprop active inactive_border_color"),
        ["ffff0000", "ffffffff", "45deg"]
    );

    let _ = t.kill_all_windows();

    // only the inactive border
    named_window_rule(
        t,
        "inactive-border-kitty",
        &[
            ("match", "class=inactive_border_kitty;focus=false"),
            ("border_color", "0deg rgba(ffff00ff) rgba(000000ff) 90deg"),
        ],
    )?;

    wins.spawn(t, "inactive_border_kitty")?;
    // a window to be focused instead, to check the inactive colours
    wins.spawn(t, "dummy_kitty")?;

    // the active colour is the global one
    dsp!(t, "focuswindow class:inactive_border_kitty");

    check_all_contain!(
        t,
        t.request("getprop active active_border_color"),
        ["ff00ff00", "ffffffff", "45deg"]
    );

    dsp!(t, "focuswindow class:dummy_kitty");

    check_all_contain!(
        t,
        t.request("getprop class:inactive_border_kitty inactive_border_color"),
        ["ffffff00", "ff000000", "90deg"]
    );

    let _ = t.kill_all_windows();

    // both colours
    named_window_rule(
        t,
        "border-color-kitty",
        &[
            ("match", "class=border_color_kitty"),
            (
                "border_color",
                "rgba(ffff00ff) rgba(000000ff) 90deg rgba(0000ffff) rgba(ff0000ff) 90deg",
            ),
        ],
    )?;

    wins.spawn(t, "border_color_kitty")?;

    dsp!(t, "focuswindow class:border_color_kitty");

    check_all_contain!(
        t,
        t.request("getprop active active_border_color"),
        ["ffffff00", "ff000000", "90deg"]
    );

    check_all_contain!(
        t,
        t.request("getprop active inactive_border_color"),
        ["ff0000ff", "ffff0000", "90deg"]
    );
    Ok(())
}

/// Border colours from window rules that match on focus, with the colours
/// written as one gradient each.
fn window_rule_border_colors_focus(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    // global border colours to check against
    cfg_set(
        t,
        "general:col.active_border",
        "rgba(00ff00ff) rgba(ffffffff) 45deg",
    )?;
    cfg_set(
        t,
        "general:col.inactive_border",
        "rgba(ff0000ff) rgba(ffffffff) 45deg",
    )?;

    // only the active border
    named_window_rule(
        t,
        "active-border-kitty",
        &[
            ("match", "class=active_border_kitty;focus=true"),
            ("border_color", "rgba(ff00ffff) rgba(000000ff) 90deg"),
        ],
    )?;

    wins.spawn(t, "active_border_kitty")?;

    dsp!(t, "focuswindow class:active_border_kitty");

    check_all_contain!(
        t,
        t.request("getprop active active_border_color"),
        ["ffff00ff", "ff000000", "90deg"]
    );

    // the inactive colour is the global one
    check_all_contain!(
        t,
        t.request("getprop active inactive_border_color"),
        ["ffff0000", "ffffffff", "45deg"]
    );

    let _ = t.kill_all_windows();

    // only the inactive border
    named_window_rule(
        t,
        "inactive-border-kitty",
        &[
            ("match", "class=inactive_border_kitty;focus=false"),
            ("border_color", "0deg rgba(ffff00ff) rgba(000000ff) 90deg"),
        ],
    )?;

    wins.spawn(t, "inactive_border_kitty")?;
    // a window to be focused instead, to check the inactive colours
    wins.spawn(t, "dummy_kitty")?;

    // the active colour is the global one
    dsp!(t, "focuswindow class:inactive_border_kitty");

    check_all_contain!(
        t,
        t.request("getprop active active_border_color"),
        ["ff00ff00", "ffffffff", "45deg"]
    );

    dsp!(t, "focuswindow class:dummy_kitty");

    check_all_contain!(
        t,
        t.request("getprop class:inactive_border_kitty inactive_border_color"),
        ["ffffff00", "ff000000", "90deg"]
    );

    let _ = t.kill_all_windows();
    Ok(())
}

/// A move expression that depends on the window's own size.
fn floating_move_expression(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    window_rule(
        t,
        &[
            ("match", "class=kitty_floatingmove"),
            ("float", "true"),
            ("size", "800 600"),
            ("move", "(monitor_w-window_w-10) (monitor_h-window_h-10)"),
        ],
    )?;

    wins.spawn(t, "kitty_floatingmove")?;

    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);

    // the expected position, from the geometry of the focused monitor
    let monitors = t.request_json("monitors");
    let focused = monitors
        .as_array()
        .and_then(|list| list.iter().find(|m| m["focused"] == true));
    require_eq!(t, focused.is_some(), true);
    let m = focused.cloned().unwrap_or_default();
    let x = m["x"].as_i64().unwrap_or(0);
    let y = m["y"].as_i64().unwrap_or(0);
    let width = m["width"].as_i64().unwrap_or(0);
    let height = m["height"].as_i64().unwrap_or(0);
    let expected_at = format!("{},{}", x + width - 800 - 10, y + height - 600 - 10);

    {
        let reply = active(t);
        check_contains!(t, reply, "floating: 1");
        check_contains!(t, reply, format!("size: {},{}", 800, 600));
        check_contains!(t, reply, format!("at: {expected_at}"));
    }

    let _ = t.kill_all_windows();
    Ok(())
}

/// A Lua subscriber of `window.update_state` that changes the window from
/// inside its handler: the change arrives as the next update, after the
/// handler returned, and the handler is not entered again while it runs
/// (the scripts get the event through `hyperctl eval`).
fn window_update_state_callback_mutation(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "acceptance_state_mutation")?;
    let clients_json = t.request_json("clients");
    let address = clients_json
        .as_array()
        .and_then(|all| {
            all.iter()
                .find(|w| w["class"].as_str() == Some("acceptance_state_mutation"))
        })
        .and_then(|w| w["address"].as_str())
        .unwrap_or_default()
        .to_string();
    require!(t, !address.is_empty(), "the window has an address");
    let eval = |t: &Test, code: &str| -> String {
        let reply = t.request(&format!("eval {code}"));
        t.log(format!("eval {code:?} -> {reply:?}"));
        reply
    };

    let setup = r#"sel = 'address:SELECTOR'
updates, order, mutated, change_result = {}, {}, false, nil
local w = hyperwm.get_window(sel)
assert(w and not w.floating and not w.pinned)
subs = {
  hyperwm.on('window.update_state', function(win, delta)
    table.insert(updates, tostring(delta.float) .. ':' .. tostring(delta.pin))
  end),
  hyperwm.on('window.update_state', function(win, delta)
    if 'address:' .. win.address ~= sel then return end
    table.insert(order, 'enter:' .. tostring(delta.float))
    if delta.float == true and not mutated then
      mutated = true
      change_result = hyperwm.dispatch(hyperwm.dsp.window.float{ action = 'disable', window = sel })
    end
    table.insert(order, 'leave:' .. tostring(delta.float))
  end),
}"#
    .replace("SELECTOR", &address);
    let setup_reply = eval(t, &setup);
    require_eq!(t, setup_reply.as_str(), "ok");
    let before = eval(t, "return table.concat(updates, ',')");
    check_eq!(t, before.as_str(), "");

    let dispatched = eval(
        t,
        "return hyperwm.dispatch(hyperwm.dsp.window.float{ action = 'enable', window = sel })",
    );
    check_eq!(t, dispatched.as_str(), "true");
    let mut updates = String::new();
    for _ in 0..50 {
        updates = eval(t, "return table.concat(updates, ',')");
        if updates == "true:nil,false:nil" {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let change_result = eval(t, "return change_result");
    let order = eval(t, "return table.concat(order, ',')");
    let lua_floating = eval(t, "return hyperwm.get_window(sel).floating");
    // the subscriptions made through eval would outlive the test otherwise
    eval(t, "for _, s in ipairs(subs) do s:remove() end");

    // the reversion is compared with the `true` the first update delivered
    check_eq!(t, updates.as_str(), "true:nil,false:nil");
    check_eq!(t, change_result.as_str(), "true");
    // the handler was not entered again while it ran
    check_eq!(
        t,
        order.as_str(),
        "enter:true,leave:true,enter:false,leave:false"
    );
    check_eq!(t, lua_floating.as_str(), "false");
    let reply = clients(t);
    let block = client_block(&reply, "acceptance_state_mutation").unwrap_or_default();
    let floating = text::attribute(&block, "floating");
    check_eq!(t, floating.as_str(), "0");
    Ok(())
}

/// The state toggles of the window state notification scenario, checked
/// through the request socket: a window is targeted independently of focus,
/// float and pin change one by one, setting an existing value changes nothing,
/// tiling a pinned window clears both, and a change that is reverted leaves the
/// window as it was. The notification deltas themselves are not observable
/// outside the compositor, so only the resulting states are compared.
fn window_update_state_deltas(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "acceptance_window_state")?;
    wins.spawn(t, "acceptance_window_state_other")?;
    // the other window is focused, the first one is the target
    check_contains!(t, active(t), "class: acceptance_window_state_other");

    let state = |t: &Test, class: &str| -> (String, String) {
        let reply = clients(t);
        let block = client_block(&reply, class).unwrap_or_default();
        (
            text::attribute(&block, "floating"),
            text::attribute(&block, "pinned"),
        )
    };
    let target = "class:^acceptance_window_state$";
    let class = "acceptance_window_state";
    let other = "acceptance_window_state_other";

    let (f, p) = state(t, class);
    t.log(format!(
        "initial state of the target: floating {f}, pinned {p}"
    ));
    check_eq!(t, f.as_str(), "0");
    check_eq!(t, p.as_str(), "0");

    // another window's state change does not touch the target
    dsp!(t, "setfloating class:^acceptance_window_state_other$");
    check_eq!(t, state(t, class), ("0".to_string(), "0".to_string()));
    let (other_floating, _) = state(t, other);
    check_eq!(t, other_floating.as_str(), "1");

    // the target is toggled while the other window keeps the focus
    dsp!(t, "togglefloating {target}");
    check_eq!(t, state(t, class), ("1".to_string(), "0".to_string()));
    check_contains!(t, active(t), "class: acceptance_window_state_other");

    dsp!(t, "pin enable,{target}");
    check_eq!(t, state(t, class), ("1".to_string(), "1".to_string()));
    dsp!(t, "pin disable,{target}");
    check_eq!(t, state(t, class), ("1".to_string(), "0".to_string()));

    // setting values that already hold changes nothing
    dsp!(t, "setfloating {target}");
    dsp!(t, "pin disable,{target}");
    check_eq!(t, state(t, class), ("1".to_string(), "0".to_string()));

    // tiling a pinned window clears both
    dsp!(t, "pin enable,{target}");
    check_eq!(t, state(t, class), ("1".to_string(), "1".to_string()));
    dsp!(t, "togglefloating {target}");
    check_eq!(t, state(t, class), ("0".to_string(), "0".to_string()));

    // a pin that is set and cleared again leaves the state as it was
    dsp!(t, "togglefloating {target}");
    check_eq!(t, state(t, class), ("1".to_string(), "0".to_string()));
    dsp!(t, "pin enable,{target}");
    dsp!(t, "pin disable,{target}");
    check_eq!(t, state(t, class), ("1".to_string(), "0".to_string()));

    // a float change that is reverted leaves the state as it was
    dsp!(t, "togglefloating {target}");
    dsp!(t, "togglefloating {target}");
    dsp!(t, "pin enable,{target}");
    dsp!(t, "pin disable,{target}");
    check_eq!(t, state(t, class), ("1".to_string(), "0".to_string()));

    // a final pin change is kept while the other window changes too
    dsp!(t, "togglefloating {target}");
    dsp!(t, "togglefloating {target}");
    dsp!(t, "pin enable,{target}");
    dsp!(t, "togglefloating class:^acceptance_window_state_other$");
    check_eq!(t, state(t, class), ("1".to_string(), "1".to_string()));
    Ok(())
}

/// A window that opens fullscreen through an exec rule becomes the active
/// window, receives the pointer events the harness injects, and hands the focus
/// back to the previous window once it exits.
fn new_fullscreen_window_receives_cursor_focus(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kittyA")?;
    let reply = active(t);
    require_contains!(t, reply, "class: kittyA\n");
    require_contains!(t, reply, "fullscreen: 0\n");

    dsp!(t, "exec [fullscreen] hyperwm-test-window --class kittyB");
    let ok = t.wait_until_windows(2);
    require_eq!(t, ok, true);
    let ok = wait_for_active_window(t, "kittyB", '2');
    t.log(format!("active window: {}", active(t)));
    require_eq!(t, ok, true);

    // the window was started by the compositor, so it is checked through the
    // focus state rather than through its event lines
    let reply = t.probe("click 272 1");
    require_eq!(t, reply, "ok");
    let reply = t.probe("click 272 0");
    require_eq!(t, reply, "ok");
    let reply = t.probe("check_pointer_focus_window kittyB");
    check_eq!(t, reply, "ok");
    let reply = t.probe("check_keyboard_focus_window kittyB");
    check_eq!(t, reply, "ok");

    // the fullscreen window ends; the previous window is active again
    dsp!(t, "closewindow class:kittyB");
    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);
    let ok = wait_for_active_window(t, "kittyA", '0');
    check_eq!(t, ok, true);
    Ok(())
}

/// A window made fullscreen while the pointer rests over another window
/// receives the injected button events, and the other window is active again
/// after it closes.
fn window_goes_fullscreen_and_receives_cursor_focus(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kittyA")?;
    wins.spawn(t, "kittyB")?;
    // focus A and warp the cursor to it
    dsp!(t, "focuswindow class:kittyA");
    require_contains!(t, active(t), "class: kittyA");
    // make B fullscreen
    dsp!(t, "fullscreen fullscreen set,class:kittyB");

    let ok = wait_for_active_window(t, "kittyB", '2');
    let reply = active(t);
    t.log(format!(
        "active window after the fullscreen request: {reply}"
    ));
    require_eq!(t, ok, true);

    // B is active, so the button reaches B
    let reply = t.probe("click 272 1");
    require_eq!(t, reply, "ok");
    let reply = t.probe("click 272 0");
    require_eq!(t, reply, "ok");
    let line = wins
        .get_mut(1)
        .wait_line("button 272 pressed", Duration::from_secs(5));
    t.log(format!("button line of B: {line:?}"));
    check!(
        t,
        line.is_some(),
        "the fullscreen window received the button"
    );

    let a_lines: Vec<String> = wins
        .get_mut(0)
        .lines_so_far()
        .into_iter()
        .filter(|l| l.starts_with("button"))
        .collect();
    check!(
        t,
        a_lines.is_empty(),
        "the window under the fullscreen one received no button: {a_lines:?}"
    );

    dsp!(t, "closewindow class:kittyB");
    let ok = t.wait_until_windows(1);
    require_eq!(t, ok, true);
    let ok = wait_for_active_window(t, "kittyA", '0');
    check_eq!(t, ok, true);
    Ok(())
}

/// A window that is made fullscreen by a dispatcher becomes the active window
/// with fullscreen state 2.
fn window_that_goes_fullscreen_becomes_active(t: &mut Test) -> TestResult {
    let mut wins = Wins::new();
    wins.spawn(t, "kittyA")?;
    wins.spawn(t, "kittyB")?;

    let reply = active(t);
    require_contains!(t, reply, "class: kittyB\n");
    check_contains!(t, reply, "fullscreen: 0\n");

    // A goes fullscreen
    dsp!(t, "fullscreen fullscreen set,class:kittyA");

    // it is the active window now
    let ok = wait_for_active_window(t, "kittyA", '2');
    t.log(format!(
        "active window after the fullscreen request: {}\nclients: {}\nkeyboard focus none: {}",
        active(t),
        clients(t),
        t.probe("check_keyboard_focus_none")
    ));
    check_eq!(t, ok, true);
    Ok(())
}
