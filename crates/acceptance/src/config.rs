// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The configuration of a test instance, kept in Lua files (docs/CONFIG.md):
// the instance's main `hyperwm.lua` in the group's private configuration
// directory (`$HYPERDE_CONFIG_DIR`, which the runner sets), above the
// packaged defaults of the private environment, which are empty. The base
// configuration (data/base-config.lua) is the head of the file; every write
// of a test is appended to it in order, so the file always reads as the
// base followed by what the test changed, and `reset_to_base` writes the
// base alone again.
//
// Option names and values are given in the classic form ("general:gaps_in",
// "5", "rgba(33ccffee)") and converted to Lua with hyperwm-config's classic
// parsers, the code `hyperctl keyword` uses to check a value, so that a
// value a test writes and a value set at run time are accepted alike. List
// entries are tables typed by the list's field table.
//
// The compositor's watcher reloads the files by itself when one changes
// (unless misc:disable_autoreload is set); `apply` additionally sends the
// `reload` request, so that the change is in effect when it returns.

//! The Lua configuration of a test instance.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use hyperwm_config::luaconf::option_path;
use hyperwm_config::schema::classic::{
    parse_bool, parse_float, parse_gaps, parse_int, parse_vec2, schema_key_of,
};
use hyperwm_config::schema::lists::{LIST_KEYS, ListKey, list_key};
use hyperwm_config::schema::{OptionKey, ValueKind};

/// The base configuration every instance starts from, as a `hyperwm.lua`.
pub const BASE_CONFIG: &str = include_str!("../data/base-config.lua");

/// The variable that names the configuration directory.
pub const CONFIG_DIR: &str = "HYPERDE_CONFIG_DIR";

/// How long after its last write the compositor's watcher has surely
/// reloaded: the watcher reloads after 150 ms of quiet (SPEC 3.5), plus the
/// time to evaluate the files.
pub const WATCHER_SETTLE: Duration = Duration::from_millis(260);

/// The user's main file in the configuration directory.
pub const MAIN_FILE: &str = "hyperwm.lua";

/// The directory of the user's modules, next to the main file.
pub const MODULE_DIR: &str = "hyperwm.lua.d";

/// The configuration directory of this process (`$HYPERDE_CONFIG_DIR`).
pub fn config_dir() -> Result<PathBuf, String> {
    match std::env::var_os(CONFIG_DIR).filter(|v| !v.is_empty()) {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Err(format!("{CONFIG_DIR} is not set (the runner sets it)")),
    }
}

// ---------------------------------------------------------------------------
// Classic values as Lua
// ---------------------------------------------------------------------------

/// A Lua string literal.
pub fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A Lua number literal of a float (always with a decimal point).
fn lua_float(v: f64) -> String {
    let text = format!("{v}");
    if text.contains('.') || text.contains('e') || text.contains("inf") || text.contains("NaN") {
        text
    } else {
        format!("{text}.0")
    }
}

/// A scalar token as Lua: an integer or a float literal when it is one,
/// else a string.
fn lua_token(token: &str) -> String {
    if token.parse::<i64>().is_ok() {
        return token.to_string();
    }
    if token.contains('.') && token.parse::<f64>().is_ok_and(f64::is_finite) {
        return token.to_string();
    }
    lua_string(token)
}

