// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The runtime layer of the configuration: values set at run time above the
// main file of hyperwm.lua (docs/CONFIG.md), never written to a file.
// `hyperctl keyword`, `hyperctl eval` and the Lua code that callbacks and
// timers run write it through the configuration manager's API
// (crate::config::manager, "Runtime layer"); this module holds the data and
// the matching rules.

//! The runtime layer above the files.
//!
//! Three sources write it: [`RuntimeSource::Callback`] (Lua code that bind
//! callbacks, event handlers and timers run after a load),
//! [`RuntimeSource::Eval`] (`hyperctl eval` and `repl`) and
//! [`RuntimeSource::Keyword`] (`hyperctl keyword`). The effective value of
//! an option is the keyword value, else the eval value, else the callback
//! value, else the files'. The effective entries of a list are the files'
//! assembled entries, then the callback, eval and keyword operations, each
//! in the order they were made; an unbind or a remove drops the matching
//! entries that come before it, a reset every entry before it.
//!
//! A reload started by the watcher keeps the runtime values, except those of
//! keys and lists whose file values changed and the entries that use a Lua
//! function (the state that kept the function is replaced); `hyperctl
//! reload` drops every runtime value.

use std::collections::BTreeMap;

use hypertk_gvariant::Variant;
use hypertk_luaconf::report::RuntimeKind;
use hypertk_luaconf::stage::Identity;
use hyperwm_config::schema::lists::ListKey;

/// Who set a runtime value (in ascending precedence).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RuntimeSource {
    /// Lua code run by a bind callback, an event handler or a timer after
    /// the load.
    Callback,
    /// `hyperctl eval` and `hyperctl repl`.
    Eval,
    /// `hyperctl keyword`.
    Keyword,
}

impl RuntimeSource {
    /// The name used in source infos and listings (`callback`, `eval`,
    /// `keyword`).
    pub fn name(self) -> &'static str {
        match self {
            RuntimeSource::Callback => "callback",
            RuntimeSource::Eval => "eval",
            RuntimeSource::Keyword => "keyword",
        }
    }

    /// The kind `j/configsources` reports.
    pub fn kind(self) -> RuntimeKind {
        match self {
            RuntimeSource::Callback => RuntimeKind::Callback,
            RuntimeSource::Eval => RuntimeKind::Eval,
            RuntimeSource::Keyword => RuntimeKind::Keyword,
        }
    }
}

/// The id of one runtime list operation (unique for the manager's life).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RuntimeEntryId(pub u64);

/// A runtime option value.
#[derive(Clone, Debug)]
pub struct RuntimeOption {
    /// The classic name (`general:gaps_in`).
    pub name: String,
    /// The classic value text as given.
    pub text: String,
    /// The value as the typed option parses it.
    pub value: Variant,
}

/// What a runtime list operation does.
#[derive(Clone, Debug)]
pub enum RuntimeListOp {
    /// Adds an entry (`a{sv}`); `fields` are the classic (name, value) pairs
    /// it was made from, used to match it when it is dropped.
    Add {
        entry: Variant,
        fields: Vec<(String, String)>,
    },
    /// Removes the binds of a key string (the list form, `SUPER + Q`) that
    /// come before it.
    Unbind { keys: String },
    /// Removes the entries before it whose identity has every field of
    /// `identity` with the same value (`hyperwm.remove`, `hyperwm.unbind`).
    Remove { identity: Identity },
    /// Drops every entry before it (`hyperwm.reset_list`).
    Reset,
}

/// One runtime list operation.
#[derive(Clone, Debug)]
pub struct RuntimeListEntry {
    pub id: RuntimeEntryId,
    pub source: RuntimeSource,
    pub list: &'static ListKey,
    pub op: RuntimeListOp,
}

impl RuntimeListEntry {
    /// The source info of the entry's errors (`keyword:binds#3`).
    pub fn source_info(&self) -> String {
        format!("{}:{}#{}", self.source.name(), self.list.key, self.id.0)
    }

    /// A classic field of an added entry.
    pub fn field(&self, name: &str) -> Option<&str> {
        match &self.op {
            RuntimeListOp::Add { fields, .. } => fields
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str()),
            _ => None,
        }
    }

    /// Whether the entry runs a Lua function (a bind or a gesture whose
    /// action is a function of `eval` or a callback): such entries are
    /// dropped at every reload, because the state that keeps the function
    /// is replaced.
    pub fn uses_lua_function(&self) -> bool {
        self.field("dispatcher")
            .is_some_and(|d| d.trim() == hyperwm_lua::LUA_DISPATCHER)
    }

    /// A short description for messages: `bind SUPER + X`, `gesture 3,
    /// left`, `window_rule x`, or the list's name.
    pub fn describe(&self) -> String {
        let what = match self.list.key {
            "binds" => "bind",
            "gestures" => "gesture",
            "window-rules" => "window_rule",
            "layer-rules" => "layer_rule",
            "workspace-rules" => "workspace_rule",
            "monitors" => "monitor",
            "devices" => "device",
            "curves" => "curve",
            "animations" => "animation",
            "permissions" => "permission",
            other => other,
        };
        let detail = match self.list.key {
            "binds" => self.field("keys").map(str::to_string),
            "gestures" => match (self.field("fingers"), self.field("direction")) {
                (Some(f), Some(d)) => Some(format!("{f}, {d}")),
                _ => None,
            },
            "monitors" => self.field("output").map(str::to_string),
            "workspace-rules" => self.field("workspace").map(str::to_string),
            "animations" => self.field("leaf").map(str::to_string),
            _ => self.field("name").map(str::to_string),
        };
        match detail {
            Some(d) if !d.trim().is_empty() => format!("{what} {}", d.trim()),
            _ => what.to_string(),
        }
    }
}

