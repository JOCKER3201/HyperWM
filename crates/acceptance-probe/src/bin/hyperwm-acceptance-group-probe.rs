// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The probe's self-tests (group `probe`, suite `probe_commands`): every
// probe command at least once against a probe compositor, with windows and
// layer surfaces of the test clients, and the error path of several.

use std::time::Duration;

use hyperwm_acceptance::{
    Client, Instance, Json, Need, Suite, Test, TestCase, TestResult, check, check_contains,
    check_eq, check_ok, check_starts_with, group_main, require, require_ok,
};

/// How long a test waits for a client's event line.
const LINE_TIMEOUT: Duration = Duration::from_secs(5);

/// The text of probe reply line `key=` (empty when missing).
fn field(reply: &str, key: &str) -> String {
    reply
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or("")
        .to_string()
}

/// The client entry of `class` in `j/clients`.
fn client_json(t: &Instance, class: &str) -> Option<Json> {
    t.request_json("clients")
        .as_array()?
        .iter()
        .find(|c| c["class"].as_str() == Some(class))
        .cloned()
}

/// The centre of the window of `class` in global coordinates.
fn window_center(t: &Instance, class: &str) -> Option<(i64, i64)> {
    let c = client_json(t, class)?;
    let x = c["at"][0].as_i64()?;
    let y = c["at"][1].as_i64()?;
    let w = c["size"][0].as_i64()?;
    let h = c["size"][1].as_i64()?;
    Some((x + w / 2, y + h / 2))
}

/// The name of the first monitor in `j/monitors`.
fn first_monitor(t: &Instance) -> String {
    t.request_json("monitors")
        .as_array()
        .and_then(|m| m.first())
        .and_then(|m| m["name"].as_str())
        .unwrap_or("")
        .to_string()
}

/// Whether `client` printed a line starting with `prefix`, already or
/// within the line timeout.
fn saw_line(client: &mut Client, prefix: &str) -> bool {
    client.lines_so_far().iter().any(|l| l.starts_with(prefix))
        || client.wait_line(prefix, LINE_TIMEOUT).is_some()
}

/// A window of `class` that reports its first configure and keyboard focus.
fn window(t: &mut Test, class: &str) -> Result<Client, hyperwm_acceptance::Abort> {
    let client = t.spawn_window(class, &[]);
    require!(t, client.is_some(), "window {class} appears");
    let mut client = client.expect("checked");
    require!(
        t,
        client.wait_line("ready", LINE_TIMEOUT).is_some(),
        "window {class} is ready"
    );
    Ok(client)
}

fn basics(t: &mut Test) -> TestResult {
    check_ok!(t, t.probe("ping"));
    check_ok!(t, t.probe("test"));
    let caps = t.probe("capabilities");
    check_contains!(t, caps, "render=");
    check_contains!(t, caps, "shell=0");
    check_eq!(
        t,
        field(&caps, "render"),
        if t.render_available() { "1" } else { "0" }
    );
    let devices = t.probe("devices");
    check_eq!(
        t,
        devices,
        "test-mouse-1\ntest-keyboard-1\ntest-keyboard-2".to_string()
    );
    let listed = t.request("devices");
    check_contains!(t, listed, "test-mouse-1");
    check_contains!(t, listed, "test-keyboard-1");
    check_contains!(t, listed, "test-keyboard-2");
    check_eq!(
        t,
        t.probe("no_such_command"),
        "unknown probe command: no_such_command".to_string()
    );
    check_starts_with!(t, t.probe("click"), "invalid input");
    check_starts_with!(t, t.probe("click 272 maybe"), "invalid input");
    check_starts_with!(t, t.probe("keybind 1 0 3"), "invalid input");
    check_eq!(t, t.probe(""), "missing probe command".to_string());
    Ok(())
}

