// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of contract 1.6 of hyperwm-embed as the compositor serves it
// (unit embed-contract): the shell's output overrides change the layout and
// the gaps of the output's workspaces (seen through the IPC requests and the
// windows' geometry), are never written to the settings files and go with the shell
// object and with the output; `Host::option` reads typed options as the IPC
// request `getoption` does; `Event::ConfigReloaded` follows a reload of the
// Lua configuration; `Host::workspace_rules` lists what the IPC request
// `workspacerules` lists.
//
// Expected values come from the contract's documentation (crates/embed), the
// option table's defaults (crates/config/src/values/config_values.rs), the
// layouts' documented behaviour (monocle gives every target the work area;
// the work area is the monitor minus `gaps_out`) and the fixture's values,
// never from running the code under test.

mod embed_support;
mod layout_support;
mod lua_env;

use std::collections::BTreeMap;

use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hyperwm_compositor::config::config_manager::{IConfigManager, set_mgr};
use hyperwm_compositor::embed::registration::{restart_after_panic, start_shell, stop_shell};
use hyperwm_compositor::embed::settings::output_overrides;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::ipc::s1::s1::Socket1;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker as _;
use hyperwm_compositor::state::workspace::placement_controller::placement_controller;
use hyperwm_embed::options::{Gaps, OptionValue, Rgba};
use hyperwm_embed::output::OutputOverrides;
use hyperwm_embed::{Event, Host, HostError, OutputId};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Up;
use layout_support::*;
use lua_env::LuaEnv;

/// The whole 1920x1080 test monitor: the work area without `gaps_out`.
const MONITOR: CBox = CBox::new(0.0, 0.0, 1920.0, 1080.0);

/// The reply of an IPC request.
fn ask(request: &str) -> String {
    Socket1::new().invoke(request)
}

/// Starts a test shell and returns its log.
fn shell() -> SharedLog {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    log
}

/// The newest shell's host.
fn host(log: &SharedLog) -> std::rc::Rc<dyn Host> {
    log.borrow().host()
}

/// The numbered id of a workspace, as `j/workspaces` prints it.
fn ws_id(w: &hyperwm_compositor::desktop::desktop_types::WorkspaceSp) -> String {
    w.numbered_id().expect("a numbered workspace").to_string()
}

/// The `tiledLayout` of workspace `id` in `j/workspaces`.
fn tiled_layout(id: &str) -> String {
    let json = ask("j/workspaces");
    let marker = format!("\"id\": {id},");
    let start = json
        .find(&marker)
        .unwrap_or_else(|| panic!("workspace {id} in {json}"));
    let rest = &json[start..];
    let key = "\"tiledLayout\": \"";
    let at = rest.find(key).expect("tiledLayout") + key.len();
    rest[at..].split('"').next().unwrap().to_string()
}

/// Monocle without gaps, as a phone-sized screen asks for it.
fn phone_overrides() -> OutputOverrides {
    let mut o = OutputOverrides::new();
    o.layout = Some("monocle".into());
    o.gaps_in = Some(Gaps::uniform(0));
    o.gaps_out = Some(Gaps::uniform(0));
    o
}

/// The horizontal space between two side-by-side windows.
fn space_between(left: &CBox, right: &CBox) -> f64 {
    right.x - (left.x + left.w)
}

