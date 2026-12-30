// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The special workspace is the (memberless) type-specific part of an `Workspace` (`Workspace::special()`), and its constructor builds the whole `Workspace` (`make_shared_cyclic`).

use hyperwm_utils::memory::{Wp, make_shared_cyclic};

use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceSpecialId, WorkspaceType};
use crate::workspace::workspace::{Workspace, WorkspaceKind};

/// The type-specific part of a special workspace.
#[derive(Debug, Default)]
pub struct SpecialWorkspace {}

impl SpecialWorkspace {
    /// Creates a special workspace on `monitor`.
    pub fn create(monitor: MonitorSp, address: String, is_empty: bool) -> WorkspaceSp {
        let mut address = address;
        if address == "special" {
            address = "special:special".to_string();
        } else if !address.starts_with("special:") {
            address = format!("special:{address}");
        }

        if address.len() == 8 {
            return WorkspaceSp::null();
        }

        let workspace =
            make_shared_cyclic(|this| SpecialWorkspace::new(this, monitor, address, is_empty));
        Workspace::init(&workspace);
        workspace
    }

    /// Creates the workspace with its monitor and address.
    #[allow(clippy::new_ret_no_self)] // the derived class's constructor builds the whole Workspace
    pub fn new(
        this: &Wp<Workspace>,
        monitor: MonitorSp,
        address: String,
        is_empty: bool,
    ) -> Workspace {
        Workspace::new(
            this,
            WorkspaceId::Special(WorkspaceSpecialId),
            monitor,
            address.clone(),
            address,
            WorkspaceType::Special,
            is_empty,
            WorkspaceKind::Special(SpecialWorkspace {}),
        )
    }
}