fn keys(t: &mut Test) -> TestResult {
    let mut w = window(t, "probe-keys")?;
    require!(
        t,
        saw_line(&mut w, "keyboard-enter"),
        "the window gets the keyboard focus"
    );
    check_ok!(t, t.probe("check_keyboard_focus_window probe-keys"));
    check_starts_with!(
        t,
        t.probe("check_keyboard_focus_window other"),
        "Keyboard focus window class is 'probe-keys'"
    );
    check_eq!(
        t,
        t.probe("check_keyboard_focus_layer nothing"),
        "Keyboard focus surface is not a layer".to_string()
    );

    // xkb keycode 38 is the evdev key 30 (A)
    require_ok!(t, t.probe("keybind 1 0 38"));
    check!(
        t,
        w.wait_line("key 30 pressed", LINE_TIMEOUT).is_some(),
        "keybind press reaches the window"
    );
    require_ok!(t, t.probe("keybind 0 0 38"));
    check!(
        t,
        w.wait_line("key 30 released", LINE_TIMEOUT).is_some(),
        "keybind release reaches the window"
    );

    require_ok!(t, t.probe("keybind2 1 0 39"));
    check!(
        t,
        w.wait_line("key 31 pressed", LINE_TIMEOUT).is_some(),
        "keybind2 press reaches the window"
    );
    require_ok!(t, t.probe("keybind2 0 0 39"));
    check!(
        t,
        w.wait_line("key 31 released", LINE_TIMEOUT).is_some(),
        "keybind2 release reaches the window"
    );

    // shift (xkb mask 1) as depressed modifier of test-keyboard-1
    require_ok!(t, t.probe("set_mods 0 1 0 0 0"));
    check!(
        t,
        w.wait_line("modifiers 1 ", LINE_TIMEOUT).is_some(),
        "set_mods reaches the window"
    );
    require_ok!(t, t.probe("set_mods 0 0 0 0 0"));
    check!(
        t,
        w.wait_line("modifiers 0 ", LINE_TIMEOUT).is_some(),
        "cleared modifiers reach the window"
    );

    require_ok!(t, t.probe("keybind_modmask 1 1 40"));
    check!(
        t,
        w.wait_line("key 32 pressed", LINE_TIMEOUT).is_some(),
        "keybind_modmask press reaches the window"
    );
    require_ok!(t, t.probe("keybind_modmask 0 0 40"));
    check!(
        t,
        w.wait_line("key 32 released", LINE_TIMEOUT).is_some(),
        "keybind_modmask release reaches the window"
    );

    check_ok!(t, t.probe("alt 1"));
    check_ok!(t, t.probe("alt 0"));
    check_ok!(t, t.probe("vkb"));

    // the recorder sees evdev codes with state 1 pressed, 0 released
    require_ok!(t, t.probe("register_keyboard_event_recorder"));
    require_ok!(t, t.probe("keybind 1 0 38"));
    require_ok!(t, t.probe("keybind 0 0 38"));
    check_ok!(t, t.probe("expect_keyboard_events 30 1 30 0"));
    check_starts_with!(
        t,
        t.probe("expect_keyboard_events 30 1"),
        "Expected 1 keyboard events, recorded 2"
    );
    check_eq!(
        t,
        t.probe("expect_keyboard_events 30"),
        "expected keycode/state pairs".to_string()
    );
    check_ok!(t, t.probe("remove_keyboard_event_recorder"));

    check_ok!(t, t.probe("nullfocus"));
    check_ok!(t, t.probe("check_keyboard_focus_none"));
    check_eq!(
        t,
        t.probe("check_keyboard_focus_window probe-keys"),
        "No keyboard focus".to_string()
    );
    check_ok!(t, t.probe("clear_surface_focus"));
    Ok(())
}

fn pointer(t: &mut Test) -> TestResult {
    let mut w = window(t, "probe-pointer")?;
    let center = window_center(t, "probe-pointer");
    require!(t, center.is_some(), "the window is in j/clients");
    let (x, y) = center.expect("checked");
    t.dispatch(&format!("movecursor {x} {y}"));
    check!(
        t,
        saw_line(&mut w, "pointer-enter"),
        "the pointer enters the window"
    );
    check_ok!(t, t.probe("check_pointer_focus_window probe-pointer"));
    check_starts_with!(
        t,
        t.probe("check_pointer_focus_layer probe-pointer"),
        "Pointer focus is a window surface with class 'probe-pointer'"
    );

    require_ok!(t, t.probe("click 272 1"));
    check!(
        t,
        w.wait_line("button 272 pressed", LINE_TIMEOUT).is_some(),
        "the button press reaches the window"
    );
    require_ok!(t, t.probe("click 272 0"));
    check!(
        t,
        w.wait_line("button 272 released", LINE_TIMEOUT).is_some(),
        "the button release reaches the window"
    );
    require_ok!(t, t.probe("scroll 10"));
    check!(
        t,
        w.wait_line("axis 0 ", LINE_TIMEOUT).is_some(),
        "the wheel reaches the window"
    );

    // a pointer focus on no surface
    t.dispatch("movecursor 5000 5000");
    t.sync(2);
    Ok(())
}

