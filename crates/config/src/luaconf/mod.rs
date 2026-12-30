// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's side of the layered Lua settings files (hyperwm.lua, its modules
// in hyperwm.lua.d/ and the packaged defaults; docs/CONFIG.md): the catalogue
// of the options with their Lua types and built-in defaults, and the list
// specifications with the identities that decide how entries of several files
// combine. Both are built on hypertk-luaconf's catalogue and stage types; the
// option table (crate::values) and the list layouts (crate::schema::lists)
// stay the single source.

//! The options and lists of `hyperwm.lua` for hypertk-luaconf.
//!
//! - [`catalogue`]: every option of the table as a
//!   [`KeyDesc`](hypertk_luaconf::catalogue::KeyDesc) whose path is the
//!   option name split at `:` and `.` (`general:col.active_border` is
//!   `general.col.active_border`), with its Lua type and built-in default.
//! - [`list_specs`]: the twelve lists with their Lua names (`window_rules`,
//!   the dashed names as aliases) and identities (SPEC 2.5).
//! - [`classic_text`] and [`is_builtin`]: the classic text of a Lua value
//!   and whether a value equals an option's built-in default.
//! - [`meta`]: the generated LuaLS annotations and the key reference table
//!   of docs/CONFIG.md (`cargo xtask luameta`).
//! - [`hyperwm_plan`]: the plan of `hyperwm.lua`, with HyperDE's packaged
//!   defaults in place of HyperWM's own in a HyperDE session.
//!
//! Lua forms of the values: booleans, integers, numbers and strings as Lua
//! has them; a colour as `"rgba(RRGGBBAA)"` (or the classic forms, or an
//! integer `0xAARRGGBB`); a gradient as `"rgba(..) rgba(..) 45deg"` (or a list
//! of those words, or `{ colors = {...}, angle = 45 }`); a vector as
//! `{ x, y }` (or `{ x = .., y = .. }`); CSS gaps as one integer or
//! `{ top, right, bottom, left }`. Options whose value the compositor's own
//! parser checks (colours, gradients, vectors, gaps, font weights, integers
//! with value names) have the catalogue type `Any`.

pub mod list_specs;
pub mod meta;

pub use list_specs::{
    LUA_LIST_NAMES, exec_label, list_key_of, list_spec, list_specs, lua_list_name,
};

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use hypertk_luaconf::catalogue::{Apply, Catalogue, KeyDesc, Storage, Strictness, ValueType};
use hypertk_luaconf::paths::{Locations, Program, SessionMode};
use hypertk_luaconf::plan::{LayerKind, Plan};
use hypertk_luaconf::value::{KeyPath, Value};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

use crate::macros::STRVAL_EMPTY;
use crate::schema::{ValueKind, classic, option_key, option_key_of};
use crate::values::config_values::{
    BoolValue, ColorValue, CssGapValue, FloatValue, FontWeightValue, GradientValue, IValue,
    IntValue, StringValue, ValidatorInfo, Vec2Value,
};

/// The plan of `hyperwm.lua` (hypertk-luaconf's [`Plan`] for
/// [`Program::HyperWm`]) with HyperWM's rule for the packaged defaults of a
/// HyperDE session: HyperDE's packaged defaults (`<defaults>/hyperde/hyperwm.lua`
/// and its `.d`) replace HyperWM's standalone packaged defaults
/// (`<defaults>/hyperwm.lua` and its `.d`) instead of ranking above them. A
/// HyperDE session therefore gets the built-ins, HyperDE's defaults and the
/// user's files, and none of the standalone defaults (their binds for a
/// terminal, a file manager or leaving the compositor, their decoration).
/// Without a HyperDE defaults file the standalone defaults stay.
///
/// The compositor and every tool that evaluates `hyperwm.lua`
/// build their plan with this function, so they agree on the defaults.
pub fn hyperwm_plan(locations: &Locations, main_override: Option<&Path>) -> Plan {
    let mut plan = Plan::build(Program::HyperWm, locations, main_override);
    if locations.mode == SessionMode::HyperDe
        && plan.files.iter().any(|f| f.kind == LayerKind::ModeDefaults)
    {
        plan.files.retain(|f| f.kind != LayerKind::Defaults);
    }
    plan
}

/// The catalogue path of an option given by its classic name
/// (`general:col.active_border`) or its dotted name
/// (`general.col.active_border`).
pub fn option_path(name: &str) -> KeyPath {
    KeyPath::parse_dotted(name.trim())
}

