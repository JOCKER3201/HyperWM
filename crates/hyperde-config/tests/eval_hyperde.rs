// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// hyperde.lua through the evaluators: the TOML file's unit tests ported to
// Lua input (crates/hyperde/src/config.rs), the priority rules for the
// services list, the portal's lenient reading and the mode overlay.

#![cfg(feature = "eval")]

mod common;

use std::path::Path;

use common::{locations, strings, tmp_dir, write_bytes, write_file};
use hyperde_config::{
    PortalSettings, ServiceDef, apps_pairs, data_api, effective_tablet_mode, lookup, mode_default,
    moved_keys, portal_api, service_def, validate_snapshot,
};
use hypertk_luaconf::data::{Snapshot, evaluate};
use hypertk_luaconf::lua::Limits;
use hypertk_luaconf::paths::{Program, SessionMode};
use hypertk_luaconf::plan::Plan;
use hypertk_luaconf::value::{KeyPath, Value};

fn evaluate_in(root: &Path, mode: Option<&str>) -> Snapshot {
    let plan = Plan::build(Program::HyperDe, &locations(root, mode), None);
    evaluate(&data_api(), &plan, None, &Limits::DATA)
}

fn portal_in(root: &Path) -> Snapshot {
    let plan = Plan::build(Program::HyperDe, &locations(root, None), None);
    evaluate(&portal_api(), &plan, None, &Limits::DATA)
}

fn write_main(root: &Path, text: &str) {
    write_file(&root.join("cfg/hyperde.lua"), text);
}

/// Evaluates `text` as the user's `hyperde.lua` in a private directory.
fn load(tag: &str, text: &str) -> Snapshot {
    let root = tmp_dir(tag);
    write_main(&root, text);
    evaluate_in(&root, None)
}

/// Everything wrong with a snapshot: evaluation errors and failed checks.
fn problems(snapshot: &Snapshot) -> Vec<String> {
    let mut all: Vec<String> = snapshot.errors().iter().map(ToString::to_string).collect();
    all.extend(validate_snapshot(snapshot));
    all
}

fn get(snapshot: &Snapshot, key: &str) -> Value {
    snapshot
        .get_dotted(key)
        .unwrap_or_else(|| panic!("no value for {key}"))
        .clone()
}

fn is_set(snapshot: &Snapshot, key: &str) -> bool {
    snapshot.resolved(&KeyPath::parse_dotted(key)).is_some()
}

fn services(snapshot: &Snapshot) -> Vec<ServiceDef> {
    snapshot
        .list("services")
        .iter()
        .map(|assembled| service_def(&assembled.entry.fields).expect("a valid entry"))
        .collect()
}

fn service_names(snapshot: &Snapshot) -> Vec<String> {
    services(snapshot).into_iter().map(|s| s.name).collect()
}

// ---------------------------------------------------------------------------
// The ported unit tests of crates/hyperde/src/config.rs

// activation_env_command_default_override_and_off
#[test]
fn activation_env_command_default_override_and_off() {
    let s = load("actenv-default", "");
    assert_eq!(
        strings(&get(&s, "activation_env_command")),
        ["dinitctl", "setenv"]
    );
    let s = load(
        "actenv-set",
        "hyperde.config{ activation_env_command = { \"envctl\", \"set\" } }\n",
    );
    assert_eq!(
        strings(&get(&s, "activation_env_command")),
        ["envctl", "set"]
    );
    assert!(problems(&s).is_empty());
    let s = load(
        "actenv-off",
        "hyperde.config{ activation_env_command = {} }\n",
    );
    assert!(strings(&get(&s, "activation_env_command")).is_empty());
    assert!(problems(&s).is_empty());
    let s = load(
        "actenv-bad",
        "hyperde.config{ activation_env_command = { \"\" } }\n",
    );
    assert!(!problems(&s).is_empty());
}