/// The Lua value of a classic option value (`option`: the classic name).
/// The value is checked by the classic parser of its kind first.
pub fn lua_option_value(option: &str, value: &str) -> Result<String, String> {
    let key: &OptionKey =
        schema_key_of(option).ok_or_else(|| format!("unknown option {option:?}"))?;
    // the same check `hyperctl keyword` makes
    hyperwm_config::schema::classic::option_value_text(key, value)
        .map_err(|e| format!("{option}: {e}"))?;
    let v = value.trim();
    Ok(match key.kind {
        ValueKind::Bool => parse_bool(v)?.to_string(),
        ValueKind::Int | ValueKind::FontWeight => parse_int(v)?.to_string(),
        ValueKind::Float => lua_float(parse_float(v)?),
        ValueKind::Enum => match v.parse::<i64>() {
            Ok(n) => n.to_string(),
            Err(_) => lua_string(v),
        },
        ValueKind::String => lua_string(value),
        // gradients, vectors and gaps are lists of their classic tokens
        ValueKind::Gradient | ValueKind::Vec2 | ValueKind::CssGap => {
            let tokens: Vec<String> = v.split_whitespace().map(lua_token).collect();
            format!("{{ {} }}", tokens.join(", "))
        }
        // a colour: a literal as the classic form spells it
        _ => match v.parse::<i64>() {
            Ok(n) => n.to_string(),
            Err(_) => lua_string(v),
        },
    })
}

/// A list field's classic value as Lua, typed by the field's GVariant type.
fn lua_field_value(ty: Option<&str>, value: &str) -> Result<String, String> {
    let v = value.trim();
    Ok(match ty {
        Some("s") => lua_string(value),
        Some("b") => parse_bool(v)?.to_string(),
        Some("x") => parse_int(v)?.to_string(),
        Some("d") => lua_float(parse_float(v)?),
        Some("as") => {
            let items: Vec<String> = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(lua_string)
                .collect();
            format!("{{ {} }}", items.join(", "))
        }
        Some("(xxxx)") => {
            let (t, r, b, l) = parse_gaps(v)?;
            format!("{{ {t}, {r}, {b}, {l} }}")
        }
        Some("(dd)") => {
            let (x, y) = parse_vec2(v)?;
            format!("{{ {}, {} }}", lua_float(x), lua_float(y))
        }
        Some("a(dd)") => {
            let n: Vec<f64> = v
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .map(parse_float)
                .collect::<Result<_, _>>()?;
            if !n.len().is_multiple_of(2) {
                return Err(format!("odd number of coordinates in {v:?}"));
            }
            let points: Vec<String> = n
                .chunks(2)
                .map(|p| format!("{{ {}, {} }}", lua_float(p[0]), lua_float(p[1])))
                .collect();
            format!("{{ {} }}", points.join(", "))
        }
        // a match map written `key=value;key=value`
        Some("a{sv}") => {
            let entries: Vec<String> = value
                .split(';')
                .filter(|e| !e.trim().is_empty())
                .filter_map(|e| e.split_once('='))
                .map(|(k, val)| {
                    let val = val.trim();
                    let lua = if val == "true" || val == "false" {
                        val.to_string()
                    } else {
                        lua_token(val)
                    };
                    format!("[{}] = {lua}", lua_string(k.trim()))
                })
                .collect();
            format!("{{ {} }}", entries.join(", "))
        }
        // an open field (a rule's effect): the value as its form says, a
        // boolean, an integer, a float or a string
        None => lua_by_form(value),
        _ => lua_string(value),
    })
}

/// A value as its form says (`true`, `7`, `0.5`, else a string), as the
/// classic conversion types the open fields of a rule.
fn lua_by_form(value: &str) -> String {
    let t = value.trim();
    if t == "true" || t == "false" {
        return t.to_string();
    }
    if !t.is_empty() && t.parse::<i64>().is_ok() {
        return t.to_string();
    }
    if t.contains('.') && t.parse::<f64>().is_ok_and(f64::is_finite) {
        return t.to_string();
    }
    lua_string(value)
}

/// One list entry as a call of the list's function; `fields` are (field,
/// classic value) pairs.
pub fn lua_entry(list: &str, fields: &[(&str, &str)]) -> Result<String, String> {
    let key = list_by_name(list)?;
    // validated by the classic conversion of the entry
    hyperwm_config::schema::classic::entry_text(key, fields)?;
    let function = lua_function(key);
    let mut parts = Vec::new();
    for (name, value) in fields {
        let ty = key.field(name).map(|f| f.gvariant_type);
        parts.push(format!(
            "{name} = {}",
            lua_field_value(ty, value).map_err(|e| format!("field '{name}': {e}"))?
        ));
    }
    Ok(format!("hyperwm.{function}{{ {} }}", parts.join(", ")))
}

