// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The constructor's listeners are members of the tracker; the tracker itself is the global of `workspace_tracker()`, so they live as long.
// `previous_workspace_monitor` is the variant of `previous_workspace` that restricts the result to a monitor.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WorkspaceSp, WorkspaceWp};
use crate::event::event_bus::bus;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::state::workspace::target::Target;
use hyperwm_config::shared::types::Integer;

/// An entry of the history.
#[derive(Clone, Default)]
pub struct HistoryEntry {
    pub workspace: WorkspaceWp,
    pub monitor: MonitorWp,
    pub target: Target,
}

/// The constructor's listeners.
#[derive(Default)]
struct WorkspaceHistoryTrackerListeners {
    workspace_active: ListenerHandle,
    monitor_focused: ListenerHandle,
}

/// Tracks the history of the active workspaces.
pub struct WorkspaceHistoryTracker {
    /// Most recently used first.
    history: Mut<VecDeque<HistoryEntry>>,
    listeners: Mut<WorkspaceHistoryTrackerListeners>,
}

impl Object for WorkspaceHistoryTracker {}
hyperwm_utils::impl_castable!(WorkspaceHistoryTracker);

/// The target of a workspace as the history records it.
fn target_of(ws: &WorkspaceSp) -> Target {
    Target {
        id: Some(ws.id()),
        address: ws.addressable_name(),
        display_name: ws.display_name(),
        type_: ws.type_(),
    }
}

impl WorkspaceHistoryTracker {
    /// Creates the tracker.
    pub fn new(this: &Wp<WorkspaceHistoryTracker>) -> WorkspaceHistoryTracker {
        let s = WorkspaceHistoryTracker {
            history: Mut::new(VecDeque::new()),
            listeners: Mut::new(WorkspaceHistoryTrackerListeners::default()),
        };

        let weak = this.clone();
        let p = bus()
            .events
            .workspace
            .active
            .listen(move |workspace: &WorkspaceSp| weak.pin().track(workspace.clone()));

        let weak = this.clone();
        let p1 = bus().events.monitor.focused.listen(move |mon: &MonitorSp| {
            // This sucks ASS, but we have to do this because switching to a workspace on another mon will trigger a workspace event right afterwards and we don't
            // want to remember the workspace that was not visible there
            // TODO: do something about this
            let weak = weak.clone();
            let mon: MonitorWp = mon.downgrade();
            G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                if let Some(mon) = mon.try_pin() {
                    weak.pin().track(mon.active_workspace.get());
                }
            });
        });

        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.workspace_active = p;
            l.monitor_focused = p1;
        }

        s
    }

    /// Tracks a workspace.
    fn track(&self, ws: WorkspaceSp) {
        if !ws.valid() || !ws.monitor.valid() {
            return;
        }

        thread_local! {
            static PALLOWWORKSPACECYCLES: ConfigValue<Integer> = ConfigValue::new("binds:allow_workspace_cycles");
        }

        let front_is_ws = self
            .history
            .with(|h| h.front().is_some_and(|e| e.workspace == ws));
        if front_is_ws && PALLOWWORKSPACECYCLES.with(|p| p.get()) == 0 {
            return;
        }

        // Erase from timeline if it exists so we can move it to the very front
        let removed: Vec<HistoryEntry> = self.history.with_mut(|h| {
            let mut removed = Vec::new();
            let mut kept = VecDeque::with_capacity(h.len());
            for entry in h.drain(..) {
                if entry.workspace == ws {
                    removed.push(entry);
                } else {
                    kept.push_back(entry);
                }
            }
            *h = kept;
            removed
        });
        drop(removed);

        // Push the newly focused workspace to the top of our MRU list
        let entry = HistoryEntry {
            workspace: ws.downgrade(),
            monitor: ws.monitor.get(),
            target: target_of(&ws),
        };
        self.history.with_mut(|h| h.push_front(entry));
    }

    /// The gc.
    fn gc(&self) {
        let mut monitor_counts: Vec<MonitorWp> = Vec::new();
        let removed: Vec<HistoryEntry> = self.history.with_mut(|h| {
            let mut removed = Vec::new();
            let mut kept = VecDeque::with_capacity(h.len());
            for entry in h.drain(..) {
                let erase = 'pred: {
                    // Search if the monitor has been seen already
                    for mon in monitor_counts.iter().skip(1) {
                        // Remove entry
                        if *mon == entry.monitor {
                            break 'pred !entry.workspace.valid();
                        }
                    }
                    // Add monitor to seen monitors
                    monitor_counts.push(entry.monitor.clone());
                    false
                };

                if erase {
                    removed.push(entry);
                } else {
                    kept.push_back(entry);
                }
            }
            *h = kept;
            removed
        });
        drop(removed);
    }

    /// The previous workspace of a workspace.
    pub fn previous_workspace(&self, ws: &WorkspaceSp) -> HistoryEntry {
        self.gc();

        self.history.with(|h| {
            let it = h.iter().position(|entry| entry.workspace == *ws);

            // If the workspace is found in history, the previous one is simply the next element down the timeline
            if let Some(i) = it
                && i + 1 < h.len()
            {
                return h[i + 1].clone();
            }

            // No prior history found
            HistoryEntry::default()
        })
    }

    /// The previous workspace of a workspace, restricted to a monitor.
    pub fn previous_workspace_monitor(
        &self,
        ws: &WorkspaceSp,
        restrict: &MonitorSp,
    ) -> HistoryEntry {
        if !restrict.valid() {
            return self.previous_workspace(ws);
        }

        self.gc();

        self.history.with(|h| {
            // Start looking from the element immediately following `ws` in the list
            let start = match h.iter().position(|entry| entry.workspace == *ws) {
                Some(i) => i + 1,
                None => 0,
            };

            // Scan down the timeline until we hit a workspace mapped to the restricted monitor
            for entry in h.iter().skip(start) {
                if entry.monitor == *restrict {
                    return entry.clone();
                }
            }

            // Entry not found
            HistoryEntry::default()
        })
    }

    /// Handles the a workspace whose identity changed.
    pub fn workspace_identity_changed(&self, workspace: &WorkspaceSp) {
        if !workspace.valid() {
            return;
        }

        let target = target_of(workspace);
        self.history.with_mut(|h| {
            for entry in h.iter_mut() {
                if entry.workspace != *workspace {
                    continue;
                }

                entry.target = target.clone();
            }
        });
    }

    /// The history, most recent first (HyperWM: for the embedded shell's
    /// snapshot and tests).
    pub fn history(&self) -> Vec<HistoryEntry> {
        self.history.with(|h| h.iter().cloned().collect())
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static TRACKER: ManuallyDrop<Sp<WorkspaceHistoryTracker>> = ManuallyDrop::new(make_shared_cyclic(WorkspaceHistoryTracker::new));
}

/// The workspace history tracker.
pub fn workspace_tracker() -> Sp<WorkspaceHistoryTracker> {
    TRACKER.with(|t| Sp::clone(t))
}
