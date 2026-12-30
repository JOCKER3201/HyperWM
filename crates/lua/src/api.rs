// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The configuration side of the `hyperwm` table: options, the lists,
//! binds and submaps, `remove` and `reset_list`, dispatchers and their
//! helpers (`hyperwm.dsp`), `safe_mode`, `print`.
//!
//! While a file of a generation is evaluated, what these functions set is
//! checked by the host and recorded in the file's record (crate::loader);
//! `get_config` reads the staged values; `dispatch` and `exec_cmd` are
//! queued for the commit. After the load (eval, callbacks) they go to the
//! host's runtime layer at once.
//!
//! Errors in the arguments of these functions do not stop the file: they
//! are reported with the caller's position (`file:line: message`), and the
//! function returns `nil` (or `false` and the message). Lua errors
//! (`error()`, a runtime error) fail the file that raised them; the other
//! files still run.

use mlua::{Function, Lua, MultiValue, Table, Value as LuaValue};

use crate::engine::{Context, error_message, to_lua};
use crate::host::{Identity, ListSpec, is_runtime};
use crate::loader::DeferredAction;
use crate::value::{CallbackId, Value, option_key};

/// The dispatcher that runs a Lua function the engine keeps; its argument
/// is the function's id. Binds and gestures whose action is a Lua function
/// use it ([`lower_lua_action`]), and the compositor registers it.
pub const LUA_DISPATCHER: &str = "lua";

/// The deepest nesting of section tables `hyperwm.config` follows (a
/// table that contains itself would otherwise recurse without end).
const MAX_CONFIG_DEPTH: usize = 32;

/// The Lua code that builds `hyperwm.dsp` on `hyperwm.dispatch`.
const DSP_PRELUDE: &str = include_str!("dsp.lua");

/// The list functions of the `hyperwm` table and the lists they add to.
const LIST_FUNCTIONS: &[(&str, &str)] = &[
    ("monitor", "monitors"),
    ("device", "devices"),
    ("curve", "curves"),
    ("bezier", "curves"),
    ("animation", "animations"),
    ("gesture", "gestures"),
    ("window_rule", "window_rules"),
    ("layer_rule", "layer_rules"),
    ("workspace_rule", "workspace_rules"),
    ("exec", "exec"),
    ("permission", "permissions"),
];

fn ctx(lua: &Lua) -> mlua::Result<Context> {
    Context::of(lua)
        .ok_or_else(|| mlua::Error::RuntimeError("the HyperWM Lua engine is gone".into()))
}

fn done() -> MultiValue {
    MultiValue::from_iter([LuaValue::Boolean(true)])
}

fn failed(lua: &Lua, message: String) -> mlua::Result<MultiValue> {
    Ok(MultiValue::from_iter([
        LuaValue::Boolean(false),
        LuaValue::String(lua.create_string(message)?),
    ]))
}

/// Creates the `hyperwm` table of a new state and the global `print`
/// (the caller makes the table a global, runs [`run_prelude`] and wraps it
/// read-only).
pub(crate) fn create(lua: &Lua, safe_mode: bool) -> mlua::Result<Table> {
    let api = lua.create_table()?;

    api.set("config", lua.create_function(hyperwm_config)?)?;
    api.set("get_config", lua.create_function(hyperwm_get_config)?)?;
    api.set("bind", lua.create_function(hyperwm_bind)?)?;
    api.set("unbind", lua.create_function(hyperwm_unbind)?)?;
    api.set("remove", lua.create_function(hyperwm_remove)?)?;
    api.set("reset_list", lua.create_function(hyperwm_reset_list)?)?;
    api.set("define_submap", lua.create_function(hyperwm_define_submap)?)?;
    api.set("dispatch", lua.create_function(hyperwm_dispatch)?)?;
    api.set("exec_cmd", lua.create_function(hyperwm_exec_cmd)?)?;
    api.set("version", lua.create_function(hyperwm_version)?)?;
    api.set("add", lua.create_function(hyperwm_add)?)?;
    api.set("safe_mode", safe_mode)?;

    for &(name, list) in LIST_FUNCTIONS {
        let f = lua.create_function(move |lua, table: LuaValue| {
            add_entry_from_lua(lua, &format!("hyperwm.{name}"), list, table)
        })?;
        api.set(name, f)?;
    }
    api.set("env", lua.create_function(hyperwm_env)?)?;

    lua.globals()
        .raw_set("print", lua.create_function(lua_print)?)?;
    Ok(api)
}

