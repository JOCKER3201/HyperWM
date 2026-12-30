// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::abstract_workspace::WorkspaceId;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The i d statement of a workspace filter.
pub struct IdStatement {
    id: u32,
}

impl IdStatement {
    /// Creates the statement.
    pub fn new(id: u32) -> IdStatement {
        IdStatement { id }
    }
}

impl Object for IdStatement {}
hyperwm_utils::impl_castable!(IdStatement: dyn IStatement);

impl IStatement for IdStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        let id = workspace.id();
        matches!(id, WorkspaceId::Numbered(numbered) if numbered.value == self.id)
    }
}
