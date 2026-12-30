// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The catalogue of hyperde.lua without Lua: keys, defaults, flags, the
// services list's rules, the checks and the portal section.

use std::collections::{BTreeMap, BTreeSet};

use hyperde_config::{
    MAX_SECONDS, MODE_DEPENDENT_KEYS, MOVED_KEYS, PORTAL_CONF_KEYS, PortalSettings, ServiceDef,
    TABLET_MODES, apps_text, catalogue, command_words, effective_tablet_mode, list_field_apply,
    list_specs, mode_default, moved_keys, portal_catalogue, service_def, service_field_apply,
    string_list, validate_values,
};
use hypertk_luaconf::catalogue::{Apply, Catalogue, Storage, Strictness, ValueType};
use hypertk_luaconf::paths::SessionMode;
use hypertk_luaconf::stage::{Combine, Identity, InFile, ListOrder};
use hypertk_luaconf::value::{KeyPath, Value};

fn path(dotted: &str) -> KeyPath {
    KeyPath(dotted.split('.').map(str::to_owned).collect())
}

fn text(s: &str) -> Value {
    Value::Str(s.to_owned())
}

fn list(items: &[&str]) -> Value {
    Value::List(items.iter().map(|s| text(s)).collect())
}

fn map(pairs: &[(&str, Value)]) -> Value {
    Value::Map(
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn fields(pairs: &[(&str, Value)]) -> Vec<(String, Value)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

fn default_of(dotted: &str) -> Value {
    catalogue()
        .get(&path(dotted))
        .unwrap_or_else(|| panic!("no key {dotted}"))
        .default
        .clone()
}

// The keys are 1:1 with the TOML file's (crates/hyperde/src/config.rs), plus
// background, portal and the moved keys.
#[test]
fn catalogue_has_exactly_the_documented_keys() {
    let expected = [
        "compositor",
        "standalone_compositor",
        "session_bus",
        "activation_env_command",
        "stop_timeout",
        "env_timeout",
        "end_grace",
        "dialog_timeout",
        "autostart",
        "portals",
        "accessibility",
        "dev.enabled",
        "dev.tablet_mode",
        "dev.phone",
        "dev.phone_diagonal",
        "dev.phone_output",
        "dev.shell_dev",
        "dev.shell_debug",
        "dev.touch_first",
        "dev.verbose",
        "apps.*",
        "background.never_stop",
        "background.freeze",
        "background.freeze_delay",
        "portal.toplevel_dynamic_bind",
        "portal.screencopy.max_fps",
        "portal.screencopy.allow_token_by_default",
        "portal.screencopy.custom_picker_binary",
        "portal.screencopy.force_shm",
        "portal.screencopy.cursor_mode",
        "shell",
        "tablet_mode",
        "auto_rotate",
        "rotate_output",
        "sensor",
    ];
    let actual: Vec<String> = catalogue().keys().map(|k| k.path.0.join(".")).collect();
    assert_eq!(actual, expected);
    assert_eq!(catalogue().strictness(), Strictness::Strict);
    for key in catalogue().keys() {
        assert!(
            !key.summary.is_empty() && !key.description.is_empty(),
            "{}",
            key.path
        );
        assert_eq!(key.storage, Storage::Setting);
        assert!(!key.secret && key.bridge.is_none());
    }
}

// Config::default() of the TOML reader.
#[test]
fn defaults_are_the_session_managers_defaults() {
    assert_eq!(
        default_of("compositor"),
        list(&["start-hyperwm", "--path", "hyper-shell"])
    );
    assert_eq!(
        default_of("standalone_compositor"),
        list(&["start-hyperwm", "--path", "hyperwm"])
    );
    assert_eq!(
        default_of("session_bus"),
        list(&["dbus-daemon", "--session"])
    );
    assert_eq!(
        default_of("activation_env_command"),
        list(&["dinitctl", "setenv"])
    );
    assert_eq!(default_of("stop_timeout"), Value::Float(5.0));
    assert_eq!(default_of("env_timeout"), Value::Float(10.0));
    assert_eq!(default_of("end_grace"), Value::Float(5.0));
    assert_eq!(default_of("dialog_timeout"), Value::Int(60));
    assert_eq!(default_of("tablet_mode"), text("auto"));
    // The dev table's defaults (DevConfig::default()).
    assert_eq!(default_of("dev.enabled"), Value::Bool(false));
    assert_eq!(default_of("dev.tablet_mode"), text("auto"));
    assert_eq!(default_of("dev.phone"), Value::Bool(false));
    assert_eq!(default_of("dev.phone_diagonal"), Value::Float(6.5));
    assert_eq!(default_of("dev.phone_output"), text(""));
    for key in ["shell_dev", "shell_debug", "touch_first", "verbose"] {
        assert_eq!(default_of(&format!("dev.{key}")), Value::Bool(false));
    }
    // The background settings (AppSettings::default()).
    assert_eq!(default_of("background.never_stop"), Value::List(Vec::new()));
    assert_eq!(default_of("background.freeze"), Value::Bool(false));
    assert_eq!(default_of("background.freeze_delay"), Value::Int(10));
}

#[test]
fn apply_flags_follow_the_spec() {
    let apply = |key: &str| catalogue().get(&path(key)).unwrap().apply;
    for key in [
        "compositor",
        "standalone_compositor",
        "session_bus",
        "activation_env_command",
        "stop_timeout",
        "env_timeout",
        "end_grace",
        "dialog_timeout",
        "autostart",
        "portals",
        "accessibility",
    ] {
        assert_eq!(apply(key), Apply::NextLogin, "{key}");
    }
    for key in catalogue().keys() {
        let top = &key.path.0[0];
        if ["dev", "apps", "background", "portal"].contains(&top.as_str()) {
            assert_eq!(key.apply, Apply::Live, "{}", key.path);
        }
    }
    assert_eq!(service_field_apply("restart_delay"), Apply::Live);
    assert_eq!(service_field_apply("max_restarts"), Apply::Live);
    assert_eq!(service_field_apply("restart_window"), Apply::Live);
    assert_eq!(service_field_apply("command"), Apply::NextLogin);
    assert_eq!(
        list_field_apply("services", "restart_delay"),
        Some(Apply::Live)
    );
    assert_eq!(list_field_apply("other", "restart_delay"), None);
}

#[test]
fn the_freeze_delay_has_its_range() {
    let c = catalogue();
    let delay = c.get(&path("background.freeze_delay")).unwrap();
    assert_eq!(delay.ty, ValueType::Int { min: 1, max: 3600 });
    assert!(c.get(&path("background.never_stop")).is_some());
    assert!(c.get(&path("background.freeze")).is_some());
}

#[test]
fn types_check_ranges_and_choices() {
    let c = catalogue();
    let ok = |key: &str, v: Value| c.check(&path(key), &v);
    // Seconds: numbers from 0; an integer is a number; the result is a float.
    assert_eq!(ok("stop_timeout", Value::Int(3)), Ok(Value::Float(3.0)));
    assert!(ok("stop_timeout", Value::Int(-1)).is_err());
    assert!(ok("stop_timeout", Value::Float(MAX_SECONDS * 2.0)).is_err());
    assert!(ok("stop_timeout", Value::Float(f64::NAN)).is_err());
    assert!(ok("stop_timeout", Value::Bool(true)).is_err());
    assert!(ok("end_grace", text("long")).is_err());
    // dialog_timeout: whole seconds from 0.
    assert_eq!(ok("dialog_timeout", Value::Float(2.0)), Ok(Value::Int(2)));
    assert!(ok("dialog_timeout", Value::Int(-1)).is_err());
    assert!(ok("dialog_timeout", Value::Float(1.5)).is_err());
    // The mode switches are booleans.
    assert!(ok("autostart", text("yes")).is_err());
    // Tablet modes.
    for mode in TABLET_MODES {
        assert!(ok("dev.tablet_mode", text(mode)).is_ok());
        assert!(ok("tablet_mode", text(mode)).is_ok());
    }
    assert!(ok("dev.tablet_mode", text("sometimes")).is_err());
    assert!(ok("tablet_mode", Value::Bool(true)).is_err());
    // The phone's diagonal: above 0 (0.1) and at most 7 inches.
    assert_eq!(
        ok("dev.phone_diagonal", Value::Int(6)),
        Ok(Value::Float(6.0))
    );
    for bad in [Value::Int(10), Value::Int(0), Value::Bool(true)] {
        assert!(ok("dev.phone_diagonal", bad).is_err());
    }
    // The command lists: lists of strings; the compositors also take a bare
    // string, so their type is Any and `command_words` decides.
    assert_eq!(ok("session_bus", list(&["a"])), Ok(list(&["a"])));
    assert_eq!(
        ok("activation_env_command", map(&[])),
        Ok(Value::List(Vec::new()))
    );
    assert!(ok("session_bus", text("a")).is_err());
    assert!(ok("compositor", text("a")).is_ok());
    // Maps: apps take any name.
    assert!(ok("apps.stop-grace-ms", Value::Int(5000)).is_ok());
    assert!(ok("apps.terminal", list(&["foot", "-e"])).is_ok());
    // Unknown keys are errors from the catalogue.
    assert!(
        c.check(&path("dev.phones"), &Value::Bool(true))
            .unwrap_err()
            .contains("unknown")
    );
    // background.
    assert!(ok("background.freeze_delay", Value::Int(0)).is_err());
    assert!(ok("background.freeze_delay", Value::Int(3601)).is_err());
    assert_eq!(
        ok("background.never_stop", map(&[])),
        Ok(Value::List(Vec::new()))
    );
}

#[test]
fn the_moved_keys_are_catalogue_keys() {
    assert_eq!(MOVED_KEYS.len(), 5);
    let all = catalogue();
    for (key, place) in MOVED_KEYS {
        let desc = all.get(&path(key)).unwrap_or_else(|| panic!("{key}"));
        assert!(desc.description.contains(place), "{key}");
        assert_eq!(desc.apply, Apply::Live);
    }
    // Only the legacy tablet_mode is checked; the others take anything.
    assert!(catalogue().check(&path("shell"), &text("dms")).is_ok());
    assert!(catalogue().check(&path("sensor"), &Value::Int(1)).is_ok());
    let set: BTreeSet<&str> = [
        "shell",
        "sensor",
        "auto_rotate",
        "tablet_mode",
        "stop_timeout",
    ]
    .into_iter()
    .collect();
    let named = moved_keys(&|key| set.contains(key));
    let names: Vec<&str> = named.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["shell", "tablet_mode", "auto_rotate", "sensor"]);
    assert_eq!(named[1].1, "HyperWM's setting desktop:tablet_mode");
    assert!(moved_keys(&|_| false).is_empty());
}

#[test]
fn compositor_commands_take_a_list_or_a_bare_string() {
    assert_eq!(
        command_words("compositor", &list(&["a", "--b"])).unwrap(),
        ["a", "--b"]
    );
    assert_eq!(
        command_words("compositor", &text("hyper-shell")).unwrap(),
        ["hyper-shell"]
    );
    for bad in [
        list(&[]),
        map(&[]),
        text(""),
        list(&[""]),
        Value::Int(1),
        Value::List(vec![Value::Int(1)]),
    ] {
        assert_eq!(
            command_words("compositor", &bad).unwrap_err(),
            "'compositor' must be a non-empty list of strings",
            "{bad:?}"
        );
    }
    assert_eq!(string_list("x", &map(&[])).unwrap(), Vec::<String>::new());
    assert!(string_list("x", &text("a")).is_err());
    assert!(string_list("x", &list(&[""])).is_err());
}

#[test]
fn validate_values_checks_what_types_cannot() {
    let values: BTreeMap<&str, Value> = BTreeMap::new();
    let get = |key: &str| values.get(key).cloned().or_else(|| Some(default_of(key)));
    assert!(validate_values(&get).is_empty(), "the defaults are valid");

    let check = |pairs: &[(&'static str, Value)]| {
        let pairs: BTreeMap<&str, Value> = pairs.iter().cloned().collect();
        validate_values(&|key: &str| pairs.get(key).cloned().or_else(|| Some(default_of(key))))
    };
    assert!(check(&[("compositor", text("hyper-shell"))]).is_empty());
    let issues = check(&[("compositor", list(&[]))]);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].key, path("compositor"));
    assert_eq!(
        issues[0].message,
        "'compositor' must be a non-empty list of strings"
    );
    assert_eq!(check(&[("standalone_compositor", map(&[]))]).len(), 1);
    assert_eq!(
        check(&[("session_bus", list(&[]))]).len(),
        1,
        "no session bus command"
    );
    assert!(
        check(&[("activation_env_command", list(&[]))]).is_empty(),
        "off"
    );
    assert_eq!(check(&[("activation_env_command", list(&[""]))]).len(), 1);
}