#[test]
fn overrides_set_layout_and_gaps_of_the_outputs_workspaces() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let log = shell();
    let host = host(&log);
    let output = OutputId(d.monitor.id.get());
    let ws = ws_id(&d.workspace);

    let a = d.open("one");
    let b = d.open("two");
    assert_eq!(tiled_layout(&ws), "dwindle");
    // Dwindle splits the work area (gaps_out 20) side by side; each window
    // keeps gaps_in (5) on its inner edge.
    // Dwindle puts the new window on the right; which one is left is read
    // from the boxes.
    let (a, b) = if window_box(&a).x <= window_box(&b).x {
        (a, b)
    } else {
        (b, a)
    };
    let (left, right) = (window_box(&a), window_box(&b));
    let (initial_left, initial_right) = (left, right);
    assert_eq!(left.y, WORK_AREA.y);
    assert_eq!(left.x, WORK_AREA.x);
    assert!((space_between(&left, &right) - 10.0).abs() < 0.01);
    let rules_before = ask("j/workspacerules");

    // Monocle without gaps: every window gets the whole monitor.
    assert_eq!(
        host.set_output_overrides(output, Some(phone_overrides())),
        Ok(())
    );
    assert_eq!(tiled_layout(&ws), "monocle");
    assert_box(window_box(&a), MONITOR);
    assert_box(window_box(&b), MONITOR);
    assert_eq!(output_overrides(output), Some(phone_overrides()));
    // The override is no rule: the rules stay as they are.
    assert_eq!(ask("j/workspacerules"), rules_before);
    assert!(host.workspace_rules().is_empty());

    // Clearing goes back to the options.
    assert_eq!(host.set_output_overrides(output, None), Ok(()));
    assert_eq!(tiled_layout(&ws), "dwindle");
    assert_box(window_box(&a), left);
    assert_box(window_box(&b), right);
    assert_eq!(output_overrides(output), None);

    // Gaps alone keep the layout: gaps_out moves the edges, gaps_in the
    // space between the windows.
    let mut gaps = OutputOverrides::new();
    gaps.gaps_out = Some(Gaps::uniform(50));
    gaps.gaps_in = Some(Gaps::uniform(15));
    assert_eq!(host.set_output_overrides(output, Some(gaps)), Ok(()));
    assert_eq!(tiled_layout(&ws), "dwindle");
    let (left, right) = (window_box(&a), window_box(&b));
    assert_eq!((left.x, left.y), (50.0, 50.0));
    assert!((right.x + right.w - 1870.0).abs() < 0.01, "{right:?}");
    assert!((left.h - 980.0).abs() < 0.01, "{left:?}");
    assert!((space_between(&left, &right) - 30.0).abs() < 0.01);

    // Overrides with no field set clear them, as None does.
    assert_eq!(
        host.set_output_overrides(output, Some(OutputOverrides::new())),
        Ok(())
    );
    assert_eq!(output_overrides(output), None);
    assert_box(window_box(&a), initial_left);
    assert_box(window_box(&b), initial_right);
    stop_shell();
}

#[test]
fn overrides_are_checked() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let log = shell();
    let host = host(&log);
    let output = OutputId(d.monitor.id.get());

    assert_eq!(
        host.set_output_overrides(OutputId(4242), Some(phone_overrides())),
        Err(HostError::NoSuchOutput(OutputId(4242)))
    );
    let mut unknown = OutputOverrides::new();
    unknown.layout = Some("no-such-layout".into());
    assert!(matches!(
        host.set_output_overrides(output, Some(unknown)),
        Err(HostError::InvalidArgument(_))
    ));
    let mut negative = OutputOverrides::new();
    negative.gaps_out = Some(Gaps {
        top: 0,
        right: -1,
        bottom: 0,
        left: 0,
    });
    assert!(matches!(
        host.set_output_overrides(output, Some(negative)),
        Err(HostError::InvalidArgument(_))
    ));
    // Nothing was set by the refused calls.
    assert_eq!(output_overrides(output), None);
    stop_shell();
}

#[test]
fn overrides_go_with_the_shell_object() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let log = shell();
    let output = OutputId(d.monitor.id.get());
    let ws = ws_id(&d.workspace);
    let a = d.open("one");

    host(&log)
        .set_output_overrides(output, Some(phone_overrides()))
        .unwrap();
    assert_box(window_box(&a), MONITOR);

    // A restarted shell finds the rules' and options' layout and gaps again.
    restart_after_panic();
    assert_eq!(log.borrow().created(), 2);
    assert_eq!(output_overrides(output), None);
    assert_eq!(tiled_layout(&ws), "dwindle");
    assert_box(window_box(&a), WORK_AREA);

    // And so does the compositor when the shell stops.
    host(&log)
        .set_output_overrides(output, Some(phone_overrides()))
        .unwrap();
    assert_eq!(tiled_layout(&ws), "monocle");
    stop_shell();
    assert_eq!(output_overrides(output), None);
    assert_eq!(tiled_layout(&ws), "dwindle");
    assert_box(window_box(&a), WORK_AREA);
}

#[test]
fn overrides_go_with_the_output() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let log = shell();
    let host = host(&log);
    let (second, ws2) = d.second_monitor(
        1,
        "TEST-2",
        Vector2D::new(1920.0, 0.0),
        Vector2D::new(1920.0, 1080.0),
        2,
    );
    let first = OutputId(d.monitor.id.get());
    let other = OutputId(1);

    host.set_output_overrides(first, Some(phone_overrides()))
        .unwrap();
    host.set_output_overrides(other, Some(phone_overrides()))
        .unwrap();
    // Each output's workspaces only.
    assert_eq!(tiled_layout(&ws_id(&d.workspace)), "monocle");
    assert_eq!(tiled_layout(&ws_id(&ws2)), "monocle");

    // The second output goes: its override goes with it, the first stays.
    bus().events.monitor.removed.emit(second.clone());
    assert_eq!(output_overrides(other), None);
    assert_eq!(output_overrides(first), Some(phone_overrides()));
    assert_eq!(tiled_layout(&ws_id(&ws2)), "dwindle");
    assert_eq!(tiled_layout(&ws_id(&d.workspace)), "monocle");
    stop_shell();
    // The monitor state still lists the second monitor (no real output went).
    assert!(monitor_state().all_monitors().contains(&second));
}

