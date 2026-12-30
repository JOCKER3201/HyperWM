// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of src/luaconf: HyperWM's catalogue and list specifications for the
// Lua settings files. Expected values: the option table as plain data
// (tests/common), the identities and merge rules of SPEC 2.5 and 2.6, and
// hypertk-luaconf's documented assembly (docs/api/hypertk-luaconf.md, A.5).

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::specs;
use hypertk_luaconf::catalogue::ValueType;
use hypertk_luaconf::paths::{Locations, Program};
use hypertk_luaconf::plan::Plan;
use hypertk_luaconf::stage::{Combine, Identity, InFile, ListOrder, Recorder};
use hypertk_luaconf::value::{KeyPath, Value};
use hyperwm_config::luaconf::{self, list_specs};
use hyperwm_config::schema::{self, classic};

fn path(s: &str) -> KeyPath {
    KeyPath::parse_dotted(s)
}

fn s(v: &str) -> Value {
    Value::Str(v.to_string())
}

fn fields(pairs: &[(&str, Value)]) -> Vec<(String, Value)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

fn map(pairs: &[(&str, Value)]) -> Value {
    Value::Map(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    )
}

fn id(pairs: &[(&str, &str)]) -> Identity {
    Identity(
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// The catalogue

#[test]
fn luaconf_catalogue_has_every_option() {
    let catalogue = luaconf::catalogue();
    let keys: Vec<_> = catalogue.keys().collect();
    let specs = specs();
    assert_eq!(keys.len(), specs.len());
    for (spec, key) in specs.iter().zip(&keys) {
        // general:col.active_border is general.col.active_border
        let dotted = spec.name.replace(':', ".");
        assert_eq!(key.path, path(&dotted), "{}", spec.name);
        // Display quotes segments that are no Lua names (tap-to-click).
        if key.path.0.iter().all(|seg| !seg.contains('-')) {
            assert_eq!(key.path.to_string(), dotted);
        }
        assert_eq!(luaconf::classic_name(&key.path), Some(spec.name.as_str()));
        assert_eq!(key.summary, spec.description);
        assert_eq!(key.legacy_id, None);
        assert!(catalogue.is_leaf(&key.path), "{}", spec.name);
    }
    assert!(!catalogue.is_leaf(&path("general")));
    assert!(!catalogue.is_leaf(&path("general.col")));
    assert!(catalogue.get(&path("general.no_such_option")).is_none());
    assert_eq!(
        path("input.touchpad.tap-to-click").to_string(),
        "input.touchpad[\"tap-to-click\"]"
    );
    assert!(
        catalogue
            .get(&path("input.touchpad.tap-to-click"))
            .is_some()
    );
    assert_eq!(
        luaconf::option_path("general:col.active_border"),
        path("general.col.active_border")
    );
}

// Expected values: the documented option table (general:border_size integer
// 0 to 20, default 1; general:gaps_in gaps 5; general:col.active_border the
// colour 0xffffffff; input:follow_mouse the map with default follow;
// decoration:blur:vibrancy 0.1696 from 0.0 to 1.0).
#[test]
fn luaconf_catalogue_types_and_defaults() {
    let catalogue = luaconf::catalogue();
    let key = |p: &str| catalogue.get(&path(p)).unwrap().clone();
    let border = key("general.border_size");
    assert_eq!(border.ty, ValueType::Int { min: 0, max: 20 });
    assert_eq!(border.default, Value::Int(1));
    assert_eq!(key("general.gaps_in").default, Value::Int(5));
    assert_eq!(key("general.gaps_in").ty, ValueType::Any);
    assert_eq!(
        key("general.col.active_border").default,
        s("rgba(ffffffff)")
    );
    assert_eq!(key("input.follow_mouse").default, s("follow"));
    assert_eq!(key("input.follow_mouse").ty, ValueType::Any);
    let vibrancy = key("decoration.blur.vibrancy");
    assert_eq!(vibrancy.default, Value::Float(0.1696));
    assert_eq!(vibrancy.ty, ValueType::Double { min: 0.0, max: 1.0 });
    assert_eq!(key("animations.enabled").default, Value::Bool(true));
    // An empty string option is the empty string, not the internal marker.
    assert_eq!(key("input.kb_model").default, s(""));
    assert_eq!(key("input.kb_model").ty, ValueType::Str);
    assert!(
        catalogue
            .check(&path("general.border_size"), &Value::Int(21))
            .is_err()
    );
    assert_eq!(
        catalogue.check(&path("general.border_size"), &Value::Float(3.0)),
        Ok(Value::Int(3))
    );
}

/// The GVariant text without its type annotation (`@x 1` is `1`).
fn untyped(text: &str) -> &str {
    match text.strip_prefix('@') {
        Some(rest) => rest.split_once(' ').map(|(_, v)| v).unwrap_or(rest),
        None => text,
    }
}

// Every Lua default converts, as the compositor converts a Lua value, to the
// option table's default (its GVariant text, OptionKey::default).
#[test]
fn luaconf_lua_defaults_equal_the_table_defaults() {
    let catalogue = luaconf::catalogue();
    for (desc, key) in catalogue.keys().zip(schema::option_keys()) {
        let text = luaconf::classic_text(&desc.default).unwrap();
        let typed =
            classic::option_value_text(&key, &text).unwrap_or_else(|e| panic!("{}: {e}", key.name));
        let expected = if key.default == "'[[EMPTY]]'" {
            "''"
        } else {
            key.default.as_str()
        };
        assert_eq!(untyped(&typed), expected, "{}", key.name);
        assert_eq!(
            luaconf::is_builtin(key.name, &desc.default),
            Ok(true),
            "{}",
            key.name
        );
    }
}

#[test]
fn luaconf_is_builtin_compares_converted_values() {
    assert_eq!(
        luaconf::is_builtin("decoration.rounding", &Value::Int(0)),
        Ok(true)
    );
    assert_eq!(
        luaconf::is_builtin("decoration:rounding", &Value::Float(0.0)),
        Ok(true)
    );
    assert_eq!(
        luaconf::is_builtin("decoration.rounding", &Value::Int(10)),
        Ok(false)
    );
    assert_eq!(
        luaconf::is_builtin("input.follow_mouse", &Value::Int(1)),
        Ok(true)
    );
    assert_eq!(
        luaconf::is_builtin("input.kb_model", &s("[[EMPTY]]")),
        Ok(true)
    );
    assert_eq!(
        luaconf::is_builtin("general.gaps_in", &Value::List(vec![Value::Int(5); 4])),
        Ok(true)
    );
    assert!(luaconf::is_builtin("general.nothing", &Value::Int(1)).is_err());
    assert!(luaconf::is_builtin("general.border_size", &s("two")).is_err());
}

// ---------------------------------------------------------------------------
// The list specifications

#[test]
fn luaconf_list_specs_follow_spec_2_5() {
    let specs = list_specs();
    let names: Vec<&str> = specs.iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        [
            "monitors",
            "devices",
            "binds",
            "curves",
            "animations",
            "gestures",
            "window_rules",
            "layer_rules",
            "workspace_rules",
            "env",
            "exec",
            "permissions"
        ]
    );
    let spec = |n: &str| specs.iter().find(|s| s.name == n).unwrap();
    for (lua, dashed) in luaconf::LUA_LIST_NAMES {
        let s = spec(lua);
        assert_eq!(luaconf::list_key_of(lua).unwrap().key, *dashed);
        if lua != dashed {
            assert_eq!(s.aliases, &[*dashed]);
        } else {
            assert!(s.aliases.is_empty());
        }
    }
    assert_eq!(
        spec("binds").identity_fields,
        &["submap", "mods", "key", "flags"]
    );
    assert_eq!(
        spec("gestures").identity_fields,
        &["fingers", "direction", "mods"]
    );
    assert_eq!(spec("monitors").identity_fields, &["output"]);
    assert_eq!(spec("workspace_rules").identity_fields, &["workspace"]);
    assert_eq!(spec("permissions").identity_fields, &["binary", "type"]);
    for n in [
        "curves",
        "animations",
        "window_rules",
        "layer_rules",
        "devices",
        "env",
        "exec",
    ] {
        assert_eq!(spec(n).identity_fields, &["name"], "{n}");
    }
    for n in [
        "window_rules",
        "layer_rules",
        "workspace_rules",
        "monitors",
        "devices",
    ] {
        assert!(matches!(spec(n).across, Combine::MergeFields), "{n}");
        assert!(matches!(spec(n).in_file, InFile::MergeFields), "{n}");
    }
    for n in [
        "binds",
        "gestures",
        "curves",
        "animations",
        "env",
        "exec",
        "permissions",
    ] {
        assert!(matches!(spec(n).across, Combine::Replace), "{n}");
    }
    for n in [
        "binds",
        "gestures",
        "animations",
        "env",
        "exec",
        "permissions",
    ] {
        assert!(matches!(spec(n).in_file, InFile::Keep), "{n}");
    }
    assert!(matches!(spec("curves").in_file, InFile::Replace));
    for s in &specs {
        let expected_first_match = s.name == "permissions";
        assert_eq!(
            matches!(s.order, ListOrder::FirstMatch),
            expected_first_match,
            "{}",
            s.name
        );
    }
}

#[test]
fn luaconf_bind_identity() {
    let spec = luaconf::list_spec("binds").unwrap();
    let identity = (spec.identity)(&fields(&[
        ("keys", s("SUPER + SHIFT + Q")),
        ("dispatcher", s("exec")),
        ("arg", s("kitty")),
    ]))
    .unwrap();
    assert_eq!(
        identity,
        Some(id(&[
            ("submap", ""),
            ("mods", "SHIFT + SUPER"),
            ("key", "q"),
            ("flags", "press")
        ]))
    );
    // Modifier spellings, key case and the order of the names do not matter;
    // behaviour flags are no trigger flags.
    let same = (spec.identity)(&fields(&[
        ("keys", s("shift + MOD4 + q")),
        ("dispatcher", s("killactive")),
        ("locked", Value::Bool(true)),
    ]))
    .unwrap();
    assert_eq!(same, identity);
    let release = (spec.identity)(&fields(&[
        ("keys", s("SUPER + Q")),
        ("release", Value::Bool(true)),
        ("submap", s("resize")),
    ]))
    .unwrap()
    .unwrap();
    assert_eq!(release.0["flags"], "release");
    assert_eq!(release.0["submap"], "resize");
    assert!((spec.identity)(&fields(&[("dispatcher", s("exec"))])).is_err());

    let parsed =
        (spec.parse_identity)(&map(&[("keys", s("SUPER + Q")), ("submap", s(""))])).unwrap();
    assert_eq!(
        parsed,
        id(&[("mods", "SUPER"), ("key", "q"), ("submap", "")])
    );
    assert_eq!(
        (spec.parse_identity)(&s("SUPER, Q")).unwrap(),
        id(&[("mods", "SUPER"), ("key", "q")])
    );
    assert!((spec.parse_identity)(&Value::Int(1)).is_err());
}

#[test]
fn luaconf_other_identities() {
    let identity =
        |list: &str, f: &[(&str, Value)]| (luaconf::list_spec(list).unwrap().identity)(&fields(f));
    assert_eq!(
        identity(
            "gestures",
            &[
                ("fingers", Value::Int(3)),
                ("direction", s("Horizontal")),
                ("action", s("workspace"))
            ]
        )
        .unwrap(),
        Some(id(&[
            ("fingers", "3"),
            ("direction", "horizontal"),
            ("mods", "")
        ]))
    );
    assert_eq!(
        identity(
            "animations",
            &[("leaf", s("windows")), ("speed", Value::Float(4.0))]
        )
        .unwrap(),
        Some(id(&[("name", "windows")]))
    );
    assert_eq!(
        identity("monitors", &[("output", s("")), ("mode", s("preferred"))]).unwrap(),
        Some(id(&[("output", "")]))
    );
    assert!(identity("monitors", &[("mode", s("preferred"))]).is_err());
    assert_eq!(
        identity("window_rules", &[("float", Value::Bool(true))]).unwrap(),
        None
    );
    assert_eq!(identity("window_rules", &[("name", s(""))]).unwrap(), None);
    assert_eq!(
        identity(
            "layer_rules",
            &[("name", s("x")), ("blur", Value::Bool(true))]
        )
        .unwrap(),
        Some(id(&[("name", "x")]))
    );
    assert_eq!(identity("exec", &[("command", s("true"))]).unwrap(), None);
    assert_eq!(
        identity("exec", &[("command", s("true")), ("name", s("bar"))]).unwrap(),
        Some(id(&[("name", "bar")]))
    );
    assert_eq!(
        identity(
            "permissions",
            &[
                ("binary", s(" /usr/bin/x ")),
                ("type", s("Screencopy")),
                ("mode", s("allow"))
            ]
        )
        .unwrap(),
        Some(id(&[("binary", " /usr/bin/x "), ("type", "screencopy")]))
    );
    assert_eq!(
        identity("workspace_rules", &[("workspace", s(" 1 "))]).unwrap(),
        Some(id(&[("workspace", "1")]))
    );
    assert!(identity("env", &[("value", s("1"))]).is_err());
    // The compositor keys a device by its name with spaces as '-', so both
    // spellings are one device (to merge with, or to remove).
    assert_eq!(
        identity(
            "devices",
            &[
                ("name", s(" Example Mouse ")),
                ("sensitivity", Value::Float(0.5))
            ]
        )
        .unwrap(),
        Some(id(&[("name", "Example-Mouse")]))
    );
    assert_eq!(
        (luaconf::list_spec("devices").unwrap().parse_identity)(&s("Example Mouse")).unwrap(),
        id(&[("name", "Example-Mouse")])
    );
    assert_eq!(
        (luaconf::list_spec("devices").unwrap().parse_identity)(&map(&[(
            "name",
            s("Example-Mouse")
        )]))
        .unwrap(),
        id(&[("name", "Example-Mouse")])
    );
    let parse = |list: &str, v: Value| (luaconf::list_spec(list).unwrap().parse_identity)(&v);
    assert_eq!(
        parse("animations", map(&[("leaf", s("fade"))])).unwrap(),
        id(&[("name", "fade")])
    );
    assert_eq!(
        parse("monitors", s("DP-1")).unwrap(),
        id(&[("output", "DP-1")])
    );
    assert_eq!(
        parse(
            "gestures",
            map(&[("fingers", Value::Int(3)), ("mods", s("super"))])
        )
        .unwrap(),
        id(&[("fingers", "3"), ("mods", "SUPER")])
    );
    // An unknown field is passed on for the recorder to report.
    assert_eq!(
        parse("curves", map(&[("colour", s("x"))])).unwrap(),
        id(&[("colour", "x")])
    );
}

#[test]
fn luaconf_exec_labels() {
    assert_eq!(
        luaconf::exec_label(&fields(&[("command", s("bar"))]), 3),
        "exec-3"
    );
    assert_eq!(
        luaconf::exec_label(&fields(&[("command", s("bar")), ("name", s("panel"))]), 3),
        "panel"
    );
}

// ---------------------------------------------------------------------------
// Assembly across files with hypertk-luaconf's recorder

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("luaconf-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("cfg")).unwrap();
    std::fs::create_dir_all(dir.join("state")).unwrap();
    std::fs::create_dir_all(dir.join("defaults")).unwrap();
    std::fs::write(dir.join("defaults/hyperwm.lua"), "-- defaults\n").unwrap();
    std::fs::write(dir.join("cfg/hyperwm.lua"), "-- main\n").unwrap();
    dir
}

fn plan(root: &Path) -> Plan {
    let vars: BTreeMap<&str, PathBuf> = BTreeMap::from([
        ("HYPERDE_CONFIG_DIR", root.join("cfg")),
        ("HYPERDE_STATE_DIR", root.join("state")),
        ("HYPERDE_DEFAULTS_DIR", root.join("defaults")),
    ]);
    let get = |name: &str| vars.get(name).map(|p| p.clone().into_os_string());
    let locations = Locations::from_vars(&get).expect("locations");
    Plan::build(Program::HyperWm, &locations, None)
}

type Calls<'a> = &'a [(&'a str, Vec<(String, Value)>)];

/// Records the defaults file's entries, then the main file's entries and
/// removals, and settles the generation.
fn generation(
    name: &str,
    defaults: Calls,
    main: Calls,
    removes: &[(&str, Value)],
) -> hypertk_luaconf::stage::Generation {
    let root = tmp(name);
    let plan = plan(&root);
    assert_eq!(plan.files.len(), 2, "{:?}", plan.files);
    let mut recorder = Recorder::new(&plan, &list_specs(), None);
    for (i, file) in plan.files.iter().enumerate() {
        recorder.begin_file(file);
        let calls = if i == 0 { defaults } else { main };
        for (n, (list, f)) in calls.iter().enumerate() {
            let origin = recorder.origin(&file.path, Some(n as u32 + 1));
            recorder.entry(list, f.clone(), origin).unwrap();
        }
        if i == 1 {
            for (list, identity) in removes {
                let origin = recorder.origin(&file.path, Some(100));
                recorder.remove(list, identity, origin).unwrap();
            }
        }
        recorder.end_file_ok();
    }
    recorder.finish()
}

fn assembled(g: &hypertk_luaconf::stage::Generation, list: &str) -> Vec<Vec<(String, Value)>> {
    g.assemble(&luaconf::list_spec(list).unwrap())
        .into_iter()
        .map(|a| a.entry.fields)
        .collect()
}

fn get<'a>(f: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    f.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

#[test]
fn luaconf_assembly_merges_named_rules_and_replaces_binds() {
    let g = generation(
        "assembly",
        &[
            (
                "window_rules",
                fields(&[
                    ("name", s("float-run")),
                    ("float", Value::Bool(true)),
                    ("match", map(&[("class", s("run"))])),
                ]),
            ),
            ("window-rules", fields(&[("float", Value::Bool(true))])),
            (
                "binds",
                fields(&[
                    ("keys", s("SUPER + Q")),
                    ("dispatcher", s("exec")),
                    ("arg", s("term")),
                ]),
            ),
            (
                "binds",
                fields(&[
                    ("keys", s("SUPER + Q")),
                    ("dispatcher", s("exec")),
                    ("arg", s("other")),
                    ("release", Value::Bool(true)),
                ]),
            ),
            (
                "binds",
                fields(&[("keys", s("SUPER + C")), ("dispatcher", s("killactive"))]),
            ),
            (
                "exec",
                fields(&[("command", s("panel")), ("name", s("panel"))]),
            ),
            ("exec", fields(&[("command", s("tray"))])),
            (
                "permissions",
                fields(&[
                    ("binary", s("a")),
                    ("type", s("screencopy")),
                    ("mode", s("deny")),
                ]),
            ),
        ],
        &[
            (
                "window_rules",
                fields(&[("name", s("float-run")), ("size", s("400 300"))]),
            ),
            (
                "binds",
                fields(&[
                    ("keys", s("super + q")),
                    ("dispatcher", s("exec")),
                    ("arg", s("mine")),
                ]),
            ),
            (
                "exec",
                fields(&[("command", s("my-panel")), ("name", s("panel"))]),
            ),
            ("exec", fields(&[("command", s("tray"))])),
            (
                "permissions",
                fields(&[
                    ("binary", s("b")),
                    ("type", s("screencopy")),
                    ("mode", s("allow")),
                ]),
            ),
        ],
        &[("binds", map(&[("keys", s("SUPER + C"))]))],
    );

    // The named rule merges per field (the main file adds size, the defaults'
    // float and match stay); the unnamed rule accumulates.
    let rules = assembled(&g, "window_rules");
    assert_eq!(rules.len(), 2);
    let named = rules.iter().find(|r| get(r, "name").is_some()).unwrap();
    assert_eq!(get(named, "float"), Some(&Value::Bool(true)));
    assert_eq!(get(named, "size"), Some(&s("400 300")));
    assert!(get(named, "match").is_some());

    // The main file's SUPER + Q press bind replaces the default press bind;
    // the release bind has another identity and stays; SUPER + C is removed.
    let binds = assembled(&g, "binds");
    let args: Vec<&Value> = binds.iter().filter_map(|b| get(b, "arg")).collect();
    assert_eq!(args, [&s("other"), &s("mine")]);

    // A named exec entry is replaced; unnamed ones accumulate.
    let exec = assembled(&g, "exec");
    let commands: Vec<&Value> = exec.iter().filter_map(|e| get(e, "command")).collect();
    assert_eq!(commands, [&s("tray"), &s("my-panel"), &s("tray")]);

    // Permissions: the main file's rule comes first (the first match decides).
    let permissions = assembled(&g, "permissions");
    let binaries: Vec<&Value> = permissions
        .iter()
        .filter_map(|p| get(p, "binary"))
        .collect();
    assert_eq!(binaries, [&s("b"), &s("a")]);
}

#[test]
fn luaconf_assembly_merges_monitors_by_output() {
    let g = generation(
        "monitors",
        &[(
            "monitors",
            fields(&[
                ("output", s("")),
                ("mode", s("preferred")),
                ("scale", s("auto")),
            ]),
        )],
        &[(
            "monitors",
            fields(&[("output", s("")), ("scale", s("1.5"))]),
        )],
        &[],
    );
    let monitors = assembled(&g, "monitors");
    assert_eq!(monitors.len(), 1);
    assert_eq!(get(&monitors[0], "mode"), Some(&s("preferred")));
    assert_eq!(get(&monitors[0], "scale"), Some(&s("1.5")));
}