/// Builds `hyperwm.dsp` (the global `hyperwm` must be the table itself).
pub(crate) fn run_prelude(lua: &Lua) -> mlua::Result<()> {
    lua.load(DSP_PRELUDE).set_name("=hyperwm.dsp").exec()
}

/// `print(...)`: to the log, and into the reply of `eval` and `repl`.
fn lua_print(lua: &Lua, args: MultiValue) -> mlua::Result<()> {
    let parts: Vec<String> = args
        .iter()
        .map(|v| {
            v.to_string()
                .unwrap_or_else(|_| format!("<{}>", v.type_name()))
        })
        .collect();
    ctx(lua)?.print(parts.join("\t"));
    Ok(())
}

/// `hyperwm.config{ section = { option = value, ... }, ... }`: nested
/// tables name the option (`general = { border_size = 2 }` is
/// `general.border_size`); a table that is an option's value (a gradient)
/// is taken as the value.
fn hyperwm_config(lua: &Lua, table: LuaValue) -> mlua::Result<()> {
    let ctx = ctx(lua)?;
    let LuaValue::Table(table) = table else {
        ctx.report_error(lua, "hyperwm.config: the argument must be a table");
        return Ok(());
    };
    walk_config(lua, &ctx, "", &table, 0)
}

fn walk_config(
    lua: &Lua,
    ctx: &Context,
    prefix: &str,
    table: &Table,
    depth: usize,
) -> mlua::Result<()> {
    if depth > MAX_CONFIG_DEPTH {
        ctx.report_error(
            lua,
            &format!(
                "hyperwm.config: '{prefix}': table nested too deeply (or a table that contains itself)"
            ),
        );
        return Ok(());
    }
    let host = ctx.host();
    let mut pairs: Vec<(String, LuaValue)> = Vec::new();
    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (k, v) = pair?;
        match k {
            LuaValue::String(k) => pairs.push((k.to_string_lossy(), v)),
            other => ctx.report_error(
                lua,
                &format!(
                    "hyperwm.config: keys must be strings, got a {} key",
                    other.type_name()
                ),
            ),
        }
    }
    pairs.sort_by(|a, b| a.0.cmp(&b.0));

    for (key, value) in pairs {
        let full = if prefix.is_empty() {
            key
        } else {
            format!("{prefix}.{key}")
        };
        let name = full.replace(':', ".");
        if !host.has_option(&name) {
            if let LuaValue::Table(sub) = &value {
                walk_config(lua, ctx, &name, sub, depth + 1)?;
            } else {
                ctx.report_error(lua, &format!("unknown config key '{name}'"));
            }
            continue;
        }
        let value = match ctx.to_host_value(lua, value) {
            Ok(v) => v,
            Err(e) => {
                ctx.report_error(lua, &format!("error setting '{name}': {e}"));
                continue;
            }
        };
        let origin = ctx.origin(lua);
        if let Err(e) = host.set_option(&name, &value, &origin) {
            ctx.report_error(lua, &format!("error setting '{name}': {e}"));
            continue;
        }
        if !is_runtime(&origin) {
            ctx.with_evaluation(|e| e.recorder.write(option_key(&name), value, origin));
        }
    }
    Ok(())
}

