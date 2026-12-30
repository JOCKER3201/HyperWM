// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The lifecycle policy is a thread-local `Sp` created on first use (docs/CONVENTIONS.md section 5).

use std::cell::RefCell;

use hyperwm_utils::memory::{Sp, make_shared};

use crate::animation::workspace_animation_controller::{AnimationType, start_animation};
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use crate::log;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::lifecycle_policy::{
    DefaultWorkspaceCandidate, IPolicyContext, MonitorLifecyclePolicy, MonitorSnapshot,
    WorkspaceIdentity, WorkspaceSnapshot,
};
use crate::state::workspace::placement_controller::placement_controller;
use crate::state::workspace::resolver::resolver;
use crate::state::workspace::state::state;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::state::workspace::target::Target;
use crate::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceIdContainer, WorkspaceNumberedId, WorkspaceType,
};

thread_local! {
    static LIFECYCLE_POLICY: RefCell<Sp<MonitorLifecyclePolicy>> = const { RefCell::new(Sp::null()) };
}

/// The lifecycle policy of the monitors.
fn lifecycle_policy() -> Sp<MonitorLifecyclePolicy> {
    LIFECYCLE_POLICY.with(|p| {
        let existing = p.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let policy = make_shared(MonitorLifecyclePolicy::default());
        *p.borrow_mut() = policy.clone();
        policy
    })
}

/// The workspace identity.
fn workspace_identity(workspace: &WorkspaceSp) -> WorkspaceIdentity {
    WorkspaceIdentity {
        id: workspace.id(),
        address: workspace.addressable_name(),
        type_: workspace.type_(),
    }
}

/// The finish lifecycle transition.
fn finish_lifecycle_transition(workspace: &WorkspaceSp) {
    start_animation(workspace, AnimationType::In, true, true, None);
}

/// The monitor snapshot.
fn monitor_snapshot(monitor: &MonitorSp) -> MonitorSnapshot {
    let active = monitor.active_workspace.get();
    MonitorSnapshot {
        address: monitor.name.get(),
        active_workspace: if active.valid() {
            Some(workspace_identity(&active))
        } else {
            None
        },
        fallback: monitor.is_unsafe_fallback.get(),
    }
}

/// The context the policy runs in.
struct PolicyContext {
    event_monitor: MonitorSp,
    /// Holds the workspaces alive through the transition.
    _transition_workspaces: Vec<WorkspaceSp>,
    /// Holds the created workspace alive through the transition.
    _created_workspace: WorkspaceSp,
}

impl PolicyContext {
    fn new(event_monitor: MonitorSp) -> PolicyContext {
        PolicyContext {
            event_monitor,
            _transition_workspaces: state().workspaces_copy(),
            _created_workspace: Sp::null(),
        }
    }

    fn find_monitor(&self, address: &str) -> MonitorSp {
        if self.event_monitor.valid() && self.event_monitor.name.get() == address {
            return self.event_monitor.clone();
        }

        monitor_state()
            .monitors()
            .into_iter()
            .find(|m| m.name.get() == address)
            .unwrap_or_default()
    }

    fn find_workspace(identity: &WorkspaceIdentity) -> WorkspaceSp {
        state()
            .query()
            .identity(identity.id, &identity.address, identity.type_)
            .run()
    }
}

impl IPolicyContext for PolicyContext {
    fn monitors(&self) -> Vec<MonitorSnapshot> {
        let mut snapshots = Vec::with_capacity(monitor_state().monitors().len() + 1);

        for monitor in monitor_state().monitors() {
            snapshots.push(monitor_snapshot(&monitor));
        }

        if self.event_monitor.valid() {
            let name = self.event_monitor.name.get();
            if !snapshots.iter().any(|candidate| candidate.address == name) {
                snapshots.push(monitor_snapshot(&self.event_monitor));
            }
        }

        snapshots
    }

    fn workspaces(&self) -> Vec<WorkspaceSnapshot> {
        let mut snapshots = Vec::new();

        for workspace in state().workspaces() {
            if !workspace.valid() {
                continue;
            }

            let monitor = workspace.pin().monitor.get().lock();
            snapshots.push(WorkspaceSnapshot {
                identity: workspace_identity(&workspace.lock()),
                monitor_address: if monitor.valid() {
                    Some(monitor.name.get())
                } else {
                    None
                },
            });
        }

        snapshots
    }