#[test]
fn apps_values_become_text() {
    assert_eq!(apps_text("a", &text("x y")).unwrap(), "x y");
    assert_eq!(apps_text("a", &Value::Int(5000)).unwrap(), "5000");
    assert_eq!(apps_text("a", &Value::Float(0.5)).unwrap(), "0.5");
    assert_eq!(apps_text("a", &Value::Bool(true)).unwrap(), "true");
    assert_eq!(
        apps_text("terminal", &list(&["foot", "-e"])).unwrap(),
        "foot -e"
    );
    assert_eq!(apps_text("a", &map(&[])).unwrap(), "");
    let error = "[apps] 'a' has the wrong type";
    assert_eq!(
        apps_text("a", &map(&[("x", Value::Int(1))])).unwrap_err(),
        error
    );
    assert_eq!(
        apps_text("a", &Value::List(vec![Value::Int(1)])).unwrap_err(),
        error
    );
}

#[test]
fn the_mode_decides_unset_switches() {
    for key in MODE_DEPENDENT_KEYS {
        assert_eq!(mode_default(key, SessionMode::HyperDe), Some(true), "{key}");
        assert_eq!(
            mode_default(key, SessionMode::Standalone),
            Some(false),
            "{key}"
        );
        assert_eq!(catalogue().get(&path(key)).unwrap().ty, ValueType::Bool);
    }
    assert_eq!(mode_default("stop_timeout", SessionMode::HyperDe), None);
}

