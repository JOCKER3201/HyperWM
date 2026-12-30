// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Sp;

/// The workspace placement controller.
pub type WorkspacePlacementController =
    crate::state::workspace::placement_controller::PlacementController;

/// The workspace placement controller, created on first use.
pub fn workspace_placement_controller() -> Sp<WorkspacePlacementController> {
    crate::state::workspace::placement_controller::placement_controller()
}
