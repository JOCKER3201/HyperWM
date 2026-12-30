// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The smoke suites of the acceptance harness: they check the harness itself
// against a running compositor (start and stop, IPC, outputs, the Lua
// configuration, hyperctl, JSON replies, events, skips by need, the
// watchdog).

//! Smoke suites: the harness checking itself.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use hyperwm_acceptance::{
    CompositorKind, Instance, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check,
    check_contains, check_eq, check_not_contains, check_ok, require, require_contains, require_ok,
};

/// The instance number the watchdog test ran on.
static TIMED_OUT_INSTANCE: AtomicU32 = AtomicU32::new(u32::MAX);

/// The suites of the group `smoke`.
pub fn suites() -> Vec<Suite> {
    vec![
        Suite {
            name: "harness",
            options: InstanceOptions::default,
            tests: vec![
                TestCase::new("base_config_loads_cleanly", base_config_loads_cleanly),
                TestCase::new("outputs_after_start", outputs_after_start),
                TestCase::new("version_and_monitors", version_and_monitors),
                TestCase::new("output_create_remove", output_create_remove),
                TestCase::new("config_set_apply", config_set_apply),
                TestCase::new("config_autoreload", config_autoreload),
                TestCase::new("binds_push_unbind", binds_push_unbind),
                TestCase::new("reset_restores_base", reset_restores_base),
                TestCase::new("hyperctl_version", hyperctl_version),
                TestCase::new("request_json_clients", request_json_clients),
                TestCase::new("events_stream", events_stream),
                TestCase::new("start_stop_leaves_no_process", start_stop_leaves_no_process),
                TestCase::new("render_flag_matches_launcher", render_flag_matches_launcher),
                TestCase::new("render_needed", render_needed).needs(Need::Render),
            ],
        },
        Suite {
            name: "watchdog",
            options: InstanceOptions::default,
            tests: vec![
                TestCase::new("times_out", times_out)
                    .timeout(Duration::from_secs(3))
                    .expect_timeout(),
                TestCase::new("next_test_runs", next_test_runs),
            ],
        },
    ]
}

fn base_config_loads_cleanly(t: &mut Test) -> TestResult {
    let errors = t.request("configerrors");
    check_eq!(t, errors.trim(), "");
    // the compositor found a configuration and wrote nothing to it (no
    // skeleton, no defaults): the main file is the harness's base alone
    let main = t.config().main_text();
    check_eq!(t, main.as_str(), t.config().base());
    let gaps = t.request("getoption general:gaps_out");
    check_contains!(t, gaps, "20");
    check_contains!(t, gaps, "set: true");
    Ok(())
}

fn outputs_after_start(t: &mut Test) -> TestResult {
    // the headless backend starts without outputs of its own; HEADLESS-2 is
    // the one the instance options create
    let all = t.request("monitors all");
    t.log(format!("monitors all after the start:\n{all}"));
    check_contains!(t, all, "Monitor HEADLESS-2 ");
    let count = hyperwm_acceptance::text::count(&all, "Monitor ");
    check_eq!(t, count, 1usize);
    Ok(())
}

fn version_and_monitors(t: &mut Test) -> TestResult {
    let version = t.request("version");
    check!(
        t,
        !version.trim().is_empty(),
        "version answers: {version:?}"
    );
    let monitors = t.request("monitors");
    check_contains!(t, monitors, "HEADLESS-2");
    check_contains!(t, monitors, "1920x1080");
    Ok(())
}

fn output_create_remove(t: &mut Test) -> TestResult {
    require_ok!(t, t.request("output create headless HEADLESS-3"));
    let appeared = t.wait_for(Duration::from_secs(5), || {
        t.request("monitors").contains("Monitor HEADLESS-3 ")
    });
    check!(t, appeared, "HEADLESS-3 appears in monitors");
    require_ok!(t, t.request("output remove HEADLESS-3"));
    let gone = t.wait_for(Duration::from_secs(5), || {
        !t.request("monitors all").contains("Monitor HEADLESS-3 ")
    });
    check!(t, gone, "HEADLESS-3 is gone from monitors all");
    Ok(())
}

