// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Layer surfaces and focus: rule effects on layers, pointer and keyboard
//! focus around layer surfaces, windows whose pointer is confined by a window
//! rule, and layer visibility above fullscreen windows.

use std::time::Duration;

use hyperwm_acceptance::{
    Need, Suite, Test, TestCase, TestResult, check, check_contains, require, require_contains,
    require_eq, require_not_contains, subtest,
};

use crate::support::{
    Keep, attr, create_output, cursor_pos, dsp, monitor_json, monitor_rule, probe, push_entry,
    remove_output, set_options, wait_layer_focus, wait_probes, wait_window_focus, window_block,
    window_geometry, window_monitor_name,
};

/// The options of a bar-like layer surface: anchored to the top edge, 48
/// pixels high, reserving its height, never taking the keyboard.
fn bar_args(layer: &'static str) -> [&'static str; 10] {
    [
        "--layer",
        layer,
        "--anchor",
        "top,left,right",
        "--size",
        "0x48",
        "--exclusive-zone",
        "48",
        "--keyboard",
        "none",
    ]
}

/// The options of a floating, centered overlay surface that takes the
/// keyboard exclusively, on the given output.
fn centered_exclusive_args(output: &str) -> Vec<String> {
    [
        "--layer",
        "overlay",
        "--anchor",
        "",
        "--size",
        "400x300",
        "--exclusive-zone",
        "0",
        "--keyboard",
        "exclusive",
        "--output",
        output,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// The line of a `layers` reply that describes the layer with a namespace.
fn layer_line(layers: &str, namespace: &str) -> String {
    let Some(pos) = layers.find(&format!("namespace: {namespace}")) else {
        return String::new();
    };
    let start = layers[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = layers[pos..]
        .find('\n')
        .map(|i| pos + i)
        .unwrap_or(layers.len());
    layers[start..end].to_string()
}

/// The suite of the layer surface tests.
pub fn suite() -> Suite {
    Suite {
        name: "layer",
        options: Default::default,
        tests: vec![
            TestCase::new("layer_rule_extra_effect", layer_rule_extra_effect).needs(Need::Probe),
            TestCase::new(
                "layer_pointer_focus_preserved_on_keyboard_refocus",
                layer_pointer_focus_preserved_on_keyboard_refocus,
            )
            .needs(Need::Probe),
            TestCase::new(
                "exclusive_layer_takes_pointer_focus_from_rule_confined_window",
                exclusive_layer_takes_pointer_focus_from_rule_confined_window,
            )
            .needs(Need::Probe),
            TestCase::new(
                "rule_confined_window_focus_restored_after_empty_workspace",
                rule_confined_window_focus_restored_after_empty_workspace,
            )
            .needs(Need::Probe),
            TestCase::new(
                "rule_confined_window_focus_restored_after_special_workspace",
                rule_confined_window_focus_restored_after_special_workspace,
            )
            .needs(Need::Probe),
            TestCase::new(
                "rule_confined_window_focus_restored_after_cross_monitor_exclusive_layer",
                rule_confined_window_focus_restored_after_cross_monitor_exclusive_layer,
            )
            .needs(Need::Probe),
            TestCase::new(
                "rule_confinement_allows_explicit_and_new_window_focus_without_warps",
                rule_confinement_allows_explicit_and_new_window_focus_without_warps,
            )
            .needs(Need::Probe),
            TestCase::new(
                "rule_confinement_runtime_toggle",
                rule_confinement_runtime_toggle,
            )
            .needs(Need::Probe),
            TestCase::new(
                "layer_visibility_on_fullscreen",
                layer_visibility_on_fullscreen,
            )
            .timeout(Duration::from_secs(180)),
            TestCase::new(
                "window_refocus_restores_keyboard_focus_after_surface_focus_cleared",
                window_refocus_restores_keyboard_focus_after_surface_focus_cleared,
            )
            .needs(Need::Probe),
        ],
    }
}

/// A layer rule effect registered by the probe reaches the layers whose
/// namespace the rule matches, and only those.
fn layer_rule_extra_effect(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    keep.layer(t, "rule-layer", &[])?;

    // The probe registers the effect name used in the rule below. A probe that
    // has no way to add a rule effect answers `not supported: <reason>`.
    let added = t.probe("add_layer_rule");
    require!(
        t,
        added == "ok",
        "the probe registers the layer rule effect: {added}"
    );
    let reloaded = t.request("reload");
    require_eq!(t, reloaded, "ok".to_string());

    // An effect that only exists at run time is one of the layer rule
    // list's open fields: the entry carries it like any other field.
    push_entry(
        t,
        "layer-rules",
        &[("match", "namespace=rule-layer"), ("plugin_rule", "effect")],
    )?;

    keep.layer(t, "rule-layer", &[])?;
    keep.layer(t, "norule-layer", &[])?;

    let three = t.wait_until_layers(3);
    require!(t, three, "three layer surfaces are mapped");

    probe(t, "check_layer_rule")
}

/// The pointer stays on a layer surface that does not take the keyboard while
/// the keyboard focus moves between windows.
fn layer_pointer_focus_preserved_on_keyboard_refocus(t: &mut Test) -> TestResult {
    const NAMESPACE: &str = "pointer-focus-layer";
    let mut keep = Keep::new();

    set_options(t, &[("input:follow_mouse", "0")])?;

    dsp(t, "workspace 1")?;
    keep.window(t, "pointer_focus_ws1")?;

    dsp(t, "workspace 2")?;
    keep.window(t, "pointer_focus_ws2")?;

    dsp(t, "workspace 1")?;
    dsp(t, "focuswindow class:pointer_focus_ws1")?;

    keep.layer(t, NAMESPACE, &bar_args("top"))?;
    let one = t.wait_until_layers(1);
    require!(t, one, "the layer surface is mapped");

    probe(t, &format!("set_pointer_focus_layer {NAMESPACE}"))?;
    probe(t, &format!("check_pointer_focus_layer {NAMESPACE}"))?;
    probe(t, "check_keyboard_focus_window pointer_focus_ws1")?;

    dsp(t, "workspace 2")?;
    let active = t.request("activewindow");
    require_contains!(t, active, "class: pointer_focus_ws2\n");
    probe(t, &format!("check_pointer_focus_layer {NAMESPACE}"))?;
    probe(t, "check_keyboard_focus_window pointer_focus_ws2")
}

/// An exclusive layer surface takes the pointer from a window whose pointer
/// is confined by a rule, and gives it back when it goes away.
fn exclusive_layer_takes_pointer_focus_from_rule_confined_window(t: &mut Test) -> TestResult {
    const WINDOW_CLASS: &str = "layer_confined_window";
    const NAMESPACE: &str = "exclusive-confined-layer";
    let mut keep = Keep::new();

    set_options(t, &[("input:follow_mouse", "0")])?;
    dsp(t, "workspace 1")?;
    push_entry(
        t,
        "window-rules",
        &[
            ("match", &format!("class=^{WINDOW_CLASS}$")),
            ("confine_pointer", "true"),
        ],
    )?;

    keep.window(t, WINDOW_CLASS)?;
    dsp(t, &format!("focuswindow class:{WINDOW_CLASS}"))?;
    dsp(t, "movecursor 960 540")?;

    let window_pointer = format!("check_pointer_focus_window {WINDOW_CLASS}");
    let window_keyboard = format!("check_keyboard_focus_window {WINDOW_CLASS}");
    probe(t, &window_pointer)?;
    probe(t, &window_keyboard)?;

    // The layer is placed on the window's own output.
    let output = window_monitor_name(t, WINDOW_CLASS);
    require!(t, output.is_some(), "the monitor of the window is known");
    let output = output.unwrap_or_default();
    let args = centered_exclusive_args(&output);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    keep.layer(t, NAMESPACE, &args)?;
    let one = t.wait_until_layers(1);
    require!(t, one, "the layer surface is mapped");

    // Registration can precede mapping. Wait without moving the cursor or
    // explicitly setting pointer focus.
    let layer_pointer = wait_probes(t, &[format!("check_pointer_focus_layer {NAMESPACE}")]);
    require_eq!(t, layer_pointer, "ok".to_string());
    probe(t, &format!("check_keyboard_focus_layer {NAMESPACE}"))?;

    let killed = t.kill_all_layers();
    require_eq!(t, killed, true);
    probe(t, &window_pointer)?;
    probe(t, &window_keyboard)
}

/// A rule-confined floating window: the cursor cannot leave it by a move, and
/// both focus kinds stay on the window.
///
/// The fixture is centered on (960, 540); the attempted motion stays on the
/// monitor but leaves the window.
fn confinement_clamps_motion(t: &mut Test, class: &str) -> TestResult {
    let settled = t.wait_for(Duration::from_secs(5), || {
        let Some(block) = window_block(&t.request("clients"), class) else {
            return false;
        };
        attr(&block, "floating") == "1"
            && window_geometry(t, class) == Some(((660, 340), (600, 400)))
    });
    require!(
        t,
        settled,
        "window {class} floats at 660,340 with size 600,400"
    );
    let focus = wait_window_focus(t, class);
    require_eq!(t, focus, "ok".to_string());

    dsp(t, "movecursor 1400 540")?;
    let pos = cursor_pos(t);
    // The cursor stops at the right edge of the window, on the pixel column
    // right before it.
    let clamped =
        matches!(pos, Some((x, y)) if (660 + 600 - 1..660 + 600).contains(&x) && y == 540);
    require!(
        t,
        clamped,
        "the cursor stays at the right edge of the confining window: {pos:?}"
    );
    let focus = wait_window_focus(t, class);
    require_eq!(t, focus, "ok".to_string());

    // Reset only during setup, never after the focus transition under test.
    dsp(t, "movecursor 960 540")
}

/// Floating, centered window rule with confinement.
fn confined_game_rule(t: &mut Test, class: &str) -> TestResult {
    push_entry(
        t,
        "window-rules",
        &[
            ("match", &format!("class=^{class}$")),
            ("float", "true"),
            ("size", "600 400"),
            ("move", "660 340"),
            ("confine_pointer", "true"),
        ],
    )
}

/// The focus of a confined window comes back after an empty workspace was
/// shown.
fn rule_confined_window_focus_restored_after_empty_workspace(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    set_options(t, &[("input:follow_mouse", "1")])?;
    dsp(t, "workspace 1")?;
    confined_game_rule(t, "confined_empty_game")?;
    keep.window(t, "confined_empty_game")?;
    dsp(t, "movecursor 960 540")?;
    require_confinement(t, "confined_empty_game")?;

    dsp(t, "workspace name:confined_empty")?;
    let workspace = t.request("activeworkspace");
    require_contains!(t, workspace, "(confined_empty)");
    let none = wait_probes(
        t,
        &[
            "check_keyboard_focus_none".to_string(),
            "check_pointer_focus_none".to_string(),
        ],
    );
    require_eq!(t, none, "ok".to_string());

    dsp(t, "workspace 1")?;
    let focus = wait_window_focus(t, "confined_empty_game");
    require_eq!(t, focus, "ok".to_string());
    Ok(())
}

/// Runs the motion clamping checks as a subtest.
fn require_confinement(t: &mut Test, class: &str) -> TestResult {
    subtest!(t, "rule_confinement_clamps_motion", {
        confinement_clamps_motion(t, class)
    });
    Ok(())
}

/// The focus of a confined window comes back after a special workspace was
/// shown and hidden.
fn rule_confined_window_focus_restored_after_special_workspace(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    set_options(t, &[("input:follow_mouse", "1")])?;
    dsp(t, "workspace 1")?;
    // Populate the special workspace before constraining the game, then reopen
    // it while constrained.
    dsp(t, "togglespecialworkspace confined_special")?;
    keep.window(t, "confined_special_client")?;
    let active = t.request("activewindow");
    require_contains!(t, active, "(special:confined_special)");
    dsp(t, "togglespecialworkspace confined_special")?;
    confined_game_rule(t, "confined_special_game")?;
    keep.window(t, "confined_special_game")?;
    dsp(t, "movecursor 960 540")?;
    require_confinement(t, "confined_special_game")?;

    dsp(t, "togglespecialworkspace confined_special")?;
    let focus = wait_window_focus(t, "confined_special_client");
    require_eq!(t, focus, "ok".to_string());
    dsp(t, "togglespecialworkspace confined_special")?;
    let focus = wait_window_focus(t, "confined_special_game");
    require_eq!(t, focus, "ok".to_string());
    Ok(())
}

/// The focus of a confined window on one output comes back when an exclusive
/// layer surface on another output is dismissed.
fn rule_confined_window_focus_restored_after_cross_monitor_exclusive_layer(
    t: &mut Test,
) -> TestResult {
    const OUTPUT: &str = "TESTOUT-CONFINED-LAYER";
    let before = t.request("monitors all");
    require_not_contains!(t, before, OUTPUT);

    let mut keep = Keep::new();
    let result = cross_monitor_body(t, &mut keep, OUTPUT);
    keep.clear();
    let _ = t.kill_all_layers();
    let _ = t.kill_all_windows();
    remove_output(t, OUTPUT);
    result
}

fn cross_monitor_body(t: &mut Test, keep: &mut Keep, output: &str) -> TestResult {
    const NAMESPACE: &str = "cross-monitor-confined-layer";

    set_options(
        t,
        &[("input:follow_mouse", "1"), ("cursor:no_warps", "false")],
    )?;
    monitor_rule(
        t,
        "HEADLESS-2",
        &[
            ("mode", "1920x1080@60"),
            ("position", "0x0"),
            ("scale", "1"),
        ],
    )?;
    monitor_rule(
        t,
        output,
        &[
            ("disabled", "false"),
            ("mode", "1920x1080@60"),
            ("position", "1920x0"),
            ("scale", "1"),
        ],
    )?;
    create_output(t, output)?;
    let placed = t.wait_for(Duration::from_secs(5), || {
        monitor_json(t, output)
            .is_some_and(|m| m["disabled"] == false && m["x"] == 1920 && m["width"] == 1920)
    });
    require!(t, placed, "output {output} is enabled at x=1920");

    dsp(t, "focusmonitor HEADLESS-2")?;
    dsp(t, "workspace name:confined_layer_game")?;
    push_entry(
        t,
        "window-rules",
        &[
            ("match", "class=^confined_layer_game$"),
            ("confine_pointer", "true"),
        ],
    )?;
    keep.window(t, "confined_layer_game")?;
    dsp(t, "movecursor 960 540")?;
    let focus = wait_window_focus(t, "confined_layer_game");
    require_eq!(t, focus, "ok".to_string());

    dsp(t, &format!("focusmonitor {output}"))?;
    let args = centered_exclusive_args(output);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    keep.layer(t, NAMESPACE, &args)?;
    let one = t.wait_until_layers(1);
    require!(t, one, "the layer surface is mapped");
    let focus = wait_layer_focus(t, NAMESPACE);
    require_eq!(t, focus, "ok".to_string());

    // Return while the layer still owns the keyboard. Dismissal must restore
    // both seat surfaces by itself.
    dsp(t, "focusmonitor HEADLESS-2")?;
    let focused = monitor_json(t, "HEADLESS-2").is_some_and(|m| m["focused"] == true);
    require!(t, focused, "HEADLESS-2 is the focused monitor");
    probe(t, &format!("check_keyboard_focus_layer {NAMESPACE}"))?;
    let killed = t.kill_all_layers();
    require_eq!(t, killed, true);
    let focus = wait_window_focus(t, "confined_layer_game");
    require_eq!(t, focus, "ok".to_string());
    Ok(())
}

/// With a confinement rule on one window, explicit focus changes and new
/// windows still take keyboard focus and the cursor does not warp.
fn rule_confinement_allows_explicit_and_new_window_focus_without_warps(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    set_options(
        t,
        &[("input:follow_mouse", "1"), ("cursor:no_warps", "true")],
    )?;
    dsp(t, "workspace 1")?;
    confined_game_rule(t, "confined_focus_a")?;
    push_entry(
        t,
        "window-rules",
        &[
            ("match", "class=^confined_focus_(existing|new)$"),
            ("float", "true"),
            ("size", "300 200"),
            ("move", "100 100"),
        ],
    )?;
    keep.window(t, "confined_focus_existing")?;
    keep.window(t, "confined_focus_a")?;

    for target in ["confined_focus_existing", "confined_focus_new"] {
        dsp(t, "focuswindow class:confined_focus_a")?;
        dsp(t, "movecursor 960 540")?;
        require_confinement(t, "confined_focus_a")?;

        if target == "confined_focus_existing" {
            dsp(t, &format!("focuswindow class:{target}"))?;
        } else {
            keep.window(t, target)?;
        }

        // Rule-only confinement must allow keyboard focus to leave A, even
        // though the cursor stays over A.
        let check = format!("check_keyboard_focus_window {target}");
        let mut last = String::new();
        let settled = t.wait_for(Duration::from_secs(5), || {
            last = t.probe(&check);
            last == "ok" && cursor_pos(t) == Some((960, 540))
        });
        require!(
            t,
            settled,
            "keyboard focus reaches {target} with the cursor unmoved: {last}"
        );
        std::thread::sleep(Duration::from_millis(250));
        probe(t, &check)?;
        let pos = cursor_pos(t);
        require_eq!(t, pos, Some((960, 540)));
    }
    Ok(())
}

/// A confinement rule can be switched on and off while its window is mapped.
fn rule_confinement_runtime_toggle(t: &mut Test) -> TestResult {
    let mut keep = Keep::new();

    set_options(t, &[("input:follow_mouse", "1")])?;
    dsp(t, "workspace 1")?;
    push_entry(
        t,
        "window-rules",
        &[
            ("match", "class=^confined_runtime$"),
            ("float", "true"),
            ("size", "600 400"),
            ("move", "660 340"),
        ],
    )?;
    push_entry(
        t,
        "window-rules",
        &[
            ("name", "runtime-confinement"),
            ("match", "class=^confined_runtime$"),
            ("confine_pointer", "false"),
        ],
    )?;
    keep.window(t, "confined_runtime")?;

    for enabled in [false, true, false, true] {
        // Establish the shared keyboard/pointer domain before changing the
        // rule on this mapped window.
        dsp(t, "movecursor 960 540")?;
        let focus = wait_window_focus(t, "confined_runtime");
        require_eq!(t, focus, "ok".to_string());
        push_entry(
            t,
            "window-rules",
            &[
                ("name", "runtime-confinement"),
                ("confine_pointer", if enabled { "true" } else { "false" }),
            ],
        )?;
        if enabled {
            require_confinement(t, "confined_runtime")?;
        } else {
            dsp(t, "movecursor 1400 540")?;
            let reply = t.request("cursorpos");
            require_eq!(t, reply, "1400, 540".to_string());
        }
    }
    Ok(())
}

/// Kills every layer and window and waits until none is left.
fn massacre(t: &mut Test, keep: &mut Keep) -> TestResult {
    keep.clear();
    let _ = t.kill_all_layers();
    t.wait_until_layers(0);
    let _ = t.kill_all_windows();
    t.wait_until_windows(0);
    Ok(())
}

/// Whether the layer surface is still shown (alpha 1) according to `layers`.
fn layer_shown(t: &Test, namespace: &str, shown: bool) -> (bool, String) {
    let line = layer_line(&t.request("layers"), namespace);
    let wanted = if shown { "a: 1" } else { "a: 0" };
    (line.contains(wanted), line)
}

/// Layer surfaces above and below fullscreen and maximized windows.
fn layer_visibility_on_fullscreen(t: &mut Test) -> TestResult {
    const NAMESPACE: &str = "bar-like-layer";
    let mut keep = Keep::new();

    // Checks the layer's visibility and the focused window's fullscreen mode.
    fn expect(t: &mut Test, layer_visible: bool, fullscreen: char) -> TestResult {
        let (ok, line) = layer_shown(t, NAMESPACE, layer_visible);
        check!(t, ok, "layer visibility is {layer_visible}: {line}");
        let active = t.request("activewindow");
        let wanted = format!("fullscreen: {fullscreen}");
        check_contains!(t, active, wanted);
        Ok(())
    }

    fn layer_and_wait(t: &mut Test, keep: &mut Keep, layer: &'static str) -> TestResult {
        keep.layer(t, NAMESPACE, &bar_args(layer))?;
        let one = t.wait_until_layers(1);
        require!(t, one, "the layer surface is mapped");
        Ok(())
    }

    // The default handling of fullscreen: a top layer created before the
    // fullscreen window.
    layer_and_wait(t, &mut keep, "top")?;
    keep.window(t, "cat")?;
    expect(t, true, '0')?;

    dsp(t, "fullscreen maximized set,class:cat")?;
    expect(t, true, '1')?;
    dsp(t, "fullscreen maximized unset,class:cat")?;
    expect(t, true, '0')?;
    dsp(t, "fullscreen fullscreen set,class:cat")?;
    expect(t, false, '2')?;
    dsp(t, "fullscreen fullscreen unset,class:cat")?;
    expect(t, true, '0')?;

    // A top layer created after the fullscreen window, with
    // allow_new_top_layers_over_existing_fullscreen = true.
    massacre(t, &mut keep)?;
    set_options(
        t,
        &[(
            "layers:allow_new_top_layers_over_existing_fullscreen",
            "true",
        )],
    )?;
    keep.window(t, "cat")?;
    dsp(t, "fullscreen maximized set,class:cat")?;
    layer_and_wait(t, &mut keep, "top")?;
    expect(t, true, '1')?;
    dsp(t, "fullscreen maximized unset,class:cat")?;
    expect(t, true, '0')?;

    massacre(t, &mut keep)?;
    keep.window(t, "cat")?;
    dsp(t, "fullscreen fullscreen set,class:cat")?;
    layer_and_wait(t, &mut keep, "top")?;
    expect(t, true, '2')?;
    dsp(t, "fullscreen fullscreen unset,class:cat")?;
    expect(t, true, '0')?;

    // allow_new_top_layers_over_existing_fullscreen = false.
    massacre(t, &mut keep)?;
    set_options(
        t,
        &[(
            "layers:allow_new_top_layers_over_existing_fullscreen",
            "false",
        )],
    )?;
    keep.window(t, "cat")?;
    dsp(t, "fullscreen maximized set,class:cat")?;
    layer_and_wait(t, &mut keep, "top")?;
    expect(t, true, '1')?;
    dsp(t, "fullscreen maximized unset,class:cat")?;
    expect(t, true, '0')?;

    massacre(t, &mut keep)?;
    keep.window(t, "cat")?;
    dsp(t, "fullscreen fullscreen set,class:cat")?;
    layer_and_wait(t, &mut keep, "top")?;
    expect(t, false, '2')?;
    dsp(t, "fullscreen fullscreen unset,class:cat")?;
    expect(t, true, '0')?;

    // An overlay layer is always on top, created before or after the
    // fullscreen window. The option above only concerns the top layer.
    massacre(t, &mut keep)?;
    layer_and_wait(t, &mut keep, "overlay")?;
    keep.window(t, "cat")?;
    expect(t, true, '0')?;
    dsp(t, "fullscreen maximized set,class:cat")?;
    expect(t, true, '1')?;
    dsp(t, "fullscreen maximized unset,class:cat")?;
    expect(t, true, '0')?;
    dsp(t, "fullscreen fullscreen set,class:cat")?;
    expect(t, true, '2')?;
    dsp(t, "fullscreen fullscreen unset,class:cat")?;
    expect(t, true, '0')?;

    massacre(t, &mut keep)?;
    keep.window(t, "cat")?;
    dsp(t, "fullscreen maximized set,class:cat")?;
    layer_and_wait(t, &mut keep, "overlay")?;
    expect(t, true, '1')?;
    dsp(t, "fullscreen maximized unset,class:cat")?;
    expect(t, true, '0')?;

    massacre(t, &mut keep)?;
    keep.window(t, "cat")?;
    dsp(t, "fullscreen fullscreen set,class:cat")?;
    layer_and_wait(t, &mut keep, "overlay")?;
    expect(t, true, '2')?;
    dsp(t, "fullscreen fullscreen unset,class:cat")?;
    expect(t, true, '0')?;

    Ok(())
}

/// A refocus restores keyboard focus after the seat's surface focus was
/// cleared behind the compositor's back.
fn window_refocus_restores_keyboard_focus_after_surface_focus_cleared(t: &mut Test) -> TestResult {
    const CLASS: &str = "keyboard_refocus_target";
    let mut keep = Keep::new();

    dsp(t, "workspace 1")?;
    keep.window(t, CLASS)?;
    dsp(t, &format!("focuswindow class:{CLASS}"))?;
    let active = t.request("activewindow");
    let wanted = format!("class: {CLASS}\n");
    require_contains!(t, active, wanted);
    probe(t, &format!("check_keyboard_focus_window {CLASS}"))?;

    probe(t, "clear_surface_focus")?;
    probe(t, &format!("window_soft_focus {CLASS}"))?;

    probe(t, &format!("check_keyboard_focus_window {CLASS}"))
}
