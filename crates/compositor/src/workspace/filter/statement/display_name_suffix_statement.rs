// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The display name suffix statement of a workspace filter.
pub struct DisplayNameSuffixStatement {
    suffix: String,
}

impl DisplayNameSuffixStatement {
    /// Creates the statement.
    pub fn new(suffix: String) -> DisplayNameSuffixStatement {
        DisplayNameSuffixStatement { suffix }
    }
}

impl Object for DisplayNameSuffixStatement {}
hyperwm_utils::impl_castable!(DisplayNameSuffixStatement: dyn IStatement);

impl IStatement for DisplayNameSuffixStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let _ = data_source;
        workspace.display_name().ends_with(&self.suffix)
    }
}