fn layers(t: &mut Test) -> TestResult {
    let layer = t.spawn_layer("probe-layer", &["--keyboard", "exclusive"]);
    require!(t, layer.is_some(), "the layer surface appears");
    let mut layer = layer.expect("checked");
    check!(
        t,
        layer.wait_line("ready", LINE_TIMEOUT).is_some(),
        "the layer surface is ready"
    );
    let focused = t.wait_for(LINE_TIMEOUT, || {
        t.probe("check_keyboard_focus_layer probe-layer") == "ok"
    });
    check!(t, focused, "the exclusive layer gets the keyboard focus");
    check_starts_with!(
        t,
        t.probe("check_keyboard_focus_layer other"),
        "Keyboard focus layer namespace is 'probe-layer'"
    );

    check_ok!(t, t.probe("set_pointer_focus_layer probe-layer"));
    check_ok!(t, t.probe("check_pointer_focus_layer probe-layer"));
    check_eq!(
        t,
        t.probe("check_pointer_focus_window probe-layer"),
        "Pointer focus surface is not a window".to_string()
    );
    check_eq!(
        t,
        t.probe("set_pointer_focus_layer missing"),
        "No layer with namespace 'missing'".to_string()
    );

    check_ok!(t, t.probe("add_layer_rule"));
    check_ok!(t, t.probe("add_layer_rule"));
    check_eq!(
        t,
        t.probe("check_layer_rule"),
        "Layers under test not here".to_string()
    );
    Ok(())
}

fn windows(t: &mut Test) -> TestResult {
    let _a = window(t, "probe-a")?;
    let _b = window(t, "probe-b")?;

    check_ok!(t, t.probe("window_soft_focus probe-a"));
    check_eq!(
        t,
        t.probe("window_soft_focus missing"),
        "No window with class 'missing'".to_string()
    );
    t.dispatch("focuswindow class:probe-a");
    check_eq!(
        t,
        t.probe("floating_focus_on_fullscreen"),
        "Window must be floating".to_string()
    );
    check_eq!(
        t,
        t.probe("snapmove"),
        "Window must be floating".to_string()
    );
    check_ok!(t, t.probe("expect_no_maximize_echo"));

    let center = window_center(t, "probe-a");
    require!(t, center.is_some(), "probe-a is in j/clients");
    let (x, y) = center.expect("checked");
    check_ok!(
        t,
        t.probe(&format!("expect_window_at_workspace 1 {x} {y} probe-a"))
    );
    check_eq!(
        t,
        t.probe(&format!("expect_window_at_workspace 1 {x} {y} probe-b")),
        "Expected window 'probe-b', got 'probe-a'".to_string()
    );
    check_eq!(
        t,
        t.probe(&format!(
            "expect_window_at_workspace 1 {x} {y} probe-a missing"
        )),
        "No window with class 'missing' to ignore".to_string()
    );
    check_eq!(
        t,
        t.probe("expect_window_at_workspace name:none 0 0 probe-a"),
        "No workspace matching 'name:none'".to_string()
    );

    check_ok!(t, t.probe("expect_drag_state false false"));
    check_ok!(t, t.probe("test_drag_lifecycle probe-a"));
    // The threshold flag keeps its value after the drag ended; no drag is
    // active either way.
    let ended = t.probe("expect_drag_state false false") == "ok"
        || t.probe("expect_drag_state false true") == "ok";
    check!(t, ended, "no drag is active after the lifecycle test");
    check_ok!(t, t.probe(&format!("drag_window probe-a {x} {y}")));
    check_eq!(
        t,
        t.probe("drag_window missing 1 1"),
        "No window with class 'missing'".to_string()
    );
    check_starts_with!(
        t,
        t.probe("expect_drag_state true false"),
        "Expected drag active true"
    );

    t.dispatch("setfloating class:probe-a");
    t.dispatch("focuswindow class:probe-a");
    t.sync(2);
    check_ok!(t, t.probe("snapmove"));

    check_ok!(t, t.probe("add_window_rule"));
    check_eq!(t, t.probe("check_window_rule"), "No rule".to_string());

    check_ok!(t, t.probe("expect_workspace_rename_event 1 renamed"));
    let monitor = first_monitor(t);
    check_ok!(
        t,
        t.probe(&format!("expect_workspace_lifecycle_state {monitor}"))
    );
    check_eq!(
        t,
        t.probe("expect_workspace_lifecycle_state NONE-9"),
        "Monitor 'NONE-9' has no active workspace".to_string()
    );
    Ok(())
}

