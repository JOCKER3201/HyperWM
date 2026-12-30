// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The values that cross between Lua and the host.
//!
//! The value type is hypertk-luaconf's [`Value`], so that what the host
//! receives is what a generation records. A Lua table that is a sequence
//! (keys 1 to n, n > 0) becomes a [`Value::List`]; any other table becomes
//! a [`Value::Map`] (sorted by key, so that what the host receives does not
//! depend on Lua's table iteration order). A Lua function becomes a
//! [`Value::Function`] whose number is a [`CallbackId`]: the engine keeps
//! the function in the Lua state that made it, and the host refers to it by
//! the id (a bind whose action is a Lua function runs the dispatcher
//! [`crate::LUA_DISPATCHER`] with the id as its argument). Such values are
//! not plain ([`Value::is_plain`]), so a file that fails keeps only the
//! entries of its last good record that need no Lua function.

use std::fmt;

pub use hypertk_luaconf::value::{KeyPath, Value};

/// The id of a Lua function the engine keeps for the host. Ids are never
/// reused, so an id from a state that was replaced finds nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallbackId(pub u64);

impl fmt::Display for CallbackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl CallbackId {
    /// Parses the argument of the Lua dispatcher.
    pub fn parse(s: &str) -> Option<CallbackId> {
        s.trim().parse().ok().map(CallbackId)
    }

    /// The callback a value names, if it is a function.
    pub fn of(value: &Value) -> Option<CallbackId> {
        match value {
            Value::Function(id) => Some(CallbackId(*id)),
            _ => None,
        }
    }
}

impl From<CallbackId> for Value {
    fn from(id: CallbackId) -> Value {
        Value::Function(id.0)
    }
}

/// Helpers of [`Value`] for the engine and its hosts.
pub trait ValueExt {
    /// The Lua type name used in error messages.
    fn type_name(&self) -> &'static str;
    /// The string, if this is one.
    fn as_str(&self) -> Option<&str>;
    /// A field of a map.
    fn field(&self, name: &str) -> Option<&Value>;
}

impl ValueExt for Value {
    fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "boolean",
            Value::Int(_) | Value::Float(_) => "number",
            Value::Str(_) => "string",
            Value::List(_) | Value::Map(_) => "table",
            Value::Function(_) => "function",
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Map(map) => map.get(name),
            _ => None,
        }
    }
}

/// The key path of an option name in the dotted form of the option table
/// (`general.col.active_border`; the classic `:` separates like `.`).
pub fn option_key(name: &str) -> KeyPath {
    KeyPath::parse_dotted(name)
}

/// The option name of a key path (its segments joined with `.`).
pub fn option_name(key: &KeyPath) -> String {
    key.0.join(".")
}
