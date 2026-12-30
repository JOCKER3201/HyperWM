// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

use hyperwm_utils::memory::Sp;

/// The workspace state tracker.
pub type WorkspaceStateTracker = crate::state::workspace::state::State;

/// The workspace state tracker, created on first use.
pub fn workspace_state() -> Sp<WorkspaceStateTracker> {
    crate::state::workspace::state::state()
}
