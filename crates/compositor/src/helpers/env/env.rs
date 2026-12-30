// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Written in full by the architect of the fleet Skeleton (the logger needs it
// from the first log line on); owner: helpers.
//
// The trace setting is read once and cached in a process-wide `OnceLock`.

use std::sync::OnceLock;

/// Set, not empty and not "0".
pub fn env_enabled(env: &str) -> bool {
    match std::env::var_os(env) {
        Some(value) => !value.is_empty() && value != "0",
        None => false,
    }
}

/// `HYPERWM_TRACE`, read once.
pub fn is_trace() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| env_enabled("HYPERWM_TRACE"))
}
