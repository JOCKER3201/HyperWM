// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Crate root of the configuration. The settings themselves live in Lua files
// (hyperwm.lua, its modules in hyperwm.lua.d/ and the packaged defaults;
// docs/CONFIG.md).

//! HyperWM configuration.
//!
//! The crate provides the option table ([`values`]: every option with its
//! type, default, range, choices, description and refresh flags), its typed
//! form and the layouts of the list-valued settings ([`schema`]), the
//! catalogue and list specifications of `hyperwm.lua` for hypertk-luaconf
//! ([`luaconf`]), and the dispatcher table ([`dispatchers`]). The packaged
//! defaults are `data/defaults/hyperwm.lua`.

pub mod config_value;
pub mod dispatchers;
pub mod helpers;
pub mod log;
pub mod luaconf;
pub mod macros;
pub mod schema;
pub mod shared;
pub mod supplementary;
pub mod values;
