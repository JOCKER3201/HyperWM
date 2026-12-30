// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Module tree of `crate::config` (owner: config-manager; shared module list, targeted edits only).

pub mod config_manager;
pub mod config_value;
pub mod dispatchers;
pub mod lists;
pub mod manager;
pub mod redirectable_config_value;
pub mod runtime;
pub mod shared;
pub mod sources;
pub mod supplementary;
pub mod typed_values;

/// `src/config/values` lives in hyperwm-config (the option table).
pub use hyperwm_config::values;
