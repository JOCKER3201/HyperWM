// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::workspace_filter::{IDataSource, WindowCountOptions};

/// The window count statement of a workspace filter.
pub struct WindowCountStatement {
    options: WindowCountOptions,
    from: u32,
    to: u32,
}

impl WindowCountStatement {
    /// Creates the statement.
    pub fn new(options: WindowCountOptions, from: u32, to: u32) -> WindowCountStatement {
        WindowCountStatement { options, from, to }
    }
}

impl Object for WindowCountStatement {}
hyperwm_utils::impl_castable!(WindowCountStatement: dyn IStatement);

impl IStatement for WindowCountStatement {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool {
        let Some(data_source) = data_source else {
            return false;
        };

        let count = data_source.window_count(workspace, &self.options);
        count >= 0 && count as u32 >= self.from && count as u32 <= self.to
    }
}
