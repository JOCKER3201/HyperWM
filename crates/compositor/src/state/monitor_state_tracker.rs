// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `all_monitors()` and `monitors()` return the vectors by value (snapshots).
// `query()` (with a body) needs `Self: Sized` to build the query on `self`; no implementation overrides it.

use crate::desktop::desktop_types::MonitorSp;
use crate::state::monitor_query::MonitorQuery;

/// The monitor state tracker.
pub trait IMonitorStateTracker {
    fn all_monitors(&self) -> Vec<MonitorSp>;
    fn monitors(&self) -> Vec<MonitorSp>;

    /// Starts a query on the tracker.
    fn query(&self) -> MonitorQuery<'_>
    where
        Self: Sized,
    {
        MonitorQuery::new(self)
    }

    /// Whether the tracker holds the monitor.
    fn contains(&self, monitor: &MonitorSp) -> bool {
        self.all_monitors().contains(monitor)
    }
}