fn gestures(t: &mut Test) -> TestResult {
    check_ok!(t, t.probe("gesture left"));
    // The base configuration starts a test window on a three-finger swipe
    // left; the window arrives asynchronously, and waiting for it keeps it
    // from landing in a later test.
    check!(
        t,
        t.wait_until_windows(1),
        "the swipe left started a window"
    );
    check_ok!(t, t.probe("gesture up 4"));
    check_starts_with!(t, t.probe("gesture"), "invalid input");
    check_ok!(t, t.probe("expect_cursor_zoom 1 0.01"));
    check_starts_with!(
        t,
        t.probe("expect_cursor_zoom 5 0.01"),
        "Expected cursor zoom 5"
    );
    check_ok!(t, t.probe("test_pinch_delta_scale 2.5"));
    check_ok!(t, t.probe("test_pinch_delta_scale -2"));
    check_ok!(t, t.probe("pinch_update 7 1.2 11 12 13"));
    check_ok!(t, t.probe("pinch_update 7 1.4 21 22 23"));
    check_ok!(t, t.probe("pinch_end"));
    check_starts_with!(t, t.probe("pinch_update 7"), "invalid input");
    Ok(())
}

/// Disables animations, as the swipe fixtures require.
fn no_animations(t: &mut Test) -> TestResult {
    let set = t.config().set("animations:enabled", "false");
    require!(t, set.is_ok(), "animations:enabled false: {:?}", set);
    let applied = t.config().apply();
    require!(
        t,
        applied.is_ok(),
        "the configuration applies: {:?}",
        applied
    );
    Ok(())
}