fn config_set_apply(t: &mut Test) -> TestResult {
    if let Err(e) = t.config().set("general:gaps_in", "7") {
        return Err(t.fail(format!("Config::set: {e}")));
    }
    if let Err(e) = t.config().set(
        "general:col.active_border",
        "rgba(ff0000ff) rgba(00ff00ff) 90deg",
    ) {
        return Err(t.fail(format!("Config::set: {e}")));
    }
    if let Err(e) = t.config().apply() {
        return Err(t.fail(format!("apply: {e}")));
    }
    let gaps = t.request("getoption general:gaps_in");
    check_contains!(t, gaps, "7 7 7 7");
    let border = t.request("getoption general:col.active_border");
    check_contains!(t, border, "ffff0000");
    check_contains!(t, border, "90deg");
    Ok(())
}

fn config_autoreload(t: &mut Test) -> TestResult {
    // the watcher alone makes the compositor reload when the file changes:
    // no `reload` request is sent here
    require!(t, t.config().set("general:gaps_out", "33").is_ok(), "set");
    let applied = t.wait_for(Duration::from_secs(5), || {
        t.request("getoption general:gaps_out")
            .contains("33 33 33 33")
    });
    check!(
        t,
        applied,
        "the change is in effect without a reload request"
    );
    Ok(())
}

fn binds_push_unbind(t: &mut Test) -> TestResult {
    if let Err(e) = t.config().bind("SUPER + F12", "exec", "true") {
        return Err(t.fail(format!("bind: {e}")));
    }
    require!(t, t.config().apply().is_ok(), "apply");
    let binds = t.request("binds");
    check_contains!(t, binds, "F12");
    let removed = t.config().unbind("SUPER + F12");
    check_eq!(t, removed, Ok::<usize, String>(1));
    require!(t, t.config().apply().is_ok(), "apply");
    let binds = t.request("binds");
    check_not_contains!(t, binds, "F12");
    // the base binds are still there
    check_contains!(t, binds, "hyperwm-test-window --class kitty");
    Ok(())
}

fn reset_restores_base(t: &mut Test) -> TestResult {
    require!(t, t.config().set("general:border_size", "9").is_ok(), "set");
    require!(
        t,
        t.config().set("misc:disable_autoreload", "false").is_ok(),
        "set an extra key"
    );
    require!(t, t.config().apply().is_ok(), "apply");
    require_contains!(t, t.request("getoption general:border_size"), "int: 9");
    if let Err(e) = t.reset() {
        return Err(t.fail(format!("reset: {e}")));
    }
    check_contains!(t, t.request("getoption general:border_size"), "int: 2");
    // the file holds the base again: no trace of the extra key
    check!(
        t,
        !t.config().main_text().contains("disable_autoreload"),
        "the main file holds the base alone after the reset"
    );
    Ok(())
}

fn hyperctl_version(t: &mut Test) -> TestResult {
    let out = t.hyperctl(&["version"]);
    t.log(format!(
        "hyperctl version: status {}, stderr {:?}",
        out.status, out.stderr
    ));
    check_eq!(t, out.status, 0);
    check!(
        t,
        !out.stdout.trim().is_empty(),
        "hyperctl version prints something"
    );
    let out = t.hyperctl(&["-j", "monitors"]);
    check_eq!(t, out.status, 0);
    check_contains!(t, out.stdout, "HEADLESS-2");
    Ok(())
}

