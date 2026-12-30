// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.

use hyperwm_utils::memory::{Sp, Wp};

use crate::desktop::view::layer_surface::LayerSurface;
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::Window;
use crate::output::monitor::Monitor;
use crate::workspace::workspace::Workspace;

/// Shared pointer to a workspace.
pub type WorkspaceSp = Sp<Workspace>;
/// Weak pointer to a workspace.
pub type WorkspaceWp = Wp<Workspace>;

/// Shared pointer to a window.
pub type WindowSp = Sp<Window>;
/// Weak pointer to a window.
pub type WindowWp = Wp<Window>;

/// Shared pointer to a layer surface.
pub type LayerSurfaceSp = Sp<LayerSurface>;
/// Weak pointer to a layer surface.
pub type LayerSurfaceWp = Wp<LayerSurface>;

/// Shared pointer to a view.
pub type ViewSp = Sp<dyn IView>;
/// Weak pointer to a view.
pub type ViewWp = Wp<dyn IView>;

/// Shared pointer to a monitor.
pub type MonitorSp = Sp<Monitor>;
/// Weak pointer to a monitor.
pub type MonitorWp = Wp<Monitor>;
