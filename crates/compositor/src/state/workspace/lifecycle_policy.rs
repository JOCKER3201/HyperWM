// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The policy's members are `Mut` and its methods take `&self`: the context's callbacks may call back into the policy (a workspace destroyed during a move).
// Slice parameters replace spans and views; monitor addresses are `&str`.

use std::collections::HashMap;

use hyperwm_utils::memory::{Mut, Object};

use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceType};

/// The identity of a workspace: its id and address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceIdentity {
    pub id: WorkspaceId,
    pub address: String,
    pub type_: WorkspaceType,
}

impl WorkspaceIdentity {
    /// Creates an identity with the default type.
    pub fn new(id: WorkspaceId, address: String) -> WorkspaceIdentity {
        WorkspaceIdentity {
            id,
            address,
            type_: WorkspaceType::Normal,
        }
    }
}

/// A snapshot of a monitor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorSnapshot {
    pub address: String,
    pub active_workspace: Option<WorkspaceIdentity>,
    pub fallback: bool,
}

/// A snapshot of a workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceSnapshot {
    pub identity: WorkspaceIdentity,
    pub monitor_address: Option<String>,
}

/// A candidate for the default workspace of a monitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultWorkspaceCandidate {
    pub identity: WorkspaceIdentity,
    pub bound_monitor_address: Option<String>,
}

/// The policy context.
pub trait IPolicyContext {
    // Mutation callbacks are synchronous: later snapshot reads must observe their effects.
    fn monitors(&self) -> Vec<MonitorSnapshot>;
    fn workspaces(&self) -> Vec<WorkspaceSnapshot>;
    fn configured_default_workspace(&self, monitor_address: &str) -> Option<WorkspaceIdentity>;
    fn default_workspace_candidates(&self, monitor_address: &str)
    -> Vec<DefaultWorkspaceCandidate>;
    fn create_workspace(&mut self, identity: &WorkspaceIdentity, monitor_address: &str);
    /// Moves a workspace to a monitor.
    fn move_workspace(
        &mut self,
        identity: &WorkspaceIdentity,
        monitor_address: &str,
        replace: bool,
    );
    fn activate_workspace(&mut self, identity: &WorkspaceIdentity, monitor_address: &str);
}

/// The monitor exists.
fn monitor_exists(monitors: &[MonitorSnapshot], address: &str) -> bool {
    monitors.iter().any(|monitor| monitor.address == address)
}

/// Finds the workspace.
fn find_workspace(
    workspaces: &[WorkspaceSnapshot],
    identity: &WorkspaceIdentity,
) -> Option<WorkspaceSnapshot> {
    workspaces.iter().find(|w| w.identity == *identity).cloned()
}

/// The lifecycle policy of the workspaces of a monitor.
#[derive(Default)]
pub struct MonitorLifecyclePolicy {
    remembered_active_workspaces: Mut<HashMap<String, WorkspaceIdentity>>,
    return_monitors: Mut<Vec<(WorkspaceIdentity, String)>>,
}

impl Object for MonitorLifecyclePolicy {}
hyperwm_utils::impl_castable!(MonitorLifecyclePolicy);

impl MonitorLifecyclePolicy {
    /// Selects the default workspace of a monitor from the configured default and the candidates.
    pub fn select_default_workspace(
        monitor_address: &str,
        configured_default: &Option<WorkspaceIdentity>,
        candidates: &[DefaultWorkspaceCandidate],
        workspaces: &[WorkspaceSnapshot],
    ) -> Option<WorkspaceIdentity> {
        if let Some(configured) = configured_default
            && !configured.address.is_empty()
        {
            return configured_default.clone();
        }

        for candidate in candidates {
            if candidate.identity.address.is_empty() {
                continue;
            }

            if let Some(bound) = &candidate.bound_monitor_address
                && bound != monitor_address
            {
                continue;
            }

            if find_workspace(workspaces, &candidate.identity).is_some() {
                continue;
            }

            return Some(candidate.identity.clone());
        }

        None
    }