/// `hyperwm.get_config(name)`: the option's value, or `nil` and a message.
/// While a file is evaluated: the value the files evaluated so far set
/// (the current file's latest write, else the strongest lower file), else
/// the built-in. Later: the live value.
fn hyperwm_get_config(lua: &Lua, name: String) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let name = name.replace(':', ".");
    let host = ctx.host();
    let value = if !host.has_option(&name) {
        None
    } else if ctx.is_evaluating() {
        ctx.staged(&option_key(&name))
            .or_else(|| host.option_default(&name))
    } else {
        host.get_option(&name)
    };
    match value {
        Some(v) => Ok(MultiValue::from_iter([to_lua(lua, &v)?])),
        None => Ok(MultiValue::from_iter([
            LuaValue::Nil,
            LuaValue::String(lua.create_string(format!("unknown config key '{name}'"))?),
        ])),
    }
}

/// Converts a Lua table to list entry fields.
fn table_fields(
    lua: &Lua,
    ctx: &Context,
    what: &str,
    table: LuaValue,
) -> Option<Vec<(String, Value)>> {
    if !matches!(table, LuaValue::Table(_)) {
        ctx.report_error(lua, &format!("{what}: the argument must be a table"));
        return None;
    }
    match ctx.to_host_value(lua, table) {
        Ok(Value::Map(fields)) => Some(fields.into_iter().collect()),
        Ok(Value::List(_)) => {
            ctx.report_error(
                lua,
                &format!("{what}: expected a table with named fields, got a list"),
            );
            None
        }
        Ok(_) => None,
        Err(e) => {
            ctx.report_error(lua, &format!("{what}: {e}"));
            None
        }
    }
}

/// The canonical list spec of a list name or alias, or the message.
fn spec_of(ctx: &Context, list: &str) -> Result<ListSpec, String> {
    ctx.list_spec(list)
        .cloned()
        .ok_or_else(|| format!("unknown list '{list}'"))
}

/// Adds the entry; reports and returns the error.
fn add_entry(
    lua: &Lua,
    ctx: &Context,
    what: &str,
    list: &str,
    fields: Vec<(String, Value)>,
) -> mlua::Result<MultiValue> {
    let result = spec_of(ctx, list).and_then(|spec| {
        let origin = ctx.origin(lua);
        ctx.host().add_list_entry(spec.name, &fields, &origin)?;
        if is_runtime(&origin) {
            return Ok(());
        }
        ctx.with_evaluation(|e| e.recorder.entry(spec.name, fields, origin))
            .unwrap_or(Ok(()))
    });
    match result {
        Ok(()) => Ok(done()),
        Err(e) => {
            ctx.report_error(lua, &format!("{what}: {e}"));
            failed(lua, e)
        }
    }
}

/// A function in a gesture's or a bind's `action` (or `dispatcher`) is the
/// entry's action: it is kept as `action = Value::Function(id)`, so that a
/// file that fails later keeps the entry only while it needs no function.
fn lua_actions(fields: &mut Vec<(String, Value)>) {
    let callback = fields.iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("action" | "dispatcher", Value::Function(id)) => Some(*id),
        _ => None,
    });
    let Some(id) = callback else {
        return;
    };
    fields.retain(|(k, v)| {
        !(matches!(k.as_str(), "dispatcher" | "arg")
            || (k == "action" && matches!(v, Value::Function(_))))
    });
    fields.push(("action".into(), Value::Function(id)));
}

/// Turns an entry's Lua function action into the fields the compositor's
/// lists take: the dispatcher [`LUA_DISPATCHER`] with the function's id as
/// its argument (a gesture also gets `action = "dispatcher"`). For the host,
/// when it applies a generation's binds and gestures; entries without a
/// function are left as they are.
pub fn lower_lua_action(list: &str, fields: &mut Vec<(String, Value)>) {
    let callback = fields.iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("action", Value::Function(id)) => Some(CallbackId(*id)),
        _ => None,
    });
    let Some(id) = callback else {
        return;
    };
    fields.retain(|(k, _)| !matches!(k.as_str(), "action" | "dispatcher" | "arg"));
    if matches!(list, "gestures") {
        fields.push(("action".into(), Value::Str("dispatcher".into())));
    }
    fields.push(("dispatcher".into(), Value::Str(LUA_DISPATCHER.into())));
    fields.push(("arg".into(), Value::Str(id.to_string())));
}

