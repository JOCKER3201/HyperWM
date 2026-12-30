// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `zwp_keyboard_shortcuts_inhibit_manager_v1`: while a focused client
//! inhibits shortcuts, key binds and gestures do not fire, except the ones
//! that opt out (`dont_inhibit` for binds, `disable_inhibit` for gestures).

use std::time::Duration;

use hyperwm_acceptance::{
    InstanceOptions, Need, Suite, Test, TestCase, TestResult, check_contains, check_eq,
    check_not_contains, check_ok, require, require_ok,
};

use crate::support::{STEP, config_ok, dispatch_ok, start_client, take_flag, wait_flag};

const CLIENT: &str = "hyperwm-test-shortcut-inhibitor";

/// The key of the test binds: the `SUPER + Y` chord, delivered to the
/// compositor as modifier 7 and key code 29 by the probe.
const BIND_KEYS: &str = "SUPER + Y";

pub fn suite() -> Suite {
    Suite {
        name: "shortcut_inhibitor",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("shortcut_inhibitor", shortcut_inhibitor).needs(Need::Probe)],
    }
}

fn shortcut_inhibitor(t: &mut Test) -> TestResult {
    t.kill_all_windows();
    let mut client = start_client(t, CLIENT, &[], true)?;
    dispatch_ok(t, &format!("focuswindow pid:{}", client.pid()))?;
    require!(t, client.send("on"), "the client takes the 'on' command");
    require!(
        t,
        client.wait_line("inhibiting", STEP).is_some(),
        "the compositor activates the shortcut inhibitor"
    );

    let flag = t.scratch_dir().join("shortcut-inhibitor.flag");
    let touch = format!("touch '{}'", flag.display());

    t.log("Testing keybinds");

    // Wait until no flag is left over from an earlier step.
    let mut clean = false;
    for _ in 0..20 {
        if !take_flag(&flag) {
            clean = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    check_eq!(t, clean, true);

    // A basic keybind must not fire while shortcuts are inhibited.
    let result = t.config().bind(BIND_KEYS, "exec", &touch);
    config_ok(t, "bind", result)?;
    let result = t.config().apply();
    config_ok(t, "apply", result)?;
    let reply = t.probe("keybind 1 7 29");
    check_ok!(t, reply);
    check_eq!(t, wait_flag(&flag, 20, Duration::from_millis(50)), false);
    let reply = t.probe("keybind 0 0 29");
    check_ok!(t, reply);
    let result = t.config().unbind(BIND_KEYS).map(|_| ());
    config_ok(t, "unbind", result)?;
    let result = t.config().apply();
    config_ok(t, "apply", result)?;

    // A bind with dont_inhibit fires regardless.
    check_eq!(t, take_flag(&flag), false);
    let result = t.config().push_list(
        "binds",
        &[
            ("keys", BIND_KEYS),
            ("dispatcher", "exec"),
            ("arg", &touch),
            ("dont_inhibit", "true"),
        ],
    );
    config_ok(t, "push the dont_inhibit bind", result)?;
    let result = t.config().apply();
    config_ok(t, "apply", result)?;
    let reply = t.probe("keybind 1 7 29");
    check_ok!(t, reply);
    // Waiting for a bind that must fire: allow for a loaded machine.
    check_eq!(t, wait_flag(&flag, 100, Duration::from_millis(50)), true);
    let reply = t.probe("keybind 0 0 29");
    check_ok!(t, reply);
    let result = t.config().unbind(BIND_KEYS).map(|_| ());
    config_ok(t, "unbind", result)?;
    let result = t.config().apply();
    config_ok(t, "apply", result)?;

    t.log("Testing gestures");

    // A basic gesture (three fingers right: float) is inhibited.
    let reply = t.probe("gesture right 3");
    require_ok!(t, reply);
    let active = t.request("activewindow");
    check_not_contains!(t, active, "floating: 1");

    // A gesture with disable_inhibit (two fingers right: float) still fires.
    let reply = t.probe("gesture right 2");
    require_ok!(t, reply);
    let active = t.request("activewindow");
    check_contains!(t, active, "floating: 1");
    Ok(())
}
