// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Keyboard event handling: the keyboard event handler stack, release binds,
//! ordered chords and key state shared between keyboards.
//!
//! Bind handlers count their triggers by appending a line to a counter file
//! in the instance's scratch directory (`exec` binds), and the probe's
//! keyboard event recorder reports which key events were forwarded to clients.

use hyperwm_acceptance::{InstanceOptions, Need, Suite, Test, TestCase, TestResult};

use crate::util::key::*;
use crate::util::*;

/// The suite `keyboard_input`.
pub fn suite() -> Suite {
    Suite {
        name: "keyboard_input",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("keyboard_event_handler", keyboard_event_handler).needs(Need::Probe),
            TestCase::new("release_bind_consumption", release_bind_consumption).needs(Need::Probe),
            TestCase::new("ordered_chord_consumption", ordered_chord_consumption)
                .needs(Need::Probe),
            TestCase::new(
                "ordered_chord_rejects_reordered_prefix",
                ordered_chord_rejects_reordered_prefix,
            )
            .needs(Need::Probe),
            TestCase::new("ordered_release_chord", ordered_release_chord).needs(Need::Probe),
            TestCase::new(
                "non_consuming_chord_preserves_order",
                non_consuming_chord_preserves_order,
            )
            .needs(Need::Probe),
            TestCase::new("virtual_keyboard_key_state", virtual_keyboard_key_state)
                .needs(Need::Probe),
        ],
    }
}

/// A key event through the first test keyboard, for an evdev key code.
fn keyboard_key(t: &hyperwm_acceptance::Instance, pressed: bool, evdev: u32) -> String {
    keybind(t, pressed, 0, evdev + XKB_OFFSET)
}

/// The probe command that compares the recorded events with `(evdev code,
/// state)` pairs, state 1 for a press and 0 for a release.
fn expect_events_cmd(events: &[(u32, u8)]) -> String {
    let mut cmd = String::from("expect_keyboard_events");
    for (code, state) in events {
        cmd.push_str(&format!(" {code} {state}"));
    }
    cmd
}

/// Checks the recorded keyboard events.
fn expect_events(t: &mut Test, events: &[(u32, u8)]) {
    let reply = t.probe(&expect_events_cmd(events));
    expect_ok!(t, &format!("recorded keyboard events {events:?}"), &reply);
}

/// Checks a trigger counter file.
fn expect_count(t: &mut Test, name: &str, expected: usize) {
    let result = counts_settle(t, &[name], &expected.to_string());
    expect_res!(t, &format!("counter {name} is {expected}"), result);
}

/// Runs a test body, then removes the recorder and the binds it added.
fn with_cleanup(
    t: &mut Test,
    body: fn(&mut Test) -> TestResult,
    keys: &[&str],
    counters: &[&str],
) -> TestResult {
    let result = body(t);
    t.probe("remove_keyboard_event_recorder");
    for k in keys {
        let _ = remove_bind(t, k);
    }
    for c in counters {
        clear_flag(t, c);
    }
    result
}

fn keyboard_event_handler(t: &mut Test) -> TestResult {
    with_cleanup(t, keyboard_event_handler_body, &[], &[])
}

fn keyboard_event_handler_body(t: &mut Test) -> TestResult {
    let xkb = KEY_F24 + XKB_OFFSET;
    let pairs = [(KEY_F24, 1), (KEY_F24, 0)];

    require_res!(
        t,
        "remove recorder",
        probe_ok(t, "remove_keyboard_event_recorder"),
    )?;
    require_res!(
        t,
        "register recorder",
        probe_ok(t, "register_keyboard_event_recorder"),
    )?;

    require_ok!(t, "press", &keybind(t, true, 0, xkb))?;
    require_ok!(t, "release", &keybind(t, false, 0, xkb))?;
    let reply = t.probe(&expect_events_cmd(&pairs));
    require_ok!(t, "recorder saw press and release", &reply)?;

    // A removed recorder stops recording: the earlier events stay as they were.
    require_res!(
        t,
        "remove recorder",
        probe_ok(t, "remove_keyboard_event_recorder"),
    )?;
    require_ok!(t, "press", &keybind(t, true, 0, xkb))?;
    require_ok!(t, "release", &keybind(t, false, 0, xkb))?;
    let reply = t.probe(&expect_events_cmd(&pairs));
    require_ok!(t, "removed recorder keeps its old events", &reply)?;
    Ok(())
}

