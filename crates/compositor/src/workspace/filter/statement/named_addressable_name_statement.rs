// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceType};
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The named addressable name statement of a workspace filter.
pub struct NamedAddressableNameStatement {
    name: String,
}

impl NamedAddressableNameStatement {
    /// Creates the statement.
    pub fn new(name: String) -> NamedAddressableNameStatement {
        NamedAddressableNameStatement { name }
    }
}

impl Object for NamedAddressableNameStatement {}
hyperwm_utils::impl_castable!(NamedAddressableNameStatement: dyn IStatement);

impl IStatement for NamedAddressableNameStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        let id = workspace.id();
        workspace.type_() == WorkspaceType::Normal
            && matches!(id, WorkspaceId::Special(_))
            && workspace.addressable_name() == self.name
    }
}
