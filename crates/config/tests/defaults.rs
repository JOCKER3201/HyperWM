// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the packaged defaults data/defaults/hyperwm.lua (SPEC 1.4): the
// file evaluates without errors, every option it sets exists and differs from
// its built-in, every list entry is valid for its list (known fields, typed
// values, an identity), every exec entry and window or layer rule is named,
// the launcher bind follows hyperwm.safe_mode, and the file names no host
// path. The evaluation uses a small recording stub of the `hyperwm` table
// (nested config tables stop where the catalogue has a key, as the loader's
// do); the loader's own RecordingHost runs these checks again in the
// compositor's tests.

use std::cell::RefCell;
use std::rc::Rc;

use hypertk_luaconf::value::{KeyPath, Value};
use hyperwm_config::luaconf;
use hyperwm_config::schema::classic;
use mlua::{Lua, Table, Value as LuaValue};

const DEFAULTS: &str = include_str!("../data/defaults/hyperwm.lua");

#[derive(Default)]
struct Recorded {
    options: Vec<(KeyPath, Value)>,
    entries: Vec<(String, Vec<(String, Value)>)>,
    errors: Vec<String>,
}

fn walk(table: &Table, prefix: &[String], out: &mut Recorded) -> mlua::Result<()> {
    let catalogue = luaconf::catalogue();
    let mut pairs: Vec<(String, LuaValue)> = Vec::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair?;
        match k {
            LuaValue::String(k) => pairs.push((k.to_str()?.to_string(), v)),
            other => out
                .errors
                .push(format!("config: a non-string key {other:?}")),
        }
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    for (key, value) in pairs {
        let mut path = prefix.to_vec();
        path.extend(KeyPath::parse_dotted(&key).0);
        let path = KeyPath(path);
        if !catalogue.is_leaf(&path) {
            match &value {
                LuaValue::Table(sub) => walk(sub, &path.0, out)?,
                _ => out
                    .errors
                    .push(format!("'{path}' is a section, not an option")),
            }
            continue;
        }
        if catalogue.get(&path).is_none() {
            out.errors.push(format!("unknown config key '{path}'"));
            continue;
        }
        match Value::from_lua(&value) {
            Ok(v) => out.options.push((path, v)),
            Err(e) => out.errors.push(format!("error setting '{path}': {e}")),
        }
    }
    Ok(())
}

fn entry_fields(value: &LuaValue) -> Result<Vec<(String, Value)>, String> {
    match Value::from_lua(value).map_err(|e| e.to_string())? {
        Value::Map(map) => Ok(map.into_iter().collect()),
        other => Err(format!("an entry must be a table, got {other:?}")),
    }
}

/// Evaluates the defaults with `hyperwm.safe_mode` set to `safe_mode`.
fn evaluate(safe_mode: bool) -> Recorded {
    let lua = Lua::new();
    let recorded = Rc::new(RefCell::new(Recorded::default()));
    let api = lua.create_table().unwrap();
    api.set("safe_mode", safe_mode).unwrap();

    let r = recorded.clone();
    api.set(
        "config",
        lua.create_function(move |_, table: Table| walk(&table, &[], &mut r.borrow_mut()))
            .unwrap(),
    )
    .unwrap();

    for (function, list) in [
        ("bind", "binds"),
        ("monitor", "monitors"),
        ("device", "devices"),
        ("curve", "curves"),
        ("bezier", "curves"),
        ("animation", "animations"),
        ("gesture", "gestures"),
        ("window_rule", "window_rules"),
        ("layer_rule", "layer_rules"),
        ("workspace_rule", "workspace_rules"),
        ("env", "env"),
        ("exec", "exec"),
        ("permission", "permissions"),
    ] {
        let r = recorded.clone();
        let f = lua
            .create_function(move |_, value: LuaValue| {
                let mut r = r.borrow_mut();
                match entry_fields(&value) {
                    Ok(fields) => r.entries.push((list.to_string(), fields)),
                    Err(e) => r.errors.push(format!("hyperwm.{function}: {e}")),
                }
                Ok(())
            })
            .unwrap();
        api.set(function, f).unwrap();
    }
    lua.globals().set("hyperwm", api).unwrap();

    lua.load(DEFAULTS)
        .set_name("@data/defaults/hyperwm.lua")
        .exec()
        .expect("the packaged defaults evaluate");
    recorded.take()
}