fn release_bind_consumption(t: &mut Test) -> TestResult {
    let bind = format!("code:{}", KEY_F24 + XKB_OFFSET);
    // Flags of the release bind and whether the key is still forwarded to
    // clients.
    let cases: [(&[(&str, &str)], bool); 3] = [
        (&[("release", "true")], false),
        (&[("release", "true"), ("non_consuming", "true")], true),
        (&[("release", "true"), ("auto_consuming", "true")], true),
    ];
    for (flags, forwarded) in cases {
        let result = release_bind_case(t, &bind, flags, forwarded);
        t.probe("remove_keyboard_event_recorder");
        let _ = remove_bind(t, &bind);
        clear_flag(t, "release-count");
        result?;
    }
    Ok(())
}

fn release_bind_case(
    t: &mut Test,
    bind: &str,
    flags: &[(&str, &str)],
    forwarded: bool,
) -> TestResult {
    clear_flag(t, "release-count");
    require_res!(
        t,
        &format!("bind {bind} with {flags:?}"),
        add_exec_bind(t, bind, &count_cmd("release-count"), flags),
    )?;
    require_res!(
        t,
        "register recorder",
        probe_ok(t, "register_keyboard_event_recorder"),
    )?;

    // Consumption is decided on press, before the release handler runs.
    expect_ok!(t, "press", &keyboard_key(t, true, KEY_F24));
    expect_count(t, "release-count", 0);
    expect_events(t, if forwarded { &[(KEY_F24, 1)] } else { &[] });
    expect_ok!(t, "release", &keyboard_key(t, false, KEY_F24));
    expect_count(t, "release-count", 1);
    expect_events(
        t,
        if forwarded {
            &[(KEY_F24, 1), (KEY_F24, 0)]
        } else {
            &[]
        },
    );
    Ok(())
}

fn ordered_chord_consumption(t: &mut Test) -> TestResult {
    with_cleanup(
        t,
        ordered_chord_consumption_body,
        &["TAB + T"],
        &["chord-count"],
    )
}

fn ordered_chord_consumption_body(t: &mut Test) -> TestResult {
    clear_flag(t, "chord-count");
    require_res!(
        t,
        "bind TAB + T",
        add_exec_bind(t, "TAB + T", &count_cmd("chord-count"), &[]),
    )?;
    require_res!(
        t,
        "register recorder",
        probe_ok(t, "register_keyboard_event_recorder"),
    )?;

    // The prefix is consumed even when the chord is not completed.
    expect_ok!(t, "press TAB", &keyboard_key(t, true, KEY_TAB));
    expect_count(t, "chord-count", 0);
    expect_events(t, &[]);
    expect_ok!(t, "release TAB", &keyboard_key(t, false, KEY_TAB));
    expect_count(t, "chord-count", 0);
    expect_events(t, &[]);

    // An unrelated key is forwarded while the prefix is held, without firing
    // the bind.
    expect_ok!(t, "press TAB", &keyboard_key(t, true, KEY_TAB));
    expect_ok!(t, "press X", &keyboard_key(t, true, KEY_X));
    expect_count(t, "chord-count", 0);
    expect_events(t, &[(KEY_X, 1)]);
    expect_ok!(t, "release X", &keyboard_key(t, false, KEY_X));
    expect_ok!(t, "release TAB", &keyboard_key(t, false, KEY_TAB));
    expect_count(t, "chord-count", 0);
    expect_events(t, &[(KEY_X, 1), (KEY_X, 0)]);
    require_res!(
        t,
        "register recorder",
        probe_ok(t, "register_keyboard_event_recorder"),
    )?;

    // A trailing key on its own is forwarded.
    expect_ok!(t, "press T", &keyboard_key(t, true, KEY_T));
    expect_count(t, "chord-count", 0);
    expect_events(t, &[(KEY_T, 1)]);
    expect_ok!(t, "release T", &keyboard_key(t, false, KEY_T));
    expect_events(t, &[(KEY_T, 1), (KEY_T, 0)]);

    // Completing the chord fires exactly once and consumes the final press.
    expect_ok!(t, "press TAB", &keyboard_key(t, true, KEY_TAB));
    expect_count(t, "chord-count", 0);
    expect_ok!(t, "press T", &keyboard_key(t, true, KEY_T));
    expect_count(t, "chord-count", 1);
    expect_events(t, &[(KEY_T, 1), (KEY_T, 0)]);
    expect_ok!(t, "release T", &keyboard_key(t, false, KEY_T));
    expect_ok!(t, "release TAB", &keyboard_key(t, false, KEY_TAB));
    expect_count(t, "chord-count", 1);
    expect_events(t, &[(KEY_T, 1), (KEY_T, 0)]);
    Ok(())
}