#[test]
fn tablet_mode_follows_dev_only_when_enabled() {
    let get = |pairs: &'static [(&'static str, &'static str)], enabled: bool| {
        move |key: &str| match key {
            "dev.enabled" => Some(Value::Bool(enabled)),
            _ => pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| text(v)),
        }
    };
    let pairs = &[("tablet_mode", "off"), ("dev.tablet_mode", "on")];
    assert_eq!(effective_tablet_mode(&get(pairs, false)), "off");
    assert_eq!(effective_tablet_mode(&get(pairs, true)), "on", "[dev] wins");
    assert_eq!(effective_tablet_mode(&get(&[], false)), "auto");
}

// ---------------------------------------------------------------------------
// The services list

fn service(pairs: &[(&str, Value)]) -> Result<ServiceDef, String> {
    service_def(&fields(pairs))
}

fn minimal() -> Vec<(&'static str, Value)> {
    vec![("name", text("a")), ("command", list(&["x"]))]
}

#[test]
fn service_defaults_and_values() {
    let def = service(&minimal()).unwrap();
    assert_eq!(def, ServiceDef::new("a", vec!["x".to_owned()]));
    assert_eq!(
        (
            def.restart_delay,
            def.max_restarts,
            def.restart_window,
            def.optional
        ),
        (2.0, 5, 60.0, false)
    );
    let mut all = minimal();
    all.extend([
        ("restart_delay", Value::Float(0.5)),
        ("max_restarts", Value::Int(1)),
        ("restart_window", Value::Int(30)),
        ("optional", Value::Bool(true)),
    ]);
    let def = service(&all).unwrap();
    assert_eq!(
        (
            def.restart_delay,
            def.max_restarts,
            def.restart_window,
            def.optional
        ),
        (0.5, 1, 30.0, true)
    );
    // Whole numbers written as floats are whole numbers.
    let mut float_count = minimal();
    float_count.push(("max_restarts", Value::Float(3.0)));
    assert_eq!(service(&float_count).unwrap().max_restarts, 3);
    // A huge count is clamped as before.
    let mut huge = minimal();
    huge.push(("max_restarts", Value::Int(i64::MAX)));
    assert_eq!(service(&huge).unwrap().max_restarts, u32::MAX);
}