/// The function of the `hyperwm` table that adds an entry to the list.
fn lua_function(key: &ListKey) -> &'static str {
    match key.key {
        "binds" => "bind",
        "curves" => "curve",
        "animations" => "animation",
        "gestures" => "gesture",
        "monitors" => "monitor",
        "devices" => "device",
        "window-rules" => "window_rule",
        "layer-rules" => "layer_rule",
        "workspace-rules" => "workspace_rule",
        "env" => "env",
        "exec" => "exec",
        "permissions" => "permission",
        other => panic!("no Lua function for the list {other}"),
    }
}

/// The Lua name of a list (`window_rules`) for `hyperwm.remove` and
/// `hyperwm.reset_list`.
fn lua_list(key: &ListKey) -> String {
    key.key.replace('-', "_")
}

fn list_by_name(list: &str) -> Result<&'static ListKey, String> {
    list_key(list).ok_or_else(|| {
        format!(
            "unknown list {list:?} (lists: {})",
            LIST_KEYS
                .iter()
                .map(|k| k.key)
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// `hyperwm.config{ ["general.border_size"] = 2 }` for a classic option.
pub fn option_statement(option: &str, value: &str) -> Result<String, String> {
    let path = option_path(option.trim());
    let lua = lua_option_value(option.trim(), value)?;
    Ok(format!(
        "hyperwm.config{{ [{}] = {lua} }}",
        lua_string(&path.to_string())
    ))
}

// ---------------------------------------------------------------------------
// The configuration of one instance
// ---------------------------------------------------------------------------

/// What a test wrote after the base.
#[derive(Clone, Debug)]
enum Op {
    /// An option.
    Set { option: String, statement: String },
    /// A list entry (its fields as the test gave them, for removal).
    Push {
        list: String,
        fields: Vec<(String, String)>,
        statement: String,
    },
    /// A statement that is not an entry (a remove, a reset, other Lua).
    Statement(String),
}

impl Op {
    fn statement(&self) -> &str {
        match self {
            Op::Set { statement, .. } | Op::Push { statement, .. } => statement,
            Op::Statement(s) => s,
        }
    }
}

/// The Lua configuration of one instance.
pub struct Config {
    /// The configuration directory of the instance.
    dir: PathBuf,
    /// The base: the harness's base configuration plus the suite's
    /// options.
    base: String,
    /// What the test wrote after the base, in order.
    ops: Mutex<Vec<Op>>,
    /// Modules the test wrote (names, to remove them again).
    modules: Mutex<Vec<String>>,
    /// Set by every write; `reset_to_base` does nothing while clear.
    dirty: Mutex<bool>,
    /// When a file was last written and the compositor's watcher may not
    /// have reloaded since (`settle` waits for it).
    last_write: Mutex<Option<Instant>>,
    /// Where `apply` sends `reload`: (runtime directory, signature).
    target: Mutex<Option<(PathBuf, String)>>,
    /// Lines for the test log.
    log: crate::log::LogSink,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Writes a file atomically: a temporary file in the same directory renamed
/// over the target (what an editor does, and what the compositor's watcher
/// expects).
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| format!("{} has no directory", path.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let temp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&temp, text).map_err(|e| format!("cannot write {}: {e}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

impl Config {
    /// The configuration of an instance with the suite's options (`config`:
    /// classic option, value) in the process's configuration directory.
    pub fn new(config: &[(String, String)], log: crate::log::LogSink) -> Result<Config, String> {
        Self::in_dir(config_dir()?, config, log)
    }

    /// [`Config::new`] in the directory `dir`.
    pub fn in_dir(
        dir: PathBuf,
        config: &[(String, String)],
        log: crate::log::LogSink,
    ) -> Result<Config, String> {
        let mut base = BASE_CONFIG.to_string();
        if !base.ends_with('\n') {
            base.push('\n');
        }
        if !config.is_empty() {
            base.push_str("\n-- the suite's options\n");
        }
        for (option, value) in config {
            base.push_str(&option_statement(option, value)?);
            base.push('\n');
        }
        Ok(Config {
            dir,
            base,
            ops: Mutex::new(Vec::new()),
            modules: Mutex::new(Vec::new()),
            dirty: Mutex::new(true),
            last_write: Mutex::new(None),
            target: Mutex::new(None),
            log,
        })
    }

    /// The base of this instance as the main file's text.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The path of the main file.
    pub fn main_file(&self) -> PathBuf {
        self.dir.join(MAIN_FILE)
    }

    /// The text of the main file as it is now (empty when it is missing).
    pub fn main_text(&self) -> String {
        std::fs::read_to_string(self.main_file()).unwrap_or_default()
    }

    /// The main file's text: the base followed by every write of the test.
    pub fn render(&self) -> String {
        let mut text = self.base.clone();
        let ops = lock(&self.ops);
        if !ops.is_empty() {
            text.push_str("\n-- written by the test\n");
        }
        for op in ops.iter() {
            text.push_str(op.statement());
            text.push('\n');
        }
        text
    }

    /// Points `apply` at the running instance.
    pub fn set_target(&self, runtime_dir: PathBuf, signature: String) {
        *lock(&self.target) = Some((runtime_dir, signature));
    }

    fn write_main(&self) -> Result<(), String> {
        *lock(&self.last_write) = Some(Instant::now());
        write_atomic(&self.main_file(), &self.render())
    }

    /// Waits until the compositor's watcher has surely seen the last write
    /// and reloaded (the watcher reloads on its own a moment after a file
    /// changes; a reload in the middle of a test would disturb it, so the
    /// tests' own `reload` comes after that one). Returns at once when
    /// nothing was written since the last call.
    pub fn settle(&self) {
        let last = lock(&self.last_write).take();
        if let Some(at) = last {
            let remaining = WATCHER_SETTLE.saturating_sub(at.elapsed());
            if !remaining.is_zero() {
                std::thread::sleep(remaining);
            }
        }
    }

    fn written(&self, op: Op) -> Result<(), String> {
        *lock(&self.dirty) = true;
        lock(&self.ops).push(op);
        self.write_main()
    }

    /// Writes the base from scratch: the main file holds the base alone and
    /// the modules are gone (used before the compositor starts).
    pub fn write_initial(&self) -> Result<(), String> {
        let _ = std::fs::remove_dir_all(self.dir.join(MODULE_DIR));
        lock(&self.ops).clear();
        lock(&self.modules).clear();
        self.write_main()?;
        *lock(&self.dirty) = false;
        Ok(())
    }

    /// Sets a classic option (`general:gaps_in`, `5`).
    pub fn set(&self, option: &str, value: &str) -> Result<(), String> {
        let statement = option_statement(option, value)?;
        self.log
            .line(format!("config: {option} = {value} ({statement})"));
        self.written(Op::Set {
            option: option.trim().to_string(),
            statement,
        })
    }

    /// Appends a Lua statement to the main file, for what the classic forms
    /// cannot say.
    pub fn add_lua(&self, statement: &str) -> Result<(), String> {
        self.log.line(format!("config: lua {statement}"));
        self.written(Op::Statement(statement.to_string()))
    }

    /// Writes a module of `hyperwm.lua.d/` (`10-name.lua`); it ranks below
    /// the main file. `reset_to_base` removes it again.
    pub fn write_module(&self, name: &str, text: &str) -> Result<(), String> {
        self.log.line(format!("config: module {name}"));
        *lock(&self.dirty) = true;
        *lock(&self.last_write) = Some(Instant::now());
        let mut modules = lock(&self.modules);
        if !modules.iter().any(|m| m == name) {
            modules.push(name.to_string());
        }
        write_atomic(&self.dir.join(MODULE_DIR).join(name), text)
    }

    /// The text of the last value set for `option` by a test (the Lua
    /// statement), `None` when no test set it.
    pub fn written_option(&self, option: &str) -> Option<String> {
        lock(&self.ops).iter().rev().find_map(|op| match op {
            Op::Set {
                option: o,
                statement,
            } if o == option.trim() => Some(statement.clone()),
            _ => None,
        })
    }

    /// Replaces a list with `entries` (each a list of (field, classic
    /// value)): the file's own earlier entries and every lower layer's go.
    pub fn set_list(&self, list: &str, entries: &[&[(&str, &str)]]) -> Result<(), String> {
        let key = list_by_name(list)?;
        let statements: Vec<String> = entries
            .iter()
            .map(|e| lua_entry(list, e))
            .collect::<Result<_, _>>()?;
        self.log.line(format!(
            "config: list {list} = {} entries",
            statements.len()
        ));
        self.written(Op::Statement(format!(
            "hyperwm.reset_list({})",
            lua_string(&lua_list(key))
        )))?;
        for (entry, statement) in entries.iter().zip(statements) {
            self.written(Op::Push {
                list: key.key.to_string(),
                fields: entry
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                statement,
            })?;
        }
        Ok(())
    }

    /// Appends one entry to a list.
    pub fn push_list(&self, list: &str, entry: &[(&str, &str)]) -> Result<(), String> {
        let key = list_by_name(list)?;
        let statement = lua_entry(list, entry)?;
        self.log.line(format!("config: list {list} += {statement}"));
        self.written(Op::Push {
            list: key.key.to_string(),
            fields: entry
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            statement,
        })
    }

    /// Removes every entry of a list whose `field` has the classic value
    /// `value`; returns how many were removed. An entry a test pushed is
    /// taken back; an entry of the base is removed by `hyperwm.remove` with
    /// the field as the identity.
    pub fn remove_from_list(&self, list: &str, field: &str, value: &str) -> Result<usize, String> {
        let key = list_by_name(list)?;
        let value = value.trim();
        let removed = {
            let mut ops = lock(&self.ops);
            let before = ops.len();
            ops.retain(|op| match op {
                Op::Push {
                    list: l, fields, ..
                } if l == key.key => !fields.iter().any(|(k, v)| k == field && v.trim() == value),
                _ => true,
            });
            before - ops.len()
        };
        let needle = format!(
            "{field} = {}",
            lua_field_value(key.field(field).map(|f| f.gvariant_type), value)?
        );
        let call = format!("hyperwm.{}{{", lua_function(key));
        let in_base = self.base.lines().any(|line| {
            line.starts_with(&call)
                && (line.contains(&format!("{needle},")) || line.contains(&format!("{needle} }}")))
        });
        self.log.line(format!(
            "config: list {list} -= {field}={value} ({removed} taken back, in the base: {in_base})"
        ));
        if in_base {
            self.written(Op::Statement(format!(
                "hyperwm.remove({}, {{ {needle} }})",
                lua_string(&lua_list(key)),
            )))?;
            return Ok(removed + 1);
        }
        if removed > 0 {
            // the taken-back entries are gone from the file
            *lock(&self.dirty) = true;
            self.write_main()?;
        }
        Ok(removed)
    }

    /// Appends a bind (`SUPER + Q`, `exec`, `kitty`).
    pub fn bind(&self, keys: &str, dispatcher: &str, arg: &str) -> Result<(), String> {
        self.push_list(
            "binds",
            &[("keys", keys), ("dispatcher", dispatcher), ("arg", arg)],
        )
    }

    /// Removes every bind with these keys; returns how many.
    pub fn unbind(&self, keys: &str) -> Result<usize, String> {
        self.remove_from_list("binds", "keys", keys)
    }

    /// Puts the configuration back to the instance's base when anything was
    /// written: the main file holds the base alone and the modules are gone.
    /// The compositor's own watcher reloads; `apply` is not called.
    pub fn reset_to_base(&self) -> Result<(), String> {
        if !*lock(&self.dirty) {
            return Ok(());
        }
        let modules: Vec<String> = std::mem::take(&mut *lock(&self.modules));
        for name in modules {
            let _ = std::fs::remove_file(self.dir.join(MODULE_DIR).join(name));
        }
        lock(&self.ops).clear();
        self.write_main()?;
        *lock(&self.dirty) = false;
        Ok(())
    }

    /// Makes the written configuration take effect: waits for the watcher's
    /// own reload of the written files ([`Config::settle`]), sends `reload`
    /// and two `version` requests; `Err` with the reply when `reload` did not
    /// answer `ok`.
    pub fn apply(&self) -> Result<(), String> {
        let target = lock(&self.target).clone();
        let Some((runtime, signature)) = target else {
            return Err("the instance is not running".into());
        };
        self.settle();
        let reply = hyperwm_ctl::request_at(&runtime, &signature, "reload")
            .map_err(|e| format!("reload: {e:?}"))?;
        for _ in 0..2 {
            let _ = hyperwm_ctl::request_at(&runtime, &signature, "version");
        }
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(format!("reload replied {reply:?}"))
        }
    }

    /// The configuration errors the compositor reports (`configerrors`).
    pub fn errors(&self) -> String {
        let target = lock(&self.target).clone();
        let Some((runtime, signature)) = target else {
            return String::new();
        };
        hyperwm_ctl::request_at(&runtime, &signature, "configerrors").unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use hyperwm_lua::RecordingHost;
    use hyperwm_lua::hypertk_luaconf::paths::{Locations, Program};
    use hyperwm_lua::hypertk_luaconf::plan::Plan;

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        // below the target directory (a unit test has no CARGO_TARGET_TMPDIR)
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        let dir = target
            .join("tmp")
            .join(format!("acceptance-config-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    /// Evaluates the main file of `dir` offline with the real catalogue and
    /// list specs, and returns the errors and the host.
    fn evaluate(dir: &Path) -> (Vec<String>, Rc<RecordingHost>) {
        let defaults = dir.join("defaults");
        std::fs::create_dir_all(&defaults).expect("defaults");
        std::fs::write(defaults.join("hyperwm.lua"), "-- empty\n").expect("defaults file");
        let vars = |name: &str| match name {
            "HYPERDE_CONFIG_DIR" => Some(dir.join("config").into_os_string()),
            "HYPERDE_DEFAULTS_DIR" => Some(defaults.clone().into_os_string()),
            "HYPERDE_STATE_DIR" => Some(dir.join("state").into_os_string()),
            _ => None,
        };
        let locations = Locations::from_vars(&vars).expect("locations");
        let plan = Plan::build(Program::HyperWm, &locations, None);
        let host = Rc::new(RecordingHost::new(
            hyperwm_config::luaconf::catalogue(),
            hyperwm_config::luaconf::list_specs(),
        ));
        let generation = host.evaluate(&plan, None).expect("a generation");
        let errors = generation
            .errors
            .iter()
            .map(|e| format!("{e:?}"))
            .collect::<Vec<_>>();
        (errors, host)
    }

    #[test]
    fn options_convert_to_lua() {
        assert_eq!(
            option_statement("general:gaps_in", "5").unwrap(),
            "hyperwm.config{ [\"general.gaps_in\"] = { 5 } }"
        );
        assert_eq!(
            option_statement(
                "general:col.active_border",
                "rgba(33ccffee) rgba(00ff99ee) 45deg"
            )
            .unwrap(),
            "hyperwm.config{ [\"general.col.active_border\"] = { \"rgba(33ccffee)\", \"rgba(00ff99ee)\", \"45deg\" } }"
        );
        assert_eq!(
            lua_option_value("general:layout", "dwindle").unwrap(),
            "\"dwindle\""
        );
        assert_eq!(lua_option_value("input:follow_mouse", "1").unwrap(), "1");
        assert_eq!(lua_option_value("general:border_size", "2").unwrap(), "2");
        assert_eq!(
            lua_option_value("decoration:blur:enabled", "false").unwrap(),
            "false"
        );
        assert!(lua_option_value("general:border_size", "thick").is_err());
        assert!(lua_option_value("no:such:option", "1").is_err());
    }

    #[test]
    fn entries_convert_to_lua() {
        assert_eq!(
            lua_entry(
                "binds",
                &[
                    ("keys", "SUPER + Q"),
                    ("dispatcher", "exec"),
                    ("arg", "x \"y\"")
                ]
            )
            .unwrap(),
            "hyperwm.bind{ keys = \"SUPER + Q\", dispatcher = \"exec\", arg = \"x \\\"y\\\"\" }"
        );
        let rule = lua_entry(
            "window-rules",
            &[("name", "r"), ("match", "class=^(a;b)$"), ("float", "true")],
        );
        assert!(rule.is_ok(), "{rule:?}");
        assert_eq!(
            lua_entry(
                "gestures",
                &[("fingers", "3"), ("direction", "up"), ("action", "close")]
            )
            .unwrap(),
            "hyperwm.gesture{ fingers = 3, direction = \"up\", action = \"close\" }"
        );
        assert!(lua_entry("nope", &[("a", "b")]).is_err());
        assert!(lua_entry("binds", &[("keys", "SUPER + Q"), ("nope", "1")]).is_err());
    }

    #[test]
    fn the_base_configuration_evaluates_without_errors_on_the_real_catalogue() {
        let dir = temp_dir("base");
        let config = Config::in_dir(dir.join("config"), &[], crate::log::LogSink::default())
            .expect("the configuration");
        config.write_initial().expect("the base");
        let (errors, host) = evaluate(&dir);
        assert!(errors.is_empty(), "{errors:#?}");
        assert!(host.list("binds").len() > 50);
        assert_eq!(host.list("monitors").len(), 8);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_follow_the_base_and_reset_to_base_returns_to_it() {
        let dir = temp_dir("writes");
        let config = Config::in_dir(
            dir.join("config"),
            &[("general:border_size".to_string(), "7".to_string())],
            crate::log::LogSink::default(),
        )
        .expect("the configuration");
        config.write_initial().expect("the base");
        let base = config.main_text();
        assert!(base.contains("[\"general.border_size\"] = 7"));

        config.set("general:gaps_in", "3 6").expect("a write");
        config.bind("SUPER + F12", "exec", "true").expect("a bind");
        config
            .push_list(
                "gestures",
                &[("fingers", "8"), ("direction", "up"), ("action", "close")],
            )
            .expect("a gesture");
        config
            .write_module(
                "10-extra.lua",
                "hyperwm.config{ decoration = { rounding = 3 } }\n",
            )
            .expect("a module");
        let (errors, host) = evaluate(&dir);
        assert!(errors.is_empty(), "{errors:#?}");
        assert!(
            host.list("binds")
                .iter()
                .any(|a| format!("{:?}", a.entry.fields).contains("SUPER + F12"))
        );
        assert_eq!(
            config.written_option("general:gaps_in").as_deref(),
            Some("hyperwm.config{ [\"general.gaps_in\"] = { 3, 6 } }")
        );

        // taking back what the test pushed, and removing a bind of the base
        assert_eq!(config.unbind("SUPER + F12").unwrap(), 1);
        assert_eq!(
            config.remove_from_list("gestures", "fingers", "8").unwrap(),
            1
        );
        assert_eq!(config.unbind("SUPER + Q").unwrap(), 1);
        let (errors, host) = evaluate(&dir);
        assert!(errors.is_empty(), "{errors:#?}");
        let binds = format!("{:?}", host.list("binds"));
        assert!(!binds.contains("SUPER + F12") && !binds.contains("\"SUPER + Q\""));

        config.reset_to_base().expect("the reset");
        assert_eq!(config.main_text(), base);
        assert!(
            !dir.join("config")
                .join(MODULE_DIR)
                .join("10-extra.lua")
                .exists()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
