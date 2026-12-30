// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The regular workspace is the type-specific part of an `Workspace` (`Workspace::regular()`), and its constructor builds the whole `Workspace` (`make_shared_cyclic`).
// The part keeps a `Wp` to its workspace (`parent`) so that `set_persistent` can reach it.

use hyperwm_utils::memory::{Mut, Wp, make_shared_cyclic};

use crate::config::shared::workspace::workspace_rule::WorkspaceRule;
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use crate::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};
use crate::workspace::workspace::{Workspace, WorkspaceKind};

/// The type-specific part of a regular workspace.
pub struct RegularWorkspace {
    parent: Wp<Workspace>,
    self_persistent: Mut<WorkspaceSp>,
    persistent: Mut<bool>,
}

impl RegularWorkspace {
    /// Creates a numbered workspace on `monitor`.
    pub fn create(
        id: WorkspaceNumberedId,
        monitor: MonitorSp,
        name: String,
        is_empty: bool,
    ) -> WorkspaceSp {
        if id.value == 0 {
            return WorkspaceSp::null();
        }

        let name = if name.is_empty() {
            id.value.to_string()
        } else {
            name
        };

        let workspace = make_shared_cyclic(|this| {
            RegularWorkspace::new(
                this,
                WorkspaceId::Numbered(id),
                monitor,
                name,
                id.value.to_string(),
                is_empty,
            )
        });
        Workspace::init(&workspace);
        workspace
    }

    /// Creates a named workspace on `monitor`.
    pub fn create_named(
        monitor: MonitorSp,
        address: String,
        display_name: String,
        is_empty: bool,
    ) -> WorkspaceSp {
        if address.is_empty() {
            return WorkspaceSp::null();
        }

        let display_name = if display_name.is_empty() {
            address.clone()
        } else {
            display_name
        };

        let workspace = make_shared_cyclic(|this| {
            RegularWorkspace::new(
                this,
                WorkspaceId::Special(WorkspaceSpecialId),
                monitor,
                display_name,
                address,
                is_empty,
            )
        });
        Workspace::init(&workspace);
        workspace
    }

    /// Sets whether the workspace persists when it is empty.
    pub fn set_persistent(&self, persistent: bool) {
        if self.persistent.get() == persistent {
            return;
        }

        self.persistent.set(persistent);

        if persistent {
            let owner = self.parent.pin();
            self.self_persistent.set(owner.self_.get().lock());
        } else {
            self.self_persistent.reset();
        }
    }

    /// Whether the workspace persists when it is empty.
    pub fn is_persistent(&self) -> bool {
        self.persistent.get()
    }

    /// Creates the workspace with its id, monitor, display name and address.
    #[allow(clippy::new_ret_no_self)] // the derived class's constructor builds the whole Workspace
    pub fn new(
        this: &Wp<Workspace>,
        id: WorkspaceId,
        monitor: MonitorSp,
        display_name: String,
        address: String,
        is_empty: bool,
    ) -> Workspace {
        Workspace::new(
            this,
            id,
            monitor,
            display_name,
            address,
            WorkspaceType::Normal,
            is_empty,
            WorkspaceKind::Regular(RegularWorkspace {
                parent: this.clone(),
                self_persistent: Mut::new(WorkspaceSp::null()),
                persistent: Mut::new(false),
            }),
        )
    }

    /// Applies the type-specific rules of a workspace rule.
    pub(crate) fn apply_type_specific_rules(&self, rule: &WorkspaceRule) {
        self.set_persistent(rule.is_persistent.unwrap_or(false));
    }
}
