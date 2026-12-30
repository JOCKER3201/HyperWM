// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperDE's Lua settings file (`hyperde.lua`): the catalogue of its keys.
// The keys are the ones of the TOML file the session manager read before
// (crates/hyperde/src/config.rs), plus the background and portal sections.

//! The catalogue of `hyperde.lua`.
//!
//! This light crate holds everything that describes HyperDE's settings file
//! without running Lua, so that the session manager, the settings
//! application and the portal can link it without each other:
//!
//! - [`catalogue`]: every key with its type, default, apply time and text;
//! - [`list_specs`]: the `services` list (`hyperde.service{}`), identity
//!   `name`, replaced across files, a duplicate in one file is an error;
//! - [`MOVED_KEYS`] and [`moved_keys`]: the keys of the older script that
//!   moved elsewhere and are still accepted;
//! - the checks a key's type cannot express ([`validate_values`],
//!   [`command_words`], [`service_def`], [`apps_text`]);
//! - the `portal` section ([`PortalSettings`]).
//!
//! With feature `eval` it also builds the evaluators of `hypertk-luaconf`:
//! [`data_api`] for the session manager and the settings application, and
//! the lenient [`portal_api`] for the portal, which reads only the `portal`
//! section and ignores the rest of the file.
//!
//! # The file
//!
//! ```lua
//! hyperde.config{
//!   standalone_compositor = { "hyperwm" }, session_bus = { "dbus-daemon", "--session" },
//!   stop_timeout = 10,
//!   autostart = true, portals = true, accessibility = false,
//!   dev = { enabled = false },
//!   background = { never_stop = { "org.example.Player" }, freeze = true, freeze_delay = 30 },
//!   portal = { toplevel_dynamic_bind = false, screencopy = { max_fps = 120 } },
//! }
//! hyperde.service{ name = "x", command = { "x", "--flag" }, optional = true, restart_delay = 2 }
//! ```
//!
//! # Unset keys that depend on the mode
//!
//! `autostart`, `portals` and `accessibility` have no fixed default: unset,
//! the session mode decides (HyperDE mode on, standalone off). Their
//! catalogue default is `false` for display only; a reader asks
//! `Snapshot::resolved(key)` (`None`: no file set it) and then
//! [`mode_default`].
//!
//! # Applying changes
//!
//! Keys marked [`Apply::Live`] apply on a reload; keys marked
//! [`Apply::NextLogin`] are read once at the start of the session and are
//! logged as "applies at next login".

#![forbid(unsafe_code)]

mod keys;
mod portal;
mod services;
mod validate;

#[cfg(feature = "eval")]
mod snapshot;

use std::sync::{Arc, OnceLock};

use hypertk_luaconf::catalogue::{Apply, Catalogue, Strictness};
use hypertk_luaconf::stage::ListSpec;

pub use portal::{PORTAL_CONF_KEYS, PortalSettings};
pub use services::{ServiceDef, service_def, service_field_apply};
pub use validate::{
    ValueIssue, apps_text, command_words, effective_tablet_mode, mode_default, moved_keys,
    string_list, validate_values,
};

#[cfg(feature = "eval")]
pub use snapshot::{apps_pairs, lookup, validate_snapshot};

/// A screen of this diagonal in inches and less is laid out as a phone's by
/// hyper-shell (one window at a time, no frame).
pub const PHONE_MAX_DIAGONAL: f64 = 7.0;

/// The tablet modes of `dev.tablet_mode` and the legacy `tablet_mode`.
pub const TABLET_MODES: [&str; 3] = ["auto", "on", "off"];

/// The longest time in seconds any timeout or restart setting may have (one
/// day); longer values would not fit a `Duration` conversion on every path.
pub const MAX_SECONDS: f64 = keys::MAX_SECONDS;

/// The keys that have no fixed default: unset, the session mode decides.
pub const MODE_DEPENDENT_KEYS: [&str; 3] = ["autostart", "portals", "accessibility"];

/// The keys of the older session script that moved elsewhere, with where
/// they went. They are accepted (and ignored) so that an older file still
/// starts the session; the session logs each one that is set.
pub const MOVED_KEYS: [(&str, &str); 5] = [
    (
        "shell",
        "every HyperDE session runs hyper-shell in the compositor's process",
    ),
    ("tablet_mode", "HyperWM's setting desktop:tablet_mode"),
    ("auto_rotate", "HyperWM's setting desktop:auto_rotate"),
    ("rotate_output", "HyperWM's setting desktop:rotate_output"),
    ("sensor", "HyperWM reads iio-sensor-proxy over D-Bus itself"),
];

/// The catalogue of every key of `hyperde.lua` (strict: an unknown key is an
/// error). Built once and shared.
pub fn catalogue() -> Arc<Catalogue> {
    static CATALOGUE: OnceLock<Arc<Catalogue>> = OnceLock::new();
    CATALOGUE
        .get_or_init(|| {
            Arc::new(
                Catalogue::new(keys::all_keys(), Strictness::Strict)
                    .expect("the catalogue of hyperde.lua is valid"),
            )
        })
        .clone()
}

/// The catalogue of the `portal` section alone, lenient (the keys of every
/// other section are ignored without a message).
pub fn portal_catalogue() -> Arc<Catalogue> {
    static CATALOGUE: OnceLock<Arc<Catalogue>> = OnceLock::new();
    CATALOGUE
        .get_or_init(|| {
            Arc::new(
                Catalogue::new(keys::portal_keys(), Strictness::Lenient)
                    .expect("the catalogue of the portal section is valid"),
            )
        })
        .clone()
}

/// The entry lists of `hyperde.lua`: `"services"` (also `hyperde.service{}`).
pub fn list_specs() -> Vec<ListSpec> {
    vec![services::services_spec()]
}

/// When a change to an entry list's field applies: the restart policy of a
/// service is live, everything else is read when the service starts.
pub fn list_field_apply(list: &str, field: &str) -> Option<Apply> {
    (list == "services").then(|| service_field_apply(field))
}

/// What `hyperde.lua` offers the session manager and the settings
/// application: the strict catalogue and the `services` list.
#[cfg(feature = "eval")]
pub fn data_api() -> hypertk_luaconf::data::DataApi {
    hypertk_luaconf::data::DataApi {
        program: hypertk_luaconf::paths::Program::HyperDe,
        catalogue: catalogue(),
        lists: list_specs(),
    }
}

/// What `hyperde.lua` offers the portal: only the `portal` section is known,
/// and everything else in the file (other keys, invalid values, services) is
/// ignored without a message, so that the portal never fails on a setting
/// that is not its own.
#[cfg(feature = "eval")]
pub fn portal_api() -> hypertk_luaconf::data::DataApi {
    hypertk_luaconf::data::DataApi {
        program: hypertk_luaconf::paths::Program::HyperDe,
        catalogue: portal_catalogue(),
        lists: vec![services::lenient_services_spec()],
    }
}
