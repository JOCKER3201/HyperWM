// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `keyword` suite: run-time settings changes through `hyperctl keyword`.
//!
//! Every change goes through the `hyperctl` binary. A keyword value lives in
//! the runtime layer over the Lua files: it takes effect at once, the reads
//! show it, the files never see it, and `hyperctl reload` drops it. Each test ends with
//! a reload, so the next one starts from the base configuration.

use std::time::{Duration, Instant};

use hyperwm_acceptance::{
    InstanceOptions, Need, Suite, Test, TestCase, TestResult, check, check_contains, check_eq,
    check_ok,
};

use crate::support::{ctl, spawn_window};

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "keyword",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("keyword_option_changes_at_run_time", option_changes),
            TestCase::new("keyword_bind_fires", bind_fires).needs(Need::Probe),
            TestCase::new(
                "keyword_monitor_rule_dropped_alone",
                monitor_rule_dropped_alone,
            ),
            TestCase::new("keyword_reload_drops_runtime_values", reload_drops),
            TestCase::new(
                "keyword_workspace_rule_reaches_existing_workspaces",
                workspace_rule_reaches_workspaces,
            ),
            TestCase::new(
                "keyword_device_option_reaches_connected_devices",
                device_option_reaches_devices,
            )
            .needs(Need::Probe),
        ],
    }
}

/// The xkb key code of an evdev key code.
const XKB_OFFSET: u32 = 8;
/// Evdev key code of Y.
const KEY_Y: u32 = 21;
/// The probe's modifier index of SUPER.
const MOD_META: u32 = 7;
/// The flag file the runtime bind touches.
const FLAG: &str = "keyword-bind.txt";

/// `hyperctl keyword <args>`.
fn keyword(t: &Test, args: &[&str]) -> String {
    let mut all = vec!["keyword"];
    all.extend_from_slice(args);
    ctl(t, &all)
}

/// `hyperctl reload`, so that the next test starts without runtime values.
fn reload(t: &mut Test) {
    let reply = ctl(t, &["reload"]);
    check_ok!(t, reply);
}

