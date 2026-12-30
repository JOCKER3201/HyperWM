// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::abstract_workspace::WorkspaceType;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The special statement of a workspace filter.
pub struct SpecialStatement {
    special: bool,
}

impl SpecialStatement {
    /// Creates the statement.
    pub fn new(special: bool) -> SpecialStatement {
        SpecialStatement { special }
    }
}

impl Object for SpecialStatement {}
hyperwm_utils::impl_castable!(SpecialStatement: dyn IStatement);

impl IStatement for SpecialStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        (workspace.type_() == WorkspaceType::Special) == self.special
    }
}
