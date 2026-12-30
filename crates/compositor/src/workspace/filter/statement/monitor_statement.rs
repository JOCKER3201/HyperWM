// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The monitor statement of a workspace filter.
pub struct MonitorStatement {
    monitor: String,
}

impl MonitorStatement {
    /// Creates the statement.
    pub fn new(monitor: String) -> MonitorStatement {
        MonitorStatement { monitor }
    }
}

impl Object for MonitorStatement {}
hyperwm_utils::impl_castable!(MonitorStatement: dyn IStatement);

impl IStatement for MonitorStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        data_source.is_some_and(|d| d.monitor_matches(workspace, &self.monitor))
    }
}