    fn configured_default_workspace(&self, monitor_address: &str) -> Option<WorkspaceIdentity> {
        let monitor = self.find_monitor(monitor_address);
        if !monitor.valid() {
            return None;
        }

        let configured = workspace_rule_mgr()
            .pin()
            .get_default_workspace_for(&*monitor);
        if configured.is_empty() {
            return None;
        }

        let target = resolver().get_workspace_target_from_string(&configured, Some(monitor));
        if !target.valid() || target.type_ == WorkspaceType::Special {
            log!(
                Debug,
                "Invalid workspace= directive name in monitor parsing, workspace name \"{}\" is invalid.",
                configured
            );
            return None;
        }

        let workspace = state().find(&target);
        if workspace.valid() {
            return Some(workspace_identity(&workspace));
        }

        Some(WorkspaceIdentity {
            id: target.id.expect("a valid target has an id"),
            address: target.address,
            type_: target.type_,
        })
    }

    fn default_workspace_candidates(
        &self,
        monitor_address: &str,
    ) -> Vec<DefaultWorkspaceCandidate> {
        let monitor = self.find_monitor(monitor_address);
        if !monitor.valid() {
            return Vec::new();
        }

        let mut id: WorkspaceIdContainer = 1;
        while id < WorkspaceIdContainer::MAX {
            let address = id.to_string();
            let identity = WorkspaceIdentity::new(
                WorkspaceId::Numbered(WorkspaceNumberedId::new(id)),
                address.clone(),
            );
            if Self::find_workspace(&identity).valid() {
                id += 1;
                continue;
            }

            let bound = workspace_rule_mgr()
                .pin()
                .get_bound_monitor_string_for_ws(&address);
            if !bound.is_empty() && !monitor.matches_static_selector(&bound) {
                id += 1;
                continue;
            }

            return vec![DefaultWorkspaceCandidate {
                identity,
                bound_monitor_address: if bound.is_empty() {
                    None
                } else {
                    Some(monitor.name.get())
                },
            }];
        }

        Vec::new()
    }

    fn create_workspace(&mut self, identity: &WorkspaceIdentity, monitor_address: &str) {
        let monitor = self.find_monitor(monitor_address);
        if !monitor.valid() || Self::find_workspace(identity).valid() {
            return;
        }

        let target = Target {
            id: Some(identity.id),
            address: identity.address.clone(),
            display_name: identity.address.clone(),
            type_: identity.type_,
        };
        if !target.valid() || target.type_ == WorkspaceType::Special {
            log!(
                Err,
                "Failed to create lifecycle workspace {} on monitor {}",
                identity.address,
                monitor_address
            );
            return;
        }

        let ws = state().create(&target, monitor, true);
        if ws.valid() {
            self._created_workspace = ws.clone();
            ws.ready();
            finish_lifecycle_transition(&ws);
        }
    }

    fn move_workspace(
        &mut self,
        identity: &WorkspaceIdentity,
        monitor_address: &str,
        replace: bool,
    ) {
        let workspace = Self::find_workspace(identity);
        placement_controller().move_workspace_to_monitor(
            &workspace,
            &self.find_monitor(monitor_address),
            true,
            false,
            replace,
        );
        finish_lifecycle_transition(&workspace);
    }

    fn activate_workspace(&mut self, identity: &WorkspaceIdentity, monitor_address: &str) {
        let monitor = self.find_monitor(monitor_address);
        let workspace = Self::find_workspace(identity);
        if !monitor.valid() || !workspace.valid() {
            return;
        }

        monitor.change_workspace(workspace.clone(), true, false, false);
        workspace.set_visible(true);
        finish_lifecycle_transition(&workspace);
    }
}

/// Handles the a monitor that connected.
pub fn monitor_connected(monitor: MonitorSp) {
    if !monitor.valid() {
        return;
    }

    let mut context = PolicyContext::new(monitor.clone());
    lifecycle_policy().monitor_connected(&monitor_snapshot(&monitor), &mut context);
}

/// Handles the a monitor that disconnected.
pub fn monitor_disconnected(monitor: MonitorSp) {
    if !monitor.valid() {
        return;
    }

    let mut context = PolicyContext::new(monitor.clone());
    lifecycle_policy().monitor_disconnected(&monitor_snapshot(&monitor), &mut context);
}

/// Handles the a destroyed workspace.
pub fn workspace_destroyed(identity: &WorkspaceIdentity) {
    lifecycle_policy().workspace_destroyed(identity);
}

/// Handles the a workspace whose identity changed.
pub fn workspace_identity_changed(
    old_identity: &WorkspaceIdentity,
    new_identity: &WorkspaceIdentity,
) {
    lifecycle_policy().workspace_identity_changed(old_identity, new_identity);
}

/// Clears the lifecycle policy.
pub fn clear_lifecycle_policy() {
    lifecycle_policy().clear();
}