/// Polls `cond` for up to `secs` seconds.
fn wait_for(secs: u64, mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// An option changed through `keyword` shows in `getoption` as set, an
/// invalid value is refused with an error that `configerrors` lists, and
/// `keyword reset` brings the configured value back.
fn option_changes(t: &mut Test) -> TestResult {
    let before = ctl(t, &["getoption", "decoration:rounding"]);
    let reply = keyword(t, &["decoration:rounding", "13"]);
    check_ok!(t, reply);
    let after = ctl(t, &["getoption", "decoration:rounding"]);
    check_eq!(t, after, "int: 13\nset: true");
    // CSS-style gaps in the classic form
    let reply = keyword(t, &["general:gaps_out", "7 11"]);
    check_ok!(t, reply);
    let gaps = ctl(t, &["getoption", "general:gaps_out"]);
    check_contains!(t, gaps, "7 11 7 11");

    // an invalid value: an error, listed by configerrors, nothing changes
    let reply = keyword(t, &["decoration:rounding", "round"]);
    check!(t, reply != "ok", "the invalid value is refused: {reply:?}");
    let errors = ctl(t, &["configerrors"]);
    check_contains!(t, errors, reply);
    let after = ctl(t, &["getoption", "decoration:rounding"]);
    check_eq!(t, after, "int: 13\nset: true");

    // one runtime value dropped alone
    let reply = keyword(t, &["reset", "decoration:rounding"]);
    check_ok!(t, reply);
    let after = ctl(t, &["getoption", "decoration:rounding"]);
    check_eq!(t, after, before);
    let gaps = ctl(t, &["getoption", "general:gaps_out"]);
    check_contains!(t, gaps, "7 11 7 11");

    reload(t);
    Ok(())
}

/// A bind added through `keyword` fires on its key; `keyword reset bind`
/// removes it again.
fn bind_fires(t: &mut Test) -> TestResult {
    let flag = t.scratch_dir().join(FLAG);
    let _ = std::fs::remove_file(&flag);
    let command = format!("touch \"$HYPERWM_ACCEPTANCE_SCRATCH/{FLAG}\"");
    let reply = keyword(t, &["bind", "SUPER,", "Y,", "exec,", &command]);
    check_ok!(t, reply);
    let binds = ctl(t, &["binds"]);
    check_contains!(t, binds, FLAG);

    t.probe(&format!("keybind 1 {MOD_META} {}", KEY_Y + XKB_OFFSET));
    t.probe(&format!("keybind 0 0 {}", KEY_Y + XKB_OFFSET));
    let fired = wait_for(10, || flag.exists());
    check!(t, fired, "the runtime bind fired");
    let _ = std::fs::remove_file(&flag);

    // dropped alone: the key does nothing any more
    let reply = keyword(t, &["reset", "bind", "SUPER,", "Y"]);
    check_ok!(t, reply);
    let binds = ctl(t, &["binds"]);
    check!(t, !binds.contains(FLAG), "the bind is gone from binds");
    t.probe(&format!("keybind 1 {MOD_META} {}", KEY_Y + XKB_OFFSET));
    t.probe(&format!("keybind 0 0 {}", KEY_Y + XKB_OFFSET));
    std::thread::sleep(Duration::from_millis(500));
    check!(t, !flag.exists(), "the dropped bind does not fire");

    reload(t);
    Ok(())
}

/// The scale of an output in `j/monitors`, `None` when it is not listed.
fn monitor_scale(t: &Test, name: &str) -> Option<f64> {
    let monitors = t.request_json("monitors");
    monitors
        .as_array()?
        .iter()
        .find(|m| m["name"] == name)?
        .get("scale")?
        .as_f64()
}

/// A monitor rule set through `keyword` applies (a preview), and `keyword
/// reset monitor <name>` drops it alone: the output returns to its
/// configured rule while another runtime value stays.
fn monitor_rule_dropped_alone(t: &mut Test) -> TestResult {
    // the instance's first output
    let first = t.request_json("monitors");
    let output = first
        .as_array()
        .and_then(|m| m.first())
        .and_then(|m| m["name"].as_str())
        .unwrap_or_default()
        .to_string();
    let output = output.as_str();
    let configured = monitor_scale(t, output);
    check!(t, configured.is_some(), "an output is listed: {output:?}");
    let configured = configured.unwrap_or(1.0);

    let reply = keyword(
        t,
        &[
            "monitor",
            &format!("{output},"),
            "1920x1080@60,",
            "auto-right,",
            "2",
        ],
    );
    check_ok!(t, reply);
    let applied = wait_for(10, || monitor_scale(t, output) == Some(2.0));
    check!(
        t,
        applied,
        "the preview scale applies: {:?}",
        monitor_scale(t, output)
    );

    let reply = keyword(t, &["decoration:rounding", "9"]);
    check_ok!(t, reply);

    let reply = keyword(t, &["reset", "monitor", output]);
    check_ok!(t, reply);
    let reverted = wait_for(10, || monitor_scale(t, output) == Some(configured));
    check!(
        t,
        reverted,
        "the configured scale is back: {:?}",
        monitor_scale(t, output)
    );
    let rounding = ctl(t, &["getoption", "decoration:rounding"]);
    check_eq!(t, rounding, "int: 9\nset: true");

    reload(t);
    Ok(())
}

/// `hyperctl reload` drops every runtime value, also in a batch.
fn reload_drops(t: &mut Test) -> TestResult {
    let before = ctl(t, &["getoption", "decoration:rounding"]);
    let reply = ctl(
        t,
        &[
            "--batch",
            "keyword decoration:rounding 11 ; keyword workspace 7, persistent:true",
        ],
    );
    check_eq!(t, reply, "ok\n\n\nok");
    let rules = ctl(t, &["workspacerules"]);
    check_contains!(t, rules, "Workspace rule 7:");

    reload(t);
    let after = ctl(t, &["getoption", "decoration:rounding"]);
    check_eq!(t, after, before);
    let rules = ctl(t, &["workspacerules"]);
    check!(
        t,
        !rules.contains("Workspace rule 7:"),
        "the runtime rule is gone"
    );
    Ok(())
}

/// The active window's workspace id and size from `j/activewindow`.
fn active_window(t: &Test) -> Option<(i64, f64, f64)> {
    let window = t.request_json("activewindow");
    let id = window["workspace"]["id"].as_i64()?;
    let size = window["size"].as_array()?;
    Some((id, size.first()?.as_f64()?, size.get(1)?.as_f64()?))
}

/// Whether `j/workspaces` lists the workspace `id`.
fn workspace_listed(t: &Test, id: i64) -> bool {
    t.request_json("workspaces")
        .as_array()
        .is_some_and(|w| w.iter().any(|w| w["id"].as_i64() == Some(id)))
}

/// A workspace rule set through `keyword` reaches the workspaces that
/// already exist: the outer gaps of the window's workspace change the
/// window's size at once, a persistent rule creates its workspace at once,
/// and `keyword reset workspace` brings the configured gaps back.
fn workspace_rule_reaches_workspaces(t: &mut Test) -> TestResult {
    let _window = spawn_window(t, "kw-workspace")?;
    let mut before = None;
    let found = wait_for(10, || {
        before = active_window(t);
        before.is_some()
    });
    check!(t, found, "the window is active: {before:?}");
    let (id, width, height) = before.unwrap_or_default();

    let rule = format!("{id}, gapsout:120");
    let reply = keyword(t, &["workspace", &rule]);
    check_ok!(t, reply);
    let mut now = None;
    let shrunk = wait_for(10, || {
        now = active_window(t);
        now.is_some_and(|(_, w, h)| w < width - 100.0 && h < height - 100.0)
    });
    check!(
        t,
        shrunk,
        "the window takes the rule's gaps: {now:?} (before {width}x{height})"
    );

    check!(t, !workspace_listed(t, 9), "workspace 9 does not exist yet");
    let reply = keyword(t, &["workspace", "9, persistent:true"]);
    check_ok!(t, reply);
    let created = wait_for(10, || workspace_listed(t, 9));
    check!(t, created, "the persistent workspace is created at once");

    let reply = keyword(t, &["reset", "workspace", &id.to_string()]);
    check_ok!(t, reply);
    let restored = wait_for(10, || {
        now = active_window(t);
        now.is_some_and(|(_, w, h)| w == width && h == height)
    });
    check!(
        t,
        restored,
        "the configured gaps are back: {now:?} (before {width}x{height})"
    );

    reload(t);
    Ok(())
}

/// The probe keyboard's name and layout from `j/devices`.
fn probe_keyboard(t: &Test) -> Option<(String, String)> {
    let devices = t.request_json("devices");
    devices["keyboards"].as_array()?.iter().find_map(|k| {
        let name = k["name"]
            .as_str()
            .filter(|n| n.starts_with("test-keyboard"))?;
        let layout = k["layout"].as_str()?;
        Some((name.to_string(), layout.to_string()))
    })
}

/// A device option set through `keyword` reaches the connected device at
/// once (the probe keyboard takes its own layout), and `keyword reset
/// device:<name>:<option>` brings the configured layout back.
fn device_option_reaches_devices(t: &mut Test) -> TestResult {
    let keyboard = probe_keyboard(t);
    check!(t, keyboard.is_some(), "the probe keyboard is listed");
    let (name, layout) = keyboard.unwrap_or_default();
    check!(
        t,
        layout != "pl",
        "the configured layout is not pl: {layout:?}"
    );

    let option = format!("device:{name}:kb_layout");
    let reply = keyword(t, &[&option, "pl"]);
    check_ok!(t, reply);
    let applied = wait_for(10, || probe_keyboard(t).is_some_and(|(_, l)| l == "pl"));
    check!(
        t,
        applied,
        "the keyboard takes the device layout: {:?}",
        probe_keyboard(t)
    );

    let reply = keyword(t, &["reset", &option]);
    check_ok!(t, reply);
    let restored = wait_for(10, || probe_keyboard(t).is_some_and(|(_, l)| l == layout));
    check!(
        t,
        restored,
        "the configured layout is back: {:?}",
        probe_keyboard(t)
    );

    reload(t);
    Ok(())
}