// test_defaults_without_a_file
#[test]
fn defaults_without_a_file() {
    let root = tmp_dir("defaults");
    let s = evaluate_in(&root, None);
    assert!(problems(&s).is_empty());
    assert_eq!(
        strings(&get(&s, "compositor")),
        ["start-hyperwm", "--path", "hyper-shell"]
    );
    assert_eq!(
        strings(&get(&s, "standalone_compositor")),
        ["start-hyperwm", "--path", "hyperwm"]
    );
    assert!(s.list("services").is_empty());
    assert_eq!(
        (get(&s, "stop_timeout"), get(&s, "env_timeout")),
        (Value::Float(5.0), Value::Float(10.0))
    );
    assert_eq!(
        (get(&s, "end_grace"), get(&s, "dialog_timeout")),
        (Value::Float(5.0), Value::Int(60))
    );
    assert_eq!(effective_tablet_mode(&lookup(&s)), "auto");
    // No file sets the switches: the mode decides.
    for key in ["autostart", "portals", "accessibility"] {
        assert!(!is_set(&s, key), "{key}");
        assert_eq!(mode_default(key, SessionMode::HyperDe), Some(true));
        assert_eq!(mode_default(key, SessionMode::Standalone), Some(false));
    }
    assert!(moved_keys(&|key| is_set(&s, key)).is_empty());
}

// test_file_overrides
#[test]
fn file_overrides() {
    let s = load(
        "overrides",
        r#"
hyperde.config{
  stop_timeout = 3,
  env_timeout = 0.5,
  end_grace = 2,
  dialog_timeout = 0,
  autostart = false,
  compositor = { "hyper-shell", "--flag" },
}
hyperde.service{
  name = "shell",
  command = { "shell", "--flag" },
  restart_delay = 0.5,
  max_restarts = 1,
  optional = true,
}
"#,
    );
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    assert_eq!(
        (
            get(&s, "stop_timeout"),
            get(&s, "env_timeout"),
            get(&s, "end_grace")
        ),
        (Value::Float(3.0), Value::Float(0.5), Value::Float(2.0))
    );
    assert_eq!(get(&s, "dialog_timeout"), Value::Int(0));
    // Set to false: not the mode's choice any more.
    assert!(is_set(&s, "autostart"));
    assert_eq!(get(&s, "autostart"), Value::Bool(false));
    assert_eq!(strings(&get(&s, "compositor")), ["hyper-shell", "--flag"]);
    let [service] = services(&s).try_into().expect("one service");
    assert_eq!(
        (
            service.name.as_str(),
            service.command.clone(),
            service.restart_delay,
            service.max_restarts,
            service.optional
        ),
        (
            "shell",
            vec!["shell".to_owned(), "--flag".to_owned()],
            0.5,
            1,
            true
        )
    );
    assert_eq!(service.restart_window, 60.0);
}

// test_bad_files_are_rejected: every case must be reported.
#[test]
fn bad_files_are_rejected() {
    let service =
        |extra: &str| format!("hyperde.service{{ name = \"a\", command = {{ \"x\" }}{extra} }}");
    let cases = [
        "hyperde.config{ env_timeout = -1 }".to_owned(),
        "hyperde.config{ stop_timeout = true }".to_owned(),
        "hyperde.config{ end_grace = \"long\" }".to_owned(),
        "hyperde.config{ dialog_timeout = -1 }".to_owned(),
        "hyperde.config{ dialog_timeout = 1.5 }".to_owned(),
        "hyperde.config{ autostart = \"yes\" }".to_owned(),
        "hyperde.config{ tablet_mode = \"sideways\" }".to_owned(),
        "hyperde.config{ tablet_mode = true }".to_owned(),
        "hyperde.config{ compositor = {} }".to_owned(),
        "hyperde.config{ compositor = \"\" }".to_owned(),
        "hyperde.config{ standalone_compositor = { \"\" } }".to_owned(),
        "hyperde.config{ session_bus = {} }".to_owned(),
        "hyperde.service{ name = \"a\", command = \"not a list\" }".to_owned(),
        format!(
            "{}\n{}",
            service(""),
            "hyperde.service{ name = \"a\", command = { \"y\" } }"
        ),
        "hyperde.service{ name = \"../a\", command = { \"x\" } }".to_owned(),
        service(", max_restarts = -1"),
        service(", max_restarts = 1.5"),
        service(", optional = \"yes\""),
        "hyperde.service{ name = \"a\", command = { \"\" } }".to_owned(),
        // The TOML file's `service = 1` and "this is not toml".
        "hyperde.service = 1".to_owned(),
        "this is not lua (".to_owned(),
    ];
    for (i, text) in cases.iter().enumerate() {
        let s = load(&format!("bad{i}"), text);
        assert!(!problems(&s).is_empty(), "accepted: {text}");
    }
    // The cases are errors of one thing each: a service error leaves the rest
    // of the file in force.
    let s = load(
        "bad-partial",
        &format!(
            "hyperde.config{{ stop_timeout = 7 }}\n{}",
            service(", max_restarts = -1")
        ),
    );
    assert_eq!(get(&s, "stop_timeout"), Value::Float(7.0));
    assert!(s.list("services").is_empty());
}