/// The classic text of a list field written in Lua, as the compositor
/// converts one (numbers of a list joined by spaces).
fn field_text(v: &Value) -> Option<String> {
    fn flat(v: &Value, out: &mut Vec<String>) -> bool {
        match v {
            Value::List(items) => items.iter().all(|i| flat(i, out)),
            other => match luaconf::classic_text(other) {
                Ok(t) => {
                    out.push(t);
                    true
                }
                Err(_) => false,
            },
        }
    }
    match v {
        Value::Map(_) => None,
        Value::List(_) => {
            let mut parts = Vec::new();
            flat(v, &mut parts).then(|| parts.join(" "))
        }
        other => luaconf::classic_text(other).ok(),
    }
}

#[test]
fn defaults_evaluate_without_errors() {
    for safe_mode in [false, true] {
        let r = evaluate(safe_mode);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
    }
}

#[test]
fn defaults_set_only_options_that_differ_from_the_builtins() {
    let r = evaluate(false);
    assert!(!r.options.is_empty());
    let mut seen = std::collections::HashSet::new();
    for (path, value) in &r.options {
        assert!(seen.insert(path.clone()), "{path} is set twice");
        assert_eq!(
            luaconf::is_builtin(&path.to_string(), value),
            Ok(false),
            "{path} equals its built-in or is invalid"
        );
    }
    // The scalars of the packaged defaults that differ from the
    // built-ins (the others equal them and are left out).
    let set: Vec<String> = r.options.iter().map(|(p, _)| p.to_string()).collect();
    for key in [
        "decoration.blur.size",
        "decoration.rounding",
        "dwindle.preserve_split",
        "general.border_size",
        "general.col.active_border",
        "general.col.inactive_border",
        "master.new_status",
    ] {
        assert!(set.contains(&key.to_string()), "{key}");
    }
    assert_eq!(set.len(), 7, "{set:?}");
}

#[test]
fn defaults_entries_are_valid_for_their_lists() {
    let r = evaluate(false);
    for (list, fields) in &r.entries {
        let spec = luaconf::list_spec(list).expect("a list");
        let layout = luaconf::list_key_of(list).expect("a layout");
        (spec.identity)(fields).unwrap_or_else(|e| panic!("{list}: {e}: {fields:?}"));
        for f in layout.fields.iter().filter(|f| f.default.is_none()) {
            assert!(
                fields.iter().any(|(k, _)| k == f.name),
                "{list}: required field {} missing: {fields:?}",
                f.name
            );
        }
        for (name, value) in fields {
            let ty = layout.field(name).map(|f| f.gvariant_type);
            assert!(
                ty.is_some() || layout.open_fields.is_some(),
                "{list}: unknown field {name}"
            );
            if let (Some(ty), Some(text)) = (ty, field_text(value)) {
                classic::field_value_text(Some(ty), &text)
                    .unwrap_or_else(|e| panic!("{list}: field {name}: {e}"));
            }
        }
    }
    let count = |list: &str| r.entries.iter().filter(|(l, _)| l == list).count();
    // The lists of the packaged defaults, without the example's
    // placeholder device (the owner dropped it: it named no real device).
    assert_eq!(count("binds"), 48);
    assert_eq!(count("animations"), 17);
    assert_eq!(count("curves"), 6);
    assert_eq!(count("window_rules"), 3);
    assert_eq!(count("monitors"), 1);
    assert_eq!(count("devices"), 0);
    assert_eq!(count("env"), 1);
    assert_eq!(count("gestures"), 1);
}

#[test]
fn defaults_name_every_exec_entry_and_rule() {
    let r = evaluate(false);
    for (list, fields) in &r.entries {
        if matches!(list.as_str(), "exec" | "window_rules" | "layer_rules") {
            let name = fields.iter().find(|(k, _)| k == "name").map(|(_, v)| v);
            assert!(
                matches!(name, Some(Value::Str(n)) if !n.is_empty()),
                "{list} entry without a name: {fields:?}"
            );
        }
    }
}