fn names_by_path() -> &'static HashMap<KeyPath, &'static str> {
    static MAP: OnceLock<HashMap<KeyPath, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        crate::schema::cached_option_keys()
            .iter()
            .map(|k| (option_path(k.name), k.name))
            .collect()
    })
}

/// The classic name of the option at a catalogue path
/// (`general.col.active_border` is `general:col.active_border`).
pub fn classic_name(path: &KeyPath) -> Option<&'static str> {
    names_by_path().get(path).copied()
}

/// The shortest decimal of an `f32` as an `f64` (`0.1696f32` is `0.1696`,
/// not `0.16959999501705170`), so that defaults read as they are written.
pub fn f32_value(v: f32) -> f64 {
    format!("{v:?}").parse().unwrap_or(f64::from(v))
}

/// A colour `0xAARRGGBB` in its Lua form: `"rgba(RRGGBBAA)"`; a negative
/// value (unset, where an option says so) stays an integer.
pub fn color_value(argb: i64) -> Value {
    if !(0..=0xffff_ffff).contains(&argb) {
        return Value::Int(argb);
    }
    Value::Str(format!(
        "rgba({:06x}{:02x})",
        argb & 0x00ff_ffff,
        (argb >> 24) & 0xff
    ))
}

/// A gradient in its Lua form: the colours as `rgba(..)` words and the angle
/// in degrees (`"rgba(33ccffee) rgba(00ff99ee) 45deg"`); a zero angle is left
/// out.
pub fn gradient_value(colors: &[i64], angle_deg: f64) -> Value {
    let mut words: Vec<String> = colors
        .iter()
        .map(|c| match color_value(*c) {
            Value::Str(s) => s,
            _ => c.to_string(),
        })
        .collect();
    if angle_deg != 0.0 {
        words.push(format!("{}deg", number_text(angle_deg)));
    }
    Value::Str(words.join(" "))
}

/// CSS gaps in their Lua form: one integer when the sides are equal, else
/// `{ top, right, bottom, left }`.
pub fn gaps_value(top: i64, right: i64, bottom: i64, left: i64) -> Value {
    if top == right && right == bottom && bottom == left {
        Value::Int(top)
    } else {
        Value::List(vec![
            Value::Int(top),
            Value::Int(right),
            Value::Int(bottom),
            Value::Int(left),
        ])
    }
}

/// A vector in its Lua form: `{ x, y }`.
pub fn vec2_value(x: f64, y: f64) -> Value {
    Value::List(vec![Value::Float(x), Value::Float(y)])
}

/// A number as classic text: integral values without a fraction.
fn number_text(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{f}")
    }
}

fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::Bool(b) => Some(b.to_string()),
        Value::Int(i) => Some(i.to_string()),
        Value::Float(f) => Some(number_text(*f)),
        Value::Str(s) => Some(s.clone()),
        _ => None,
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Nil => "nil",
        Value::Bool(_) => "boolean",
        Value::Int(_) => "integer",
        Value::Float(_) => "number",
        Value::Str(_) => "string",
        Value::List(_) => "list",
        Value::Map(_) => "table",
        Value::Function(_) => "function",
    }
}

/// The classic text of an option value written in Lua (the form
/// [`classic::option_value_text`] takes): a scalar's text; a list's items
/// separated by spaces (`{ "rgba(33ccffee)", "45deg" }`, `{ 10, 20 }`); a
/// gradient `{ colors = {...}, angle = 45 }`; a vector `{ x = 1, y = 2 }`;
/// gaps `{ top = 1, right = 2, bottom = 3, left = 4 }`.
pub fn classic_text(v: &Value) -> Result<String, String> {
    if let Some(s) = scalar_text(v) {
        return Ok(s);
    }
    match v {
        Value::List(items) => {
            let parts: Result<Vec<String>, String> = items
                .iter()
                .map(|i| {
                    scalar_text(i).ok_or_else(|| format!("unexpected {} in the list", type_name(i)))
                })
                .collect();
            Ok(parts?.join(" "))
        }
        Value::Map(map) => {
            if let Some(Value::List(colors)) = map.get("colors") {
                let mut parts: Vec<String> = colors.iter().filter_map(scalar_text).collect();
                if let Some(angle) = map.get("angle").and_then(scalar_text) {
                    parts.push(format!("{angle}deg"));
                }
                return Ok(parts.join(" "));
            }
            if let (Some(x), Some(y)) = (
                map.get("x").and_then(scalar_text),
                map.get("y").and_then(scalar_text),
            ) {
                return Ok(format!("{x} {y}"));
            }
            let gaps: Option<Vec<String>> = ["top", "right", "bottom", "left"]
                .iter()
                .map(|k| map.get(*k).and_then(scalar_text))
                .collect();
            if let Some(g) = gaps {
                return Ok(g.join(" "));
            }
            Err("expected a gradient { colors, angle }, a vector { x, y } or gaps { top, right, bottom, left }".into())
        }
        Value::Function(_) => Err("a function is no option value".into()),
        other => Err(format!("unexpected {}", type_name(other))),
    }
}