// The compositors take a bare string now (the spec's change from the TOML file).
#[test]
fn a_bare_string_is_a_compositor_command() {
    let s = load("bare", "hyperde.config{ compositor = \"hyper-shell\" }\n");
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    assert_eq!(get(&s, "compositor"), Value::Str("hyper-shell".to_owned()));
    assert_eq!(
        hyperde_config::command_words("compositor", &get(&s, "compositor")).unwrap(),
        ["hyper-shell"]
    );
}

// older_keys_are_accepted_and_named
#[test]
fn older_keys_are_accepted_and_named() {
    let s = load(
        "moved",
        "hyperde.config{ shell = \"dms\", sensor = \"x\", auto_rotate = \"always\", tablet_mode = \"on\" }\n",
    );
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    let named = moved_keys(&|key| is_set(&s, key));
    let names: Vec<&str> = named.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["shell", "tablet_mode", "auto_rotate", "sensor"]);
    assert_eq!(get(&s, "tablet_mode"), Value::Str("on".to_owned()));
    assert_eq!(effective_tablet_mode(&lookup(&s)), "on");
}

// test_off_by_default
#[test]
fn dev_is_off_by_default() {
    let s = load("dev-off", "");
    assert_eq!(get(&s, "dev.enabled"), Value::Bool(false));
    assert_eq!(get(&s, "dev.tablet_mode"), Value::Str("auto".to_owned()));
    assert_eq!(get(&s, "dev.phone_diagonal"), Value::Float(6.5));
    assert_eq!(get(&s, "dev.phone_output"), Value::Str(String::new()));
    assert_eq!(effective_tablet_mode(&lookup(&s)), "auto");
    assert!(moved_keys(&|key| is_set(&s, key)).is_empty());
}

// test_options_apply_only_when_enabled (the values; the environment built from
// them stays in the session manager).
#[test]
fn dev_options_apply_only_when_enabled() {
    let s = load(
        "dev-off2",
        "hyperde.config{ dev = { tablet_mode = \"on\", phone = true, shell_dev = true } }\n",
    );
    assert!(problems(&s).is_empty());
    assert_eq!(
        effective_tablet_mode(&lookup(&s)),
        "auto",
        "not enabled: tablet mode follows the switch"
    );
    assert_eq!(get(&s, "dev.enabled"), Value::Bool(false));
    let s = load(
        "dev-on",
        r#"hyperde.config{ dev = {
  enabled = true, tablet_mode = "on", phone = true, phone_diagonal = 6, phone_output = "DSI-1",
  shell_dev = true, shell_debug = true, touch_first = true, verbose = true,
} }"#,
    );
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    assert_eq!(effective_tablet_mode(&lookup(&s)), "on");
    assert_eq!(get(&s, "dev.phone_diagonal"), Value::Float(6.0));
    assert_eq!(get(&s, "dev.phone_output"), Value::Str("DSI-1".to_owned()));
    for key in [
        "phone",
        "shell_dev",
        "shell_debug",
        "touch_first",
        "verbose",
    ] {
        assert_eq!(get(&s, &format!("dev.{key}")), Value::Bool(true), "{key}");
    }
}

