// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::{IAbstractWorkspace, WorkspaceId};
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The range statement of a workspace filter.
pub struct RangeStatement {
    from: u32,
    to: u32,
}

impl RangeStatement {
    /// Creates the statement.
    pub fn new(from: u32, to: u32) -> RangeStatement {
        RangeStatement { from, to }
    }
}

impl Object for RangeStatement {}
hyperwm_utils::impl_castable!(RangeStatement: dyn IStatement);

impl IStatement for RangeStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        let id = workspace.id();
        matches!(id, WorkspaceId::Numbered(numbered) if numbered.value >= self.from && numbered.value <= self.to)
    }
}