#[test]
fn defaults_pick_the_launcher_with_safe_mode() {
    let launcher = |safe_mode: bool| -> Value {
        let r = evaluate(safe_mode);
        let bind = r
            .entries
            .iter()
            .find(|(l, f)| {
                l == "binds"
                    && f.iter()
                        .any(|(k, v)| k == "keys" && *v == Value::Str("SUPER + R".into()))
            })
            .expect("the launcher bind");
        bind.1
            .iter()
            .find(|(k, _)| k == "arg")
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(launcher(false), Value::Str("hyperwm-launcher".into()));
    assert_eq!(launcher(true), Value::Str("hyperwm-run".into()));
}

#[test]
fn defaults_name_no_host_path() {
    for needle in ["/home/", "/root/", "/tmp/", "/run/user/"] {
        assert!(!DEFAULTS.contains(needle), "{needle}");
    }
}

/// The scalars the packaged defaults carry, as (option, GVariant text). The
/// list entries are checked by count above.
const PACKAGED_SCALARS: &[(&str, &str)] = &[
    ("animations:enabled", "true"),
    ("decoration:active_opacity", "1.0"),
    ("decoration:blur:enabled", "true"),
    ("decoration:blur:passes", "1"),
    ("decoration:blur:size", "3"),
    ("decoration:blur:vibrancy", "0.1696"),
    ("decoration:inactive_opacity", "1.0"),
    ("decoration:rounding", "10"),
    ("decoration:rounding_power", "2.0"),
    ("decoration:shadow:color", "([3994688026], 0.0)"),
    ("decoration:shadow:enabled", "true"),
    ("decoration:shadow:range", "4"),
    ("decoration:shadow:render_power", "3"),
    ("dwindle:preserve_split", "true"),
    ("general:allow_tearing", "false"),
    ("general:border_size", "2"),
    (
        "general:col.active_border",
        "([3996372223, 3993042841], 45.0)",
    ),
    ("general:col.inactive_border", "([2857982297], 0.0)"),
    ("general:gaps_in", "(5, 5, 5, 5)"),
    ("general:gaps_out", "(20, 20, 20, 20)"),
    ("general:layout", "'dwindle'"),
    ("general:resize_on_border", "false"),
    ("input:follow_mouse", "'follow'"),
    ("input:kb_layout", "'us'"),
    ("input:kb_model", "''"),
    ("input:kb_options", "''"),
    ("input:kb_rules", "''"),
    ("input:kb_variant", "''"),
    ("input:sensitivity", "0.0"),
    ("input:touchpad:natural_scroll", "false"),
    (
        "layers:allow_new_top_layers_over_existing_fullscreen",
        "true",
    ),
    ("master:new_status", "'master'"),
    ("misc:disable_default_wallpaper", "false"),
    ("misc:force_default_wallpaper", "-1"),
    ("scrolling:fullscreen_on_one_column", "true"),
];

/// GVariant text without a leading type annotation (`@x 2` is `2`), numbers
/// compared as `f32` (the table stores `f32`), `[[EMPTY]]` as the empty
/// string.
fn normalized_gvariant(text: &str) -> String {
    let text = text.trim();
    let text = match text.strip_prefix('@') {
        Some(rest) => rest.split_once(' ').map_or(rest, |(_, v)| v),
        None => text,
    };
    let text = text.replace("'[[EMPTY]]'", "''");
    let mut out = String::new();
    let mut number = String::new();
    let flush = |number: &mut String, out: &mut String| {
        if !number.is_empty() {
            match number.parse::<f64>() {
                Ok(v) => out.push_str(&format!("{:?}", v as f32)),
                Err(_) => out.push_str(number),
            }
            number.clear();
        }
    };
    let mut in_string = false;
    for c in text.chars() {
        if c == '\'' {
            in_string = !in_string;
        }
        if !in_string && (c.is_ascii_digit() || c == '.' || c == '-' || c == 'e') {
            number.push(c);
        } else {
            flush(&mut number, &mut out);
            out.push(c);
        }
    }
    flush(&mut number, &mut out);
    out
}

// Each scalar of the packaged defaults either equals its built-in (and is
// left out of the Lua file) or is set in the Lua file to the same value.
#[test]
fn defaults_keep_every_packaged_scalar() {
    let r = evaluate(false);
    let mut carried = 0;
    for (name, expected) in PACKAGED_SCALARS {
        let name = *name;
        let key = hyperwm_config::schema::option_key_of(name).expect("an option");
        let expected = normalized_gvariant(expected);
        let path = luaconf::option_path(name);
        match r.options.iter().find(|(p, _)| *p == path) {
            Some((_, value)) => {
                let option = hyperwm_config::schema::option_key_of(name).expect("an option");
                let text = classic::option_value_text(
                    option,
                    &luaconf::classic_text(value).expect("a classic text"),
                )
                .unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(normalized_gvariant(&text), expected, "{name}");
                assert_ne!(normalized_gvariant(&key.default), expected, "{name}");
                carried += 1;
            }
            None => assert_eq!(
                normalized_gvariant(&key.default),
                expected,
                "{name} differs from its built-in but is missing from the defaults"
            ),
        }
    }
    assert_eq!(
        carried,
        r.options.len(),
        "an option that is not in the list of packaged scalars"
    );
}
