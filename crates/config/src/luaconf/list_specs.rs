// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The list specifications of hyperwm.lua for hypertk-luaconf's staging: each
// list's Lua name and dashed alias, its order rule, how entries of one file
// and of several files combine, and its identity (SPEC 2.5). The identities
// are normalised the way the compositor compares the fields (modifier names,
// case-insensitive key names, trimmed names, device names with spaces as
// `-`).

//! The twelve lists of `hyperwm.lua` with their identities.
//!
//! | List | Identity | Within a file | Across files |
//! |---|---|---|---|
//! | `binds` | `submap`, `mods`, `key`, `flags` | kept in order | replace |
//! | `gestures` | `fingers`, `direction`, `mods` | kept in order | replace |
//! | `curves` | `name` | replace | replace |
//! | `animations` | `name` (the `leaf` field) | kept in order | replace |
//! | `window_rules`, `layer_rules` | `name` when non-empty | merge per field | merge per field |
//! | `workspace_rules` | `workspace` | merge per field | merge per field |
//! | `monitors` | `output` | merge per field | merge per field |
//! | `devices` | `name` | merge per field | merge per field |
//! | `env` | `name` | kept in order | replace |
//! | `exec` | `name` when non-empty | kept in order | replace |
//! | `permissions` | `binary`, `type` | kept in order | replace; first match decides |
//!
//! Entries without identity (unnamed rules and exec entries) accumulate.
//! Bind identities: `mods` is the set of modifiers of `keys` in a fixed order
//! (`SHIFT`, `CAPS`, `CTRL`, `ALT`, `MOD2`, `MOD3`, `SUPER`, `MOD5`, joined by
//! ` + `; `CONTROL` is `CTRL`, `MOD1` is `ALT`, `WIN`, `LOGO`, `MOD4` and
//! `META` are `SUPER`), `key` the other names of `keys` in lowercase (sorted,
//! joined by ` + `), `flags` the trigger class: `press`, or the set of
//! `click`, `drag`, `long_press`, `mouse`, `release` and `repeating` that the
//! entry sets (joined by `+`).

use std::collections::BTreeMap;

use hypertk_luaconf::stage::{Combine, Identity, InFile, ListOrder, ListSpec};
use hypertk_luaconf::value::Value;

use crate::schema::classic::{classic_keys, parse_bool};
use crate::schema::lists::{ListKey, list_key};

/// The lists by (Lua name, dashed name of the list layout), in layout order.
pub const LUA_LIST_NAMES: &[(&str, &str)] = &[
    ("monitors", "monitors"),
    ("devices", "devices"),
    ("binds", "binds"),
    ("curves", "curves"),
    ("animations", "animations"),
    ("gestures", "gestures"),
    ("window_rules", "window-rules"),
    ("layer_rules", "layer-rules"),
    ("workspace_rules", "workspace-rules"),
    ("env", "env"),
    ("exec", "exec"),
    ("permissions", "permissions"),
];

/// The Lua name of a list given by its Lua or dashed name
/// (`window-rules` is `window_rules`).
pub fn lua_list_name(name: &str) -> Option<&'static str> {
    LUA_LIST_NAMES
        .iter()
        .find(|(lua, dashed)| *lua == name || *dashed == name)
        .map(|(lua, _)| *lua)
}

/// The list layout of a list given by its Lua or dashed name.
pub fn list_key_of(name: &str) -> Option<&'static ListKey> {
    LUA_LIST_NAMES
        .iter()
        .find(|(lua, dashed)| *lua == name || *dashed == name)
        .and_then(|(_, dashed)| list_key(dashed))
}

/// The name of an exec entry in messages: its `name`, else `exec-<n>` with
/// `position` its place in the list, counted from 1 (not part of the
/// identity).
pub fn exec_label(fields: &[(String, Value)], position: usize) -> String {
    match text_field(fields, "name") {
        Some(name) if !name.is_empty() => name,
        _ => format!("exec-{position}"),
    }
}

// ---------------------------------------------------------------------------
// Field helpers
// ---------------------------------------------------------------------------

