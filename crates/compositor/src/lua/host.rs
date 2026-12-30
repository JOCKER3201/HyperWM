// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The compositor's side of the Lua engine (`hyperwm_lua::Host`).
//!
//! While a generation of `hyperwm.lua` is evaluated (a file origin), the
//! host only checks values: the engine records what the host accepts in the
//! generation, and the configuration manager applies the committed
//! generation (crate::config::manager). Code that runs after the load (a
//! runtime origin: `hyperctl eval` and `repl`, bind callbacks, event
//! handlers, timers) changes the manager's runtime layer at once, as
//! [`RuntimeSource::Eval`] (code of `eval`) or [`RuntimeSource::Callback`].
//!
//! The manager takes the classic text forms; Lua values are converted to
//! them here: scalars as their text, tables as the classic forms of
//! gradients, vectors and gaps for options, and as GVariant text (`@gv ...`)
//! for table-valued list fields. Values are checked with hyperwm-config's
//! classic conversion and the option's own parser, so that the file and line
//! of a bad value reach the error.

use hypertk_gvariant::{Variant, VariantType};
use hyperwm_config::dispatchers::{Dispatch, parse as parse_dispatcher};
use hyperwm_config::luaconf;
use hyperwm_config::schema::classic;
use hyperwm_config::schema::text as gv_text;
use hyperwm_lua::host::{Identity, ListSpec, is_runtime};
use hyperwm_lua::{Host, Origin, Value, ValueExt};

use crate::config::dispatchers::registry::registry as dispatcher_registry;
use crate::config::manager::LuaConfigManager;
use crate::config::runtime::RuntimeSource;
use crate::log;

/// The compositor as the engine's host. It holds nothing: every call looks
/// up the current configuration manager.
pub struct CompositorHost;

/// Whether a dispatcher call reloads the configuration.
pub fn is_reload(name: &str, arg: &str) -> bool {
    matches!(
        parse_dispatcher(name.trim(), arg),
        Ok(Dispatch::ReloadConfig)
    )
}

/// The runtime source of a runtime origin: `eval` code, else a callback.
pub fn source_of(origin: &Origin) -> RuntimeSource {
    if origin.file.as_os_str() == "eval" {
        RuntimeSource::Eval
    } else {
        RuntimeSource::Callback
    }
}

/// The classic name of an option given in the dotted (or classic) form.
pub fn classic_option_name(name: &str) -> Option<&'static str> {
    luaconf::classic_name(&luaconf::option_path(name))
}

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

/// The classic text of an option value (hyperwm-config's
/// `luaconf::classic_text`): a scalar's text; a list's items separated by
/// spaces; a gradient `{ colors = {...}, angle = 45 }`; a vector
/// `{ x = 1, y = 2 }`; gaps `{ top = 1, right = 2, bottom = 3, left = 4 }`.
pub fn option_text(v: &Value) -> Result<String, String> {
    luaconf::classic_text(v)
}

/// A host value as a GVariant value (lists of strings as `as`, other lists
/// as `av`, tables as `a{sv}`).
pub fn to_variant(v: &Value) -> Result<Variant, String> {
    Ok(match v {
        Value::Nil => return Err("nil is no value".into()),
        Value::Bool(b) => Variant::Boolean(*b),
        Value::Int(i) => Variant::Int64(*i),
        Value::Float(f) => Variant::Double(*f),
        Value::Str(s) => Variant::String(s.clone()),
        Value::List(items) => {
            if items.iter().all(|i| matches!(i, Value::Str(_))) && !items.is_empty() {
                Variant::Array(
                    VariantType::new("s").expect("a type"),
                    items.iter().map(to_variant).collect::<Result<_, _>>()?,
                )
            } else {
                Variant::Array(
                    VariantType::new("v").expect("a type"),
                    items
                        .iter()
                        .map(|i| to_variant(i).map(|x| Variant::Variant(Box::new(x))))
                        .collect::<Result<_, _>>()?,
                )
            }
        }
        Value::Map(pairs) => Variant::Array(
            VariantType::new("{sv}").expect("a type"),
            pairs
                .iter()
                .map(|(k, x)| {
                    to_variant(x).map(|x| {
                        Variant::DictEntry(
                            Box::new(Variant::String(k.clone())),
                            Box::new(Variant::Variant(Box::new(x))),
                        )
                    })
                })
                .collect::<Result<_, _>>()?,
        ),
        Value::Function(_) => return Err("a function is no value here".into()),
    })
}

fn flatten_numbers(v: &Value, out: &mut Vec<String>) -> Result<(), String> {
    match v {
        Value::List(items) => {
            for i in items {
                flatten_numbers(i, out)?;
            }
            Ok(())
        }
        other => {
            out.push(
                scalar_text(other).ok_or_else(|| format!("unexpected {}", other.type_name()))?,
            );
            Ok(())
        }
    }
}

