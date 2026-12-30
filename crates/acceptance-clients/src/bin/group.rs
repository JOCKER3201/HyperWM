// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `clients` group: self-tests of `hyperwm-test-window` and
//! `hyperwm-test-layer` against a running compositor.

use std::time::Duration;

use hyperwm_acceptance::{
    InstanceOptions, Need, Suite, Test, TestCase, TestResult, check, check_contains, check_eq,
    group_main, require,
};

const WAIT: Duration = Duration::from_secs(5);

fn main() {
    std::process::exit(group_main("clients", suites()));
}

fn suites() -> Vec<Suite> {
    vec![
        Suite {
            name: "window_client",
            options: InstanceOptions::default,
            tests: vec![
                TestCase::new("maps_with_class_and_title", maps_with_class_and_title),
                TestCase::new("reports_configure", reports_configure),
                TestCase::new("title_command", title_command),
                TestCase::new("fullscreen_request", fullscreen_request),
                TestCase::new("size_option_without_configure_size", size_option),
                TestCase::new("killwindow_ends_the_process", killwindow_ends_the_process),
                TestCase::new("kill_right_after_spawn", kill_right_after_spawn),
                TestCase::new("quit_command", quit_command),
                TestCase::new("spawn_child_has_the_parent_pid", spawn_child),
                TestCase::new("keyboard_events_from_the_probe", keyboard_events).needs(Need::Probe),
                TestCase::new("pointer_events_from_the_probe", pointer_events).needs(Need::Probe),
            ],
        },
        Suite {
            name: "layer_client",
            options: InstanceOptions::default,
            tests: vec![
                TestCase::new("appears_in_layers", layer_appears),
                TestCase::new("reserves_its_zone", layer_reserves_zone),
                TestCase::new("zone_command", layer_zone_command),
                TestCase::new("quit_command", layer_quit),
            ],
        },
    ]
}

fn parent_pid(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is in parentheses and may contain spaces.
    let after = stat.rsplit_once(')')?.1;
    after.split_whitespace().nth(1)?.parse().ok()
}

fn maps_with_class_and_title(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-a", &["--title", "hello title"]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    let clients = t.request("clients");
    check_contains!(t, clients, "class: clients-a");
    check_contains!(t, clients, "title: hello title");
    check_eq!(t, t.window_count(), 1);
    Ok(())
}

fn reports_configure(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-b", &[]) else {
        return Err(t.fail("the window did not map"));
    };
    let line = w.wait_line("configure ", WAIT);
    require!(t, line.is_some(), "a configure line arrives");
    let line = line.unwrap();
    let words: Vec<&str> = line.split_whitespace().collect();
    check_eq!(t, words.len(), 4);
    let width: i32 = words.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
    let height: i32 = words.get(2).and_then(|v| v.parse().ok()).unwrap_or(0);
    check!(
        t,
        width > 0 && height > 0,
        "configure size {width}x{height} is positive"
    );
    Ok(())
}

fn title_command(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-c", &[]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    w.send("title renamed window");
    let changed = t.wait_for(WAIT, || {
        t.request("clients").contains("title: renamed window")
    });
    check!(t, changed, "the title change reaches the compositor");
    Ok(())
}

fn fullscreen_request(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-d", &[]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    w.send("fullscreen");
    let mut seen = false;
    for _ in 0..10 {
        match w.wait_line("configure ", WAIT) {
            Some(line) if line.contains("fullscreen") => {
                seen = true;
                break;
            }
            Some(_) => {}
            None => break,
        }
    }
    check!(
        t,
        seen,
        "a configure with the fullscreen state follows the request"
    );
    Ok(())
}

