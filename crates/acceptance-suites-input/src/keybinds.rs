// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Key bindings: plain, chord, long press, repeating, release, per-device and
//! submap binds, and `sendshortcut` binds.
//!
//! Binds run `exec` commands that touch a flag file (or append to a counter
//! file) in the instance's scratch directory; keys are injected through the
//! probe and the keys a client receives are read from the test window's
//! event lines.

use std::time::Duration;

use hyperwm_acceptance::{InstanceOptions, Need, Suite, Test, TestCase, TestResult};

use crate::util::key::*;
use crate::util::*;

/// Flag file touched by the binds of the `keybinds` test (the base
/// configuration's submap binds touch the same file).
const FLAG: &str = "keybinds.txt";
const SHORT_CHORD_FLAG: &str = "keybinds-short-chord.txt";
const LONG_CHORD_FLAG: &str = "keybinds-long-chord.txt";

/// The suite `keybinds`.
pub fn suite() -> Suite {
    Suite {
        name: "keybinds",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("keybinds", keybinds)
                .needs(Need::Probe)
                .timeout(Duration::from_secs(300)),
            TestCase::new("ordered_sub_chord_deferral", ordered_sub_chord_deferral)
                .needs(Need::Probe),
            TestCase::new(
                "modifier_release_bind_shadowing",
                modifier_release_bind_shadowing,
            )
            .needs(Need::Probe),
            TestCase::new(
                "modifier_release_bind_after_scroll",
                modifier_release_bind_after_scroll,
            )
            .needs(Need::Probe),
            TestCase::new("mouse_release_bind_shadowing", mouse_release_bind_shadowing)
                .needs(Need::Probe),
            TestCase::new("lua_dispatcher_strings", lua_dispatcher_strings)
                .skip("needs the reference's Lua bind objects (a handler field and an unbind method on the value a bind returns); HyperWM's Lua binds take a function but return no bind object"),
            TestCase::new(
                "bind_listing_dispatcher_strings",
                bind_listing_dispatcher_strings,
            ),
        ],
    }
}

/// A key event for an evdev key code through the first test keyboard.
fn kb(t: &mut Test, press: bool, modifier: u32, evdev: u32) -> TestResult {
    require_ok!(
        t,
        &format!("keybind press={press} modifier={modifier} key={evdev}"),
        keybind(t, press, modifier, evdev + XKB_OFFSET)
    )
}

/// A key event with a modifier mask built from one-based indices.
fn kb_mask(t: &mut Test, press: bool, mods: &[u32], evdev: u32) -> TestResult {
    require_ok!(
        t,
        &format!("keybind press={press} mods={mods:?} key={evdev}"),
        keybind_mask(t, press, mods, evdev + XKB_OFFSET)
    )
}

/// Presses and releases a key without checking the replies (used by the
/// submap subtests).
fn tap(t: &Test, evdev: u32, modifier: u32) {
    keybind(t, true, modifier, evdev + XKB_OFFSET);
    keybind(t, false, modifier, evdev + XKB_OFFSET);
}

/// A flag file must not exist when a subtest starts.
fn flag_is_clear(t: &mut Test) {
    expect_eq!(t, "flag file is clear", check_flag(t, FLAG), false);
}

fn bind_flag(t: &mut Test, keys: &str, extra: &[(&str, &str)]) -> TestResult {
    require_res!(
        t,
        &format!("bind {keys} {extra:?}"),
        add_exec_bind(t, keys, &touch_cmd(FLAG), extra)
    )
}

fn unbind(t: &mut Test, keys: &str) -> TestResult {
    require_res!(
        t,
        &format!("unbind {keys}"),
        remove_bind(t, keys).and_then(|n| if n > 0 {
            Ok(())
        } else {
            Err("no such bind".to_string())
        })
    )
}

/// Runs one subtest and records its name in `failed` when it fails. A failed
/// subtest does not end the test: the later subtests still run, so one run
/// reports every failing area.
fn subtest(
    t: &mut Test,
    failed: &mut Vec<&'static str>,
    name: &'static str,
    body: fn(&mut Test) -> TestResult,
) {
    t.log(format!("subtest {name}"));
    let before = t.failure_count();
    let result = body(t);
    if result.is_err() || t.failure_count() > before {
        t.mark_failed(format!("subtest {name} failed"));
        failed.push(name);
        // Release whatever the failed subtest may have left held.
        keybind(t, false, 0, KEY_Y + XKB_OFFSET);
        keybind(t, false, 0, KEY_Q + XKB_OFFSET);
        keybind(t, false, 0, 37 + XKB_OFFSET);
        keybind(t, false, 0, KEY_LEFTALT + XKB_OFFSET);
    } else {
        t.pass(format!("subtest {name}"));
    }
}