#[test]
fn overrides_follow_the_output_when_a_workspace_moves() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let log = shell();
    let host = host(&log);
    let (second, ws2) = d.second_monitor(
        1,
        "TEST-2",
        Vector2D::new(1920.0, 0.0),
        Vector2D::new(1920.0, 1080.0),
        2,
    );
    let ws = ws_id(&d.workspace);
    let a = d.open("one");
    let b = d.open("two");
    let (left, right) = (window_box(&a), window_box(&b));
    // Only the second output is overridden.
    host.set_output_overrides(OutputId(1), Some(phone_overrides()))
        .unwrap();
    assert_eq!(tiled_layout(&ws_id(&ws2)), "monocle");
    assert_eq!(tiled_layout(&ws), "dwindle");

    // The first output's workspace moves onto the overridden output: it takes
    // the override's layout and gaps (every window on the whole output).
    placement_controller().move_workspace_to_monitor(&d.workspace, &second, true, false, true);
    assert!(d.workspace.monitor.get() == second);
    assert_eq!(tiled_layout(&ws), "monocle");
    let second_box = CBox::new(1920.0, 0.0, 1920.0, 1080.0);
    assert_box(window_box(&a), second_box);
    assert_box(window_box(&b), second_box);

    // And back: the options' layout and gaps again.
    placement_controller().move_workspace_to_monitor(&d.workspace, &d.monitor, true, false, true);
    assert!(d.workspace.monitor.get() == d.monitor);
    assert_eq!(tiled_layout(&ws), "dwindle");
    assert_box(window_box(&a), left);
    assert_box(window_box(&b), right);
    // The override stayed with its output.
    assert_eq!(output_overrides(OutputId(1)), Some(phone_overrides()));
    stop_shell();
}

// ------------------------------------------------------------------------ //
// The Lua configuration: options, reloads, rules, nothing written

/// Every file below `dir` with its text, recursively.
fn dump(dir: &std::path::Path, out: &mut BTreeMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            dump(&path, out);
        } else {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            out.insert(path.display().to_string(), text);
        }
    }
}

