// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The parent reference is a `Wp`; clearing the manager's callbacks when the tracker is dropped installs no-op handlers (the generated wrappers have no unset).

use hypertk_protocols::wayland;
use hypertk_wayland_client::Proxy;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};

use crate::core::portal_manager::G_PORTAL_MANAGER;
use crate::log;
use crate::protocols::ext_workspace_v1 as ext_ws;

/// A workspace group of the compositor.
pub struct TrackedWorkspaceGroup {
    pub handle: Sp<ext_ws::CcExtWorkspaceGroupHandleV1>,
    pub outputs: Mut<Vec<Wp<wayland::CcWlOutput>>>,
    pub pending_outputs: Mut<Vec<Wp<wayland::CcWlOutput>>>,
}

impl Object for TrackedWorkspaceGroup {}

/// A workspace of the compositor.
pub struct TrackedWorkspace {
    pub name: Mut<String>,
    pub id: Mut<String>,
    pub tracker_id: u64,
    pub removed: Mut<bool>,
    pub handle: Mut<Sp<ext_ws::CcExtWorkspaceHandleV1>>,

    parent: Wp<WorkspaceTracker>,
    pending_name: Mut<String>,
    pending_id: Mut<String>,
    group: Mut<Wp<TrackedWorkspaceGroup>>,
    pending_group: Mut<Wp<TrackedWorkspaceGroup>>,
}

impl Object for TrackedWorkspace {}

impl TrackedWorkspace {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<TrackedWorkspace>,
        parent: &WorkspaceTracker,
        parent_wp: Wp<WorkspaceTracker>,
        handle: Sp<ext_ws::CcExtWorkspaceHandleV1>,
    ) -> Self {
        let tracker_id = parent.next_id.get();
        parent.next_id.set(tracker_id + 1);
        let s = TrackedWorkspace {
            name: Mut::new(String::new()),
            id: Mut::new(String::new()),
            tracker_id,
            removed: Mut::new(false),
            handle: Mut::new(handle.clone()),
            parent: parent_wp,
            pending_name: Mut::new(String::new()),
            pending_id: Mut::new(String::new()),
            group: Mut::new(Wp::null()),
            pending_group: Mut::new(Wp::null()),
        };

        let t = this.clone();
        handle.set_id(move |_, id| {
            if let Some(this) = t.try_pin() {
                this.pending_id.set(id.to_owned());
            }
        });
        let t = this.clone();
        handle.set_name(move |_, name| {
            if let Some(this) = t.try_pin() {
                this.pending_name.set(name.to_owned());
            }
        });

        let t = this.clone();
        handle.set_removed(move |_| {
            // Keep the callback's owner alive while erasing the last references to this record.
            let Some(this) = t.try_pin() else { return };
            let _handle = this.handle.get();
            let parent = this.parent.clone();
            this.removed.set(true);
            this.handle.reset();
            if let Some(parent) = parent.try_pin() {
                let me = t.clone();
                parent.workspaces.erase_if(|ws| *ws == me);
                let me = t.clone();
                parent.pending_workspaces.erase_if(|ws| *ws == me);
            }
        });

        s
    }

    /// The outputs of the workspace's group.
    pub fn outputs(&self) -> Vec<Sp<wayland::CcWlOutput>> {
        let mut result = Vec::new();
        let group = self.group.lock();
        if !group.valid() {
            return result;
        }

        for output in group.outputs.snapshot() {
            let output = output.lock();
            if output.valid() {
                result.push(output);
            }
        }
        result
    }
}

/// The list of the compositor's workspaces.
pub struct WorkspaceTracker {
    manager: Sp<ext_ws::CcExtWorkspaceManagerV1>,
    groups: Mut<Vec<Sp<TrackedWorkspaceGroup>>>,

    workspaces: Mut<Vec<Sp<TrackedWorkspace>>>,
    pending_workspaces: Mut<Vec<Sp<TrackedWorkspace>>>,
    next_id: Mut<u64>,
    self_: Wp<WorkspaceTracker>,
}

impl Object for WorkspaceTracker {
    fn destructor(&self) {
        self.manager.set_workspace_group(|_, _| {});
        self.manager.set_workspace(|_, _| {});
        self.manager.set_done(|_| {});
        self.manager.set_finished(|_| {});
        self.clear();
    }
}