/// All the subtests share one instance state, run in order.
fn keybinds(t: &mut Test) -> TestResult {
    clear_flag(t, FLAG);
    clear_flag(t, SHORT_CHORD_FLAG);
    clear_flag(t, LONG_CHORD_FLAG);
    let mut failed = Vec::new();
    subtest(t, &mut failed, "bind", sub_bind);
    subtest(t, &mut failed, "bind_key", sub_bind_key);
    subtest(t, &mut failed, "overlapping_chords", sub_overlapping_chords);
    subtest(t, &mut failed, "long_press", sub_long_press);
    subtest(t, &mut failed, "key_long_press", sub_key_long_press);
    subtest(t, &mut failed, "long_press_release", sub_long_press_release);
    subtest(
        t,
        &mut failed,
        "long_press_only_key_release",
        sub_long_press_only_key_release,
    );
    subtest(t, &mut failed, "repeat", sub_repeat);
    subtest(t, &mut failed, "key_repeat", sub_key_repeat);
    subtest(t, &mut failed, "repeat_release", sub_repeat_release);
    subtest(
        t,
        &mut failed,
        "repeat_only_key_release",
        sub_repeat_only_key_release,
    );
    subtest(t, &mut failed, "shortcut_bind", sub_shortcut_bind);
    subtest(t, &mut failed, "shortcut_bind_key", sub_shortcut_bind_key);
    subtest(
        t,
        &mut failed,
        "shortcut_long_press",
        sub_shortcut_long_press,
    );
    subtest(
        t,
        &mut failed,
        "shortcut_long_press_key_release",
        sub_shortcut_long_press_key_release,
    );
    subtest(t, &mut failed, "shortcut_repeat", sub_shortcut_repeat);
    subtest(
        t,
        &mut failed,
        "shortcut_repeat_key_release",
        sub_shortcut_repeat_key_release,
    );
    subtest(t, &mut failed, "submap", sub_submap);
    subtest(t, &mut failed, "submap_mouse_binds", sub_submap_mouse_binds);
    subtest(t, &mut failed, "submap_universal", sub_submap_universal);
    subtest(t, &mut failed, "binds_after_scroll", sub_binds_after_scroll);
    subtest(t, &mut failed, "per_device_keybind", sub_per_device_keybind);
    subtest(t, &mut failed, "unbind", sub_unbind);
    if failed.is_empty() {
        Ok(())
    } else {
        Err(t.fail(format!("failed subtests: {}", failed.join(", "))))
    }
}

fn sub_bind(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "SUPER + Y", &[])?;
    kb(t, true, MOD_META, KEY_Y)?;
    expect_that!(t, attempt_flag(t, FLAG, 20, 50), "the bind fired");
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")
}

fn sub_bind_key(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "Y", &[])?;
    kb(t, true, 0, KEY_Y)?;
    expect_that!(t, attempt_flag(t, FLAG, 20, 50), "the bind fired");
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "Y")
}

fn bind_to(t: &mut Test, keys: &str, flag: &str, extra: &[(&str, &str)]) -> TestResult {
    require_res!(
        t,
        &format!("bind {keys} touching {flag}"),
        add_exec_bind(t, keys, &touch_cmd(flag), extra)
    )
}