/// The GVariant text an option value converts to (empty strings and
/// `STRVAL_EMPTY` alike).
fn typed_text(name: &str, v: &Value) -> Result<String, String> {
    let key = option_key_of(name).ok_or_else(|| format!("unknown config key '{name}'"))?;
    let mut text = classic::option_value_text(key, &classic_text(v)?)?;
    if key.kind == ValueKind::String && text == format!("'{STRVAL_EMPTY}'") {
        text = "''".into();
    }
    Ok(text)
}

/// Whether `value` is the built-in default of the option `name` (classic or
/// dotted), compared as the compositor converts both: `rounding = 0` and
/// `rounding = 0.0` are the default, as are the empty string and
/// `STRVAL_EMPTY`. An unknown option or a value the option does not accept
/// is an error.
pub fn is_builtin(name: &str, value: &Value) -> Result<bool, String> {
    let path = option_path(name);
    let classic = classic_name(&path).ok_or_else(|| format!("unknown config key '{path}'"))?;
    let desc = catalogue()
        .get(&path)
        .cloned()
        .ok_or_else(|| format!("unknown config key '{path}'"))?;
    Ok(typed_text(classic, value)? == typed_text(classic, &desc.default)?)
}

/// The Lua type and built-in default of one option.
fn lua_type_and_default(value: &Sp<dyn IValue>) -> (ValueType, Value) {
    if let Some(x) = dynamic_pointer_cast::<BoolValue, _>(value).try_deref() {
        return (ValueType::Bool, Value::Bool(x.default_val()));
    }
    if let Some(x) = dynamic_pointer_cast::<IntValue, _>(value).try_deref() {
        let key = option_key(value);
        if key.kind == ValueKind::Enum {
            let nick = key
                .enum_values
                .iter()
                .find(|(_, v)| *v == x.default_val())
                .map(|(n, _)| n.clone())
                .unwrap_or_default();
            return (ValueType::Any, Value::Str(nick));
        }
        if x.map.is_some() {
            return (ValueType::Any, Value::Int(x.default_val()));
        }
        return (
            ValueType::Int {
                min: x.min.unwrap_or(i64::MIN),
                max: x.max.unwrap_or(i64::MAX),
            },
            Value::Int(x.default_val()),
        );
    }
    if let Some(x) = dynamic_pointer_cast::<FloatValue, _>(value).try_deref() {
        return (
            ValueType::Double {
                min: x.min.map(f32_value).unwrap_or(f64::MIN),
                max: x.max.map(f32_value).unwrap_or(f64::MAX),
            },
            Value::Float(f32_value(x.default_val())),
        );
    }
    if let Some(x) = dynamic_pointer_cast::<StringValue, _>(value).try_deref() {
        let mut default = x.default_val();
        if default == STRVAL_EMPTY {
            default.clear();
        }
        if let Some(validator) = x.validator()
            && let ValidatorInfo::StrChoice(list) = validator.info()
            && list.iter().all(|e| !e.is_empty() && !e.ends_with('*'))
        {
            let mut choices = Vec::with_capacity(list.len() + 1);
            if !list.contains(&default) {
                choices.push(default.clone());
            }
            choices.extend(list.iter().cloned());
            return (ValueType::Enum(choices), Value::Str(default));
        }
        return (ValueType::Str, Value::Str(default));
    }
    if let Some(x) = dynamic_pointer_cast::<ColorValue, _>(value).try_deref() {
        return (ValueType::Any, color_value(x.default_val()));
    }
    if let Some(x) = dynamic_pointer_cast::<GradientValue, _>(value).try_deref() {
        let g = x.default_val();
        let colors: Vec<i64> = g.colors.iter().map(|c| c.get_as_hex() as i64).collect();
        let degrees = f32_value(g.angle.to_degrees());
        return (ValueType::Any, gradient_value(&colors, degrees));
    }
    if let Some(x) = dynamic_pointer_cast::<Vec2Value, _>(value).try_deref() {
        let v = x.default_val();
        return (ValueType::Any, vec2_value(f32_value(v.x), f32_value(v.y)));
    }
    if let Some(x) = dynamic_pointer_cast::<CssGapValue, _>(value).try_deref() {
        let g = x.default_val();
        return (ValueType::Any, gaps_value(g.top, g.right, g.bottom, g.left));
    }
    if let Some(x) = dynamic_pointer_cast::<FontWeightValue, _>(value).try_deref() {
        return (ValueType::Any, Value::Int(x.default_val().value));
    }
    panic!(
        "luaconf: option {} has a value type this module does not know",
        value.name()
    );
}

