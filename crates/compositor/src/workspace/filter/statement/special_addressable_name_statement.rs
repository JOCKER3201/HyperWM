// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::abstract_workspace::WorkspaceType;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The special addressable name statement of a workspace filter.
pub struct SpecialAddressableNameStatement {
    name: String,
}

impl SpecialAddressableNameStatement {
    /// Creates the statement.
    pub fn new(name: String) -> SpecialAddressableNameStatement {
        SpecialAddressableNameStatement { name }
    }
}

impl Object for SpecialAddressableNameStatement {}
hyperwm_utils::impl_castable!(SpecialAddressableNameStatement: dyn IStatement);

impl IStatement for SpecialAddressableNameStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        workspace.type_() == WorkspaceType::Special && workspace.addressable_name() == self.name
    }
}