fn add_entry_from_lua(
    lua: &Lua,
    what: &str,
    list: &str,
    table: LuaValue,
) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let Some(mut fields) = table_fields(lua, &ctx, what, table) else {
        return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
    };
    lua_actions(&mut fields);
    add_entry(lua, &ctx, what, list, fields)
}

/// `hyperwm.add(list, table)`: an entry of any list by its name (or an
/// old dashed alias).
fn hyperwm_add(lua: &Lua, (list, table): (String, LuaValue)) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let spec = match spec_of(&ctx, &list) {
        Ok(spec) => spec,
        Err(e) => {
            let names: Vec<&str> = ctx.engine().list_specs().iter().map(|s| s.name).collect();
            let message = format!("hyperwm.add: {e} (expected one of {})", names.join(", "));
            ctx.report_error(lua, &message);
            return failed(lua, message);
        }
    };
    if spec.name == "binds" {
        let Some(fields) = table_fields(lua, &ctx, "hyperwm.add", table) else {
            return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
        };
        return add_bind(lua, &ctx, fields);
    }
    add_entry_from_lua(lua, "hyperwm.add", spec.name, table)
}

/// `hyperwm.env(name, value [, dbus])` or `hyperwm.env{ name, value, dbus }`.
fn hyperwm_env(lua: &Lua, args: MultiValue) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let mut args = args.into_iter();
    let first = args.next().unwrap_or(LuaValue::Nil);
    if let LuaValue::Table(_) = first {
        return add_entry_from_lua(lua, "hyperwm.env", "env", first);
    }
    let name = match first {
        LuaValue::String(s) => s.to_string_lossy(),
        _ => {
            ctx.report_error(lua, "hyperwm.env: expected a name and a value");
            return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
        }
    };
    let value = match args.next() {
        Some(LuaValue::String(s)) => s.to_string_lossy(),
        Some(LuaValue::Integer(i)) => i.to_string(),
        Some(LuaValue::Number(n)) => n.to_string(),
        _ => {
            ctx.report_error(lua, "hyperwm.env: expected a name and a value");
            return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
        }
    };
    let mut fields = vec![
        ("name".to_string(), Value::Str(name)),
        ("value".to_string(), Value::Str(value)),
    ];
    if let Some(LuaValue::Boolean(b)) = args.next() {
        fields.push(("dbus".into(), Value::Bool(b)));
    }
    add_entry(lua, &ctx, "hyperwm.env", "env", fields)
}

/// Adds a bind entry: the submap of `define_submap`, a Lua function as the
/// action, a classic action string `"name argument"`.
fn add_bind(
    lua: &Lua,
    ctx: &Context,
    mut fields: Vec<(String, Value)>,
) -> mlua::Result<MultiValue> {
    // `action = "exec kitty"`: the classic syntax.
    let action_str = fields.iter().find_map(|(k, v)| match (k.as_str(), v) {
        ("action", Value::Str(s)) => Some(s.clone()),
        _ => None,
    });
    if let Some(action) = action_str {
        fields.retain(|(k, _)| !matches!(k.as_str(), "action" | "dispatcher" | "arg"));
        let (name, arg) = match action.split_once(' ') {
            Some((n, a)) => (n.to_string(), a.trim_start().to_string()),
            None => (action.clone(), String::new()),
        };
        fields.push(("dispatcher".into(), Value::Str(name)));
        fields.push(("arg".into(), Value::Str(arg)));
    }
    lua_actions(&mut fields);
    let (submap, reset) = ctx.submap();
    if !submap.is_empty() && !fields.iter().any(|(k, _)| k == "submap") {
        fields.push(("submap".into(), Value::Str(submap)));
        if !reset.is_empty() && !fields.iter().any(|(k, _)| k == "submap_reset") {
            fields.push(("submap_reset".into(), Value::Str(reset)));
        }
    }
    // `desc` is the short form of `description`.
    for (k, _) in fields.iter_mut() {
        if k == "desc" {
            *k = "description".into();
        }
    }
    add_entry(lua, ctx, "hyperwm.bind", "binds", fields)
}