fn sub_overlapping_chords(t: &mut Test) -> TestResult {
    // Evdev codes of the keys Q and K.
    const KEY_Q_CODE: u32 = KEY_Q;
    const KEY_K_CODE: u32 = 37;

    clear_flag(t, SHORT_CHORD_FLAG);
    clear_flag(t, LONG_CHORD_FLAG);
    // Long chord first, short chord second: the long chord wins when both keys are held.
    bind_to(t, "SUPER + Q + K", LONG_CHORD_FLAG, &[])?;
    bind_to(t, "SUPER + K", SHORT_CHORD_FLAG, &[])?;
    kb(t, true, MOD_META, KEY_Q_CODE)?;
    kb(t, true, MOD_META, KEY_K_CODE)?;
    expect_that!(
        t,
        attempt_flag(t, LONG_CHORD_FLAG, 20, 50),
        "long chord fired"
    );
    sleep_ms(100);
    expect_eq!(
        t,
        "short chord flag",
        flag_exists(t, SHORT_CHORD_FLAG),
        false
    );
    kb(t, false, MOD_META, KEY_K_CODE)?;
    kb(t, false, 0, KEY_Q_CODE)?;
    unbind(t, "SUPER + Q + K")?;
    unbind(t, "SUPER + K")?;
    clear_flag(t, SHORT_CHORD_FLAG);
    clear_flag(t, LONG_CHORD_FLAG);

    // Short chord is a prefix of the long chord: it waits for the long one.
    bind_to(t, "SUPER + Q", SHORT_CHORD_FLAG, &[])?;
    bind_to(t, "SUPER + Q + K", LONG_CHORD_FLAG, &[])?;
    kb(t, true, MOD_META, KEY_Q_CODE)?;
    sleep_ms(100);
    expect_eq!(
        t,
        "short chord waits",
        flag_exists(t, SHORT_CHORD_FLAG),
        false
    );
    kb(t, true, MOD_META, KEY_K_CODE)?;
    expect_that!(
        t,
        attempt_flag(t, LONG_CHORD_FLAG, 20, 50),
        "long chord fired"
    );
    sleep_ms(100);
    expect_eq!(
        t,
        "short chord flag",
        flag_exists(t, SHORT_CHORD_FLAG),
        false
    );
    kb(t, false, MOD_META, KEY_K_CODE)?;
    kb(t, false, 0, KEY_Q_CODE)?;

    // Releasing the prefix alone fires the short chord.
    clear_flag(t, LONG_CHORD_FLAG);
    kb(t, true, MOD_META, KEY_Q_CODE)?;
    sleep_ms(100);
    expect_eq!(
        t,
        "short chord waits",
        flag_exists(t, SHORT_CHORD_FLAG),
        false
    );
    kb(t, false, 0, KEY_Q_CODE)?;
    expect_that!(
        t,
        attempt_flag(t, SHORT_CHORD_FLAG, 20, 50),
        "short chord fired on release"
    );
    unbind(t, "SUPER + Q")?;
    unbind(t, "SUPER + Q + K")?;
    clear_flag(t, SHORT_CHORD_FLAG);
    clear_flag(t, LONG_CHORD_FLAG);

    // A release bind on the long chord with a press bind on the prefix.
    bind_to(t, "SUPER + Q", SHORT_CHORD_FLAG, &[])?;
    bind_to(t, "SUPER + Q + K", LONG_CHORD_FLAG, &[("release", "true")])?;
    kb(t, true, MOD_META, KEY_Q_CODE)?;
    kb(t, true, MOD_META, KEY_K_CODE)?;
    kb(t, false, MOD_META, KEY_Q_CODE)?;
    sleep_ms(100);
    expect_eq!(
        t,
        "short chord flag",
        flag_exists(t, SHORT_CHORD_FLAG),
        false
    );
    kb(t, false, 0, KEY_K_CODE)?;
    expect_that!(
        t,
        attempt_flag(t, LONG_CHORD_FLAG, 20, 50),
        "long release chord fired"
    );
    expect_eq!(
        t,
        "short chord flag",
        flag_exists(t, SHORT_CHORD_FLAG),
        false
    );
    unbind(t, "SUPER + Q")?;
    unbind(t, "SUPER + Q + K")?;
    clear_flag(t, SHORT_CHORD_FLAG);
    clear_flag(t, LONG_CHORD_FLAG);

    // Two release binds: the one that matches the held keys fires.
    bind_to(t, "SUPER + K", SHORT_CHORD_FLAG, &[("release", "true")])?;
    bind_to(t, "SUPER + Q + K", LONG_CHORD_FLAG, &[("release", "true")])?;
    kb(t, true, MOD_META, KEY_K_CODE)?;
    kb(t, false, 0, KEY_K_CODE)?;
    expect_that!(
        t,
        attempt_flag(t, SHORT_CHORD_FLAG, 20, 50),
        "short release chord fired"
    );
    expect_eq!(t, "long chord flag", flag_exists(t, LONG_CHORD_FLAG), false);
    unbind(t, "SUPER + K")?;
    unbind(t, "SUPER + Q + K")?;
    clear_flag(t, SHORT_CHORD_FLAG);
    clear_flag(t, LONG_CHORD_FLAG);

    // Three nested chords with a press prefix.
    bind_to(t, "SUPER + Q", SHORT_CHORD_FLAG, &[])?;
    bind_to(t, "SUPER + Q + K", LONG_CHORD_FLAG, &[])?;
    require_res!(
        t,
        "bind SUPER + Q + K + L",
        add_exec_bind(t, "SUPER + Q + K + L", "true", &[])
    )?;
    kb(t, true, MOD_META, KEY_Q_CODE)?;
    kb(t, true, MOD_META, KEY_K_CODE)?;
    kb(t, false, MOD_META, KEY_Q_CODE)?;
    sleep_ms(100);
    expect_eq!(
        t,
        "short chord flag",
        flag_exists(t, SHORT_CHORD_FLAG),
        false
    );
    kb(t, false, 0, KEY_K_CODE)?;
    expect_that!(
        t,
        attempt_flag(t, LONG_CHORD_FLAG, 20, 50),
        "middle chord fired"
    );
    unbind(t, "SUPER + Q")?;
    unbind(t, "SUPER + Q + K")?;
    unbind(t, "SUPER + Q + K + L")?;
    clear_flag(t, SHORT_CHORD_FLAG);
    clear_flag(t, LONG_CHORD_FLAG);
    Ok(())
}

/// Sets the key repeat delay (and optionally rate).
fn repeat_config(t: &mut Test, delay: u32, rate: Option<u32>) -> TestResult {
    require_res!(
        t,
        "input:repeat_delay",
        set_option(t, "input:repeat_delay", &delay.to_string())
    )?;
    if let Some(rate) = rate {
        require_res!(
            t,
            "input:repeat_rate",
            set_option(t, "input:repeat_rate", &rate.to_string())
        )?;
    }
    Ok(())
}

