// HyperWM: the snapshot of the compositor's state the
// shell receives when it registers (also after a restart).

//! The state snapshot handed over at registration.

use crate::ContractVersion;
use crate::clipboard::SelectionInfo;
use crate::idle::IdleState;
use crate::ids::{ElementId, OutputId, WindowId, WorkspaceId};
use crate::keyboard::KeyboardState;
use crate::layer::LayerInfo;
use crate::lock::LockState;
use crate::output::OutputInfo;
use crate::tablet::TabletModeState;
use crate::text_input::TextInputState;
use crate::window::WindowInfo;
use crate::workspace::WorkspaceInfo;

/// About the compositor.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostInfo {
    /// The contract version the compositor implements.
    pub contract: ContractVersion,
    /// HyperWM's version.
    pub version: String,
    /// The instance signature (`HYPERWM_INSTANCE_SIGNATURE`).
    pub instance_signature: String,
    /// The Wayland socket name clients connect to.
    pub wayland_socket: String,
}

/// Focus.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusInfo {
    /// The focused window.
    pub window: Option<WindowId>,
    /// The focused output.
    pub output: Option<OutputId>,
    /// The workspace of the focused output.
    pub workspace: Option<WorkspaceId>,
    /// The shell element that has the keyboard focus, if any.
    pub element: Option<ElementId>,
    /// Windows by recency of focus, most recent first.
    pub history: Vec<WindowId>,
}

/// The compositor's state at registration.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// About the compositor.
    pub host: HostInfo,
    /// How many times the shell was restarted after a panic (0 at the first
    /// registration).
    pub restarts: u32,
    /// Outputs, enabled and disabled.
    pub outputs: Vec<OutputInfo>,
    /// Workspaces.
    pub workspaces: Vec<WorkspaceInfo>,
    /// Mapped windows, in stacking order (bottom first).
    pub windows: Vec<WindowInfo>,
    /// Clients' layer surfaces.
    pub layers: Vec<LayerInfo>,
    /// Focus.
    pub focus: FocusInfo,
    /// The session lock.
    pub lock: LockState,
    /// Idle inhibitors.
    pub idle: IdleState,
    /// Tablet mode and orientation.
    pub tablet: TabletModeState,
    /// The keyboard, when one exists.
    pub keyboard: Option<KeyboardState>,
    /// The focused text field, if any.
    pub text_input: Option<TextInputState>,
    /// The current selections.
    pub selections: Vec<SelectionInfo>,
    /// The active key binding submap (empty: the default map).
    pub submap: String,
}