fn workspace_swipes(t: &mut Test) -> TestResult {
    no_animations(t)?;
    check_ok!(t, t.probe("workspace_swipe_reset"));
    check_eq!(
        t,
        t.probe("swipe_begin 3"),
        "Prepare a fixture and end the previous swipe before beginning".to_string()
    );
    require_ok!(t, t.probe("workspace_swipe_fixture false false"));
    let s = t.probe("workspace_snapshot 9902");
    check_eq!(t, field(&s, "exists"), "true");
    check_eq!(t, field(&s, "active"), "true");
    check_eq!(t, field(&s, "swiping"), "false");
    let s = t.probe("workspace_snapshot 9901");
    check_eq!(t, field(&s, "alpha"), "0.25");
    check_eq!(t, field(&s, "offset_x"), "31");
    check_eq!(t, field(&s, "offset_y"), "-17");
    check_eq!(t, field(&s, "forced"), "false");
    let missing = t.probe("workspace_snapshot name:none");
    check_eq!(t, missing.lines().next().unwrap_or(""), "exists=false");

    check_ok!(t, t.probe("swipe_begin 3"));
    check_ok!(t, t.probe("swipe_update -40"));
    check_ok!(t, t.probe("swipe_update -40"));
    check_ok!(t, t.probe("swipe_end true"));
    check_eq!(
        t,
        t.probe("swipe_end false"),
        "No staged swipe to end".to_string()
    );
    check_ok!(t, t.probe("workspace_swipe_cancel"));
    check_eq!(
        t,
        t.probe("workspace_swipe_invalid_end"),
        "Invalid-end probe requires a live preview and an invalid real r+1 target".to_string()
    );

    check_ok!(t, t.probe("workspace_swipe_adapter_probe false"));
    check_ok!(t, t.probe("workspace_swipe_adapter_probe true"));
    let reentrant = t.probe("workspace_swipe_reentrant_end_probe 1 false");
    check_ok!(t, reentrant);
    check_eq!(
        t,
        t.probe("workspace_swipe_reentrant_end_probe 2 false"),
        "Expected swipe direction -1 or 1".to_string()
    );

    // The staged swipes to the left are three-finger swipes left, which the
    // base configuration binds to starting a test window. It arrives
    // asynchronously and sits on the fixture's workspace, which then stays
    // alive; wait for it and close it.
    check!(
        t,
        t.wait_until_windows(1),
        "the staged swipe left started a window"
    );
    check!(t, t.kill_all_windows(), "the window is closed again");

    // The previous fixture's workspaces are destroyed by the compositor's
    // workspace cleanup, which runs after the request that released them.
    let again = t.wait_for(LINE_TIMEOUT, || {
        t.probe("workspace_swipe_fixture false true") == "ok"
    });
    require!(t, again, "a second fixture can be prepared");
    check_eq!(
        t,
        field(&t.probe("workspace_snapshot 9901"), "forced"),
        "true"
    );
    check_ok!(t, t.probe("workspace_swipe_touch_setup"));
    check_eq!(
        t,
        t.probe("workspace_swipe_touch_setup"),
        "Touch setup requires an idle fixture and no outstanding gesture contacts".to_string()
    );
    check_ok!(t, t.probe("workspace_swipe_touch down 0 1 0.5"));
    let touch = t.probe("workspace_swipe_touch_snapshot 0 1");
    check_contains!(t, touch, "consumed=");
    check_contains!(t, touch, "focus_events=");
    check_ok!(t, t.probe("workspace_swipe_touch motion 0 1 0.6"));
    check_ok!(t, t.probe("workspace_swipe_touch up 0 1"));
    check_eq!(
        t,
        t.probe("workspace_swipe_touch slide 0 1"),
        "Unknown synthetic touch action".to_string()
    );
    check_eq!(
        t,
        t.probe("workspace_swipe_touch down 2 1"),
        "Invalid synthetic touch event".to_string()
    );
    // The edge swipe of a touchscreen: the contact that starts the session
    // owns it, a second contact is consumed but does not.
    for (option, value) in [
        ("gestures:workspace_swipe_touch", "true"),
        ("gestures:workspace_swipe_touch_invert", "false"),
    ] {
        let set = t.config().set(option, value);
        require!(t, set.is_ok(), "{option} {value}: {:?}", set);
    }
    let applied = t.config().apply();
    require!(
        t,
        applied.is_ok(),
        "the configuration applies: {:?}",
        applied
    );
    check_ok!(t, t.probe("workspace_swipe_touch down 0 0 0.0"));
    check_ok!(t, t.probe("workspace_swipe_touch motion 0 0 0.3"));
    let owner = t.probe("workspace_swipe_touch_snapshot 0 0");
    check_eq!(t, field(&owner, "owner"), "true");
    check_ok!(t, t.probe("workspace_swipe_touch down 0 1 0.5"));
    let other = t.probe("workspace_swipe_touch_snapshot 0 1");
    check_eq!(t, field(&other, "owner"), "false");
    check_ok!(t, t.probe("workspace_swipe_touch up 0 1"));
    check_ok!(t, t.probe("workspace_swipe_touch up 0 0"));
    let after = t.probe("workspace_swipe_touch_snapshot 0 0");
    check_eq!(t, field(&after, "owner"), "false");
    check_eq!(
        t,
        t.probe("workspace_swipe_peer NONE-9"),
        "Could not prepare the peer output workspace".to_string()
    );
    check_eq!(
        t,
        t.probe("workspace_swipe_remove_origin_output"),
        "Could not remove the fixture output".to_string()
    );

    let bounds = t.wait_for(LINE_TIMEOUT, || {
        t.probe("workspace_swipe_fixture true false") == "ok"
    });
    require!(t, bounds, "the bounds fixture can be prepared");
    check_eq!(
        t,
        field(
            &t.probe("workspace_snapshot name:acceptance-swipe-wrap"),
            "exists"
        ),
        "true"
    );
    check_ok!(t, t.probe("workspace_swipe_reset"));
    check_eq!(t, field(&t.probe("workspace_snapshot 1"), "active"), "true");
    Ok(())
}