// test_tablet_mode_at_the_top_is_still_read
#[test]
fn tablet_mode_at_the_top_is_still_read() {
    let s = load("tablet-top", "hyperde.config{ tablet_mode = \"off\" }\n");
    assert_eq!(effective_tablet_mode(&lookup(&s)), "off");
    assert_eq!(moved_keys(&|key| is_set(&s, key))[0].0, "tablet_mode");
    let s = load(
        "tablet-dev",
        "hyperde.config{ tablet_mode = \"off\", dev = { enabled = true, tablet_mode = \"on\" } }\n",
    );
    assert_eq!(effective_tablet_mode(&lookup(&s)), "on", "dev wins");
}

// test_bad_values: the messages are the evaluator's now (the key's full
// path in quotes, with file and line in front).
#[test]
fn bad_values_are_named() {
    for (i, (text, message)) in [
        ("dev = 1", "expected a table"),
        ("dev = { enabled = \"yes\" }", "'dev.enabled'"),
        ("dev = { tablet_mode = \"sometimes\" }", "'dev.tablet_mode'"),
        ("dev = { tablet_mode = \"sometimes\" }", "auto, on, off"),
        ("dev = { phone_diagonal = 10 }", "'dev.phone_diagonal'"),
        ("dev = { phone_diagonal = 0 }", "'dev.phone_diagonal'"),
        ("dev = { phone_diagonal = true }", "'dev.phone_diagonal'"),
        ("dev = { phones = true }", "unknown config key 'dev.phones'"),
    ]
    .iter()
    .enumerate()
    {
        let s = load(
            &format!("devbad{i}"),
            &format!("hyperde.config{{ {text} }}\n"),
        );
        let all = problems(&s).join("\n");
        assert!(all.contains(message), "{text}: {all}");
        assert!(
            all.contains("hyperde.lua:1:"),
            "{text}: no position in {all}"
        );
    }
}

// test_settings_file_that_is_not_utf8_is_a_settings_error
#[test]
fn a_value_that_is_not_utf8_is_a_settings_error() {
    let root = tmp_dir("utf8");
    write_bytes(
        &root.join("cfg/hyperde.lua"),
        b"hyperde.config{ dev = { phone_output = \"\xff\" } }\n",
    );
    let s = evaluate_in(&root, None);
    assert!(!problems(&s).is_empty());
    // The value was not taken.
    assert_eq!(get(&s, "dev.phone_output"), Value::Str(String::new()));
}

// modes_have_names is the session manager's (the `Mode` type is not part of the
// catalogue); the part of it that belongs here, the mode overlay of the
// packaged defaults, is tested below.

// ---------------------------------------------------------------------------
// Priority, lists and the overlay

#[test]
fn main_beats_modules_which_beat_the_defaults() {
    let root = tmp_dir("priority");
    write_file(
        &root.join("defaults/hyperde.lua"),
        "hyperde.config{ stop_timeout = 1 }\n",
    );
    let value = |root: &Path| get(&evaluate_in(root, None), "stop_timeout");
    assert_eq!(value(&root), Value::Float(1.0));
    write_file(
        &root.join("cfg/hyperde.lua.d/99-z.lua"),
        "hyperde.config{ stop_timeout = 2 }\n",
    );
    assert_eq!(value(&root), Value::Float(2.0));
    write_file(
        &root.join("cfg/hyperde.lua.d/10-y.lua"),
        "hyperde.config{ stop_timeout = 3 }\n",
    );
    assert_eq!(value(&root), Value::Float(3.0));
    write_file(
        &root.join("cfg/hyperde.lua.d/00-x.lua"),
        "hyperde.config{ stop_timeout = 4 }\n",
    );
    assert_eq!(value(&root), Value::Float(4.0), "00 beats 10 beats 99");
    write_main(&root, "hyperde.config{ stop_timeout = 5 }\n");
    let s = evaluate_in(&root, None);
    assert_eq!(
        get(&s, "stop_timeout"),
        Value::Float(5.0),
        "main beats every module"
    );
    let resolved = s.resolved(&KeyPath::parse_dotted("stop_timeout")).unwrap();
    assert!(resolved.origin.file.ends_with("hyperde.lua"));
    assert_eq!(resolved.origin.line, Some(1));
    assert_eq!(resolved.chain.len(), 4);
}