fn request_json_clients(t: &mut Test) -> TestResult {
    let clients = t.request_json("clients");
    check!(t, clients.is_array(), "j/clients is an array: {clients}");
    let monitors = t.request_json("monitors");
    let names: Vec<String> = monitors
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| m["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    check_eq!(t, names, vec!["HEADLESS-2".to_string()]);
    Ok(())
}

fn events_stream(t: &mut Test) -> TestResult {
    let mut events = match t.events() {
        Ok(e) => e,
        Err(e) => return Err(t.fail(format!("events: {e}"))),
    };
    let _ = events.set_read_timeout(Some(Duration::from_secs(5)));
    require_ok!(t, t.dispatch("workspace 2"));
    let mut seen = Vec::new();
    let mut found = false;
    while let Ok(Some(event)) = events.read_event() {
        seen.push(format!("{}>>{}", event.name, event.data));
        if event.name == "workspace" && event.data == "2" {
            found = true;
            break;
        }
    }
    check!(t, found, "workspace>>2 arrives; events seen: {seen:?}");
    Ok(())
}

fn start_stop_leaves_no_process(t: &mut Test) -> TestResult {
    let options = InstanceOptions {
        compositor: CompositorKind::Plain,
        create_outputs: Vec::new(),
        ..InstanceOptions::default()
    };
    let second = match Instance::start_with_log(options, t.log_sink()) {
        Ok(i) => i,
        Err(e) => return Err(t.fail(format!("second instance: {e}"))),
    };
    let pid = second.pid();
    let dir = second.instance_dir();
    check!(t, second.alive(), "the second compositor runs (pid {pid})");
    check!(
        t,
        !second.request("version").is_empty(),
        "the second compositor answers"
    );
    let children = hyperwm_acceptance::procs::descendants(pid);
    t.log(format!(
        "descendants of the second compositor: {children:?}"
    ));
    second.stop();
    check!(
        t,
        !hyperwm_acceptance::procs::alive(pid),
        "the second compositor is gone"
    );
    for child in children {
        check!(
            t,
            !hyperwm_acceptance::procs::alive(child),
            "its child {child} is gone"
        );
    }
    check!(
        t,
        !dir.join(".socket.sock").exists(),
        "its request socket is removed"
    );
    // the suite's own instance still answers
    check!(
        t,
        !t.request("version").is_empty(),
        "the suite's compositor still answers"
    );
    Ok(())
}

/// `Instance::render_available` agrees with what the launcher printed at
/// startup, and a run started with `--no-render` (which sets
/// `HYPERWM_ACCEPTANCE_RENDER=0`) has no rendering; the test marked
/// `Need::Render` is then skipped with its reason.
fn render_flag_matches_launcher(t: &mut Test) -> TestResult {
    let (stdout, _) = t.output_paths();
    let text = std::fs::read_to_string(&stdout).unwrap_or_default();
    let printed = if text.contains("acceptance: render=1") {
        Some(true)
    } else if text.contains("acceptance: render=0") {
        Some(false)
    } else {
        None
    };
    check_eq!(t, printed, Some(t.render_available()));
    if std::env::var("HYPERWM_ACCEPTANCE_RENDER").as_deref() == Ok("0") {
        check!(
            t,
            !t.render_available(),
            "rendering is off when HYPERWM_ACCEPTANCE_RENDER=0"
        );
    }
    Ok(())
}

fn render_needed(t: &mut Test) -> TestResult {
    check!(
        t,
        t.render_available(),
        "this test only runs with rendering"
    );
    Ok(())
}

fn times_out(t: &mut Test) -> TestResult {
    TIMED_OUT_INSTANCE.store(t.number(), Ordering::SeqCst);
    // waits far longer than the test's timeout; the watchdog kills the
    // compositor, after which the wait returns at once
    t.wait_for(Duration::from_secs(120), || false);
    Ok(())
}

fn next_test_runs(t: &mut Test) -> TestResult {
    let before = TIMED_OUT_INSTANCE.load(Ordering::SeqCst);
    check!(t, before != u32::MAX, "the timeout test ran first");
    check!(
        t,
        t.number() != before,
        "a new compositor runs after the timeout ({} after {before})",
        t.number()
    );
    check!(t, t.alive(), "the compositor runs");
    check_ok!(t, t.dispatch("workspace 3"));
    Ok(())
}