/// `hyperwm.bind(keys, action [, opts])` or `hyperwm.bind{ keys = ..., ... }`.
/// `action` is a Lua function (a `hyperwm.dsp` helper's result or any
/// function) or a dispatcher in the classic syntax (`"exec kitty"`);
/// `opts` takes the other fields of a bind entry.
fn hyperwm_bind(lua: &Lua, args: MultiValue) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let mut args = args.into_iter();
    let first = args.next().unwrap_or(LuaValue::Nil);
    if let LuaValue::Table(_) = first {
        let Some(fields) = table_fields(lua, &ctx, "hyperwm.bind", first) else {
            return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
        };
        return add_bind(lua, &ctx, fields);
    }
    let keys = match first {
        LuaValue::String(s) => s.to_string_lossy(),
        other => {
            let message = format!(
                "hyperwm.bind: bad argument 1: expected a key string, got {}",
                other.type_name()
            );
            ctx.report_error(lua, &message);
            return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
        }
    };
    let action = args.next().unwrap_or(LuaValue::Nil);
    let action = match action {
        LuaValue::Function(_) | LuaValue::String(_) => match ctx.to_host_value(lua, action) {
            Ok(v) => v,
            Err(e) => {
                ctx.report_error(lua, &format!("hyperwm.bind: {e}"));
                return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
            }
        },
        other => {
            ctx.report_error(
                lua,
                &format!(
                    "hyperwm.bind: bad argument 2: expected a function or a dispatcher string, got {}",
                    other.type_name()
                ),
            );
            return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
        }
    };
    let mut fields = match args.next() {
        None | Some(LuaValue::Nil) => Vec::new(),
        Some(opts @ LuaValue::Table(_)) => match table_fields(lua, &ctx, "hyperwm.bind", opts) {
            Some(f) => f,
            None => return Ok(MultiValue::from_iter([LuaValue::Boolean(false)])),
        },
        Some(other) => {
            ctx.report_error(
                lua,
                &format!(
                    "hyperwm.bind: bad argument 3: expected a table, got {}",
                    other.type_name()
                ),
            );
            return Ok(MultiValue::from_iter([LuaValue::Boolean(false)]));
        }
    };
    fields.retain(|(k, _)| !matches!(k.as_str(), "keys" | "action" | "dispatcher" | "arg"));
    fields.insert(0, ("keys".into(), Value::Str(keys)));
    fields.push(("action".into(), action));
    add_bind(lua, &ctx, fields)
}

/// Removes entries: recorded in the file's record while a file is
/// evaluated (lower ranks and the file's earlier entries, spec 2.6), else
/// handed to the host's runtime layer. Returns the message on failure.
fn remove_entries(lua: &Lua, ctx: &Context, list: &str, identity: Value) -> Result<(), String> {
    let spec = spec_of(ctx, list)?;
    let origin = ctx.origin(lua);
    if !is_runtime(&origin) {
        return ctx
            .with_evaluation(|e| e.recorder.remove(spec.name, &identity, origin))
            .unwrap_or(Ok(()));
    }
    let parsed = parse_identity(&spec, &identity)?;
    ctx.host().remove_entries(spec.name, &parsed, &origin)
}

