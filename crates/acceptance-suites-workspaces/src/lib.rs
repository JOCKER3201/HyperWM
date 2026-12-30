// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Acceptance suites for workspaces, persistent workspaces and monitor
//! behaviour: monitor rules, reconnects, colour management and the fallback
//! monitor.

mod util;

mod fallback_state;
mod monitor_colors;
mod monitor_reconnect;
mod monitor_rules;
mod persistent;
mod workspaces;

use hyperwm_acceptance::Suite;

/// Every suite of the group, in the order they run.
pub fn suites() -> Vec<Suite> {
    vec![
        workspaces::suite(),
        persistent::suite(),
        monitor_rules::suite(),
        monitor_reconnect::suite(),
        monitor_colors::suite(),
        fallback_state::suite(),
    ]
}
