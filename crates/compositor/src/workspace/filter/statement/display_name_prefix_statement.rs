// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The display name prefix statement of a workspace filter.
pub struct DisplayNamePrefixStatement {
    prefix: String,
}

impl DisplayNamePrefixStatement {
    /// Creates the statement.
    pub fn new(prefix: String) -> DisplayNamePrefixStatement {
        DisplayNamePrefixStatement { prefix }
    }
}

impl Object for DisplayNamePrefixStatement {}
hyperwm_utils::impl_castable!(DisplayNamePrefixStatement: dyn IStatement);

impl IStatement for DisplayNamePrefixStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        workspace.display_name().starts_with(&self.prefix)
    }
}