impl WorkspaceTracker {
    /// Creates a new instance.
    pub fn new(this: &Wp<WorkspaceTracker>, mgr: Sp<ext_ws::CcExtWorkspaceManagerV1>) -> Self {
        let s = WorkspaceTracker {
            manager: mgr.clone(),
            groups: Mut::new(Vec::new()),
            workspaces: Mut::new(Vec::new()),
            pending_workspaces: Mut::new(Vec::new()),
            next_id: Mut::new(1),
            self_: this.clone(),
        };

        let t = this.clone();
        mgr.set_workspace_group(move |_, group| {
            if let Some(this) = t.try_pin() {
                this.add_group(group);
            }
        });
        let t = this.clone();
        mgr.set_workspace(move |_, ws| {
            log!(Trace, "[WorkspaceTracker] new workspace {}", ws.id());
            let Some(this) = t.try_pin() else { return };
            let handle = ext_ws::CcExtWorkspaceHandleV1::new(ws.clone());
            let parent = t.clone();
            let tracked = make_shared_cyclic(|w| TrackedWorkspace::new(w, &this, parent, handle));
            this.pending_workspaces.push(tracked);
        });
        let t = this.clone();
        mgr.set_done(move |_| {
            let Some(this) = t.try_pin() else { return };
            for group in this.groups.snapshot() {
                group.outputs.set(group.pending_outputs.get());
            }
            for ws in this.pending_workspaces.snapshot() {
                ws.name.set(ws.pending_name.get());
                ws.id.set(ws.pending_id.get());
                ws.group.set(ws.pending_group.get());
            }
            this.workspaces.set(this.pending_workspaces.get());
        });
        let t = this.clone();
        mgr.set_finished(move |_| {
            if let Some(this) = t.try_pin() {
                this.clear();
            }
        });

        s
    }

    fn add_group(&self, group: &Proxy) {
        let p_group = make_shared(TrackedWorkspaceGroup {
            handle: ext_ws::CcExtWorkspaceGroupHandleV1::new(group.clone()),
            outputs: Mut::new(Vec::new()),
            pending_outputs: Mut::new(Vec::new()),
        });
        self.groups.push(p_group.clone());
        let weak: Wp<TrackedWorkspaceGroup> = p_group.downgrade();

        let w = weak.clone();
        p_group.handle.set_output_enter(move |_, output| {
            let group = w.lock();
            if !group.valid() {
                return;
            }
            let Some(output) = output else { return };

            for candidate in G_PORTAL_MANAGER.pin().get_all_outputs() {
                if candidate.output.proxy().as_ref() != Some(output) {
                    continue;
                }
                if !group
                    .pending_outputs
                    .any(|current| current.lock() == candidate.output)
                {
                    group.pending_outputs.push(candidate.output.downgrade());
                }
                break;
            }
        });
        let w = weak.clone();
        p_group.handle.set_output_leave(move |_, output| {
            let group = w.lock();
            if !group.valid() {
                return;
            }

            group.pending_outputs.erase_if(|current| {
                let o = current.lock();
                !o.valid() || o.proxy().as_ref() == output
            });
        });
        let w = weak.clone();
        let parent = self.self_wp();
        p_group.handle.set_workspace_enter(move |_, workspace| {
            let Some(this) = parent.try_pin() else { return };
            for ws in this.pending_workspaces.snapshot() {
                let handle = ws.handle.get();
                if !handle.valid() || handle.proxy().as_ref() != workspace {
                    continue;
                }
                ws.pending_group.set(w.clone());
                break;
            }
        });
        let w = weak.clone();
        let parent = self.self_wp();
        p_group.handle.set_workspace_leave(move |_, workspace| {
            let Some(this) = parent.try_pin() else { return };
            for ws in this.pending_workspaces.snapshot() {
                let handle = ws.handle.get();
                if !handle.valid() || handle.proxy().as_ref() != workspace {
                    continue;
                }
                if ws.pending_group.lock() == w.lock() {
                    ws.pending_group.reset();
                }
                break;
            }
        });
        let w = weak;
        let parent = self.self_wp();
        p_group.handle.set_removed(move |_| {
            // Keep the callback's owner alive until dispatch completes. Workspace
            // references expire even if no output_leave or done event follows.
            let group = w.lock();
            if let Some(this) = parent.try_pin() {
                this.groups.erase_if(|g| *g == group);
            }
            drop(group);
        });
    }

    fn self_wp(&self) -> Wp<WorkspaceTracker> {
        self.self_.clone()
    }

    fn clear(&self) {
        self.groups.clear();
        for ws in self.pending_workspaces.snapshot() {
            ws.removed.set(true);
            ws.handle.reset();
        }
        self.workspaces.clear();
        self.pending_workspaces.clear();
    }

    /// The live workspaces.
    pub fn workspaces(&self) -> Vec<Sp<TrackedWorkspace>> {
        self.workspaces.snapshot()
    }

    /// The only live workspace with that name.
    pub fn from_name(&self, name: &str) -> Sp<TrackedWorkspace> {
        let mut result: Sp<TrackedWorkspace> = Sp::null();
        for w in self.workspaces.snapshot() {
            if w.removed.get() || w.name.get() != name {
                continue;
            }
            if result.valid() {
                return Sp::null();
            }
            result = w;
        }

        result
    }

    /// The live workspace with that id.
    pub fn from_id(&self, id: u64) -> Sp<TrackedWorkspace> {
        for w in self.workspaces.snapshot() {
            if !w.removed.get() && w.tracker_id == id {
                return w;
            }
        }
        Sp::null()
    }
}