// The `[[service]]` cases of test_bad_files_are_rejected and their messages.
#[test]
fn service_errors_keep_the_toml_messages() {
    let with = |extra: (&'static str, Value)| {
        let mut all = minimal();
        all.retain(|(k, _)| *k != extra.0);
        all.push(extra);
        service(&all).unwrap_err()
    };
    let command = "service 'a': 'command' must be a non-empty list of strings";
    assert_eq!(with(("command", text("not a list"))), command);
    assert_eq!(with(("command", list(&[]))), command);
    assert_eq!(with(("command", list(&[""]))), command);
    assert_eq!(
        service(&[("name", text("a"))]).unwrap_err(),
        command,
        "no command"
    );
    let plain = "service: 'name' must be a plain non-empty name";
    for name in ["", "../a", "a/b", ".", ".."] {
        assert_eq!(with(("name", text(name))), plain, "{name:?}");
    }
    assert_eq!(
        service(&[("command", list(&["x"]))]).unwrap_err(),
        plain,
        "no name"
    );
    assert_eq!(
        with(("name", Value::Int(1))),
        "service: 'name' has the wrong type"
    );
    assert_eq!(
        with(("optional", text("yes"))),
        "service 'a': 'optional' must be true or false"
    );
    assert_eq!(
        with(("max_restarts", Value::Int(-1))),
        "service 'a': 'max_restarts' must not be negative"
    );
    assert_eq!(
        with(("max_restarts", Value::Float(1.5))),
        "service 'a': 'max_restarts' has the wrong type"
    );
    assert_eq!(
        with(("restart_delay", Value::Float(-0.5))),
        "service 'a': 'restart_delay' must not be negative"
    );
    assert_eq!(
        with(("restart_window", Value::Int(-1))),
        "service 'a': 'restart_window' must not be negative"
    );
    assert_eq!(
        with(("restart_window", text("long"))),
        "service 'a': 'restart_window' has the wrong type"
    );
    assert_eq!(
        with(("restart_delay", Value::Float(f64::INFINITY))),
        "service 'a': 'restart_delay' must be a finite number"
    );
    assert!(
        with(("restart_delay", Value::Float(MAX_SECONDS + 1.0))).contains("must not be more than")
    );
    assert_eq!(
        with(("restart_dely", Value::Int(1))),
        "service 'a': unknown option 'restart_dely'"
    );
}

