// HyperWM: workspaces as the shell sees them
// (the compositor's workspace state and the `workspaces` output of hyperctl).

//! Workspaces.

use crate::ids::{OutputId, WindowId, WorkspaceId};

/// Everything the shell knows about a workspace.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceInfo {
    /// The workspace.
    pub id: WorkspaceId,
    /// Name (the id as text for numbered workspaces; `special:<name>` for
    /// special ones).
    pub name: String,
    /// The output it belongs to.
    pub output: Option<OutputId>,
    /// Whether it is a special workspace.
    pub special: bool,
    /// Whether it is shown on its output.
    pub visible: bool,
    /// Number of windows on it.
    pub windows: u32,
    /// Whether a window on it is fullscreen or maximized.
    pub has_fullscreen: bool,
    /// The window focused last on it.
    pub last_window: Option<WindowId>,
    /// Whether a workspace rule keeps it alive when empty.
    pub persistent: bool,
}

/// A workspace rule as it takes effect ([`crate::Host::workspace_rules`],
/// contract 1.6): the same data as the IPC request `workspacerules`, plus
/// the fields that request does not print. A field that is `None` is not set
/// by the rule (the options or other rules decide).
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceRuleInfo {
    /// The workspace selector (`1`, `name:web`, `special:term`, `r[1-4]`,
    /// `m[DP-1]`, ...), `workspaceString` of `workspacerules`.
    pub selector: String,
    /// The monitor the workspace is bound to, as the rule names it (a
    /// connector name or `desc:...`).
    pub monitor: Option<String>,
    /// Whether the rule is in effect (rules that HyperWM switches, such as
    /// those of the workspaces per monitor, can be off).
    pub enabled: bool,
    /// Whether the workspace is the monitor's default one.
    pub default: Option<bool>,
    /// Whether the workspace stays when it is empty.
    pub persistent: Option<bool>,
    /// The tiled layout by name.
    pub layout: Option<String>,
    /// The layout's options (`layoutopt:` entries).
    pub layout_options: std::collections::BTreeMap<String, String>,
    /// The gaps between windows.
    pub gaps_in: Option<crate::options::Gaps>,
    /// The gaps between the windows and the output's edges.
    pub gaps_out: Option<crate::options::Gaps>,
    /// The gaps of floating windows.
    pub float_gaps: Option<crate::options::Gaps>,
    /// The border size.
    pub border_size: Option<i64>,
    /// Whether windows get a border (`border` of `workspacerules`).
    pub border: Option<bool>,
    /// Whether windows get rounded corners (`rounding`).
    pub rounding: Option<bool>,
    /// Whether windows get decorations (`decorate`).
    pub decorate: Option<bool>,
    /// Whether windows get a shadow (`shadow`).
    pub shadow: Option<bool>,
    /// The workspace's default name (`defaultName`).
    pub default_name: Option<String>,
    /// The command run when the workspace is created empty
    /// (`onCreatedEmpty`).
    pub on_created_empty: Option<String>,
    /// The workspace's animation style.
    pub animation_style: Option<String>,
}
