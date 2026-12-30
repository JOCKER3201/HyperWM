// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// A workspace is downcast through `Any` (`Castable: Any`).

use std::any::Any;

use hyperwm_utils::memory::{dynamic_pointer_cast, erase_if};

use crate::desktop::desktop_types::WorkspaceSp;
use crate::desktop::state::focus_state::focus_state;
use crate::managers::fullscreen::fullscreen_controller::controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::output::i_monitor_addressable::IMonitorAddressable;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::workspace_filter::{
    IDataSource, WindowCountOptions, WorkspaceFilter,
};
use crate::workspace::workspace::Workspace;

/// Downcasts an abstract workspace to the compositor's workspace.
fn as_workspace(workspace: &dyn IAbstractWorkspace) -> Option<&Workspace> {
    let any: &dyn Any = workspace;
    any.downcast_ref::<Workspace>()
}

/// The data source of the compositor's workspaces.
struct WorkspaceFilterDataSource;

impl IDataSource for WorkspaceFilterDataSource {
    fn monitor_matches(&self, workspace: &dyn IAbstractWorkspace, selector: &str) -> bool {
        let monitor = monitor_state()
            .query()
            .relative_to(focus_state().monitor())
            .config_string(selector)
            .run();
        monitor.valid()
            && workspace.monitor() == dynamic_pointer_cast::<dyn IMonitorAddressable, _>(&monitor)
    }

    fn window_count(
        &self,
        workspace: &dyn IAbstractWorkspace,
        options: &WindowCountOptions,
    ) -> i32 {
        let Some(workspace) = as_workspace(workspace) else {
            return 0;
        };

        let pinned = if options.pinned { Some(true) } else { None };
        let visible = if options.visible { Some(true) } else { None };
        if options.groups {
            workspace.get_groups(options.tiled, pinned, visible)
        } else {
            workspace.get_window_count(options.tiled, pinned, visible)
        }
    }

    fn fullscreen_state(&self, workspace: &dyn IAbstractWorkspace) -> i32 {
        let Some(workspace) = as_workspace(workspace) else {
            return -1;
        };

        let self_ = workspace.self_.get().lock();
        if !self_.valid() || !controller().has_fullscreen_workspace(&self_, true) {
            return -1;
        }

        let modes = controller().get_fullscreen_modes_workspace(&self_, true);
        if modes.internal == FullscreenMode::Maximized {
            return 1;
        }
        if modes.internal == FullscreenMode::Fullscreen
            && modes.client != FullscreenMode::Fullscreen
        {
            return 2;
        }
        if modes.internal == FullscreenMode::Fullscreen {
            return 0;
        }

        -1
    }
}

static DATA_SOURCE: WorkspaceFilterDataSource = WorkspaceFilterDataSource;

/// The data source of the compositor's workspaces.
pub fn workspace_data_source() -> &'static dyn IDataSource {
    &DATA_SOURCE
}

impl WorkspaceFilter<'_> {
    /// Filters workspaces.
    pub fn transform(&self, workspaces: &mut Vec<WorkspaceSp>) {
        erase_if(workspaces, |workspace| {
            workspace.try_deref().is_none_or(|w| !self.matches(w))
        });
    }
}
