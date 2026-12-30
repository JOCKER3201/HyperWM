// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Castable;

use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::workspace_filter::IDataSource;

/// The statement.
pub trait IStatement: Castable {
    fn matches(
        &self,
        workspace: &dyn IAbstractWorkspace,
        data_source: Option<&dyn IDataSource>,
    ) -> bool;
}