/// A field's value (the last one when a name repeats).
fn field<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// A scalar as identity text: strings trimmed, integral numbers without a
/// fraction.
fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.trim().to_string()),
        Value::Int(i) => Some(i.to_string()),
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => Some(format!("{}", *f as i64)),
        Value::Float(f) => Some(f.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn text_field(fields: &[(String, Value)], name: &str) -> Option<String> {
    field(fields, name).and_then(scalar_text)
}

fn required(list: &str, fields: &[(String, Value)], name: &str) -> Result<String, String> {
    match field(fields, name) {
        None | Some(Value::Nil) => Err(format!("{list}: field '{name}' is required")),
        Some(v) => scalar_text(v).ok_or_else(|| format!("{list}: field '{name}' must be a string")),
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        other => scalar_text(other).is_some_and(|t| parse_bool(&t) == Ok(true)),
    }
}

fn identity<const N: usize>(pairs: [(&str, String); N]) -> Identity {
    Identity(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The fields of a remove() argument: a table of fields, or (for lists whose
/// identity is one field, and for binds) a string naming that field.
fn identity_table(
    list: &str,
    arg: &Value,
    single: &str,
) -> Result<BTreeMap<String, String>, String> {
    match arg {
        Value::Str(s) => Ok(BTreeMap::from([(single.to_string(), s.trim().to_string())])),
        Value::Map(map) => map
            .iter()
            .map(|(k, v)| {
                scalar_text(v)
                    .map(|t| (k.clone(), t))
                    .ok_or_else(|| format!("{list}: identity field '{k}' must be a string"))
            })
            .collect(),
        _ => Err(format!("{list}: remove() takes a table of identity fields")),
    }
}

// ---------------------------------------------------------------------------
// Modifiers and keys
// ---------------------------------------------------------------------------

/// The canonical modifiers in their order, with the names that mean each.
const MODIFIERS: &[(&str, &[&str])] = &[
    ("SHIFT", &["SHIFT"]),
    ("CAPS", &["CAPS"]),
    ("CTRL", &["CTRL", "CONTROL"]),
    ("ALT", &["ALT", "MOD1"]),
    ("MOD2", &["MOD2"]),
    ("MOD3", &["MOD3"]),
    ("SUPER", &["SUPER", "WIN", "LOGO", "MOD4", "META"]),
    ("MOD5", &["MOD5"]),
];

fn modifier(name: &str) -> Option<usize> {
    let upper = name.to_ascii_uppercase();
    MODIFIERS
        .iter()
        .position(|(_, names)| names.contains(&upper.as_str()))
}

fn mods_text(mask: &[bool; 8]) -> String {
    MODIFIERS
        .iter()
        .zip(mask)
        .filter(|(_, set)| **set)
        .map(|((name, _), _)| *name)
        .collect::<Vec<_>>()
        .join(" + ")
}

/// The canonical modifier set of a modifier text, matched as the compositor
/// matches a gesture's modifiers: every modifier name the text contains
/// (`"SUPER SHIFT"`, `"super+shift"`, `"SUPER_SHIFT"` are `SHIFT + SUPER`).
pub fn normalize_mods(text: &str) -> String {
    let upper = text.to_ascii_uppercase();
    let mut mask = [false; 8];
    for (i, (_, names)) in MODIFIERS.iter().enumerate() {
        if names.iter().any(|n| upper.contains(n)) {
            mask[i] = true;
        }
    }
    mods_text(&mask)
}

/// A key string (`SUPER + SHIFT + Q`, or the classic `SUPER SHIFT, Q`) as
/// (modifiers, keys): the canonical modifier set and the other names in
/// lowercase, sorted and joined by ` + `.
pub fn parse_keys(keys: &str) -> Result<(String, String), String> {
    let list_form = if keys.contains(',') && !keys.contains('+') {
        let (mods, key) = keys.split_once(',').expect("contains a comma");
        classic_keys(mods, key)?
    } else {
        keys.to_string()
    };
    let mut mask = [false; 8];
    let mut names: Vec<String> = Vec::new();
    for token in list_form.split('+') {
        let token = token.trim();
        if token.is_empty() {
            return Err(format!("empty key in key string {keys:?}"));
        }
        match modifier(token) {
            Some(i) => mask[i] = true,
            None => names.push(token.to_ascii_lowercase()),
        }
    }
    names.sort();
    names.dedup();
    Ok((mods_text(&mask), names.join(" + ")))
}

/// The bind fields that decide when a bind fires, in identity order.
const TRIGGER_FLAGS: &[&str] = &[
    "click",
    "drag",
    "long_press",
    "mouse",
    "release",
    "repeating",
];

fn trigger_class<'a>(set: impl Iterator<Item = &'a str>) -> String {
    let mut flags: Vec<&str> = set.collect();
    flags.sort();
    flags.dedup();
    if flags.is_empty() {
        "press".to_string()
    } else {
        flags.join("+")
    }
}

// ---------------------------------------------------------------------------
// Identities
// ---------------------------------------------------------------------------

fn bind_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    let keys = required("binds", fields, "keys")?;
    let (mods, key) = parse_keys(&keys).map_err(|e| format!("binds: {e}"))?;
    let submap = text_field(fields, "submap").unwrap_or_default();
    let flags = trigger_class(
        TRIGGER_FLAGS
            .iter()
            .copied()
            .filter(|f| field(fields, f).is_some_and(truthy)),
    );
    Ok(Some(identity([
        ("submap", submap),
        ("mods", mods),
        ("key", key),
        ("flags", flags),
    ])))
}

fn bind_parse(arg: &Value) -> Result<Identity, String> {
    let mut out = BTreeMap::new();
    for (k, v) in identity_table("binds", arg, "keys")? {
        match k.as_str() {
            "keys" => {
                let (mods, key) = parse_keys(&v).map_err(|e| format!("binds: {e}"))?;
                out.insert("mods".to_string(), mods);
                out.insert("key".to_string(), key);
            }
            "mods" => {
                out.insert(k, normalize_mods(&v));
            }
            "key" => {
                // empty for a bind of modifiers alone (its identity says so)
                let key = if v.trim().is_empty() {
                    String::new()
                } else {
                    parse_keys(&v).map_err(|e| format!("binds: {e}"))?.1
                };
                out.insert(k, key);
            }
            "flags" => {
                out.insert(
                    k,
                    trigger_class(
                        v.split('+')
                            .map(str::trim)
                            .filter(|f| !f.is_empty() && *f != "press"),
                    ),
                );
            }
            _ => {
                out.insert(k, v);
            }
        }
    }
    Ok(Identity(out))
}

fn fingers_text(list: &str, v: &str) -> Result<String, String> {
    v.parse::<i64>()
        .map(|n| n.to_string())
        .map_err(|_| format!("{list}: field 'fingers' must be an integer"))
}

fn gesture_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    let fingers = fingers_text("gestures", &required("gestures", fields, "fingers")?)?;
    let direction = required("gestures", fields, "direction")?.to_ascii_lowercase();
    let mods = normalize_mods(&text_field(fields, "mods").unwrap_or_default());
    Ok(Some(identity([
        ("fingers", fingers),
        ("direction", direction),
        ("mods", mods),
    ])))
}

fn gesture_parse(arg: &Value) -> Result<Identity, String> {
    let mut out = BTreeMap::new();
    for (k, v) in identity_table("gestures", arg, "fingers")? {
        let v = match k.as_str() {
            "fingers" => fingers_text("gestures", &v)?,
            "direction" => v.to_ascii_lowercase(),
            "mods" => normalize_mods(&v),
            _ => v,
        };
        out.insert(k, v);
    }
    Ok(Identity(out))
}

/// The identity of a list whose identity is one required field.
fn single(
    list: &str,
    fields: &[(String, Value)],
    name: &str,
    id: &str,
) -> Result<Option<Identity>, String> {
    Ok(Some(identity([(id, required(list, fields, name)?)])))
}

/// The identity of a list whose identity is one optional name.
fn optional_name(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    Ok(text_field(fields, "name")
        .filter(|n| !n.is_empty())
        .map(|n| identity([("name", n)])))
}

fn single_parse(list: &str, arg: &Value, id: &str, aliases: &[&str]) -> Result<Identity, String> {
    let mut out = BTreeMap::new();
    for (k, v) in identity_table(list, arg, id)? {
        let k = if aliases.contains(&k.as_str()) {
            id.to_string()
        } else {
            k
        };
        out.insert(k, v);
    }
    Ok(Identity(out))
}

fn curve_identity(f: &[(String, Value)]) -> Result<Option<Identity>, String> {
    single("curves", f, "name", "name")
}
fn curve_parse(a: &Value) -> Result<Identity, String> {
    single_parse("curves", a, "name", &[])
}
fn animation_identity(f: &[(String, Value)]) -> Result<Option<Identity>, String> {
    single("animations", f, "leaf", "name")
}
fn animation_parse(a: &Value) -> Result<Identity, String> {
    single_parse("animations", a, "name", &["leaf"])
}
fn window_rule_identity(f: &[(String, Value)]) -> Result<Option<Identity>, String> {
    optional_name(f)
}
fn window_rule_parse(a: &Value) -> Result<Identity, String> {
    single_parse("window_rules", a, "name", &[])
}
fn layer_rule_parse(a: &Value) -> Result<Identity, String> {
    single_parse("layer_rules", a, "name", &[])
}
fn workspace_rule_identity(f: &[(String, Value)]) -> Result<Option<Identity>, String> {
    single("workspace_rules", f, "workspace", "workspace")
}
fn workspace_rule_parse(a: &Value) -> Result<Identity, String> {
    single_parse("workspace_rules", a, "workspace", &[])
}
fn monitor_identity(f: &[(String, Value)]) -> Result<Option<Identity>, String> {
    single("monitors", f, "output", "output")
}
fn monitor_parse(a: &Value) -> Result<Identity, String> {
    single_parse("monitors", a, "output", &[])
}
/// A device name as the compositor keys devices: spaces become `-`.
fn device_name(name: String) -> String {
    name.replace(' ', "-")
}
fn device_identity(f: &[(String, Value)]) -> Result<Option<Identity>, String> {
    Ok(Some(identity([(
        "name",
        device_name(required("devices", f, "name")?),
    )])))
}
fn device_parse(a: &Value) -> Result<Identity, String> {
    let mut id = single_parse("devices", a, "name", &[])?;
    if let Some(name) = id.0.remove("name") {
        id.0.insert("name".to_string(), device_name(name));
    }
    Ok(id)
}
fn env_identity(f: &[(String, Value)]) -> Result<Option<Identity>, String> {
    single("env", f, "name", "name")
}
fn env_parse(a: &Value) -> Result<Identity, String> {
    single_parse("env", a, "name", &[])
}
fn exec_parse(a: &Value) -> Result<Identity, String> {
    single_parse("exec", a, "name", &[])
}

fn permission_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    let binary = match field(fields, "binary") {
        Some(Value::Str(s)) => s.clone(),
        Some(Value::Nil) | None => {
            return Err("permissions: field 'binary' is required".into());
        }
        Some(_) => return Err("permissions: field 'binary' must be a string".into()),
    };
    let ty = required("permissions", fields, "type")?.to_ascii_lowercase();
    Ok(Some(identity([("binary", binary), ("type", ty)])))
}

