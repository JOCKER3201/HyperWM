// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `workspace_refs()` returns the references by value (a snapshot).
// `query()` needs `Self: Sized` to build the query on `self`.

use crate::desktop::desktop_types::{WorkspaceSp, WorkspaceWp};
use crate::state::workspace::query::Query;

/// The state tracker.
pub trait IStateTracker {
    fn workspace_refs(&self) -> Vec<WorkspaceWp>;

    /// Starts a query on the tracker. Never override.
    fn query(&self) -> Query<'_>
    where
        Self: Sized,
    {
        Query::new(self)
    }

    /// Whether the tracker holds the workspace. Never override.
    fn contains(&self, workspace: &WorkspaceSp) -> bool {
        self.workspace_refs()
            .iter()
            .any(|candidate| candidate == workspace)
    }
}
