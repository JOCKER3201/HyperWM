// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The parent is a `Wp<Workspace>`: the tracker is a member of the workspace, which is built with `make_shared_cyclic`.

use hyperwm_utils::memory::{Mut, Wp};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::event::event_bus::bus;
use crate::workspace::workspace::Workspace;

/// Remembers the window that had the focus on a workspace.
pub struct WorkspaceWindowFocusTracker {
    parent: Wp<Workspace>,
    last: Mut<WindowWp>,
    listener: Mut<ListenerHandle>,
}

impl WorkspaceWindowFocusTracker {
    /// Creates the tracker of a workspace.
    pub fn new(ws: Wp<Workspace>) -> WorkspaceWindowFocusTracker {
        let s = WorkspaceWindowFocusTracker {
            parent: ws,
            last: Mut::new(Wp::null()),
            listener: Mut::new(ListenerHandle::null()),
        };

        let parent = s.parent.clone();
        s.listener
            .set(bus().events.window.active.listen(move |(w, _reason)| {
                if w.valid() && w.workspace.get() == parent {
                    if let Some(p) = parent.try_pin() {
                        p.focus_tracker().remember(w.clone());
                    }
                }
            }));

        s
    }

    /// The last remembered window.
    pub fn last(&self) -> WindowSp {
        self.last.get().lock()
    }

    /// Remembers the window as the focused one.
    pub fn remember(&self, window: WindowSp) {
        self.last.set(window.downgrade());
    }

    /// The workspace the tracker belongs to.
    pub fn parent(&self) -> Wp<Workspace> {
        self.parent.clone()
    }
}