fn permission_parse(arg: &Value) -> Result<Identity, String> {
    let mut out = BTreeMap::new();
    if let Value::Map(map) = arg
        && let Some(Value::Str(binary)) = map.get("binary")
    {
        // A regular expression: kept exactly, spaces included.
        out.insert("binary".to_string(), binary.clone());
    }
    for (k, v) in identity_table("permissions", arg, "binary")? {
        match k.as_str() {
            "binary" => {
                out.entry(k).or_insert(v);
            }
            "type" => {
                out.insert(k, v.to_ascii_lowercase());
            }
            _ => {
                out.insert(k, v);
            }
        }
    }
    Ok(Identity(out))
}

/// The list specifications of `hyperwm.lua`, in layout order.
pub fn list_specs() -> Vec<ListSpec> {
    vec![
        ListSpec {
            name: "monitors",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::MergeFields,
            in_file: InFile::MergeFields,
            identity_fields: &["output"],
            identity: monitor_identity,
            parse_identity: monitor_parse,
        },
        ListSpec {
            name: "devices",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::MergeFields,
            in_file: InFile::MergeFields,
            identity_fields: &["name"],
            identity: device_identity,
            parse_identity: device_parse,
        },
        ListSpec {
            name: "binds",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["submap", "mods", "key", "flags"],
            identity: bind_identity,
            parse_identity: bind_parse,
        },
        ListSpec {
            name: "curves",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Replace,
            identity_fields: &["name"],
            identity: curve_identity,
            parse_identity: curve_parse,
        },
        ListSpec {
            name: "animations",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["name"],
            identity: animation_identity,
            parse_identity: animation_parse,
        },
        ListSpec {
            name: "gestures",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["fingers", "direction", "mods"],
            identity: gesture_identity,
            parse_identity: gesture_parse,
        },
        ListSpec {
            name: "window_rules",
            aliases: &["window-rules"],
            order: ListOrder::LastWins,
            across: Combine::MergeFields,
            in_file: InFile::MergeFields,
            identity_fields: &["name"],
            identity: window_rule_identity,
            parse_identity: window_rule_parse,
        },
        ListSpec {
            name: "layer_rules",
            aliases: &["layer-rules"],
            order: ListOrder::LastWins,
            across: Combine::MergeFields,
            in_file: InFile::MergeFields,
            identity_fields: &["name"],
            identity: window_rule_identity,
            parse_identity: layer_rule_parse,
        },
        ListSpec {
            name: "workspace_rules",
            aliases: &["workspace-rules"],
            order: ListOrder::LastWins,
            across: Combine::MergeFields,
            in_file: InFile::MergeFields,
            identity_fields: &["workspace"],
            identity: workspace_rule_identity,
            parse_identity: workspace_rule_parse,
        },
        ListSpec {
            name: "env",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["name"],
            identity: env_identity,
            parse_identity: env_parse,
        },
        ListSpec {
            name: "exec",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["name"],
            identity: optional_name,
            parse_identity: exec_parse,
        },
        ListSpec {
            name: "permissions",
            aliases: &[],
            order: ListOrder::FirstMatch,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["binary", "type"],
            identity: permission_identity,
            parse_identity: permission_parse,
        },
    ]
}

