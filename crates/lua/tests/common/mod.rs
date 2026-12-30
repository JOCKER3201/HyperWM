// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Shared helpers of hyperwm-lua's integration tests: temporary
// configuration trees, a small option catalogue and list specs of the shape
// spec 2.5 gives (the real ones are hyperwm-config's), and a recording host.

#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use hyperwm_lua::hypertk_luaconf::catalogue::{
    Apply, Catalogue, KeyDesc, Storage, Strictness, ValueType,
};
use hyperwm_lua::hypertk_luaconf::paths::{Locations, Program};
use hyperwm_lua::hypertk_luaconf::plan::Plan;
use hyperwm_lua::hypertk_luaconf::stage::{
    Combine, FileStatus, Generation, Identity, InFile, ListOrder, ListSpec,
};
use hyperwm_lua::value::KeyPath;
use hyperwm_lua::{RecordingHost, Value};

/// A fresh, empty directory under CARGO_TARGET_TMPDIR (its real path).
pub fn tmp_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("hyperwm-lua-{name}"));
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("remove the old test directory");
    }
    fs::create_dir_all(&dir).expect("create the test directory");
    set_mode(&dir, 0o755);
    fs::canonicalize(&dir).expect("resolve the test directory")
}

pub fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set the mode");
}

/// Writes `text` to `path` (mode 0644), creating the parents (0755).
pub fn write_file(path: &Path, text: &str) {
    let parent = path.parent().expect("a parent");
    fs::create_dir_all(parent).expect("create the parents");
    let mut dir = parent;
    while dir.exists() && dir.starts_with(env!("CARGO_TARGET_TMPDIR")) {
        set_mode(dir, 0o755);
        match dir.parent() {
            Some(p) => dir = p,
            None => break,
        }
    }
    fs::write(path, text).expect("write a file");
    set_mode(path, 0o644);
}

fn vars(pairs: &[(&str, String)]) -> impl Fn(&str) -> Option<OsString> + use<> {
    let map: HashMap<String, OsString> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), OsString::from(v)))
        .collect();
    move |name: &str| map.get(name).cloned()
}

/// A configuration tree: `$CFG = root/cfg`, `$STATE = root/state`,
/// `$DEFAULTS = root/defaults`.
pub struct Tree {
    pub root: PathBuf,
}

impl Tree {
    pub fn new(name: &str) -> Tree {
        Tree {
            root: tmp_dir(name),
        }
    }

    pub fn locations(&self, mode: Option<&str>, safe: bool) -> Locations {
        let mut pairs = vec![
            (
                "HYPERDE_CONFIG_DIR",
                self.root.join("cfg").display().to_string(),
            ),
            (
                "HYPERDE_STATE_DIR",
                self.root.join("state").display().to_string(),
            ),
            (
                "HYPERDE_DEFAULTS_DIR",
                self.root.join("defaults").display().to_string(),
            ),
        ];
        if let Some(mode) = mode {
            pairs.push(("HYPERDE_MODE", mode.to_string()));
        }
        if safe {
            pairs.push(("HYPERDE_SAFE_MODE", "1".to_string()));
        }
        Locations::from_vars(&vars(&pairs)).expect("locations")
    }

    pub fn plan(&self) -> Plan {
        Plan::build(Program::HyperWm, &self.locations(None, false), None)
    }

    pub fn plan_with(&self, mode: Option<&str>, safe: bool) -> Plan {
        Plan::build(Program::HyperWm, &self.locations(mode, safe), None)
    }

    pub fn main(&self) -> PathBuf {
        self.root.join("cfg/hyperwm.lua")
    }

    pub fn module(&self, name: &str) -> PathBuf {
        self.root.join("cfg/hyperwm.lua.d").join(name)
    }

    pub fn lib(&self, name: &str) -> PathBuf {
        self.root.join("cfg/hyperwm.lua.d/lib").join(name)
    }

    pub fn defaults_main(&self) -> PathBuf {
        self.root.join("defaults/hyperwm.lua")
    }

    pub fn defaults_module(&self, name: &str) -> PathBuf {
        self.root.join("defaults/hyperwm.lua.d").join(name)
    }

    pub fn overlay_main(&self) -> PathBuf {
        self.root.join("defaults/hyperde/hyperwm.lua")
    }

    pub fn overlay_module(&self, name: &str) -> PathBuf {
        self.root.join("defaults/hyperde/hyperwm.lua.d").join(name)
    }

    pub fn write(&self, path: &Path, text: &str) {
        write_file(path, text);
    }
}

fn key(path: &str, ty: ValueType, default: Value) -> KeyDesc {
    KeyDesc {
        path: KeyPath(path.split('.').map(str::to_owned).collect()),
        ty,
        default,
        summary: String::new(),
        description: String::new(),
        apply: Apply::Live,
        storage: Storage::Setting,
        legacy_id: None,
        secret: false,
        bridge: None,
    }
}

/// A few options of the shape of HyperWM's option table.
pub fn catalogue() -> Arc<Catalogue> {
    let int = |min, max| ValueType::Int { min, max };
    let keys = vec![
        key("general.border_size", int(0, 100), Value::Int(1)),
        key("general.gaps_in", int(0, 1000), Value::Int(5)),
        key("general.gaps_out", int(0, 1000), Value::Int(20)),
        key(
            "general.col.active_border",
            ValueType::Any,
            Value::Str("0xffffffff".into()),
        ),
        key("decoration.blur.passes", int(0, 10), Value::Int(1)),
        key("misc.order", ValueType::Str, Value::Str(String::new())),
        key("misc.probe", ValueType::Any, Value::Nil),
        key("misc.count", int(0, 1000), Value::Int(0)),
        key("misc.launcher", ValueType::Str, Value::Str(String::new())),
    ];
    Arc::new(Catalogue::new(keys, Strictness::Strict).expect("a valid catalogue"))
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::Str(s) => Some(s.clone()),
        Value::Int(i) => Some(i.to_string()),
        _ => None,
    }
}