fn special_swipes(t: &mut Test) -> TestResult {
    no_animations(t)?;
    check_eq!(
        t,
        t.probe("special_swipe_begin"),
        "Prepare a special swipe fixture before beginning".to_string()
    );
    require_ok!(t, t.probe("special_swipe_fixture false false"));
    let s = t.probe("special_swipe_snapshot");
    check_eq!(t, field(&s, "exists"), "true");
    check_eq!(t, field(&s, "gesture_alive"), "true");
    check_eq!(t, field(&s, "session"), "false");
    check_eq!(t, field(&s, "released"), "true");
    check_eq!(t, field(&s, "visible"), "false");

    check_ok!(t, t.probe("special_swipe_begin"));
    let s = t.probe("special_swipe_snapshot");
    check_eq!(t, field(&s, "session"), "true");
    check_eq!(t, field(&s, "released"), "false");
    check_eq!(t, field(&s, "acquired"), "true");
    check_eq!(t, field(&s, "forced"), "true");
    check_eq!(t, field(&s, "active"), "true");

    check_ok!(t, t.probe("special_swipe_update 30"));
    check_ok!(t, t.probe("special_swipe_reentrant_end"));
    check_ok!(t, t.probe("special_swipe_end false"));
    check_ok!(t, t.probe("special_swipe_settle"));
    let s = t.probe("special_swipe_snapshot");
    check_eq!(t, field(&s, "session"), "false");
    check_eq!(t, field(&s, "released"), "true");

    check_ok!(t, t.probe("special_swipe_begin"));
    check_ok!(t, t.probe("special_swipe_update 20"));
    check_ok!(t, t.probe("special_swipe_invalidate replace"));
    let s = t.probe("special_swipe_snapshot");
    check_eq!(t, field(&s, "gesture_alive"), "false");
    check_eq!(
        t,
        t.probe("special_swipe_end false"),
        "No special swipe gesture object".to_string()
    );

    require_ok!(t, t.probe("special_swipe_fixture true true"));
    let s = t.probe("special_swipe_snapshot");
    check_eq!(t, field(&s, "visible"), "true");
    check_eq!(t, field(&s, "forced"), "true");
    check_eq!(
        t,
        t.probe("special_swipe_invalidate replace"),
        "Invalidation probe requires a live special swipe".to_string()
    );
    check_ok!(t, t.probe("special_swipe_begin"));
    check_eq!(
        t,
        field(&t.probe("special_swipe_snapshot"), "acquired"),
        "false"
    );
    check_eq!(
        t,
        t.probe("special_swipe_invalidate remove"),
        "Only the dedicated special swipe output may be removed".to_string()
    );
    check_ok!(t, t.probe("special_swipe_destroy"));
    check_ok!(t, t.probe("special_swipe_drop_workspace"));
    check_eq!(
        t,
        field(&t.probe("special_swipe_snapshot"), "gesture_alive"),
        "false"
    );
    check_ok!(t, t.probe("special_swipe_reset"));
    Ok(())
}

fn frames_unavailable(t: &mut Test) -> TestResult {
    if t.render_available() {
        t.log("outputs render: the replies without rendering do not apply");
        return Ok(());
    }
    for command in [
        "arm_monitor_render_recording HEADLESS-2",
        "check_monitor_render_recording false",
        "reset_monitor_render_recording",
        "arm_popup_opacity probe 1 false",
        "check_popup_opacity",
        "reset_popup_opacity",
        "start_cursor_fixture theme",
        "restore_cursor_fixture",
        "cursor_fixture_image default",
        "arm_cursor_render HEADLESS-2 24",
        "check_cursor_render",
    ] {
        check_eq!(t, t.probe(command), "render unavailable".to_string());
    }
    Ok(())
}

