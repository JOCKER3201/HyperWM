// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Module tree of `crate::config::shared` (owner: config-manager; shared module list, targeted edits only).

pub mod actions;
pub mod animation;
pub mod config_errors;
pub mod monitor;
pub mod parser_utils;
pub mod types;
pub mod workspace;

/// `src/config/shared/complex` lives in hyperwm-config.
pub use hyperwm_config::shared::complex;