fn size_option(t: &mut Test) -> TestResult {
    // The first buffer has the requested size when the compositor does not
    // dictate one; the window must at least map with it and report ready.
    let Some(mut w) = t.spawn_window("clients-e", &["--size", "321x123"]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    Ok(())
}

fn killwindow_ends_the_process(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-f", &[]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    check!(t, t.kill_all_windows(), "the compositor closes the window");
    let code = w.wait_exit(WAIT);
    t.log(format!("exit status after killwindow: {code:?}"));
    check!(t, code.is_some(), "the client process ends");
    Ok(())
}

/// A close request that reaches the window before it printed `ready` (or
/// while it is still mapping) must still end the process. The delay between
/// the window appearing in `clients` and the close request is varied so that
/// the request lands at different points of the client's start-up sequence
/// (before the first configure is acknowledged, between the round trips,
/// right after `ready`, and well after it).
fn kill_right_after_spawn(t: &mut Test) -> TestResult {
    const DELAYS_MS: [u64; 10] = [0, 0, 1, 2, 3, 5, 8, 13, 25, 60];
    for (round, delay) in DELAYS_MS.iter().enumerate() {
        let Some(mut w) = t.spawn_window("clients-kill", &[]) else {
            return Err(t.fail("the window did not map"));
        };
        if *delay > 0 {
            std::thread::sleep(Duration::from_millis(*delay));
        }
        check!(
            t,
            t.kill_all_windows(),
            "round {round} (delay {delay} ms): the window closes"
        );
        let code = w.wait_exit(WAIT);
        check!(
            t,
            code.is_some(),
            "round {round} (delay {delay} ms): the client process ends"
        );
    }
    Ok(())
}

fn quit_command(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-g", &[]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    w.send("quit");
    check_eq!(t, w.wait_exit(WAIT), Some(0));
    check!(t, t.wait_until_windows(0), "the window is gone");
    Ok(())
}

fn spawn_child(t: &mut Test) -> TestResult {
    let Some(mut parent) = t.spawn_window("clients-parent", &[]) else {
        return Err(t.fail("the parent window did not map"));
    };
    check!(
        t,
        parent.wait_line("ready", WAIT).is_some(),
        "parent reports ready"
    );
    parent.send("spawn-child --class clients-child --title 'child window'");
    let line = parent.wait_line("child ", WAIT);
    require!(t, line.is_some(), "the parent reports the child pid");
    let pid: i32 = line
        .unwrap()
        .trim_start_matches("child ")
        .trim()
        .parse()
        .unwrap_or(0);
    check!(t, pid > 0, "child pid {pid} is valid");
    check_eq!(t, parent_pid(pid), Some(parent.pid()));
    check!(t, t.wait_until_windows(2), "the child window maps");
    let clients = t.request("clients");
    check_contains!(t, clients, "class: clients-child");
    check_contains!(t, clients, format!("pid: {pid}"));
    Ok(())
}

fn keyboard_events(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-kbd", &[]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    // The keyboard enter arrives while the window maps, before `ready`.
    let entered = w.lines_so_far().iter().any(|l| l == "keyboard-enter");
    check!(t, entered, "the window got keyboard focus");
    let pressed = t.probe("keybind 1 0 30");
    let released = t.probe("keybind 0 0 30");
    t.log(format!("probe replies: {pressed:?} {released:?}"));
    // The probe takes keycodes in the compositor's offset form (evdev + 8).
    check!(
        t,
        w.wait_line("key 22 pressed", WAIT).is_some(),
        "the key press reaches the window"
    );
    check!(
        t,
        w.wait_line("key 22 released", WAIT).is_some(),
        "the key release reaches the window"
    );
    Ok(())
}

fn pointer_events(t: &mut Test) -> TestResult {
    let Some(mut w) = t.spawn_window("clients-ptr", &[]) else {
        return Err(t.fail("the window did not map"));
    };
    check!(
        t,
        w.wait_line("ready", WAIT).is_some(),
        "window reports ready"
    );
    t.dispatch("movecursor 960 540");
    t.log(format!("click: {:?}", t.probe("click 272 1")));
    t.log(format!("release: {:?}", t.probe("click 272 0")));
    check!(
        t,
        w.wait_line("button 272 pressed", WAIT).is_some(),
        "a button press reaches the window"
    );
    Ok(())
}

fn layer_appears(t: &mut Test) -> TestResult {
    let Some(mut l) = t.spawn_layer("clients-bar", &[]) else {
        return Err(t.fail("the layer surface did not map"));
    };
    check!(
        t,
        l.wait_line("ready", WAIT).is_some(),
        "layer reports ready"
    );
    let layers = t.request("layers");
    check_contains!(t, layers, "namespace: clients-bar");
    check_contains!(t, layers, format!("pid: {}", l.pid()));
    check_eq!(t, t.layer_count(), 1);
    Ok(())
}

fn reserved_top(t: &Test) -> Option<i64> {
    let monitors = t.request_json("monitors");
    monitors
        .as_array()?
        .iter()
        .filter_map(|m| m.get("reserved")?.as_array()?.get(1)?.as_i64())
        .max()
}

fn layer_reserves_zone(t: &mut Test) -> TestResult {
    let Some(mut l) = t.spawn_layer("clients-bar", &["--exclusive-zone", "30", "--size", "0x30"])
    else {
        return Err(t.fail("the layer surface did not map"));
    };
    check!(
        t,
        l.wait_line("ready", WAIT).is_some(),
        "layer reports ready"
    );
    let reserved = t.wait_for(WAIT, || reserved_top(t) == Some(30));
    check!(
        t,
        reserved,
        "the top edge reserves 30 pixels, got {:?}",
        reserved_top(t)
    );
    Ok(())
}

fn layer_zone_command(t: &mut Test) -> TestResult {
    let Some(mut l) = t.spawn_layer("clients-bar", &["--exclusive-zone", "30"]) else {
        return Err(t.fail("the layer surface did not map"));
    };
    check!(
        t,
        l.wait_line("ready", WAIT).is_some(),
        "layer reports ready"
    );
    l.send("exclusive-zone 50");
    let reserved = t.wait_for(WAIT, || reserved_top(t) == Some(50));
    check!(
        t,
        reserved,
        "the new zone is reserved, got {:?}",
        reserved_top(t)
    );
    Ok(())
}

fn layer_quit(t: &mut Test) -> TestResult {
    let Some(mut l) = t.spawn_layer("clients-bar", &[]) else {
        return Err(t.fail("the layer surface did not map"));
    };
    check!(
        t,
        l.wait_line("ready", WAIT).is_some(),
        "layer reports ready"
    );
    l.send("quit");
    check_eq!(t, l.wait_exit(WAIT), Some(0));
    check!(
        t,
        t.wait_for(WAIT, || t.layer_count() == 0),
        "the layer is gone"
    );
    Ok(())
}
