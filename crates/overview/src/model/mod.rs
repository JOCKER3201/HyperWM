// HyperWM: what the compositor tells the overview about its state. hyper-shell read the same
// from the compositor's JSON IPC (`j/monitors`, `j/workspaces`, `j/clients`, `j/getoption`, `j/workspacerules`; its
// services and core/workspace_rules.rs); HyperWM's glue fills it from the desktop model in process
// (docs/OVERVIEW.md sections 1 and 12). Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): architect (the input types, written in full); the submodules are unit overview-model's;
// docs/OVERVIEW.md section 12. Fleet Overview 2: the architect added `Model::window_order` (section 14).

//! The desk model: the compositor's state as the overview reads it, and what the overview makes of it.

pub mod desks;
pub mod entries;
pub mod ranges;
pub mod store;

use std::collections::BTreeMap;

use crate::geometry::{Point, Size};
use crate::profile::Profile;

pub use desks::{Desk, PendingDesk, Side, Window, Workspace};
pub use ranges::{Range, Ranges};

/// The compositor's state, as one consistent snapshot. The glue builds it from the desktop model whenever something
/// the overview reads changed (and before it routes input or advances the overview's clock).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    /// The enabled monitors, in the compositor's order.
    pub monitors: Vec<MonitorInfo>,
    /// The focused monitor's name (`focusedmon`), if any.
    pub focused_monitor: Option<String>,
    /// Every workspace of every monitor (`j/workspaces`): id, name (special ones start with `special:`) and monitor
    /// name. Numbered workspaces keep their numbers; named and special ones have the ids the compositor gives them.
    pub workspaces: Vec<Workspace>,
    /// Every client window (`j/clients`), in the compositor's window order (the compositor's client list; the stacking inside
    /// a desk is the overview's, `desks::desks`).
    pub windows: Vec<WindowInfo>,
    /// The tiled layouts' own window order, by workspace id (docs/OVERVIEW.md section 13.2 item 3): the addresses of a
    /// workspace's tiled windows in the order its layout keeps them (scrolling: the columns left to right, top to
    /// bottom within a column; monocle: its cycle order). A workspace whose layout has no order of its own (dwindle,
    /// master) is absent, and its row orders its windows by their positions (`covers::window_order`). Added by the
    /// architect of the fleet Overview 2; the glue fills it (docs/OVERVIEW.md section 14).
    pub window_order: BTreeMap<i64, Vec<String>>,
    /// The decoration options the overview reads.
    pub decoration: Decoration,
    /// The workspace rules (the configured `workspace-rules` list as the compositor parsed it), for the desk ranges.
    pub workspace_rules: Vec<WorkspaceRule>,
}

/// One monitor.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MonitorInfo {
    /// The output's name (`DP-1`).
    pub name: String,
    /// Its top-left corner in global logical coordinates.
    pub origin: Point,
    /// Its size, scale, density, work area, frame radius and touch first (the shell's `OutputStyle`, or HyperWM's own
    /// values: docs/OVERVIEW.md section 6).
    pub profile: Profile,
    /// Its active workspace's id, -1 for none.
    pub active_workspace: i64,
    /// Whether one of the shell's overlays (app drawer, shade, power menu) is open on it
    /// (`Host::set_shell_overlay`): a navigation swipe there brings no overview in.
    pub shell_overlay_open: bool,
    /// Whether it is home: the windows of its workspace are under the desktop (HyperWM's home, docs/HOME.md). A
    /// navigation swipe there brings no windows' flights in: the hidden windows come into their covers with the
    /// overview's opening, not from their places on screen (docs/HOME.md section 2.4).
    pub home: bool,
}

/// One client window, as `j/clients` describes it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindowInfo {
    /// Its address as the compositor's clients report it: bare lower-case hex, no `0x`. The glue maps it back to the window
    /// for every action.
    pub address: String,
    /// Its workspace's id, -1 for none.
    pub workspace: i64,
    /// Hidden by the compositor (an inactive member of a group).
    pub hidden: bool,
    /// Floating.
    pub floating: bool,
    /// Fullscreen (any mode).
    pub fullscreen: bool,
    /// 0 for the focused window, larger for older ones, `None` when unknown.
    pub focus_history_id: Option<i64>,
    /// Its position, global logical coordinates.
    pub at: Point,
    /// Its size, logical.
    pub size: Size,
    /// Its class (app id).
    pub class: String,
    /// Its title.
    pub title: String,
    /// The logical size of its current buffer, which the overview shows live (docs/OVERVIEW.md section 1 item 1);
    /// `None` while it has none.
    pub buffer: Option<Size>,
}

/// The decoration options the overview reads (`j/getoption`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoration {
    /// `decoration:rounding`, -1 when unknown.
    pub rounding: i64,
    /// `general:border_size`, -1 when unknown.
    pub border_size: i64,
    /// The smallest side of `general:gaps_out`, -1 when unknown.
    pub gaps_out: i64,
}

impl Default for Decoration {
    fn default() -> Self {
        Decoration {
            rounding: -1,
            border_size: -1,
            gaps_out: -1,
        }
    }
}

/// One workspace rule as configured (the `workspace-rules` list: `workspace`, `monitor`, `enabled`), the fields
/// the JSON workspace-rule query gave the shell.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceRule {
    /// The workspace selector string (`3`, `name:mail`, `m[DP-1]`, ...).
    pub workspace: String,
    /// The monitor the rule puts it on, "" for none.
    pub monitor: String,
    /// Whether the rule is enabled.
    pub enabled: bool,
}