#[test]
fn services_are_replaced_by_name_across_files() {
    let root = tmp_dir("services-across");
    write_file(
        &root.join("defaults/hyperde.lua"),
        "hyperde.service{ name = \"base\", command = { \"base\" } }\nhyperde.service{ name = \"keep\", command = { \"keep\" } }\n",
    );
    write_file(
        &root.join("cfg/hyperde.lua.d/50-a.lua"),
        "hyperde.service{ name = \"base\", command = { \"module\" }, restart_delay = 9 }\nhyperde.service{ name = \"extra\", command = { \"extra\" } }\n",
    );
    let s = evaluate_in(&root, None);
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    let all = services(&s);
    assert_eq!(service_names(&s), ["keep", "base", "extra"]);
    assert_eq!(all[1].command, ["module"]);
    assert_eq!(all[1].restart_delay, 9.0);

    // The main file replaces the module's entry entirely: not merged.
    write_main(
        &root,
        "hyperde.service{ name = \"base\", command = { \"main\" } }\n",
    );
    let s = evaluate_in(&root, None);
    let all = services(&s);
    let base = all.iter().find(|s| s.name == "base").unwrap();
    assert_eq!(base.command, ["main"]);
    assert_eq!(base.restart_delay, 2.0, "the module's delay is gone");
    assert_eq!(service_names(&s).iter().filter(|n| *n == "base").count(), 1);
}

#[test]
fn services_can_be_removed_and_reset() {
    let root = tmp_dir("services-remove");
    write_file(
        &root.join("defaults/hyperde.lua"),
        "hyperde.service{ name = \"a\", command = { \"a\" } }\nhyperde.service{ name = \"b\", command = { \"b\" } }\n",
    );
    write_main(
        &root,
        "hyperde.remove(\"services\", { name = \"a\" })\nhyperde.service{ name = \"c\", command = { \"c\" } }\n",
    );
    let s = evaluate_in(&root, None);
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    assert_eq!(service_names(&s), ["b", "c"]);
    write_main(
        &root,
        "hyperde.reset_list(\"services\")\nhyperde.service{ name = \"c\", command = { \"c\" } }\n",
    );
    assert_eq!(service_names(&evaluate_in(&root, None)), ["c"]);
    // An unknown identity field removes nothing and is reported.
    write_main(&root, "hyperde.remove(\"services\", { command = \"a\" })\n");
    let s = evaluate_in(&root, None);
    assert_eq!(service_names(&s), ["a", "b"]);
    assert!(
        problems(&s)
            .join("\n")
            .contains("unknown identity field 'command'")
    );
}

#[test]
fn a_service_name_twice_in_one_file_is_an_error() {
    let s = load(
        "services-twice",
        "hyperde.service{ name = \"a\", command = { \"x\" } }\nhyperde.service{ name = \"a\", command = { \"y\" } }\n",
    );
    let all = problems(&s).join("\n");
    assert!(
        all.contains("duplicate services entry { name = \"a\" }"),
        "{all}"
    );
    assert!(all.contains("hyperde.lua:2:"), "{all}");
    // The first entry stays.
    assert_eq!(services(&s)[0].command, ["x"]);
    assert_eq!(services(&s).len(), 1);
}

#[test]
fn the_service_alias_and_the_plural_both_work() {
    let s = load(
        "services-alias",
        "hyperde.service{ name = \"a\", command = { \"x\" } }\nhyperde.services{ name = \"b\", command = { \"y\" } }\n",
    );
    assert!(problems(&s).is_empty());
    assert_eq!(service_names(&s), ["a", "b"]);
    // An invalid entry is reported with its position and skipped.
    let s = load(
        "services-bad",
        "\nhyperde.service{ name = \"a\", command = {} }\n",
    );
    let all = problems(&s).join("\n");
    assert!(
        all.contains("hyperde.lua:2: service 'a': 'command' must be a non-empty list of strings"),
        "{all}"
    );
    assert!(s.list("services").is_empty());
}