/// Parses a `remove` identity as a generation's recorder does.
fn parse_identity(spec: &ListSpec, identity: &Value) -> Result<Identity, String> {
    let parsed = (spec.parse_identity)(identity)?;
    if parsed.0.is_empty() {
        return Err(format!(
            "remove(\"{}\", ...) needs at least one identity field",
            spec.name
        ));
    }
    if let Some(field) = parsed
        .0
        .keys()
        .find(|f| !spec.identity_fields.contains(&f.as_str()))
    {
        return Err(format!("{}: unknown identity field '{field}'", spec.name));
    }
    Ok(parsed)
}

/// `hyperwm.remove(list, identity)`: removes the entries of `list` that
/// match `identity` (a table of identity fields: `{ keys = "SUPER + Q" }`,
/// `{ name = "x" }`, `{ output = "DP-1" }`) from the lower layers and from
/// the same file before the call. Returns `true`, or `false` and the
/// message (an unknown list or field removes nothing).
fn hyperwm_remove(lua: &Lua, (list, identity): (LuaValue, LuaValue)) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let result = match list {
        LuaValue::String(s) => {
            let list = s.to_string_lossy();
            match identity {
                LuaValue::Table(_) => ctx
                    .to_host_value(lua, identity)
                    .and_then(|identity| remove_entries(lua, &ctx, &list, identity)),
                other => Err(format!(
                    "bad argument 2: expected an identity table, got {}",
                    other.type_name()
                )),
            }
        }
        other => Err(format!(
            "bad argument 1: expected a list name, got {}",
            other.type_name()
        )),
    };
    match result {
        Ok(()) => Ok(done()),
        Err(e) => {
            let message = format!("hyperwm.remove: {e}");
            ctx.report_error(lua, &message);
            failed(lua, message)
        }
    }
}

/// `hyperwm.reset_list(list)`: drops every entry of `list` from the lower
/// layers and from the same file before the call.
fn hyperwm_reset_list(lua: &Lua, list: LuaValue) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let result = match list {
        LuaValue::String(s) => spec_of(&ctx, &s.to_string_lossy()).and_then(|spec| {
            let origin = ctx.origin(lua);
            if is_runtime(&origin) {
                ctx.host().reset_list(spec.name, &origin)
            } else {
                ctx.with_evaluation(|e| e.recorder.reset_list(spec.name, origin))
                    .unwrap_or(Ok(()))
            }
        }),
        other => Err(format!(
            "bad argument 1: expected a list name, got {}",
            other.type_name()
        )),
    };
    match result {
        Ok(()) => Ok(done()),
        Err(e) => {
            let message = format!("hyperwm.reset_list: {e}");
            ctx.report_error(lua, &message);
            failed(lua, message)
        }
    }
}

/// `hyperwm.unbind(keys)`: `hyperwm.remove("binds", { keys = keys })`.
/// Returns `true`, or `false` and the message.
fn hyperwm_unbind(lua: &Lua, keys: LuaValue) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let result = match keys {
        LuaValue::String(s) => {
            let keys = s.to_string_lossy();
            if keys.trim().is_empty() {
                Err("bad argument 1: expected a key string, got an empty string".to_string())
            } else if keys.trim() == "all" {
                Err("unbinding \"all\" is not supported: list the key strings".to_string())
            } else {
                let identity = Value::Map([("keys".to_string(), Value::Str(keys))].into());
                remove_entries(lua, &ctx, "binds", identity)
            }
        }
        other => Err(format!(
            "bad argument 1: expected a key string, got {}",
            other.type_name()
        )),
    };
    match result {
        Ok(()) => Ok(done()),
        Err(e) => {
            let message = format!("hyperwm.unbind: {e}");
            ctx.report_error(lua, &message);
            failed(lua, message)
        }
    }
}

