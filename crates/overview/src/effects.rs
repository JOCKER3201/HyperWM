// HyperWM: what the overview asks of the compositor. hyper-shell sent compositor dispatches
// (crates/hyper-shell/src/recents/recents_window.rs `focus_workspace_dispatch` .. `move_window_dispatch`, and
// crates/hyper-shell/src/navigation/navigation.rs `PREVIOUS_DISPATCH`, `NEXT_DISPATCH`) and called its ShellState;
// HyperWM makes direct calls on its desktop model and sends hyperwm-embed events (docs/OVERVIEW.md sections 1 item 5
// and 7). Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): architect (written in full); docs/OVERVIEW.md section 12.

//! Effects: calls on the desktop model and events for the shell.

/// A call on the desktop model, in the order the overview makes them (the shell's dispatches).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `focusmonitor NAME`: focus this monitor (only sent when it is not focused; always before the
    /// workspace focus or move it belongs to).
    FocusMonitor(String),
    /// `workspace N`: show workspace N (creating it on the focused monitor when it does not
    /// exist).
    FocusWorkspace(i64),
    /// `focuswindow address:0xA`: focus that window (and its workspace).
    FocusWindow(String),
    /// `movetoworkspacesilent N,address:0xA`: move the window to workspace
    /// N without following it.
    MoveWindow {
        /// The window's address.
        address: String,
        /// The workspace.
        workspace: i64,
    },
    /// `closewindow address:0xA`: the close request, never a kill.
    CloseWindow(String),
    /// The window menu's "Kill": the window's process gets SIGKILL (`killwindow address:0xA`), for a window that
    /// does not close.
    KillWindow(String),
    /// The window menu's "Fullscreen": that window goes fullscreen (`fullscreen` on it), sent right after the
    /// launch gave it the keyboard.
    FullscreenWindow(String),
    /// `focuscurrentorlast`: the previous window (navigation's Previous).
    FocusLast,
    /// `cyclenext`: the next window (navigation's Next).
    CycleNext,
}

/// How a navigation swipe ended, as the shell is told (`hyperwm_embed::overview::NavigationOutcome`): the shell's
/// `overview_action` of the outcome. Swipes that end in nothing are not reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavigationOutcome {
    /// Home, with no overview open at the swipe's start.
    Home,
    /// The overview opens, or closes back to the desk (also a Home swipe from the open overview).
    Overview,
    /// The previous window.
    Previous,
    /// The next window.
    Next,
}

/// An event for the shell (`hyperwm_embed::Event::Overview` and `Event::Navigation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The overview opened on `output` and holds the keyboard: the shell closes its overlays there.
    Opened {
        /// The output's name.
        output: String,
    },
    /// The overview on `output` is gone; `launched`: it left by launching a desk or a window (a tap, Return), so the
    /// shell leaves its home screen there.
    Closed {
        /// The output's name.
        output: String,
        /// Whether it launched.
        launched: bool,
    },
    /// A navigation swipe on `output` ended with `outcome`.
    Navigation {
        /// The output's name.
        output: String,
        /// The outcome.
        outcome: NavigationOutcome,
    },
}

/// One effect, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// A call on the desktop model.
    Action(Action),
    /// An event for the shell.
    Notice(Notice),
}