#[test]
fn validation_messages_name_the_file_and_line() {
    let s = load("positions", "\n\nhyperde.config{ compositor = {} }\n");
    let issues = validate_snapshot(&s);
    assert_eq!(issues.len(), 1);
    assert!(
        issues[0].ends_with("hyperde.lua:3: 'compositor' must be a non-empty list of strings"),
        "{issues:?}"
    );
}

#[test]
fn apps_take_text_values() {
    let s = load(
        "apps",
        r#"hyperde.config{ apps = {
  ["stop-grace-ms"] = 3000, ["nap-never-stop"] = true, ["nap-cpu-max"] = "5000 100000",
  terminal = { "foot", "-e" }, ["cgroup-root"] = "/user.slice/x",
} }"#,
    );
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    let pairs: Vec<(String, String)> = apps_pairs(&s);
    assert_eq!(
        pairs,
        [
            ("cgroup-root", "/user.slice/x"),
            ("nap-cpu-max", "5000 100000"),
            ("nap-never-stop", "true"),
            ("stop-grace-ms", "3000"),
            ("terminal", "foot -e"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
    // A table is not text.
    let s = load("apps-bad", "hyperde.config{ apps = { x = { y = 1 } } }\n");
    assert!(apps_pairs(&s).is_empty());
    let all = validate_snapshot(&s).join("\n");
    assert!(
        all.contains("hyperde.lua:1: [apps] 'x' has the wrong type"),
        "{all}"
    );
    // Nothing set, nothing listed.
    assert!(apps_pairs(&load("apps-none", "")).is_empty());
}

#[test]
fn background_keys_are_typed_and_live() {
    let s = load(
        "background",
        "hyperde.config{ background = { never_stop = { \"org.example.Player\" }, freeze = true, freeze_delay = 30 } }\n",
    );
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    assert_eq!(
        strings(&get(&s, "background.never_stop")),
        ["org.example.Player"]
    );
    assert_eq!(get(&s, "background.freeze"), Value::Bool(true));
    assert_eq!(get(&s, "background.freeze_delay"), Value::Int(30));
    let s = load(
        "background-bad",
        "hyperde.config{ background = { freeze_delay = 0 } }\n",
    );
    assert!(
        problems(&s)
            .join("\n")
            .contains("'background.freeze_delay'")
    );
    assert_eq!(
        get(&s, "background.freeze_delay"),
        Value::Int(10),
        "the default stays"
    );
}

#[test]
fn the_mode_overlay_decides_the_unset_switches() {
    let root = tmp_dir("overlay");
    write_file(
        &root.join("defaults/hyperde.lua"),
        "hyperde.config{ autostart = false, portals = false }\n",
    );
    write_file(
        &root.join("defaults/hyperde/hyperde.lua"),
        "hyperde.config{ autostart = true, portals = true }\n",
    );
    let standalone = evaluate_in(&root, None);
    assert_eq!(get(&standalone, "autostart"), Value::Bool(false));
    assert_eq!(get(&standalone, "portals"), Value::Bool(false));
    let hyperde = evaluate_in(&root, Some("hyperde"));
    assert_eq!(get(&hyperde, "autostart"), Value::Bool(true));
    assert_eq!(get(&hyperde, "portals"), Value::Bool(true));
    // The user's file still wins over the overlay.
    write_main(&root, "hyperde.config{ autostart = false }\n");
    let hyperde = evaluate_in(&root, Some("hyperde"));
    assert_eq!(get(&hyperde, "autostart"), Value::Bool(false));
    assert_eq!(get(&hyperde, "portals"), Value::Bool(true));
}

#[test]
fn get_reads_staged_values_and_defaults() {
    let s = load(
        "get",
        "hyperde.config{ stop_timeout = hyperde.get(\"stop_timeout\") + 2 }\nhyperde.config{ end_grace = hyperde.get(\"stop_timeout\") }\n",
    );
    assert!(problems(&s).is_empty(), "{:?}", problems(&s));
    assert_eq!(get(&s, "stop_timeout"), Value::Float(7.0));
    assert_eq!(get(&s, "end_grace"), Value::Float(7.0));
}

#[test]
fn colon_calls_are_errors() {
    let s = load("colon", "hyperde:config{ stop_timeout = 3 }\n");
    assert!(!problems(&s).is_empty());
    assert_eq!(get(&s, "stop_timeout"), Value::Float(5.0));
}

// ---------------------------------------------------------------------------
// The portal's lenient reading

#[test]
fn the_portal_reads_its_section() {
    let root = tmp_dir("portal");
    write_main(
        &root,
        r#"
hyperde.config{
  portal = {
    toplevel_dynamic_bind = true,
    screencopy = { max_fps = 30, allow_token_by_default = true, custom_picker_binary = "/opt/picker",
                   force_shm = true, cursor_mode = 2 },
  },
}"#,
    );
    let s = portal_in(&root);
    assert!(s.errors().is_empty(), "{:?}", s.errors());
    assert_eq!(
        PortalSettings::from_snapshot(&s),
        PortalSettings {
            toplevel_dynamic_bind: true,
            max_fps: 30,
            allow_token_by_default: true,
            custom_picker_binary: "/opt/picker".to_owned(),
            force_shm: true,
            cursor_mode: 2,
        }
    );
    // The full evaluator agrees.
    assert_eq!(
        PortalSettings::from_snapshot(&evaluate_in(&root, None)),
        PortalSettings::from_snapshot(&s)
    );
    // Without a file: the defaults.
    let empty = tmp_dir("portal-empty");
    assert_eq!(
        PortalSettings::from_snapshot(&portal_in(&empty)),
        PortalSettings::default()
    );
}

#[test]
fn the_portal_ignores_everything_that_is_not_its_own() {
    let root = tmp_dir("portal-lenient");
    write_main(
        &root,
        r#"
hyperde.config{
  stop_timeout = "bad", unknown_key = 1, autostart = "yes",
  dev = { phones = true, enabled = "yes" }, apps = { x = { y = 1 } },
  shell = "dms",
  portal = { screencopy = { max_fps = 60 } },
}
hyperde.service{ name = "../a", command = "not a list" }
hyperde.service{ name = "a", command = { "x" } }
hyperde.service{ name = "a", command = { "y" } }
hyperde.remove("services", { name = "a" })
hyperde.reset_list("services")
"#,
    );
    let s = portal_in(&root);
    assert!(s.errors().is_empty(), "{:?}", s.errors());
    let settings = PortalSettings::from_snapshot(&s);
    assert_eq!(settings.max_fps, 60);
    assert_eq!(
        settings,
        PortalSettings {
            max_fps: 60,
            ..PortalSettings::default()
        }
    );
    // The same file is not valid for the session manager.
    assert!(!problems(&evaluate_in(&root, None)).is_empty());
}

#[test]
fn the_portal_still_reports_its_own_mistakes() {
    let root = tmp_dir("portal-mistakes");
    write_main(
        &root,
        "hyperde.config{ portal = { screencopy = { max_fps = \"lots\", cursor_mode = 2 } } }\n",
    );
    let s = portal_in(&root);
    let all: Vec<String> = s.errors().iter().map(ToString::to_string).collect();
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(
        all[0].contains("hyperde.lua:1:") && all[0].contains("'portal.screencopy.max_fps'"),
        "{all:?}"
    );
    let settings = PortalSettings::from_snapshot(&s);
    assert_eq!(settings.max_fps, 120, "the default stays");
    assert_eq!(settings.cursor_mode, 2, "the other values apply");
    // A flag is a boolean now.
    write_main(
        &root,
        "hyperde.config{ portal = { toplevel_dynamic_bind = 1 } }\n",
    );
    assert!(!portal_in(&root).errors().is_empty());
}

#[test]
fn snapshots_are_shared_across_threads() {
    let root = tmp_dir("threads");
    write_main(&root, "hyperde.config{ stop_timeout = 9 }\n");
    let snapshot = std::sync::Arc::new(evaluate_in(&root, None));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let snapshot = snapshot.clone();
            std::thread::spawn(move || get(&snapshot, "stop_timeout"))
        })
        .collect();
    for handle in handles {
        assert_eq!(handle.join().unwrap(), Value::Float(9.0));
    }
}