#[test]
fn services_list_rules() {
    let specs = list_specs();
    let [spec] = specs.as_slice() else {
        panic!("one list");
    };
    assert_eq!(spec.name, "services");
    assert_eq!(spec.aliases, ["service"]);
    assert_eq!(spec.identity_fields, ["name"]);
    assert!(matches!(spec.order, ListOrder::LastWins));
    assert!(matches!(spec.across, Combine::Replace));
    assert!(matches!(spec.in_file, InFile::Error));
    // The identity is the name; the entry is validated on the way.
    let identity = (spec.identity)(&fields(&minimal())).unwrap().unwrap();
    assert_eq!(
        identity,
        Identity(BTreeMap::from([("name".to_owned(), "a".to_owned())]))
    );
    assert!((spec.identity)(&fields(&[("name", text("a"))])).is_err());
    // remove("services", { name = "x" })
    let parsed = (spec.parse_identity)(&map(&[("name", text("x"))])).unwrap();
    assert_eq!(parsed.0.get("name").map(String::as_str), Some("x"));
    assert!((spec.parse_identity)(&text("x")).is_err());
    assert!((spec.parse_identity)(&map(&[("name", Value::Int(1))])).is_err());
}

// ---------------------------------------------------------------------------
// The portal section

#[test]
fn portal_defaults_are_the_portals_defaults() {
    // PortalConfig::default() of the portal's old reader.
    let settings = PortalSettings::default();
    assert_eq!(
        (
            settings.toplevel_dynamic_bind,
            settings.max_fps,
            settings.allow_token_by_default,
            settings.custom_picker_binary.as_str(),
            settings.force_shm,
            settings.cursor_mode
        ),
        (false, 120, false, "", false, 0)
    );
    let from_catalogue =
        PortalSettings::from_values(&|key| catalogue().get(&path(key)).map(|k| k.default.clone()));
    assert_eq!(from_catalogue, settings);
}