    /// Handles a monitor that connected: the event monitor must be present
    /// in `context.monitors()`.
    pub fn monitor_connected(&self, monitor: &MonitorSnapshot, context: &mut dyn IPolicyContext) {
        if monitor.address.is_empty() {
            return;
        }

        let monitors = context.monitors();
        let real_count = monitors
            .iter()
            .filter(|candidate| !candidate.fallback)
            .count();
        let mut workspaces = context.workspaces();

        for workspace in &workspaces {
            let return_ = self
                .return_monitors
                .find(|entry| entry.0 == workspace.identity);
            let returning = return_.as_ref().is_some_and(|r| r.1 == monitor.address);
            let orphaned = workspace
                .monitor_address
                .as_ref()
                .is_none_or(|address| !monitor_exists(&monitors, address));
            let recovery = orphaned && (monitor.fallback || real_count == 1);

            if !returning && !recovery {
                continue;
            }

            if workspace.monitor_address.as_deref() != Some(monitor.address.as_str()) {
                context.move_workspace(&workspace.identity, &monitor.address, true);
            }

            if returning {
                self.return_monitors
                    .erase_if(|entry| entry.0 == workspace.identity && entry.1 == monitor.address);
            }
        }

        if let Some(remembered) = self.remembered_active_workspace(&monitor.address) {
            workspaces = context.workspaces();
            let active_workspace = find_workspace(&workspaces, &remembered);
            if let Some(active_workspace) = active_workspace {
                if active_workspace.monitor_address.as_deref() != Some(monitor.address.as_str()) {
                    context.move_workspace(&remembered, &monitor.address, true);
                }

                context.activate_workspace(&remembered, &monitor.address);
                return;
            }
        }

        let updated_monitors = context.monitors();
        let updated_monitor = updated_monitors
            .iter()
            .find(|m| m.address == monitor.address);
        if let Some(updated_monitor) = updated_monitor
            && updated_monitor.active_workspace.is_some()
        {
            return;
        }

        workspaces = context.workspaces();
        let default = Self::select_default_workspace(
            &monitor.address,
            &if monitor.fallback {
                None
            } else {
                context.configured_default_workspace(&monitor.address)
            },
            &context.default_workspace_candidates(&monitor.address),
            &workspaces,
        );
        let Some(default) = default else {
            return;
        };

        let workspace = find_workspace(&workspaces, &default);
        match workspace {
            None => context.create_workspace(&default, &monitor.address),
            Some(workspace)
                if workspace.monitor_address.as_deref() != Some(monitor.address.as_str()) =>
            {
                context.move_workspace(&default, &monitor.address, true)
            }
            Some(_) => {}
        }

        context.activate_workspace(&default, &monitor.address);
    }

    /// Handles a monitor that disconnected: the event monitor must be
    /// present in `context.monitors()`.
    pub fn monitor_disconnected(
        &self,
        monitor: &MonitorSnapshot,
        context: &mut dyn IPolicyContext,
    ) {
        if monitor.address.is_empty() {
            return;
        }

        if let Some(active) = &monitor.active_workspace
            && !active.address.is_empty()
        {
            self.remembered_active_workspaces
                .borrow_mut()
                .insert(monitor.address.clone(), active.clone());
        }

        let monitors = context.monitors();
        let backup = monitors
            .iter()
            .find(|candidate| candidate.address != monitor.address)
            .cloned();
        let workspaces = context.workspaces();

        for workspace in &workspaces {
            let on_disconnecting_monitor =
                workspace.monitor_address.as_deref() == Some(monitor.address.as_str());
            let orphaned = workspace
                .monitor_address
                .as_ref()
                .is_none_or(|address| !monitor_exists(&monitors, address));

            if !on_disconnecting_monitor && !orphaned {
                continue;
            }

            let return_ = self
                .return_monitors
                .any(|entry| entry.0 == workspace.identity);
            if on_disconnecting_monitor && !monitor.fallback && !return_ {
                self.return_monitors
                    .push((workspace.identity.clone(), monitor.address.clone()));
            }

            if let Some(backup) = &backup {
                context.move_workspace(&workspace.identity, &backup.address, false);
            }
        }
    }

    /// Handles the a destroyed workspace.
    pub fn workspace_destroyed(&self, identity: &WorkspaceIdentity) {
        self.return_monitors.erase_if(|entry| entry.0 == *identity);

        let removed: Vec<WorkspaceIdentity> = {
            let mut map = self.remembered_active_workspaces.borrow_mut();
            let keys: Vec<String> = map
                .iter()
                .filter(|e| e.1 == identity)
                .map(|e| e.0.clone())
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        drop(removed);
    }

    /// Handles the a workspace whose identity changed.
    pub fn workspace_identity_changed(
        &self,
        old_identity: &WorkspaceIdentity,
        new_identity: &WorkspaceIdentity,
    ) {
        if old_identity == new_identity {
            return;
        }

        let return_ = self
            .return_monitors
            .position(|entry| entry.0 == *old_identity);
        if let Some(index) = return_ {
            self.return_monitors.borrow_mut()[index].0 = new_identity.clone();
        }

        for workspace in self.remembered_active_workspaces.borrow_mut().values_mut() {
            if workspace == old_identity {
                *workspace = new_identity.clone();
            }
        }
    }

    /// Clears it.
    pub fn clear(&self) {
        let remembered = std::mem::take(&mut *self.remembered_active_workspaces.borrow_mut());
        drop(remembered);
        self.return_monitors.clear();
    }

    /// The workspace that was active on a monitor before it went away.
    pub fn remembered_active_workspace(&self, monitor_address: &str) -> Option<WorkspaceIdentity> {
        self.remembered_active_workspaces
            .borrow()
            .get(monitor_address)
            .cloned()
    }

    /// The address of the monitor a workspace returns to.
    pub fn return_monitor_address(&self, identity: &WorkspaceIdentity) -> Option<String> {
        self.return_monitors
            .find(|entry| entry.0 == *identity)
            .map(|entry| entry.1)
    }
}
