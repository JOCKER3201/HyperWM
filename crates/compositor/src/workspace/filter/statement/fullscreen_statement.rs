// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The fullscreen statement of a workspace filter.
pub struct FullscreenStatement {
    state: i32,
}

impl FullscreenStatement {
    /// Creates the statement.
    pub fn new(state: i32) -> FullscreenStatement {
        FullscreenStatement { state }
    }
}

impl Object for FullscreenStatement {}
hyperwm_utils::impl_castable!(FullscreenStatement: dyn IStatement);

impl IStatement for FullscreenStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        data_source.is_some_and(|d| d.fullscreen_state(workspace) == self.state)
    }
}