/// The catalogue entry of one option.
pub fn key_desc(value: &Sp<dyn IValue>) -> KeyDesc {
    let (ty, default) = lua_type_and_default(value);
    let key = option_key(value);
    KeyDesc {
        path: option_path(value.name()),
        ty,
        default,
        summary: key.summary.clone(),
        description: key.description_text(),
        apply: Apply::Live,
        storage: Storage::Setting,
        legacy_id: None,
        secret: false,
        bridge: None,
    }
}

/// Every option's catalogue entry, in the order of the option table.
pub fn key_descs() -> Vec<KeyDesc> {
    crate::values::hyperwm_values::all_config_values()
        .iter()
        .map(key_desc)
        .collect()
}

/// HyperWM's catalogue (strict: unknown keys are errors), built once per
/// process.
pub fn catalogue() -> Arc<Catalogue> {
    static CATALOGUE: OnceLock<Arc<Catalogue>> = OnceLock::new();
    CATALOGUE
        .get_or_init(|| {
            Arc::new(
                Catalogue::new(key_descs(), Strictness::Strict)
                    .unwrap_or_else(|e| panic!("the option table is no valid catalogue: {e}")),
            )
        })
        .clone()
}

/// The built-in defaults of every option by catalogue path.
pub fn builtin_defaults() -> BTreeMap<KeyPath, Value> {
    catalogue()
        .keys()
        .map(|k| (k.path.clone(), k.default.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_forms() {
        assert_eq!(
            color_value(0xee33_ccff),
            Value::Str("rgba(33ccffee)".into())
        );
        assert_eq!(color_value(-1), Value::Int(-1));
        assert_eq!(
            gradient_value(&[0xee33_ccff, 0xee00_ff99], 45.0),
            Value::Str("rgba(33ccffee) rgba(00ff99ee) 45deg".into())
        );
        assert_eq!(
            gradient_value(&[0xff44_4444], 0.0),
            Value::Str("rgba(444444ff)".into())
        );
        assert_eq!(gaps_value(5, 5, 5, 5), Value::Int(5));
        assert_eq!(
            gaps_value(1, 2, 3, 4),
            Value::List(vec![
                Value::Int(1),
                Value::Int(2),
                Value::Int(3),
                Value::Int(4)
            ])
        );
        assert_eq!(f32_value(0.1696), 0.1696);
    }

    #[test]
    fn classic_texts() {
        assert_eq!(classic_text(&Value::Float(2.0)).unwrap(), "2");
        assert_eq!(classic_text(&Value::Float(0.5)).unwrap(), "0.5");
        let gradient = Value::Map(BTreeMap::from([
            (
                "colors".to_string(),
                Value::List(vec![Value::Str("rgba(33ccffee)".into())]),
            ),
            ("angle".to_string(), Value::Int(45)),
        ]));
        assert_eq!(classic_text(&gradient).unwrap(), "rgba(33ccffee) 45deg");
        let vector = Value::Map(BTreeMap::from([
            ("x".to_string(), Value::Int(1)),
            ("y".to_string(), Value::Float(2.5)),
        ]));
        assert_eq!(classic_text(&vector).unwrap(), "1 2.5");
        assert!(classic_text(&Value::Function(1)).is_err());
        assert!(classic_text(&Value::Nil).is_err());
    }
}
