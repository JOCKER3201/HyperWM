// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `wl_keyboard.modifiers` on focus: when a client gains keyboard focus, the
//! locked modifiers of every keyboard of the seat are merged into the event.

use hyperwm_acceptance::{
    Client, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check_eq, require_ok,
};

use crate::support::{STEP, dispatch_ok, start_client};

const CLIENT: &str = "hyperwm-test-keyboard-modifiers";

pub fn suite() -> Suite {
    Suite {
        name: "keyboard_modifiers",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "keyboard_modifiers_merged_on_focus",
                keyboard_modifiers_merged_on_focus,
            )
            .needs(Need::Probe),
        ],
    }
}

/// The locked modifier mask of the last `wl_keyboard.modifiers` event.
fn locked_mods(client: &mut Client) -> Option<u32> {
    if !client.send("get") {
        return None;
    }
    client.next_line(STEP)?.trim().parse().ok()
}

fn keyboard_modifiers_merged_on_focus(t: &mut Test) -> TestResult {
    t.log("keyboard modifiers merged on focus");
    let result = merged_on_focus(t);
    // Leave both test keyboards without modifiers for the next test.
    for keyboard in 0..2 {
        let _ = t.probe(&format!("set_mods {keyboard} 0 0 0 0"));
    }
    result
}

fn merged_on_focus(t: &mut Test) -> TestResult {
    let mut client = start_client(t, CLIENT, true)?;
    let pid = client.pid();
    dispatch_ok(t, &format!("focuswindow pid:{pid}"))?;

    let locked = locked_mods(&mut client);
    check_eq!(t, locked, Some(0));

    // Take the keyboard focus away, then set different locked modifiers on
    // the two keyboards.
    let reply = t.probe("nullfocus");
    require_ok!(t, reply);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let reply = t.probe("set_mods 0 0 0 2 0");
    require_ok!(t, reply);
    let reply = t.probe("set_mods 1 0 0 16 0");
    require_ok!(t, reply);

    dispatch_ok(t, &format!("focuswindow pid:{pid}"))?;
    std::thread::sleep(std::time::Duration::from_millis(50));

    let locked = locked_mods(&mut client);
    t.log(format!("the client reports locked modifiers {locked:?}"));
    // 2 (caps lock) from the first keyboard plus 16 (num lock) from the second.
    check_eq!(t, locked, Some(18));
    Ok(())
}