/// The classic text of a list field (`ty`: the field's GVariant type, `None`
/// for an open field such as a rule effect).
pub fn field_text(ty: Option<&str>, v: &Value) -> Result<String, String> {
    match (ty, v) {
        (_, Value::Nil) => Err("nil is no value".into()),
        (_, Value::Function(_)) => {
            Err("a function is only allowed as a bind's or a gesture's action".into())
        }
        // open fields keep the Lua type exactly
        (None, Value::Str(s)) => Ok(format!("@gv {}", gv_text::string_text(s))),
        (None, Value::Float(f)) => Ok(format!("@gv @d {}", gv_text::double_text(*f))),
        (Some("as"), Value::List(items)) => {
            let items: Vec<Value> = items
                .iter()
                .map(|i| {
                    scalar_text(i)
                        .map(Value::Str)
                        .ok_or_else(|| format!("unexpected {} in the list", i.type_name()))
                })
                .collect::<Result<_, _>>()?;
            if items.is_empty() {
                return Ok("@gv @as []".into());
            }
            Ok(format!(
                "@gv {}",
                to_variant(&Value::List(items))?.print(true)
            ))
        }
        (Some("as"), Value::Map(map)) if map.is_empty() => Ok("@gv @as []".into()),
        (None | Some("a{sv}"), Value::Map(_)) => Ok(format!("@gv {}", to_variant(v)?.print(true))),
        (Some("a{sv}"), Value::List(items)) if items.is_empty() => Ok("@gv @a{sv} {}".into()),
        (None, Value::List(_)) => Ok(format!("@gv {}", to_variant(v)?.print(true))),
        (Some(_), Value::List(_)) => {
            let mut parts = Vec::new();
            flatten_numbers(v, &mut parts)?;
            Ok(parts.join(" "))
        }
        (Some(_), Value::Map(_)) => option_text(v),
        (_, other) => scalar_text(other).ok_or_else(|| format!("unexpected {}", other.type_name())),
    }
}

/// The classic (field, text) pairs of an entry of a list (`list`: a Lua
/// list name or a dashed alias), after a Lua function action is lowered to
/// the `lua` dispatcher; checked with the list's classic conversion.
pub fn entry_texts(
    list: &str,
    fields: &[(String, Value)],
) -> Result<Vec<(String, String)>, String> {
    let key = luaconf::list_key_of(list).ok_or_else(|| format!("unknown list {list:?}"))?;
    let lua_name = luaconf::lua_list_name(list).unwrap_or(list);
    let mut fields = fields.to_vec();
    hyperwm_lua::lower_lua_action(lua_name, &mut fields);
    let mut texts: Vec<(String, String)> = Vec::with_capacity(fields.len());
    for (name, value) in &fields {
        if matches!(value, Value::Nil) {
            continue;
        }
        let ty = key.field(name).map(|f| f.gvariant_type);
        if ty.is_none() && key.open_fields.is_none() {
            return Err(format!("unknown field '{name}'"));
        }
        let text = field_text(ty, value).map_err(|e| format!("field '{name}': {e}"))?;
        texts.push((name.clone(), text));
    }
    classic::entry_text(key, &texts)?;
    Ok(texts)
}

/// The typed form of an option's printed value.
fn typed(text: String) -> Value {
    if let Ok(i) = text.parse::<i64>() {
        return Value::Int(i);
    }
    if let Ok(f) = text.parse::<f64>() {
        if f.is_finite() {
            return Value::Float(f);
        }
    }
    Value::Str(text)
}

fn manager() -> Result<hyperwm_utils::memory::Pinned<LuaConfigManager>, String> {
    LuaConfigManager::current().ok_or_else(|| "the configuration manager is not running".into())
}

impl Host for CompositorHost {
    fn has_option(&self, name: &str) -> bool {
        classic_option_name(name).is_some()
    }

    fn set_option(&self, name: &str, value: &Value, origin: &Origin) -> Result<(), String> {
        let classic_name =
            classic_option_name(name).ok_or_else(|| format!("unknown option {name:?}"))?;
        let text = option_text(value)?;
        if is_runtime(origin) {
            return manager()?.set_runtime_option(source_of(origin), classic_name, &text);
        }
        LuaConfigManager::check_option_text(classic_name, &text).map(|_| ())
    }

    fn get_option(&self, name: &str) -> Option<Value> {
        let classic_name = classic_option_name(name)?;
        let mgr = LuaConfigManager::current()?;
        mgr.effective_option(classic_name).map(typed)
    }

    fn option_default(&self, name: &str) -> Option<Value> {
        luaconf::catalogue()
            .get(&luaconf::option_path(name))
            .map(|d| d.default.clone())
    }

    fn list_specs(&self) -> Vec<ListSpec> {
        luaconf::list_specs()
    }

    fn add_list_entry(
        &self,
        list: &str,
        fields: &[(String, Value)],
        origin: &Origin,
    ) -> Result<(), String> {
        let texts = entry_texts(list, fields)?;
        if !is_runtime(origin) {
            return Ok(());
        }
        let key = luaconf::list_key_of(list).ok_or_else(|| format!("unknown list {list:?}"))?;
        let refs: Vec<(&str, &str)> = texts
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        manager()?
            .add_runtime_list_entry(source_of(origin), key.key, &refs)
            .map(|_| ())
    }

    fn remove_entries(
        &self,
        list: &str,
        identity: &Identity,
        origin: &Origin,
    ) -> Result<(), String> {
        let key = luaconf::list_key_of(list).ok_or_else(|| format!("unknown list {list:?}"))?;
        manager()?
            .add_runtime_remove(source_of(origin), key.key, identity.clone())
            .map(|_| ())
    }

    fn reset_list(&self, list: &str, origin: &Origin) -> Result<(), String> {
        let key = luaconf::list_key_of(list).ok_or_else(|| format!("unknown list {list:?}"))?;
        manager()?
            .add_runtime_reset(source_of(origin), key.key)
            .map(|_| ())
    }

    fn dispatch(&self, name: &str, arg: &str) -> Result<(), String> {
        let result = dispatcher_registry().dispatch(name, arg);
        if result.success {
            Ok(())
        } else {
            Err(result.error)
        }
    }

    fn config_error(&self, message: &str) {
        log!(Err, "[lua] {}", message);
        if let Some(mgr) = LuaConfigManager::current() {
            mgr.add_error(message.to_string());
        }
    }

    fn log(&self, message: &str) {
        log!(Info, "{}", message);
    }

    fn version(&self) -> String {
        crate::version::HYPERWM_VERSION.to_string()
    }
}