fn frames(t: &mut Test) -> TestResult {
    let monitor = first_monitor(t);
    check_eq!(
        t,
        t.probe("check_monitor_render_recording false"),
        "Monitor render recorder is not armed".to_string()
    );
    require_ok!(
        t,
        t.probe(&format!("arm_monitor_render_recording {monitor}"))
    );
    let done = t.wait_for(LINE_TIMEOUT, || {
        !t.probe("check_monitor_render_recording false")
            .starts_with("Monitor render pending")
    });
    check!(t, done, "a frame was recorded");
    check_ok!(t, t.probe("check_monitor_render_recording false"));
    check_ok!(t, t.probe("reset_monitor_render_recording"));
    // Without the popup scenario no window of that class exists: the check
    // is not ready and says so.
    check_starts_with!(t, t.probe("arm_popup_opacity probe 1 false"), "Waiting");
    check_eq!(
        t,
        t.probe("check_popup_opacity"),
        "Popup opacity probe is not armed".to_string()
    );
    check_eq!(
        t,
        t.probe("arm_popup_opacity probe 1.5 false"),
        "Invalid parent fade".to_string()
    );
    // The workspace-sourced modes are implemented: without the scenario
    // they are not ready either, and an unknown mode is rejected.
    check_starts_with!(
        t,
        t.probe("arm_popup_opacity probe 1 false false isolated-windows-workspace-offset"),
        "Waiting"
    );
    check_eq!(
        t,
        t.probe("arm_popup_opacity probe 1 false false isolated-bogus"),
        "Invalid workspace presentation mode".to_string()
    );
    check_ok!(t, t.probe("reset_popup_opacity"));

    // The workspace background form: an idle monitor, without and with the
    // active workspace.
    for with_workspace in [false, true] {
        require_ok!(
            t,
            t.probe(&format!(
                "arm_monitor_render_recording {monitor} {with_workspace}"
            ))
        );
        let done = t.wait_for(LINE_TIMEOUT, || {
            !t.probe("check_monitor_render_recording false")
                .starts_with("Monitor render pending")
        });
        check!(t, done, "the background probe ran");
        check_ok!(t, t.probe("check_monitor_render_recording false"));
        check_ok!(t, t.probe("reset_monitor_render_recording"));
    }
    Ok(())
}

/// Writes an Xcursor file with a red image of nominal size 24 and a green
/// one of nominal size 32.
fn write_cursor_file(path: &std::path::Path) -> std::io::Result<()> {
    let images: [(u32, u32); 2] = [(24, 0xFFFF_0000), (32, 0xFF00_FF00)];
    let mut file: Vec<u8> = Vec::new();
    let put = |file: &mut Vec<u8>, value: u32| file.extend_from_slice(&value.to_le_bytes());
    // header: magic "Xcur", header length, version, table of contents entries
    put(&mut file, 0x7275_6358);
    put(&mut file, 16);
    put(&mut file, 1 << 16);
    put(&mut file, images.len() as u32);
    let mut position = 16 + 12 * images.len() as u32;
    for (size, _) in images {
        put(&mut file, 0xfffd_0002);
        put(&mut file, size);
        put(&mut file, position);
        position += 36 + size * size * 4;
    }
    for (size, colour) in images {
        // chunk header: length, type, nominal size, version; then the image
        for value in [36, 0xfffd_0002, size, 1, size, size, size / 4, size / 2, 0] {
            put(&mut file, value);
        }
        for _ in 0..size * size {
            put(&mut file, colour);
        }
    }
    std::fs::write(path, file)
}

/// Waits for the verdict of an armed cursor render probe.
fn cursor_render(t: &mut Test, monitor: &str, pixels: u32) -> String {
    let armed = t.probe(&format!("arm_cursor_render {monitor} {pixels}"));
    if armed != "ok" {
        return armed;
    }
    let mut verdict = String::new();
    t.wait_for(LINE_TIMEOUT, || {
        verdict = t.probe("check_cursor_render");
        !verdict.contains("Cursor render pending")
    });
    verdict
}

/// The cursor fixture on an Xcursor theme: the image follows the highest
/// output scale, a reset or a null client surface clears it and a named
/// image brings it back.
fn cursor(t: &mut Test) -> TestResult {
    const THEME: &str = "acceptance-cursor-theme";
    const LEFT: &str = "CURSOR-LEFT";
    const RIGHT: &str = "CURSOR-RIGHT";
    let home = std::env::var("HOME").unwrap_or_default();
    require!(t, !home.is_empty(), "a private home directory exists");
    let cursors = std::path::Path::new(&home)
        .join(".icons")
        .join(THEME)
        .join("cursors");
    require!(
        t,
        std::fs::create_dir_all(&cursors).is_ok()
            && write_cursor_file(&cursors.join("default")).is_ok()
            && write_cursor_file(&cursors.join("left_ptr")).is_ok(),
        "the cursor theme fixture is written"
    );
    let result = cursor_steps(t, THEME, LEFT, RIGHT);
    t.probe("restore_cursor_fixture");
    for name in [RIGHT, LEFT] {
        t.request(&format!("output remove {name}"));
    }
    let _ = t.config().reset_to_base();
    t.request("reload");
    let _ = std::fs::remove_dir_all(std::path::Path::new(&home).join(".icons").join(THEME));
    result
}