fn ordered_chord_rejects_reordered_prefix(t: &mut Test) -> TestResult {
    with_cleanup(
        t,
        ordered_chord_rejects_reordered_prefix_body,
        &["A + B + C"],
        &["chord-count"],
    )
}

fn ordered_chord_rejects_reordered_prefix_body(t: &mut Test) -> TestResult {
    clear_flag(t, "chord-count");
    require_res!(
        t,
        "bind A + B + C",
        add_exec_bind(t, "A + B + C", &count_cmd("chord-count"), &[]),
    )?;

    // Having all keys held is insufficient: the prefix must be pressed in order.
    expect_ok!(t, "press B", &keyboard_key(t, true, KEY_B));
    expect_ok!(t, "press A", &keyboard_key(t, true, KEY_A));
    expect_ok!(t, "press C", &keyboard_key(t, true, KEY_C));
    expect_count(t, "chord-count", 0);
    expect_ok!(t, "release C", &keyboard_key(t, false, KEY_C));
    expect_ok!(t, "release A", &keyboard_key(t, false, KEY_A));
    expect_ok!(t, "release B", &keyboard_key(t, false, KEY_B));
    expect_count(t, "chord-count", 0);

    // A fresh, correctly ordered chord still works after the rejected attempt.
    expect_ok!(t, "press A", &keyboard_key(t, true, KEY_A));
    expect_ok!(t, "press B", &keyboard_key(t, true, KEY_B));
    expect_count(t, "chord-count", 0);
    expect_ok!(t, "press C", &keyboard_key(t, true, KEY_C));
    expect_count(t, "chord-count", 1);
    expect_ok!(t, "release C", &keyboard_key(t, false, KEY_C));
    expect_ok!(t, "release B", &keyboard_key(t, false, KEY_B));
    expect_ok!(t, "release A", &keyboard_key(t, false, KEY_A));
    expect_count(t, "chord-count", 1);
    Ok(())
}

fn ordered_release_chord(t: &mut Test) -> TestResult {
    with_cleanup(
        t,
        ordered_release_chord_body,
        &["A + B + C"],
        &["chord-count"],
    )
}

fn ordered_release_chord_body(t: &mut Test) -> TestResult {
    clear_flag(t, "chord-count");
    require_res!(
        t,
        "release bind A + B + C",
        add_exec_bind(
            t,
            "A + B + C",
            &count_cmd("chord-count"),
            &[("release", "true")],
        ),
    )?;

    // An out-of-order prefix must not arm the release bind.
    expect_ok!(t, "press B", &keyboard_key(t, true, KEY_B));
    expect_ok!(t, "press A", &keyboard_key(t, true, KEY_A));
    expect_ok!(t, "press C", &keyboard_key(t, true, KEY_C));
    expect_count(t, "chord-count", 0);
    expect_ok!(t, "release A", &keyboard_key(t, false, KEY_A));
    expect_ok!(t, "release B", &keyboard_key(t, false, KEY_B));
    expect_count(t, "chord-count", 0);
    expect_ok!(t, "release C", &keyboard_key(t, false, KEY_C));
    expect_count(t, "chord-count", 0);

    // Releasing the prefix first must preserve a correctly armed release bind.
    expect_ok!(t, "press A", &keyboard_key(t, true, KEY_A));
    expect_ok!(t, "press B", &keyboard_key(t, true, KEY_B));
    expect_ok!(t, "press C", &keyboard_key(t, true, KEY_C));
    expect_count(t, "chord-count", 0);
    expect_ok!(t, "release A", &keyboard_key(t, false, KEY_A));
    expect_ok!(t, "release B", &keyboard_key(t, false, KEY_B));
    expect_count(t, "chord-count", 0);
    expect_ok!(t, "release C", &keyboard_key(t, false, KEY_C));
    expect_count(t, "chord-count", 1);
    Ok(())
}