fn field<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// `"SUPER + SHIFT + Q"` as (normalised modifiers, key).
fn split_keys(keys: &str) -> (String, String) {
    let mut parts: Vec<String> = keys
        .split('+')
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    let key = parts.pop().unwrap_or_default().to_lowercase();
    let mut mods: Vec<String> = parts.iter().map(|m| m.to_uppercase()).collect();
    mods.sort();
    (mods.join("+"), key)
}

fn bind_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    let keys = field(fields, "keys")
        .and_then(text)
        .ok_or("bind: 'keys' is required")?;
    let (mods, key) = split_keys(&keys);
    let submap = field(fields, "submap").and_then(text).unwrap_or_default();
    let flags = field(fields, "flags").and_then(text).unwrap_or_default();
    Ok(Some(Identity(BTreeMap::from([
        ("submap".to_string(), submap),
        ("mods".to_string(), mods),
        ("key".to_string(), key),
        ("flags".to_string(), flags),
    ]))))
}

fn parse_fields(value: &Value) -> Result<BTreeMap<String, String>, String> {
    let Value::Map(map) = value else {
        return Err("an identity is a table".into());
    };
    let mut out = BTreeMap::new();
    for (k, v) in map {
        let v = text(v).ok_or_else(|| format!("identity field '{k}' must be a string"))?;
        out.insert(k.clone(), v);
    }
    Ok(out)
}

fn parse_bind(value: &Value) -> Result<Identity, String> {
    let mut fields = parse_fields(value)?;
    if let Some(keys) = fields.remove("keys") {
        let (mods, key) = split_keys(&keys);
        fields.insert("mods".into(), mods);
        fields.insert("key".into(), key);
    }
    Ok(Identity(fields))
}

fn parse_plain(value: &Value) -> Result<Identity, String> {
    parse_fields(value).map(Identity)
}

fn by(names: &'static [&'static str], fields: &[(String, Value)]) -> Option<Identity> {
    let mut out = BTreeMap::new();
    for name in names {
        let v = field(fields, name).and_then(text)?;
        if v.is_empty() {
            return None;
        }
        out.insert(name.to_string(), v);
    }
    Some(Identity(out))
}

fn name_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    Ok(by(&["name"], fields))
}

fn permission_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    Ok(by(&["binary", "type"], fields))
}

fn gesture_identity(fields: &[(String, Value)]) -> Result<Option<Identity>, String> {
    let fingers = field(fields, "fingers")
        .and_then(text)
        .ok_or("gesture: 'fingers' is required")?;
    let direction = field(fields, "direction")
        .and_then(text)
        .unwrap_or_default();
    let mods = field(fields, "mods").and_then(text).unwrap_or_default();
    Ok(Some(Identity(BTreeMap::from([
        ("fingers".to_string(), fingers),
        ("direction".to_string(), direction),
        ("mods".to_string(), mods),
    ]))))
}

/// List specs of the shape spec 2.5 gives for HyperWM.
pub fn lists() -> Vec<ListSpec> {
    vec![
        ListSpec {
            name: "binds",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["submap", "mods", "key", "flags"],
            identity: bind_identity,
            parse_identity: parse_bind,
        },
        ListSpec {
            name: "gestures",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["fingers", "direction", "mods"],
            identity: gesture_identity,
            parse_identity: parse_plain,
        },
        ListSpec {
            name: "window_rules",
            aliases: &["window-rules"],
            order: ListOrder::LastWins,
            across: Combine::MergeFields,
            in_file: InFile::MergeFields,
            identity_fields: &["name"],
            identity: name_identity,
            parse_identity: parse_plain,
        },
        ListSpec {
            name: "env",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Replace,
            identity_fields: &["name"],
            identity: name_identity,
            parse_identity: parse_plain,
        },
        ListSpec {
            name: "exec",
            aliases: &[],
            order: ListOrder::LastWins,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["name"],
            identity: name_identity,
            parse_identity: parse_plain,
        },
        ListSpec {
            name: "permissions",
            aliases: &[],
            order: ListOrder::FirstMatch,
            across: Combine::Replace,
            in_file: InFile::Keep,
            identity_fields: &["binary", "type"],
            identity: permission_identity,
            parse_identity: parse_plain,
        },
    ]
}

/// A recording host over [`catalogue`] and [`lists`].
pub fn host() -> Rc<RecordingHost> {
    Rc::new(RecordingHost::new(catalogue(), lists()))
}

/// The status of a planned file.
pub fn status<'a>(generation: &'a Generation, path: &Path) -> &'a FileStatus {
    &generation
        .files
        .iter()
        .find(|(file, _)| file.path == path)
        .unwrap_or_else(|| panic!("{} is not planned", path.display()))
        .1
}

/// The errors of a generation as `file:line: message` lines.
pub fn errors(generation: &Generation) -> Vec<String> {
    generation.errors.iter().map(|e| e.to_string()).collect()
}

/// The resolved value of an option.
pub fn value(generation: &Generation, name: &str) -> Option<Value> {
    generation
        .resolve(&KeyPath::parse_dotted(name))
        .map(|r| r.value)
}

/// A string value.
pub fn s(text: &str) -> Value {
    Value::Str(text.to_string())
}
