// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `ConfigValue<T>` and its base (registry, cache flushing) live in hyperwm-config (crates/config/src/config_value.rs) and are re-exported here; this file holds the population function, which the config manager installs there as the population hook.
// The stored type is `ConfigOptionReply::value` and the slot's `ConfigData` variant; nothing queries it separately.

pub use hyperwm_config::config_value::*;

use std::rc::Rc;

use crate::config::config_manager;

/// The storage of an option of the current config manager.
pub fn local_config_value_populate(val: &str) -> Option<ConfigSlotRef> {
    let mgr = config_manager::mgr()?;
    mgr.get_config_slot(val)
}

/// Installs `local_config_value_populate` as hyperwm-config's population
/// hook and rebinds every live value (flushes the caches).
pub fn install_population_hook() {
    set_populate_hook(Some(Rc::new(local_config_value_populate)));
    flush_caches();
}

/// Removes the hook (no manager) and empties every bound value.
pub fn remove_population_hook() {
    set_populate_hook(None);
    flush_caches();
}