fn sub_long_press(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "SUPER + Y", &[("long_press", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, MOD_META, KEY_Y)?;
    // Nothing fires on a short press.
    sleep_ms(50);
    expect_eq!(t, "flag after a short press", check_flag(t, FLAG), false);
    // The repeat delay passes.
    sleep_ms(200);
    expect_eq!(t, "flag after the repeat delay", check_flag(t, FLAG), true);
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")
}

fn sub_key_long_press(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "Y", &[("long_press", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, 0, KEY_Y)?;
    sleep_ms(50);
    expect_eq!(t, "flag after a short press", check_flag(t, FLAG), false);
    sleep_ms(200);
    expect_eq!(t, "flag after the repeat delay", check_flag(t, FLAG), true);
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "Y")
}

fn sub_long_press_release(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "SUPER + Y", &[("long_press", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(50);
    expect_eq!(t, "flag after a short press", check_flag(t, FLAG), false);
    // Releasing before the delay cancels the long press.
    kb(t, false, 0, KEY_Y)?;
    sleep_ms(200);
    expect_eq!(t, "flag after the delay", check_flag(t, FLAG), false);
    unbind(t, "SUPER + Y")
}

fn sub_long_press_only_key_release(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "SUPER + Y", &[("long_press", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(50);
    expect_eq!(t, "flag after a short press", check_flag(t, FLAG), false);
    // Release the key, keep the modifier.
    kb(t, false, MOD_META, KEY_Y)?;
    sleep_ms(200);
    expect_eq!(t, "flag after the delay", check_flag(t, FLAG), false);
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")
}

fn sub_repeat(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "SUPER + Y", &[("repeating", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(200);
    expect_eq!(t, "flag after the first trigger", check_flag(t, FLAG), true);
    sleep_ms(200);
    expect_eq!(t, "flag after the repeat delay", check_flag(t, FLAG), true);
    // It continues repeating.
    sleep_ms(200);
    expect_eq!(t, "flag while repeating", check_flag(t, FLAG), true);
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")
}

/// Waits until the flag file is gone (CI timing can vary).
fn wait_flag_clear(t: &mut Test) {
    let mut ok = false;
    for _ in 0..20 {
        if !check_flag(t, FLAG) {
            ok = true;
            break;
        }
        sleep_ms(10);
    }
    expect_eq!(t, "flag file settles to clear", ok, true);
}

fn sub_key_repeat(t: &mut Test) -> TestResult {
    wait_flag_clear(t);
    bind_flag(t, "Y", &[("repeating", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, 0, KEY_Y)?;
    sleep_ms(50);
    expect_eq!(t, "flag after the first trigger", check_flag(t, FLAG), true);
    sleep_ms(200);
    expect_eq!(t, "flag after the repeat delay", check_flag(t, FLAG), true);
    sleep_ms(200);
    expect_eq!(t, "flag while repeating", check_flag(t, FLAG), true);
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "Y")
}

fn sub_repeat_release(t: &mut Test) -> TestResult {
    wait_flag_clear(t);
    bind_flag(t, "SUPER + Y", &[("repeating", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(50);
    expect_eq!(t, "flag after the first trigger", check_flag(t, FLAG), true);
    kb(t, false, 0, KEY_Y)?;
    sleep_ms(200);
    clear_flag(t, FLAG);
    sleep_ms(200);
    expect_eq!(t, "flag after the release", check_flag(t, FLAG), false);
    // It is not repeating any more.
    sleep_ms(200);
    expect_eq!(t, "flag after more time", check_flag(t, FLAG), false);
    unbind(t, "SUPER + Y")
}

fn sub_repeat_only_key_release(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "SUPER + Y", &[("repeating", "true")])?;
    repeat_config(t, 100, None)?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(200);
    expect_eq!(t, "flag after the first trigger", check_flag(t, FLAG), true);
    // Release the key, keep the modifier.
    kb(t, false, MOD_META, KEY_Y)?;
    sleep_ms(200);
    clear_flag(t, FLAG);
    sleep_ms(200);
    expect_eq!(t, "flag after the key release", check_flag(t, FLAG), false);
    sleep_ms(200);
    expect_eq!(t, "flag after more time", check_flag(t, FLAG), false);
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")
}

/// Binds `keys` to send `shortcut` (the `sendshortcut` argument) to the
/// focused window.
fn bind_shortcut(
    t: &mut Test,
    keys: &str,
    shortcut_key: &str,
    extra: &[(&str, &str)],
) -> TestResult {
    require_res!(
        t,
        &format!("bind {keys} to send {shortcut_key}"),
        add_bind(
            t,
            keys,
            "sendshortcut",
            &format!(",{shortcut_key},activewindow"),
            extra
        )
    )
}

fn focus_window(t: &mut Test, class: &str) -> TestResult {
    let reply = t.dispatch(&format!("focuswindow class:{class}"));
    require_ok!(t, &format!("focuswindow class:{class}"), reply)
}

fn sub_shortcut_bind(t: &mut Test) -> TestResult {
    let mut window = spawn_focused(t, "keybinds_test")?;
    let mut ev = Events::default();
    ev.pump(&mut window, 100);

    // SUPER.
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SUPER + Y", "q", &[])?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(50);
    kb(t, false, 0, KEY_Y)?;
    sleep_ms(50);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    expect_that!(t, ev.presses(KEY_Q) >= 1, "the window received q");
    unbind(t, "SUPER + Y")?;

    // SUPER + SHIFT (a different shortcut, to avoid caching).
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SUPER + SHIFT + Y", "w", &[])?;
    kb_mask(t, true, &[MOD_META, MOD_SHIFT], KEY_Y)?;
    sleep_ms(50);
    kb_mask(t, false, &[], KEY_Y)?;
    sleep_ms(50);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    expect_that!(t, ev.presses(KEY_W) >= 1, "the window received w");
    unbind(t, "SUPER + SHIFT + Y")?;

    // SUPER + SHIFT with a number: 1 is not changed by case folding.
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SUPER + SHIFT + Y", "1", &[])?;
    kb_mask(t, true, &[MOD_META, MOD_SHIFT], KEY_Y)?;
    sleep_ms(50);
    kb_mask(t, false, &[], KEY_Y)?;
    sleep_ms(50);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    expect_that!(t, ev.presses(KEY_1) >= 1, "the window received 1");
    unbind(t, "SUPER + SHIFT + Y")?;

    t.kill_all_windows();
    Ok(())
}

fn sub_shortcut_bind_key(t: &mut Test) -> TestResult {
    let mut window = spawn_focused(t, "keybinds_test")?;
    let mut ev = Events::default();
    ev.pump(&mut window, 100);

    // Lowercase Y.
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "Y", "e", &[])?;
    kb(t, true, 0, KEY_Y)?;
    sleep_ms(50);
    kb(t, false, 0, KEY_Y)?;
    sleep_ms(50);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    expect_that!(t, ev.presses(KEY_E) >= 1, "the window received e");
    unbind(t, "Y")?;

    // SHIFT + Y (a different shortcut, to avoid caching).
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SHIFT + Y", "r", &[])?;
    kb_mask(t, true, &[MOD_SHIFT], KEY_Y)?;
    sleep_ms(50);
    kb_mask(t, false, &[], KEY_Y)?;
    sleep_ms(50);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    expect_that!(t, ev.presses(KEY_R) >= 1, "the window received r");
    unbind(t, "SHIFT + Y")?;

    // SHIFT + Y with a number: 2 is not changed by case folding.
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SHIFT + Y", "2", &[])?;
    kb_mask(t, true, &[MOD_SHIFT], KEY_Y)?;
    sleep_ms(50);
    kb_mask(t, false, &[], KEY_Y)?;
    sleep_ms(50);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    expect_that!(t, ev.presses(KEY_2) >= 1, "the window received 2");
    unbind(t, "SHIFT + Y")?;

    t.kill_all_windows();
    Ok(())
}

fn sub_shortcut_long_press(t: &mut Test) -> TestResult {
    let mut window = spawn_focused(t, "keybinds_test")?;
    let mut ev = Events::default();
    ev.pump(&mut window, 100);
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SUPER + Y", "q", &[("long_press", "true")])?;
    repeat_config(t, 100, Some(10))?;
    kb(t, true, MOD_META, KEY_Y)?;
    // The repeat delay passes.
    sleep_ms(200);
    kb(t, false, 0, KEY_Y)?;
    sleep_ms(200);
    ev.pump(&mut window, 100);
    let (y, q) = (ev.presses(KEY_Y), ev.presses(KEY_Q));
    // The press is forwarded once (or twice with a repeat) and the long press
    // sends one shortcut; the final release stops everything.
    expect_that!(
        t,
        y == 1 || y == 2,
        &format!("y presses is 1 or 2 (got {y})")
    );
    expect_that!(
        t,
        q == 1 || q == 2,
        &format!("q presses is 1 or 2 (got {q})")
    );
    unbind(t, "SUPER + Y")?;
    t.kill_all_windows();
    Ok(())
}

fn sub_shortcut_long_press_key_release(t: &mut Test) -> TestResult {
    let mut window = spawn_focused(t, "keybinds_test")?;
    let mut ev = Events::default();
    ev.pump(&mut window, 100);
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SUPER + Y", "q", &[("long_press", "true")])?;
    repeat_config(t, 100, Some(10))?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(10);
    // Release the key, keep the modifier.
    kb(t, false, MOD_META, KEY_Y)?;
    sleep_ms(200);
    ev.pump(&mut window, 100);
    expect_eq!(t, "q presses", ev.presses(KEY_Q), 0);
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")?;
    t.kill_all_windows();
    Ok(())
}

fn sub_shortcut_repeat(t: &mut Test) -> TestResult {
    let mut window = spawn_focused(t, "keybinds_test")?;
    let mut ev = Events::default();
    ev.pump(&mut window, 100);
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SUPER + Y", "q", &[("repeating", "true")])?;
    require_res!(
        t,
        "input:repeat_rate",
        set_option(t, "input:repeat_rate", "5")
    )?;
    require_res!(
        t,
        "input:repeat_delay",
        set_option(t, "input:repeat_delay", "200")
    )?;
    kb(t, true, MOD_META, KEY_Y)?;
    // Wait for one repeat.
    sleep_ms(210);
    kb(t, false, 0, KEY_Y)?;
    sleep_ms(450);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    let q = ev.presses(KEY_Q);
    // The press sends one shortcut immediately, a repeat sends another; the
    // final release stops the repeats.
    expect_that!(
        t,
        q == 2 || q == 3,
        &format!("q presses is 2 or 3 (got {q})")
    );
    unbind(t, "SUPER + Y")?;
    t.kill_all_windows();
    Ok(())
}

fn sub_shortcut_repeat_key_release(t: &mut Test) -> TestResult {
    let mut window = spawn_focused(t, "keybinds_test")?;
    let mut ev = Events::default();
    ev.pump(&mut window, 100);
    ev.clear();
    focus_window(t, "keybinds_test")?;
    bind_shortcut(t, "SUPER + Y", "q", &[("repeating", "true")])?;
    require_res!(
        t,
        "input:repeat_rate",
        set_option(t, "input:repeat_rate", "5")
    )?;
    require_res!(
        t,
        "input:repeat_delay",
        set_option(t, "input:repeat_delay", "200")
    )?;
    kb(t, true, MOD_META, KEY_Y)?;
    sleep_ms(210);
    // Release the key, keep the modifier. A repeat still running would add two more.
    kb(t, false, MOD_META, KEY_Y)?;
    sleep_ms(450);
    ev.pump(&mut window, 100);
    expect_eq!(t, "y presses", ev.presses(KEY_Y), 0);
    let q = ev.presses(KEY_Q);
    expect_that!(
        t,
        q == 2 || q == 3,
        &format!("q presses is 2 or 3 (got {q})")
    );
    // Release the modifier.
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")?;
    t.kill_all_windows();
    Ok(())
}

fn submap_is(t: &mut Test, name: &str) {
    expect_contains!(t, &format!("submap is {name}"), t.request("submap"), name);
}

fn sub_submap(t: &mut Test) -> TestResult {
    // Submap 1, no resets.
    tap(t, KEY_U, MOD_META);
    submap_is(t, "submap1");
    tap(t, KEY_O, 0);
    expect_that!(t, t.wait_until_windows(1), "o opened a window");
    submap_is(t, "submap1");
    // Submap 2 resets to submap 1.
    tap(t, KEY_U, 0);
    submap_is(t, "submap2");
    tap(t, KEY_O, 0);
    expect_that!(t, t.wait_until_windows(2), "o opened a second window");
    submap_is(t, "submap1");
    // Submap 3 resets to the default map.
    tap(t, KEY_I, 0);
    submap_is(t, "submap3");
    tap(t, KEY_O, 0);
    expect_that!(t, t.wait_until_windows(3), "o opened a third window");
    submap_is(t, "default");
    // Submap 1, reset by a bind.
    tap(t, KEY_U, MOD_META);
    submap_is(t, "submap1");
    tap(t, KEY_P, 0);
    submap_is(t, "default");

    // Submap 1 with an identical bind inside it.
    tap(t, KEY_U, MOD_META);
    submap_is(t, "submap1");
    tap(t, KEY_U, MOD_META);
    submap_is(t, "submap3");
    tap(t, KEY_O, 0);
    expect_that!(t, t.wait_until_windows(4), "o opened a fourth window");
    submap_is(t, "default");
    t.kill_all_windows();
    Ok(())
}

fn sub_submap_mouse_binds(t: &mut Test) -> TestResult {
    // Scroll and mouse button binds in a non-default submap must keep firing.
    flag_is_clear(t);
    require_res!(
        t,
        "binds:scroll_event_delay",
        set_option(t, "binds:scroll_event_delay", "0")
    )?;

    // Enter submap1 (SUPER + U); release with the modifiers cleared so the
    // modifier-less mouse binds match.
    keybind(t, true, MOD_META, KEY_U + XKB_OFFSET);
    keybind(t, false, 0, KEY_U + XKB_OFFSET);
    submap_is(t, "submap1");

    // Scroll.
    require_ok!(t, "scroll", scroll(t, 120))?;
    expect_that!(t, attempt_flag(t, FLAG, 20, 50), "scroll bind fired");

    // Mouse button.
    require_ok!(t, "button press", click(t, BTN_LEFT, true))?;
    require_ok!(t, "button release", click(t, BTN_LEFT, false))?;
    expect_that!(t, attempt_flag(t, FLAG, 20, 50), "button bind fired");

    // Back to the default submap.
    tap(t, KEY_P, 0);
    submap_is(t, "default");
    Ok(())
}

fn sub_submap_universal(t: &mut Test) -> TestResult {
    flag_is_clear(t);
    bind_flag(t, "SUPER + Y", &[("submap_universal", "true")])?;
    submap_is(t, "default");

    // The bind works in the default submap.
    kb(t, true, MOD_META, KEY_Y)?;
    kb(t, false, MOD_META, KEY_Y)?;
    expect_that!(
        t,
        attempt_flag(t, FLAG, 20, 50),
        "bind fired in the default submap"
    );

    // It works in submap1 too.
    keybind(t, true, MOD_META, KEY_U + XKB_OFFSET);
    keybind(t, false, MOD_META, KEY_U + XKB_OFFSET);
    submap_is(t, "submap1");
    kb(t, true, MOD_META, KEY_Y)?;
    kb(t, false, MOD_META, KEY_Y)?;
    expect_that!(t, attempt_flag(t, FLAG, 20, 50), "bind fired in submap1");

    // Back to the default submap.
    tap(t, KEY_P, 0);
    submap_is(t, "default");
    unbind(t, "SUPER + Y")
}

fn sub_binds_after_scroll(t: &mut Test) -> TestResult {
    // xkb codes of Alt_R and w.
    const ALT_R: u32 = 108;
    const W: u32 = 25;

    clear_flag(t, FLAG);
    bind_flag(t, "ALT + w", &[])?;

    // Press the bind before any scroll.
    require_ok!(t, "Alt_R press", keybind(t, true, 0, ALT_R))?;
    require_ok!(t, "w press", keybind(t, true, MOD_ALT, W))?;
    expect_that!(
        t,
        attempt_flag(t, FLAG, 20, 50),
        "bind fired before scrolling"
    );
    require_ok!(t, "w release", keybind(t, false, MOD_ALT, W))?;
    require_ok!(t, "Alt_R release", keybind(t, false, 0, ALT_R))?;

    // Scroll.
    require_ok!(t, "scroll", scroll(t, 120))?;
    require_ok!(t, "scroll", scroll(t, -120))?;
    require_ok!(t, "scroll", scroll(t, 120))?;

    // Press the bind after scrolling.
    require_ok!(t, "Alt_R press", keybind(t, true, 0, ALT_R))?;
    require_ok!(t, "w press", keybind(t, true, MOD_ALT, W))?;
    expect_that!(
        t,
        attempt_flag(t, FLAG, 20, 50),
        "bind fired after scrolling"
    );
    require_ok!(t, "w release", keybind(t, false, MOD_ALT, W))?;
    require_ok!(t, "Alt_R release", keybind(t, false, 0, ALT_R))?;

    clear_flag(t, FLAG);
    unbind(t, "ALT + w")
}

fn sub_per_device_keybind(t: &mut Test) -> TestResult {
    // Inclusive.
    flag_is_clear(t);
    bind_flag(
        t,
        "SUPER + Y",
        &[
            ("device_inclusive", "true"),
            ("device_list", "test-keyboard-1"),
        ],
    )?;
    kb(t, true, MOD_META, KEY_Y)?;
    expect_that!(
        t,
        attempt_flag(t, FLAG, 20, 50),
        "inclusive device bind fired"
    );
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")?;

    // Exclusive.
    flag_is_clear(t);
    bind_flag(
        t,
        "SUPER + Y",
        &[
            ("device_inclusive", "false"),
            ("device_list", "test-keyboard-1"),
        ],
    )?;
    kb(t, true, MOD_META, KEY_Y)?;
    expect_that!(
        t,
        flag_stays_absent(t, FLAG, 1000),
        "exclusive device bind did not fire for the excluded device"
    );
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")?;

    // With a description.
    flag_is_clear(t);
    bind_flag(
        t,
        "SUPER + Y",
        &[
            ("description", "test description"),
            ("device_inclusive", "true"),
            ("device_list", "test-keyboard-1"),
        ],
    )?;
    kb(t, true, MOD_META, KEY_Y)?;
    expect_that!(
        t,
        attempt_flag(t, FLAG, 20, 50),
        "described device bind fired"
    );
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")?;

    // A tag in the device list.
    flag_is_clear(t);
    bind_flag(
        t,
        "SUPER + Y",
        &[("device_inclusive", "true"), ("device_list", "test-tag")],
    )?;
    kb(t, true, MOD_META, KEY_Y)?;
    expect_that!(t, attempt_flag(t, FLAG, 20, 50), "tagged device bind fired");
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "SUPER + Y")
}

fn sub_unbind(t: &mut Test) -> TestResult {
    // The key string of a bind is normalised: spaces and case do not matter.
    flag_is_clear(t);
    bind_flag(
        t,
        "super     +   y",
        &[
            ("device_inclusive", "true"),
            ("device_list", "test-keyboard-1"),
        ],
    )?;
    kb(t, true, MOD_META, KEY_Y)?;
    expect_that!(
        t,
        attempt_flag(t, FLAG, 20, 50),
        "the bind with a loose key string fired"
    );
    kb(t, false, 0, KEY_Y)?;
    unbind(t, "super     +   y")?;

    // After removing it nothing fires.
    kb(t, true, MOD_META, KEY_Y)?;
    kb(t, false, 0, KEY_Y)?;
    expect_that!(
        t,
        flag_stays_absent(t, FLAG, 1000),
        "the removed bind does not fire"
    );
    Ok(())
}

fn ordered_sub_chord_deferral(t: &mut Test) -> TestResult {
    let names = ["overlap-x", "overlap-d", "overlap-long"];
    for n in names {
        clear_flag(t, n);
    }
    let result = ordered_sub_chord_deferral_body(t, &names);
    for keys in ["SUPER + X", "SUPER + D", "SUPER + X + D + F"] {
        let _ = remove_bind(t, keys);
    }
    for n in names {
        clear_flag(t, n);
    }
    result
}

fn counts(t: &mut Test, names: &[&str], expected: &str) {
    let result = counts_settle(t, names, expected);
    expect_res!(t, &format!("counters {expected}"), result);
}

fn ordered_sub_chord_deferral_body(t: &mut Test, names: &[&str; 3]) -> TestResult {
    require_res!(
        t,
        "bind SUPER + X",
        add_exec_bind(t, "SUPER + X", &count_cmd(names[0]), &[])
    )?;
    require_res!(
        t,
        "bind SUPER + D",
        add_exec_bind(t, "SUPER + D", &count_cmd(names[1]), &[])
    )?;
    require_res!(
        t,
        "bind SUPER + X + D + F",
        add_exec_bind(t, "SUPER + X + D + F", &count_cmd(names[2]), &[])
    )?;

    kb(t, true, MOD_META, KEY_X)?;
    counts(t, names, "0:0:0");
    kb(t, false, 0, KEY_X)?;
    counts(t, names, "1:0:0");

    // Without X held first, D cannot extend the longer chord and fires immediately.
    kb(t, true, MOD_META, KEY_D)?;
    counts(t, names, "1:1:0");
    kb(t, false, 0, KEY_D)?;
    counts(t, names, "1:1:0");

    kb(t, true, MOD_META, KEY_X)?;
    counts(t, names, "1:1:0");
    kb(t, true, MOD_META, KEY_D)?;
    counts(t, names, "1:1:0");
    kb(t, true, MOD_META, KEY_F)?;
    counts(t, names, "1:1:1");
    kb(t, false, MOD_META, KEY_F)?;
    kb(t, false, MOD_META, KEY_D)?;
    kb(t, false, 0, KEY_X)?;
    counts(t, names, "1:1:1");
    Ok(())
}

fn modifier_release_bind_shadowing(t: &mut Test) -> TestResult {
    let names = ["alt-release", "alt-p"];
    for n in names {
        clear_flag(t, n);
    }
    let result = modifier_release_bind_shadowing_body(t, &names);
    for keys in ["ALT + ALT_L", "ALT + P"] {
        let _ = remove_bind(t, keys);
    }
    for n in names {
        clear_flag(t, n);
    }
    result
}

fn modifier_release_bind_shadowing_body(t: &mut Test, names: &[&str; 2]) -> TestResult {
    require_res!(
        t,
        "release bind ALT + ALT_L",
        add_exec_bind(
            t,
            "ALT + ALT_L",
            &count_cmd(names[0]),
            &[("release", "true")]
        )
    )?;
    require_res!(
        t,
        "bind ALT + P",
        add_exec_bind(t, "ALT + P", &count_cmd(names[1]), &[])
    )?;

    kb(t, true, 0, KEY_LEFTALT)?;
    counts(t, names, "0:0");
    kb(t, true, MOD_ALT, KEY_P)?;
    counts(t, names, "0:1");
    kb(t, false, MOD_ALT, KEY_P)?;
    kb(t, false, 0, KEY_LEFTALT)?;
    counts(t, names, "0:1");

    kb(t, true, 0, KEY_LEFTALT)?;
    kb(t, false, 0, KEY_LEFTALT)?;
    counts(t, names, "1:1");
    Ok(())
}

fn modifier_release_bind_after_scroll(t: &mut Test) -> TestResult {
    let names = ["scroll-release", "scroll-bind"];
    for n in names {
        clear_flag(t, n);
    }
    let result = modifier_release_bind_after_scroll_body(t, &names);
    for keys in ["Super_L", "SUPER + mouse_up"] {
        let _ = remove_bind(t, keys);
    }
    for n in names {
        clear_flag(t, n);
    }
    result
}

fn modifier_release_bind_after_scroll_body(t: &mut Test, names: &[&str; 2]) -> TestResult {
    require_res!(
        t,
        "binds:scroll_event_delay",
        set_option(t, "binds:scroll_event_delay", "0")
    )?;
    // The base configuration binds SUPER + mouse_up; replace it.
    let _ = remove_bind(t, "SUPER + mouse_up");
    require_res!(
        t,
        "release bind Super_L",
        add_exec_bind(t, "Super_L", &count_cmd(names[0]), &[("release", "true")])
    )?;
    require_res!(
        t,
        "bind SUPER + mouse_up",
        add_exec_bind(t, "SUPER + mouse_up", &count_cmd(names[1]), &[])
    )?;

    kb(t, true, MOD_META, KEY_LEFTMETA)?;
    counts(t, names, "0:0");
    require_ok!(t, "scroll", scroll(t, -120))?;
    counts(t, names, "0:1");
    kb(t, false, 0, KEY_LEFTMETA)?;
    counts(t, names, "0:1");

    kb(t, true, 0, KEY_LEFTMETA)?;
    counts(t, names, "0:1");
    kb(t, false, 0, KEY_LEFTMETA)?;
    counts(t, names, "1:1");
    Ok(())
}

fn mouse_release_bind_shadowing(t: &mut Test) -> TestResult {
    let names = ["mouse-press", "mouse-release"];
    for n in names {
        clear_flag(t, n);
    }
    let result = mouse_release_bind_shadowing_body(t, &names);
    let _ = remove_bind(t, "mouse:275");
    for n in names {
        clear_flag(t, n);
    }
    result
}

fn mouse_release_bind_shadowing_body(t: &mut Test, names: &[&str; 2]) -> TestResult {
    require_res!(
        t,
        "bind mouse:275",
        add_exec_bind(t, "mouse:275", &count_cmd(names[0]), &[])
    )?;
    require_res!(
        t,
        "release bind mouse:275",
        add_exec_bind(t, "mouse:275", &count_cmd(names[1]), &[("release", "true")])
    )?;

    require_ok!(t, "button press", click(t, BTN_SIDE, true))?;
    counts(t, names, "1:0");
    require_ok!(t, "button release", click(t, BTN_SIDE, false))?;
    counts(t, names, "1:1");

    require_ok!(t, "button press", click(t, BTN_SIDE, true))?;
    counts(t, names, "2:1");
    // Releasing an unrelated key must not shadow the held button's release bind.
    kb(t, true, 0, KEY_F24)?;
    kb(t, false, 0, KEY_F24)?;
    counts(t, names, "2:1");
    require_ok!(t, "button release", click(t, BTN_SIDE, false))?;
    counts(t, names, "2:2");
    Ok(())
}

fn lua_dispatcher_strings(_t: &mut Test) -> TestResult {
    Ok(())
}

/// The bind listing names each bind's dispatcher and argument.
fn bind_listing_dispatcher_strings(t: &mut Test) -> TestResult {
    let result = bind_listing_body(t);
    let _ = remove_bind(t, "SUPER + F24");
    result
}

fn bind_listing_body(t: &mut Test) -> TestResult {
    require_res!(
        t,
        "bind SUPER + F24 exec",
        add_exec_bind(t, "SUPER + F24", "true", &[])
    )?;
    let listing = t.request("binds");
    require_contains!(
        t,
        "exec bind in the listing",
        listing,
        "dispatcher: exec\n\targ: true"
    )?;
    unbind(t, "SUPER + F24")?;

    require_res!(
        t,
        "bind SUPER + F24 killactive",
        add_bind(t, "SUPER + F24", "killactive", "", &[])
    )?;
    let listing = t.request("binds");
    require_contains!(
        t,
        "killactive bind in the listing",
        listing,
        "dispatcher: killactive"
    )?;
    unbind(t, "SUPER + F24")?;

    let listing = t.request("binds");
    expect_not_contains_listing(t, &listing);
    Ok(())
}

fn expect_not_contains_listing(t: &mut Test, listing: &str) {
    expect_not_contains!(
        t,
        "removed bind is gone from the listing",
        listing,
        "key: F24"
    );
}