/// The specification of a list given by its Lua name or an alias.
pub fn list_spec(name: &str) -> Option<ListSpec> {
    list_specs()
        .into_iter()
        .find(|s| s.name == name || s.aliases.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_normalise() {
        assert_eq!(
            parse_keys("SUPER + SHIFT + Q").unwrap(),
            ("SHIFT + SUPER".to_string(), "q".to_string())
        );
        assert_eq!(
            parse_keys("shift+mod4+q").unwrap(),
            ("SHIFT + SUPER".to_string(), "q".to_string())
        );
        assert_eq!(
            parse_keys("SUPER SHIFT, Q").unwrap(),
            ("SHIFT + SUPER".to_string(), "q".to_string())
        );
        assert_eq!(
            parse_keys("XF86AudioMute").unwrap(),
            (String::new(), "xf86audiomute".to_string())
        );
        assert_eq!(
            parse_keys("SUPER + mouse:272").unwrap(),
            ("SUPER".to_string(), "mouse:272".to_string())
        );
        assert!(parse_keys("SUPER + + Q").is_err());
        assert_eq!(normalize_mods("super_shift"), "SHIFT + SUPER");
        assert_eq!(normalize_mods(""), "");
    }

    #[test]
    fn names_and_aliases() {
        assert_eq!(lua_list_name("window-rules"), Some("window_rules"));
        assert_eq!(lua_list_name("window_rules"), Some("window_rules"));
        assert_eq!(lua_list_name("rules"), None);
        assert_eq!(list_key_of("layer_rules").unwrap().key, "layer-rules");
        assert_eq!(
            list_spec("workspace-rules").unwrap().name,
            "workspace_rules"
        );
        assert!(list_spec("binds").unwrap().aliases.is_empty());
    }
}