fn non_consuming_chord_preserves_order(t: &mut Test) -> TestResult {
    with_cleanup(
        t,
        non_consuming_chord_preserves_order_body,
        &["A + B + C"],
        &["chord-count"],
    )
}

fn non_consuming_chord_preserves_order_body(t: &mut Test) -> TestResult {
    clear_flag(t, "chord-count");
    require_res!(
        t,
        "non-consuming bind A + B + C",
        add_exec_bind(
            t,
            "A + B + C",
            &count_cmd("chord-count"),
            &[("non_consuming", "true")],
        ),
    )?;
    require_res!(
        t,
        "register recorder",
        probe_ok(t, "register_keyboard_event_recorder"),
    )?;

    expect_ok!(t, "press B", &keyboard_key(t, true, KEY_B));
    expect_ok!(t, "press A", &keyboard_key(t, true, KEY_A));
    expect_ok!(t, "press C", &keyboard_key(t, true, KEY_C));
    expect_count(t, "chord-count", 0);
    expect_events(t, &[(KEY_B, 1), (KEY_A, 1), (KEY_C, 1)]);
    expect_ok!(t, "release C", &keyboard_key(t, false, KEY_C));
    expect_ok!(t, "release A", &keyboard_key(t, false, KEY_A));
    expect_ok!(t, "release B", &keyboard_key(t, false, KEY_B));
    expect_count(t, "chord-count", 0);
    expect_events(
        t,
        &[
            (KEY_B, 1),
            (KEY_A, 1),
            (KEY_C, 1),
            (KEY_C, 0),
            (KEY_A, 0),
            (KEY_B, 0),
        ],
    );

    // Reset only after releasing all keys: the recorder owns forwarded keys
    // until release.
    require_res!(
        t,
        "register recorder",
        probe_ok(t, "register_keyboard_event_recorder"),
    )?;
    expect_ok!(t, "press A", &keyboard_key(t, true, KEY_A));
    expect_events(t, &[(KEY_A, 1)]);
    expect_ok!(t, "press B", &keyboard_key(t, true, KEY_B));
    expect_count(t, "chord-count", 0);
    expect_events(t, &[(KEY_A, 1), (KEY_B, 1)]);
    expect_ok!(t, "press C", &keyboard_key(t, true, KEY_C));
    expect_count(t, "chord-count", 1);
    expect_events(t, &[(KEY_A, 1), (KEY_B, 1), (KEY_C, 1)]);
    expect_ok!(t, "release C", &keyboard_key(t, false, KEY_C));
    expect_ok!(t, "release B", &keyboard_key(t, false, KEY_B));
    expect_ok!(t, "release A", &keyboard_key(t, false, KEY_A));
    expect_count(t, "chord-count", 1);
    expect_events(
        t,
        &[
            (KEY_A, 1),
            (KEY_B, 1),
            (KEY_C, 1),
            (KEY_C, 0),
            (KEY_B, 0),
            (KEY_A, 0),
        ],
    );
    Ok(())
}

/// Key state is shared between physical keyboards but not with a virtual
/// keyboard; the probe creates the devices and checks the pressed keys.
fn virtual_keyboard_key_state(t: &mut Test) -> TestResult {
    let reply = t.probe("vkb");
    if reply == "ok" {
        t.pass("virtual keyboard key state");
        Ok(())
    } else {
        Err(t.fail(format!("vkb tests failed, the probe returned:\n{reply}")))
    }
}
