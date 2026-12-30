// HyperWM: windows as the shell sees them. The
// fields follow what the compositor keeps about a window and the `clients`
// output of hyperctl.

//! Windows.

use crate::geometry::Rect;
use crate::ids::{OutputId, WindowId, WorkspaceId};

/// Fullscreen modes, with the values the compositor's fullscreen modes use.
#[non_exhaustive]
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FullscreenMode {
    /// Neither maximized nor fullscreen.
    #[default]
    None = 0,
    /// Maximized.
    Maximized = 1,
    /// Fullscreen.
    Fullscreen = 2,
}

/// Everything the shell knows about a window.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowInfo {
    /// The window.
    pub id: WindowId,
    /// Application id (the window class).
    pub app_id: String,
    /// The application id at the first map.
    pub initial_app_id: String,
    /// Title.
    pub title: String,
    /// The title at the first map.
    pub initial_title: String,
    /// The client's process id (0 when unknown).
    pub pid: i32,
    /// The workspace the window is on.
    pub workspace: WorkspaceId,
    /// The output the window is on.
    pub output: Option<OutputId>,
    /// Position and size in global logical coordinates.
    pub geometry: Rect,
    /// Whether the window is mapped.
    pub mapped: bool,
    /// Whether the window floats.
    pub floating: bool,
    /// The fullscreen state the compositor applies.
    pub fullscreen: FullscreenMode,
    /// The fullscreen state the client is told.
    pub client_fullscreen: FullscreenMode,
    /// Whether the window is minimized.
    pub minimized: bool,
    /// Whether the window wants attention.
    pub urgent: bool,
    /// Whether the window is pinned (shown on every workspace).
    pub pinned: bool,
    /// Whether the window is an Xwayland window.
    pub xwayland: bool,
    /// Place in the focus history (0: the focused or most recently focused
    /// window), `None` when it was never focused.
    pub focus_history_index: Option<u32>,
    /// The members of the window's group, in group order (empty when the
    /// window is not grouped).
    pub group: Vec<WindowId>,
    /// Tags (set by tag rules).
    pub tags: Vec<String>,
    /// Whether the window is in the background: sent there from the
    /// overview (its close button, Clear all, dismissing, Delete) while
    /// HyperDE's background state is on, hidden and suspended, its app still
    /// running (contract 1.5; docs/BACKGROUND.md sections 3.1 and 4). It
    /// comes back on activation or when the app is started again. Not the
    /// same as [`WindowInfo::minimized`], which records the shell's minimize
    /// requests.
    pub background: bool,
}