fn cursor_steps(t: &mut Test, theme: &str, left: &str, right: &str) -> TestResult {
    check_eq!(
        t,
        t.probe("cursor_fixture_image default"),
        "Cursor fixture is not active".to_string()
    );
    for (name, mode, position, scale) in [
        (left, "800x600@60", "5000x0", "1"),
        (right, "1000x750@60", "5800x0", "1.25"),
    ] {
        require!(
            t,
            t.config()
                .push_list(
                    "monitors",
                    &[
                        ("output", name),
                        ("mode", mode),
                        ("position", position),
                        ("scale", scale),
                    ],
                )
                .is_ok(),
            "the monitor rule of {name} is stored"
        );
    }
    let _ = t.config().apply();
    // The right output appears later: first the scale 1 output alone.
    require_ok!(t, t.request(&format!("output create headless {left}")));
    let there = t.wait_for(LINE_TIMEOUT, || t.request("monitors").contains(left));
    require!(t, there, "{left} appears");
    require_ok!(t, t.probe(&format!("start_cursor_fixture {theme}")));
    check_eq!(
        t,
        t.probe(&format!("start_cursor_fixture {theme}")),
        "Cursor fixture already active".to_string()
    );
    check_eq!(
        t,
        t.probe("cursor_fixture_image sideways"),
        "Unknown cursor fixture action".to_string()
    );
    check_eq!(t, cursor_render(t, left, 24), "ok".to_string());

    // An output of scale 1.25 selects the 32 pixel image for every output.
    require_ok!(t, t.request(&format!("output create headless {right}")));
    let there = t.wait_for(LINE_TIMEOUT, || t.request("monitors").contains(right));
    require!(t, there, "{right} appears");
    check_eq!(t, cursor_render(t, left, 32), "ok".to_string());
    check_eq!(t, cursor_render(t, right, 32), "ok".to_string());
    // A wrong expectation is reported, not accepted.
    check_contains!(t, cursor_render(t, left, 24), "expected a 24px image");

    for action in ["reset", "surface"] {
        require_ok!(t, t.probe(&format!("cursor_fixture_image {action}")));
        check_eq!(t, cursor_render(t, left, 0), "ok".to_string());
        check_eq!(t, cursor_render(t, right, 0), "ok".to_string());
        // Neither an animation tick nor a theme refresh brings the image
        // back.
        require_ok!(t, t.probe("cursor_fixture_image refresh"));
        check_eq!(t, cursor_render(t, left, 0), "ok".to_string());
        require_ok!(t, t.probe("cursor_fixture_image default"));
        check_eq!(t, cursor_render(t, left, 32), "ok".to_string());
        check_eq!(t, cursor_render(t, right, 32), "ok".to_string());
    }
    check_eq!(t, t.probe("check_cursor_render"), "ok".to_string());
    Ok(())
}

fn suites() -> Vec<Suite> {
    vec![Suite {
        name: "probe_commands",
        options: Default::default,
        tests: vec![
            TestCase::new("basics", basics).needs(Need::Probe),
            TestCase::new("keys", keys).needs(Need::Probe),
            TestCase::new("pointer", pointer).needs(Need::Probe),
            TestCase::new("layers", layers).needs(Need::Probe),
            TestCase::new("windows", windows).needs(Need::Probe),
            TestCase::new("gestures", gestures).needs(Need::Probe),
            TestCase::new("workspace_swipes", workspace_swipes).needs(Need::Probe),
            TestCase::new("special_swipes", special_swipes).needs(Need::Probe),
            TestCase::new("frames_unavailable", frames_unavailable).needs(Need::Probe),
            TestCase::new("frames", frames)
                .needs(Need::Probe)
                .needs(Need::Render),
            TestCase::new("cursor", cursor)
                .needs(Need::Probe)
                .needs(Need::Render),
        ],
    }]
}

fn main() {
    std::process::exit(group_main("probe", suites()));
}
