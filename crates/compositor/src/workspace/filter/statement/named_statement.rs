// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceType};
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The named statement of a workspace filter.
pub struct NamedStatement {
    named: bool,
}

impl NamedStatement {
    /// Creates the statement.
    pub fn new(named: bool) -> NamedStatement {
        NamedStatement { named }
    }
}

impl Object for NamedStatement {}
hyperwm_utils::impl_castable!(NamedStatement: dyn IStatement);

impl IStatement for NamedStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        let id = workspace.id();
        (workspace.type_() == WorkspaceType::Normal && matches!(id, WorkspaceId::Special(_)))
            == self.named
    }
}
