// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceType};

/// The target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub id: Option<WorkspaceId>,
    pub address: String,
    pub display_name: String,
    pub type_: WorkspaceType,
}

impl Target {
    /// Whether the target is valid.
    pub fn valid(&self) -> bool {
        let Some(id) = &self.id else {
            return false;
        };
        if self.address.is_empty() {
            return false;
        }

        match id {
            WorkspaceId::Numbered(n) => n.value != 0 && self.type_ == WorkspaceType::Normal,
            WorkspaceId::Special(_) => true,
        }
    }
}
