// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The builder methods take and return `Self` by value; the tracker reference is a borrow (`Query<'a>`).

use hyperwm_utils::memory::Sp;

use crate::desktop::desktop_types::WorkspaceSp;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceNumberedId, WorkspaceType};
use crate::workspace::query::query::Query as WorkspaceQuery;

/// A workspace query on a state tracker.
pub struct Query<'a> {
    query: WorkspaceQuery,
    tracker: &'a dyn IStateTracker,
}

impl<'a> Query<'a> {
    /// Creates a query on the tracker.
    pub fn new(tracker: &'a dyn IStateTracker) -> Query<'a> {
        Query {
            query: WorkspaceQuery::new(),
            tracker,
        }
    }

    /// Queries a numbered workspace.
    pub fn numbered(mut self, id: WorkspaceNumberedId) -> Self {
        self.query = self.query.numbered(id);
        self
    }

    /// Queries by id, address and type.
    pub fn identity(mut self, id: WorkspaceId, address: &str, type_: WorkspaceType) -> Self {
        self.query = self.query.identity(id, address, type_);
        self
    }

    /// Queries by address.
    pub fn address(mut self, address: &str) -> Self {
        self.query = self.query.address(address);
        self
    }

    /// Queries by input string.
    pub fn input(mut self, input: &str) -> Self {
        self.query = self.query.input(input);
        self
    }

    /// Runs the query.
    pub fn run(self) -> WorkspaceSp {
        for reference in self.tracker.workspace_refs() {
            let workspace = reference.lock();
            let Some(w) = workspace.try_deref() else {
                continue;
            };
            if !self.query.matches(w) {
                continue;
            }

            return workspace;
        }

        Sp::null()
    }
}