/// `hyperwm.define_submap(name [, reset], function)`: the binds the
/// function makes belong to the submap.
fn hyperwm_define_submap(lua: &Lua, args: MultiValue) -> mlua::Result<()> {
    let ctx = ctx(lua)?;
    let args: Vec<LuaValue> = args.into_iter().collect();
    let name = match args.first() {
        Some(LuaValue::String(s)) => s.to_string_lossy(),
        _ => {
            ctx.report_error(
                lua,
                "hyperwm.define_submap: bad argument 1: expected the submap's name",
            );
            return Ok(());
        }
    };
    let (reset, function) = match (args.get(1), args.get(2)) {
        (Some(LuaValue::String(r)), Some(LuaValue::Function(f))) => {
            (r.to_string_lossy(), f.clone())
        }
        (Some(LuaValue::Function(f)), _) => (String::new(), f.clone()),
        _ => {
            ctx.report_error(
                lua,
                "hyperwm.define_submap: expected (name, [reset,] function)",
            );
            return Ok(());
        }
    };
    let previous = ctx.set_submap((name.clone(), reset));
    let result = function.call::<()>(());
    ctx.set_submap(previous);
    if let Err(e) = result {
        ctx.report_error(
            lua,
            &format!(
                "hyperwm.define_submap: error in submap \"{name}\": {}",
                error_message(&e)
            ),
        );
    }
    Ok(())
}

/// `hyperwm.dispatch(name [, argument])` runs a dispatcher in the classic
/// syntax; `hyperwm.dispatch(function)` calls a dispatcher function (a
/// `hyperwm.dsp` helper's result). Returns `true`, or `false` and the
/// dispatcher's error. While a file is evaluated the dispatcher is queued
/// for the commit (and `true` returned).
fn hyperwm_dispatch(lua: &Lua, args: MultiValue) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let mut args = args.into_iter();
    let first = args.next().unwrap_or(LuaValue::Nil);
    let result = match first {
        LuaValue::Function(f) => match f.call::<MultiValue>(()) {
            Ok(values) => {
                return Ok(if values.is_empty() { done() } else { values });
            }
            Err(e) => Err(error_message(&e)),
        },
        LuaValue::String(name) => {
            let name = name.to_string_lossy();
            let arg = match args.next() {
                None | Some(LuaValue::Nil) => String::new(),
                Some(v) => v.to_string()?,
            };
            let action = DeferredAction::Dispatch {
                name: name.clone(),
                arg: arg.clone(),
            };
            if ctx.defer(lua, action) {
                Ok(())
            } else {
                ctx.host().dispatch(&name, &arg)
            }
        }
        other => Err(format!(
            "bad argument 1: expected a dispatcher name or function, got {}",
            other.type_name()
        )),
    };
    match result {
        Ok(()) => Ok(done()),
        Err(e) => failed(lua, format!("hyperwm.dispatch: {e}")),
    }
}

/// `hyperwm.exec_cmd(command)`: runs a shell command (the `exec`
/// dispatcher); queued while a file is evaluated.
fn hyperwm_exec_cmd(lua: &Lua, command: String) -> mlua::Result<MultiValue> {
    let ctx = ctx(lua)?;
    let action = DeferredAction::Dispatch {
        name: "exec".into(),
        arg: command.clone(),
    };
    if ctx.defer(lua, action) {
        return Ok(done());
    }
    match ctx.host().dispatch("exec", &command) {
        Ok(()) => Ok(done()),
        Err(e) => failed(lua, e),
    }
}

/// `hyperwm.version()`.
fn hyperwm_version(lua: &Lua, (): ()) -> mlua::Result<String> {
    Ok(ctx(lua)?.host().version())
}

/// A dispatcher function for `hyperwm.dsp`: calls the dispatcher in the
/// classic syntax when it runs.
pub fn dispatcher_function(lua: &Lua, name: &str, arg: &str) -> mlua::Result<Function> {
    let name = name.to_string();
    let arg = arg.to_string();
    lua.create_function(move |lua, ()| {
        hyperwm_dispatch(
            lua,
            MultiValue::from_iter([
                LuaValue::String(lua.create_string(&name)?),
                LuaValue::String(lua.create_string(&arg)?),
            ]),
        )
    })
}
