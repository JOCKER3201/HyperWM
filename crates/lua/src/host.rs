// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! What the engine needs from the compositor.
//!
//! The compositor implements [`Host`]; the engine never reaches into the
//! compositor otherwise, so this crate does not depend on it. Calls that
//! change the configuration carry an [`Origin`]: the file, the line of the
//! call, the layer and the rank.
//!
//! - While a generation is evaluated (`Origin::kind` is a file layer), the
//!   host only checks: the engine records what the host accepts in the
//!   generation, and nothing reaches the compositor's managers before the
//!   commit (`crate::loader`).
//! - Later (`Origin::kind` is [`LayerKind::Runtime`]: `hyperctl eval` and
//!   `repl`, bind callbacks, event handlers, timers) the host checks and
//!   applies the change to its runtime layer at once.

pub use hypertk_luaconf::plan::LayerKind;
pub use hypertk_luaconf::stage::{Identity, ListSpec, Origin};

use crate::value::Value;

/// The Lua names of the configuration's entry lists that the API adds to
/// (the names of `ListSpec::name`; the old dashed names are aliases).
pub const LIST_NAMES: &[&str] = &[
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
    "permissions",
];

/// Whether an origin belongs to the runtime layer (code run after the
/// load), so that a host applies the change at once.
pub fn is_runtime(origin: &Origin) -> bool {
    origin.kind == LayerKind::Runtime
}

/// The compositor side of the engine.
pub trait Host {
    /// Whether an option of this name exists (the name in the dotted form
    /// of the option table: `general.border_size`,
    /// `decoration.blur.passes`, `general.col.active_border`).
    fn has_option(&self, name: &str) -> bool;

    /// Checks a value for an option; the error is the option's parse error
    /// (the engine reports it as `file:line: error setting 'name': ...`).
    /// With a runtime origin ([`is_runtime`]) the value is also applied to
    /// the runtime layer; with a file origin nothing is applied (the engine
    /// records the value in the generation).
    fn set_option(&self, name: &str, value: &Value, origin: &Origin) -> Result<(), String>;

    /// The current value of an option (the live effective value), `None`
    /// when there is none of that name. `hyperwm.get_config` asks it after
    /// the load; while a generation is evaluated it reads the staged value
    /// instead, and [`Host::option_default`] when no file set it.
    fn get_option(&self, name: &str) -> Option<Value>;

    /// The built-in value of an option (what applies when no file sets it),
    /// `None` when there is none of that name.
    fn option_default(&self, name: &str) -> Option<Value>;

    /// The entry lists the configuration has (their identities and merge
    /// rules, spec 2.5). The engine asks once, when it is created.
    fn list_specs(&self) -> Vec<ListSpec>;

    /// Checks one entry of a list (`list` is a canonical [`ListSpec::name`]);
    /// the fields are the call's named fields. A Lua function in a bind's or
    /// a gesture's `action` is a [`Value::Function`] (see
    /// `crate::api::lower_lua_action`). Errors are the entry's checks
    /// (reported as `file:line: hyperwm.<function>: ...`). With a runtime
    /// origin the entry is also added to the runtime layer.
    fn add_list_entry(
        &self,
        list: &str,
        fields: &[(String, Value)],
        origin: &Origin,
    ) -> Result<(), String>;

    /// Removes the runtime layer's view of every entry of `list` matching
    /// `identity` (a subset of the list's identity fields, as
    /// `hyperwm.remove` and `hyperwm.unbind` parse it). Called only with a
    /// runtime origin: during a generation the engine records the removal
    /// itself. The default refuses.
    fn remove_entries(
        &self,
        list: &str,
        identity: &Identity,
        origin: &Origin,
    ) -> Result<(), String> {
        let _ = (list, identity, origin);
        Err("removing entries is not supported here".into())
    }

    /// Drops every entry of `list` below the runtime layer and the runtime
    /// entries made before (`hyperwm.reset_list`). Called only with a
    /// runtime origin. The default refuses.
    fn reset_list(&self, list: &str, origin: &Origin) -> Result<(), String> {
        let _ = (list, origin);
        Err("resetting lists is not supported here".into())
    }

    /// Runs a dispatcher in the classic syntax. While a generation is
    /// evaluated the engine never calls it: dispatches are queued with the
    /// file and returned for the commit (`crate::loader::Deferred`).
    fn dispatch(&self, name: &str, arg: &str) -> Result<(), String>;

    /// Reports an error of Lua code run after the load (a callback, a
    /// handler, a timer); errors of a generation are in its `errors`.
    fn config_error(&self, message: &str);

    /// Writes a line to the compositor's log.
    fn log(&self, message: &str);

    /// The compositor's version string.
    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }
}