// The old portal reader took any integer for these two (an unknown cursor mode
// leaves the portal's own choice, a frame rate of 0 or less means no limit),
// so any integer value must be accepted.
#[test]
fn portal_integers_accept_what_the_old_reader_accepted() {
    let portal = portal_catalogue();
    for key in ["portal.screencopy.max_fps", "portal.screencopy.cursor_mode"] {
        for value in [-1, 0, 5, 100_000, i64::MIN, i64::MAX] {
            assert_eq!(
                portal.check(&path(key), &Value::Int(value)),
                Ok(Value::Int(value)),
                "{key} = {value}"
            );
        }
    }
}

#[test]
fn portal_conf_keys_map_to_catalogue_keys() {
    assert_eq!(PORTAL_CONF_KEYS.len(), 6);
    let portal = portal_catalogue();
    assert_eq!(portal.strictness(), Strictness::Lenient);
    assert_eq!(portal.keys().count(), 6);
    for (old, new) in PORTAL_CONF_KEYS {
        assert!(old.contains(':'), "{old}");
        let desc = portal
            .get(&KeyPath::parse_dotted(new))
            .unwrap_or_else(|| panic!("{new}"));
        assert_eq!(desc.apply, Apply::Live);
        assert!(catalogue().get(&desc.path).is_some(), "{new}");
    }
    // The flags that were 0 and 1 are booleans.
    for flag in [
        "portal.toplevel_dynamic_bind",
        "portal.screencopy.allow_token_by_default",
        "portal.screencopy.force_shm",
    ] {
        assert_eq!(
            portal.get(&path(flag)).unwrap().ty,
            ValueType::Bool,
            "{flag}"
        );
    }
}

#[test]
fn portal_settings_read_values_and_keep_defaults_for_the_rest() {
    let get = |key: &str| match key {
        "portal.toplevel_dynamic_bind" => Some(Value::Bool(true)),
        "portal.screencopy.max_fps" => Some(Value::Int(30)),
        "portal.screencopy.custom_picker_binary" => Some(text("/opt/picker")),
        "portal.screencopy.force_shm" => Some(Value::Int(1)), // wrong type: ignored
        "portal.screencopy.cursor_mode" => Some(Value::Int(2)),
        _ => None,
    };
    assert_eq!(
        PortalSettings::from_values(&get),
        PortalSettings {
            toplevel_dynamic_bind: true,
            max_fps: 30,
            allow_token_by_default: false,
            custom_picker_binary: "/opt/picker".to_owned(),
            force_shm: false,
            cursor_mode: 2,
        }
    );
}

#[test]
fn shared_values_cross_threads() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Catalogue>();
    send_sync::<ServiceDef>();
    send_sync::<PortalSettings>();
    let shared = catalogue();
    let handle = std::thread::spawn(move || shared.keys().count());
    assert_eq!(handle.join().unwrap(), catalogue().keys().count());
    // One catalogue is built and shared.
    assert!(std::sync::Arc::ptr_eq(&catalogue(), &catalogue()));
}