#[test]
fn settings_on_the_lua_configuration() {
    let d = LayoutDesktop::new("dwindle", &[]);
    let env = LuaEnv::new("embed-1-6");
    // The reload's refresh reaches the keyboard layout, which reads the
    // keybind manager (the layout desktop has none).
    hyperwm_compositor::keybinds::manager::mgr().set(hyperwm_utils::memory::make_unique(
        hyperwm_compositor::keybinds::manager::KeybindManager::new(),
    ));
    // Two keys of the user's own; every other option keeps the table's
    // default.
    env.write_main(
        "hyperwm.config{ decoration = { rounding = 6 }, general = { border_size = 2 } }\n",
    );
    // The configuration manager on the private files, started as the
    // compositor does.
    let manager = env.start();
    let reloads = manager.reload_count();

    let log = shell();
    let host = host(&log);

    // Typed options: the user's keys, else the option table's defaults.
    assert_eq!(
        host.option("decoration:rounding"),
        Some(OptionValue::Int(6))
    );
    assert_eq!(
        host.option("general:border_size"),
        Some(OptionValue::Int(2))
    );
    assert_eq!(
        host.option("general:gaps_out"),
        Some(OptionValue::Gaps(Gaps::uniform(20)))
    );
    assert_eq!(
        host.option("decoration:dim_strength"),
        Some(OptionValue::Float(0.5))
    );
    assert_eq!(
        host.option("decoration:blur:enabled"),
        Some(OptionValue::Bool(true))
    );
    assert_eq!(
        host.option("general:layout"),
        Some(OptionValue::String("dwindle".into()))
    );
    assert_eq!(
        host.option("decoration:shadow:offset"),
        Some(OptionValue::Vec2(0.0, 0.0))
    );
    assert_eq!(
        host.option("decoration:blur:acrylic:tint"),
        Some(OptionValue::Color(Rgba::from_argb(0x14EEF5FF)))
    );
    match host.option("general:col.active_border") {
        Some(OptionValue::Gradient(g)) => {
            assert_eq!(g.colors, vec![Rgba::from_argb(0xffffffff)]);
            assert_eq!(g.angle, 0.0);
        }
        other => panic!("a gradient, not {other:?}"),
    }
    assert_eq!(
        host.option("group:groupbar:font_weight_active"),
        Some(OptionValue::Text("400".into()))
    );
    assert_eq!(host.option("no:such:option"), None);
    assert_eq!(host.option(""), None);

    // A change in the file and a reload: the new value, then the event.
    env.write_main(
        r#"
hyperwm.config{ decoration = { rounding = 6 }, general = { border_size = 3 } }
hyperwm.workspace_rule{
  workspace = "1", monitor = "TEST-1", persistent = true, layout = "master",
  gaps_out = { 7, 7, 7, 7 },
}
hyperwm.workspace_rule{ workspace = "name:web", default = true, no_border = true }
"#,
    );
    assert!(env.wait_for_watcher_reload(&manager));
    assert!(manager.reload_count() > reloads);
    let reloaded_at = log
        .borrow()
        .events_of(0)
        .iter()
        .rposition(|e| *e == Event::ConfigReloaded);
    assert!(
        reloaded_at.is_some(),
        "Event::ConfigReloaded after the reload"
    );
    assert_eq!(
        host.option("general:border_size"),
        Some(OptionValue::Int(3))
    );

    // The rules match `j/workspacerules`, in its order.
    let rules = host.workspace_rules();
    let json = ask("j/workspacerules");
    assert_eq!(
        rules.len(),
        json.matches("\"workspaceString\"").count(),
        "{json}"
    );
    assert_eq!(rules.len(), 2, "{rules:?}");
    let mut at = 0;
    for rule in &rules {
        let key = format!("\"workspaceString\": \"{}\"", rule.selector);
        let found = json[at..]
            .find(&key)
            .unwrap_or_else(|| panic!("{key} in {json}"));
        at += found + key.len();
        let end = json[at..].find('}').map_or(json.len(), |e| at + e);
        let body = &json[at..end];
        let field = |name: &str, value: Option<String>| match value {
            Some(v) => assert!(
                body.contains(&format!("\"{name}\": {v}")),
                "{name} {v} in {body}"
            ),
            None => assert!(
                !body.contains(&format!("\"{name}\"")),
                "no {name} in {body}"
            ),
        };
        field("monitor", rule.monitor.as_ref().map(|m| format!("\"{m}\"")));
        field("enabled", Some(rule.enabled.to_string()));
        field("default", rule.default.map(|v| v.to_string()));
        field("persistent", rule.persistent.map(|v| v.to_string()));
        field("border", rule.border.map(|v| v.to_string()));
        let gaps = |g: Gaps| format!("[{}, {}, {}, {}]", g.top, g.right, g.bottom, g.left);
        field("gapsOut", rule.gaps_out.map(gaps));
        field("gapsIn", rule.gaps_in.map(gaps));
    }
    assert_eq!(rules[0].selector, "1");
    assert_eq!(rules[0].monitor.as_deref(), Some("TEST-1"));
    assert_eq!(rules[0].persistent, Some(true));
    assert_eq!(rules[0].layout.as_deref(), Some("master"));
    assert_eq!(rules[0].gaps_out, Some(Gaps::uniform(7)));
    assert_eq!(rules[1].selector, "name:web");
    assert_eq!(rules[1].default, Some(true));
    assert_eq!(rules[1].border, Some(false));

    // The override wins over the rule (master, gaps_out 7) and writes
    // nothing: the files, the manager's configuration and the rules stay.
    let ws = ws_id(&d.workspace);
    let a = d.open("one");
    let output = OutputId(d.monitor.id.get());
    let mut before = BTreeMap::new();
    dump(&env.root, &mut before);
    let config_before = manager.get_config_string();
    host.set_output_overrides(output, Some(phone_overrides()))
        .unwrap();
    assert_eq!(tiled_layout(&ws), "monocle");
    assert_box(window_box(&a), MONITOR);
    manager.reload_config();
    let mut after = BTreeMap::new();
    dump(&env.root, &mut after);
    assert_eq!(before, after);
    assert_eq!(manager.get_config_string(), config_before);
    assert_eq!(host.workspace_rules(), rules);
    assert_eq!(
        host.option("general:gaps_out"),
        Some(OptionValue::Gaps(Gaps::uniform(20)))
    );
    // Cleared, the rule's layout and gaps are back.
    host.set_output_overrides(output, None).unwrap();
    assert_eq!(tiled_layout(&ws), "master");
    assert_box(window_box(&a), CBox::new(7.0, 7.0, 1906.0, 1066.0));

    stop_shell();
    drop(manager);
    set_mgr(Up::null());
    hyperwm_compositor::lua::reset_engine();
    drop(env);
    drop(d);
}