/// What a listing of the runtime layer shows for one value.
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeValueInfo {
    pub source: RuntimeSource,
    /// The option name, the list key (`binds`, `monitors` ...), `unbind`,
    /// `remove` or `reset`.
    pub name: String,
    /// The classic value text, or the entry as GVariant text.
    pub value: String,
    /// The id of a list operation.
    pub id: Option<RuntimeEntryId>,
}

/// The runtime values of every source.
#[derive(Default)]
pub struct RuntimeLayer {
    /// Options by the key of the manager's option map, per source.
    pub options: BTreeMap<RuntimeSource, BTreeMap<String, RuntimeOption>>,
    /// List operations in the order they were made.
    pub list_ops: Vec<RuntimeListEntry>,
    next_id: u64,
}

impl RuntimeLayer {
    /// A new id.
    pub fn next_id(&mut self) -> RuntimeEntryId {
        self.next_id += 1;
        RuntimeEntryId(self.next_id)
    }

    /// The effective runtime value of an option (keyword before eval before
    /// callback).
    pub fn option(&self, key: &str) -> Option<&RuntimeOption> {
        [
            RuntimeSource::Keyword,
            RuntimeSource::Eval,
            RuntimeSource::Callback,
        ]
        .iter()
        .find_map(|s| self.options.get(s).and_then(|m| m.get(key)))
    }

    /// The source of an option's effective runtime value.
    pub fn option_source(&self, key: &str) -> Option<RuntimeSource> {
        [
            RuntimeSource::Keyword,
            RuntimeSource::Eval,
            RuntimeSource::Callback,
        ]
        .into_iter()
        .find(|s| self.options.get(s).is_some_and(|m| m.contains_key(key)))
    }

    /// The operations of a list in effective order: the callback, eval and
    /// keyword operations, each in the order they were made.
    pub fn ops_of(&self, list: &str) -> Vec<RuntimeListEntry> {
        let mut ops: Vec<RuntimeListEntry> = self
            .list_ops
            .iter()
            .filter(|e| e.list.key == list)
            .cloned()
            .collect();
        ops.sort_by_key(|e| (e.source, e.id));
        ops
    }

    /// Drops every value of `source` (`None`: of all); returns the list
    /// keys whose operations were dropped and whether options were dropped.
    pub fn drop_source(&mut self, source: Option<RuntimeSource>) -> (Vec<&'static str>, bool) {
        let mut options_dropped = false;
        self.options.retain(|s, m| {
            let drop = source.is_none_or(|x| x == *s);
            options_dropped |= drop && !m.is_empty();
            !drop
        });
        let mut lists = Vec::new();
        self.list_ops.retain(|e| {
            let drop = source.is_none_or(|x| x == e.source);
            if drop && !lists.contains(&e.list.key) {
                lists.push(e.list.key);
            }
            !drop
        });
        (lists, options_dropped)
    }
}

/// The canonical form of a key string (`SUPER + Q`, `super+q`): its keys
/// lowercased and sorted, so that two spellings of the same chord compare
/// equal.
pub fn canonical_keys(keys: &str) -> Vec<String> {
    let mut parts: Vec<String> = keys
        .split('+')
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    parts.sort();
    parts
}

/// Whether a runtime entry of `list` matches a selector of `keyword reset`
/// (an empty selector matches every entry; removes and resets match only
/// it):
/// - `monitors`: the output name;
/// - `workspace-rules`: the workspace selector;
/// - `binds`: the keys (`MODS, key` or the list form `SUPER + Q`); an unbind
///   matches its keys;
/// - `window-rules`, `layer-rules`, `curves`: the rule or curve name;
/// - `animations`: the animation name (leaf);
/// - `gestures`: `fingers, direction`;
/// - `devices`: the device name.
pub fn entry_matches(entry: &RuntimeListEntry, selector: &str) -> bool {
    let selector = selector.trim();
    if selector.is_empty() {
        return true;
    }
    let field_is = |name: &str| entry.field(name).is_some_and(|v| v.trim() == selector);
    match entry.list.key {
        "monitors" => field_is("output"),
        "workspace-rules" => field_is("workspace"),
        "window-rules" | "layer-rules" | "curves" | "devices" => field_is("name"),
        "animations" => field_is("leaf"),
        "gestures" => {
            let mut parts = selector.split(',').map(str::trim);
            let (Some(f), Some(d)) = (parts.next(), parts.next()) else {
                return false;
            };
            entry.field("fingers").is_some_and(|v| v.trim() == f)
                && entry.field("direction").is_some_and(|v| v.trim() == d)
        }
        "binds" => {
            let wanted = selector_keys(selector);
            match &entry.op {
                RuntimeListOp::Add { .. } => entry
                    .field("keys")
                    .is_some_and(|k| canonical_keys(k) == wanted),
                RuntimeListOp::Unbind { keys } => canonical_keys(keys) == wanted,
                _ => false,
            }
        }
        _ => false,
    }
}

/// The canonical keys of a bind selector: `MODS, key` (classic) or the list
/// form.
pub fn selector_keys(selector: &str) -> Vec<String> {
    match selector.split_once(',') {
        Some((mods, key)) => hyperwm_config::schema::classic::classic_keys(mods, key)
            .map(|k| canonical_keys(&k))
            .unwrap_or_default(),
        None => canonical_keys(selector),
    }
}
