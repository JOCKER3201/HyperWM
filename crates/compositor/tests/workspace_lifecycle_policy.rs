// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

// The fixture is filled field by field after construction.
#![allow(clippy::field_reassign_with_default)]

use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_compositor::state::workspace::lifecycle_policy::{
    DefaultWorkspaceCandidate, IPolicyContext, MonitorLifecyclePolicy, MonitorSnapshot,
    WorkspaceIdentity, WorkspaceSnapshot,
};
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};

/// The kind of a recorded action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionType {
    Create,
    Move,
    Activate,
}

/// An action the policy asked the context to perform.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RecordedAction {
    type_: ActionType,
    workspace: String,
    monitor: String,
}

fn action(type_: ActionType, workspace: &str, monitor: &str) -> RecordedAction {
    RecordedAction {
        type_,
        workspace: workspace.to_string(),
        monitor: monitor.to_string(),
    }
}

/// A fake policy context that records the actions.
#[derive(Default)]
struct FakePolicyContext {
    monitors: Vec<MonitorSnapshot>,
    workspaces: Vec<WorkspaceSnapshot>,
    configured_defaults: HashMap<String, WorkspaceIdentity>,
    default_candidates: HashMap<String, Vec<DefaultWorkspaceCandidate>>,
    actions: Vec<RecordedAction>,
    on_move: Option<Box<dyn Fn()>>,
}

impl IPolicyContext for FakePolicyContext {
    fn monitors(&self) -> Vec<MonitorSnapshot> {
        self.monitors.clone()
    }

    fn workspaces(&self) -> Vec<WorkspaceSnapshot> {
        self.workspaces.clone()
    }

    fn configured_default_workspace(&self, monitor_address: &str) -> Option<WorkspaceIdentity> {
        self.configured_defaults.get(monitor_address).cloned()
    }

    fn default_workspace_candidates(
        &self,
        monitor_address: &str,
    ) -> Vec<DefaultWorkspaceCandidate> {
        self.default_candidates
            .get(monitor_address)
            .cloned()
            .unwrap_or_default()
    }

    fn create_workspace(&mut self, identity: &WorkspaceIdentity, monitor_address: &str) {
        self.actions.push(action(
            ActionType::Create,
            &identity.address,
            monitor_address,
        ));
        self.workspaces.push(WorkspaceSnapshot {
            identity: identity.clone(),
            monitor_address: Some(monitor_address.to_string()),
        });
    }

    fn move_workspace(
        &mut self,
        identity: &WorkspaceIdentity,
        monitor_address: &str,
        replace: bool,
    ) {
        self.actions.push(action(
            ActionType::Move,
            &identity.address,
            &format!("{monitor_address} {replace}"),
        ));

        let workspace = self.workspaces.iter_mut().find(|w| w.identity == *identity);
        let workspace = workspace.expect("ASSERT_NE(WORKSPACE, m_workspaces.end())");
        workspace.monitor_address = Some(monitor_address.to_string());

        if let Some(on_move) = &self.on_move {
            on_move();
        }
    }

    fn activate_workspace(&mut self, identity: &WorkspaceIdentity, monitor_address: &str) {
        self.actions.push(action(
            ActionType::Activate,
            &identity.address,
            monitor_address,
        ));

        let monitor = self
            .monitors
            .iter_mut()
            .find(|m| m.address == monitor_address);
        let monitor = monitor.expect("ASSERT_NE(MONITOR, m_monitors.end())");
        monitor.active_workspace = Some(identity.clone());
    }
}

impl FakePolicyContext {
    fn remove_monitor(&mut self, address: &str) {
        self.monitors.retain(|monitor| monitor.address != address);
    }

    fn remove_workspace(&mut self, identity: &WorkspaceIdentity) {
        self.workspaces
            .retain(|workspace| workspace.identity != *identity);
    }

    fn workspace(&self, identity: &WorkspaceIdentity) -> &WorkspaceSnapshot {
        self.workspaces
            .iter()
            .find(|w| w.identity == *identity)
            .expect("EXPECT_NE(WORKSPACE, m_workspaces.end())")
    }
}

fn identity(address: &str) -> WorkspaceIdentity {
    identity_typed(
        address,
        WorkspaceId::Special(WorkspaceSpecialId),
        WorkspaceType::Normal,
    )
}

fn identity_typed(address: &str, id: WorkspaceId, type_: WorkspaceType) -> WorkspaceIdentity {
    WorkspaceIdentity {
        id,
        address: address.to_string(),
        type_,
    }
}

fn monitor(address: &str, active: Option<&str>, fallback: bool) -> MonitorSnapshot {
    MonitorSnapshot {
        address: address.to_string(),
        active_workspace: active.map(identity),
        fallback,
    }
}

fn workspace(address: &str, monitor_address: Option<&str>) -> WorkspaceSnapshot {
    WorkspaceSnapshot {
        identity: identity(address),
        monitor_address: monitor_address.map(str::to_string),
    }
}

fn candidate(address: &str, monitor_address: Option<&str>) -> DefaultWorkspaceCandidate {
    DefaultWorkspaceCandidate {
        identity: identity(address),
        bound_monitor_address: monitor_address.map(str::to_string),
    }
}

#[test]
fn workspace_lifecycle_policy_selects_first_unused_candidate_bound_to_connecting_monitor() {
    let workspaces = vec![workspace("workspace:occupied", Some("monitor:left"))];
    let candidates = vec![
        candidate("workspace:occupied", None),
        candidate("workspace:other", Some("monitor:right")),
        candidate("workspace:left", Some("monitor:left")),
    ];

    assert_eq!(
        MonitorLifecyclePolicy::select_default_workspace(
            "monitor:left",
            &None,
            &candidates,
            &workspaces
        ),
        Some(identity("workspace:left"))
    );
}

#[test]
fn workspace_lifecycle_policy_configured_default_moves_existing_workspace_and_activates_it() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![
        monitor("monitor:left", Some("workspace:left"), false),
        monitor("monitor:right", None, false),
    ];
    context.workspaces = vec![
        workspace("workspace:left", Some("monitor:left")),
        workspace("development", Some("monitor:left")),
    ];
    context
        .configured_defaults
        .insert("monitor:right".to_string(), identity("development"));

    let event = context.monitors[1].clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context.actions,
        vec![
            action(ActionType::Move, "development", "monitor:right true"),
            action(ActionType::Activate, "development", "monitor:right"),
        ]
    );
}

#[test]
fn workspace_lifecycle_policy_generated_default_is_created_and_activated() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![monitor("monitor:left", None, false)];
    context.default_candidates.insert(
        "monitor:left".to_string(),
        vec![candidate("workspace:first", None)],
    );

    let event = context.monitors[0].clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context.actions,
        vec![
            action(ActionType::Create, "workspace:first", "monitor:left"),
            action(ActionType::Activate, "workspace:first", "monitor:left"),
        ]
    );
}

#[test]
fn workspace_lifecycle_policy_disconnect_remembers_active_address_and_reconnect_restores_it() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![
        monitor("monitor:left", Some("workspace:left"), false),
        monitor("monitor:right", Some("workspace:right"), false),
    ];
    context.workspaces = vec![
        workspace("workspace:left", Some("monitor:left")),
        workspace("workspace:right", Some("monitor:right")),
    ];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);

    assert_eq!(
        policy.remembered_active_workspace("monitor:left"),
        Some(identity("workspace:left"))
    );
    assert_eq!(
        policy
            .return_monitor_address(&identity("workspace:left"))
            .as_deref(),
        Some("monitor:left")
    );
    assert_eq!(
        context
            .workspace(&identity("workspace:left"))
            .monitor_address
            .as_deref(),
        Some("monitor:right")
    );

    context.remove_monitor("monitor:left");
    context.monitors.push(monitor("monitor:left", None, false));
    context.actions.clear();
    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context
            .workspace(&identity("workspace:left"))
            .monitor_address
            .as_deref(),
        Some("monitor:left")
    );
    assert!(
        policy
            .return_monitor_address(&identity("workspace:left"))
            .is_none()
    );
    assert_eq!(
        context.actions,
        vec![
            action(ActionType::Move, "workspace:left", "monitor:left true"),
            action(ActionType::Activate, "workspace:left", "monitor:left"),
        ]
    );
}

#[test]
fn workspace_lifecycle_policy_reconnect_tolerates_workspace_destruction_during_move() {
    let policy = Rc::new(MonitorLifecyclePolicy::default());
    let mut context = FakePolicyContext::default();
    let workspace_ = identity("workspace:left");
    context.monitors = vec![
        monitor("monitor:left", Some("workspace:left"), false),
        monitor("monitor:right", Some("workspace:right"), false),
    ];
    context.workspaces = vec![
        workspace("workspace:left", Some("monitor:left")),
        workspace("workspace:right", Some("monitor:right")),
    ];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    context.remove_monitor("monitor:left");
    context.monitors.push(monitor("monitor:left", None, false));
    context.actions.clear();
    let destroyed = workspace_.clone();
    let p = policy.clone();
    context.on_move = Some(Box::new(move || p.workspace_destroyed(&destroyed)));

    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert!(policy.return_monitor_address(&workspace_).is_none());
    assert!(policy.remembered_active_workspace("monitor:left").is_none());
    assert_eq!(
        context.actions,
        vec![action(
            ActionType::Move,
            "workspace:left",
            "monitor:left true"
        )]
    );
}

#[test]
fn workspace_lifecycle_policy_fallback_recovery_preserves_real_monitor_provenance() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![monitor("monitor:real", Some("name:active"), false)];
    context.workspaces = vec![workspace("name:active", Some("monitor:real"))];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    context.remove_monitor("monitor:real");
    context
        .monitors
        .push(monitor("monitor:fallback", None, true));
    context
        .configured_defaults
        .insert("monitor:fallback".to_string(), identity("name:active"));
    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context
            .workspace(&identity("name:active"))
            .monitor_address
            .as_deref(),
        Some("monitor:fallback")
    );
    assert_eq!(
        policy
            .return_monitor_address(&identity("name:active"))
            .as_deref(),
        Some("monitor:real")
    );

    context.monitors.push(monitor("monitor:real", None, false));
    context.actions.clear();
    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context
            .workspace(&identity("name:active"))
            .monitor_address
            .as_deref(),
        Some("monitor:real")
    );
    assert!(
        policy
            .return_monitor_address(&identity("name:active"))
            .is_none()
    );
    assert_eq!(
        context.actions,
        vec![
            action(ActionType::Move, "name:active", "monitor:real true"),
            action(ActionType::Activate, "name:active", "monitor:real"),
        ]
    );
}

#[test]
fn workspace_lifecycle_policy_cascaded_disconnects_return_each_workspace_to_its_first_owner() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![
        monitor("monitor:left", Some("workspace:left-active"), false),
        monitor("monitor:right", Some("workspace:right-active"), false),
    ];
    context.workspaces = vec![
        workspace("workspace:left-active", Some("monitor:left")),
        workspace("workspace:left-extra", Some("monitor:left")),
        workspace("workspace:right-active", Some("monitor:right")),
    ];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    context.remove_monitor("monitor:left");
    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);

    assert_eq!(
        policy
            .return_monitor_address(&identity("workspace:left-active"))
            .as_deref(),
        Some("monitor:left")
    );
    assert_eq!(
        policy
            .return_monitor_address(&identity("workspace:left-extra"))
            .as_deref(),
        Some("monitor:left")
    );
    assert_eq!(
        policy
            .return_monitor_address(&identity("workspace:right-active"))
            .as_deref(),
        Some("monitor:right")
    );

    context.remove_monitor("monitor:right");
    context
        .monitors
        .push(monitor("monitor:fallback", None, true));
    context.default_candidates.insert(
        "monitor:fallback".to_string(),
        vec![candidate("workspace:fallback-default", None)],
    );
    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context
            .workspace(&identity("workspace:left-active"))
            .monitor_address
            .as_deref(),
        Some("monitor:fallback")
    );
    assert_eq!(
        context
            .workspace(&identity("workspace:left-extra"))
            .monitor_address
            .as_deref(),
        Some("monitor:fallback")
    );
    assert_eq!(
        context
            .workspace(&identity("workspace:right-active"))
            .monitor_address
            .as_deref(),
        Some("monitor:fallback")
    );
    assert_eq!(
        policy
            .return_monitor_address(&identity("workspace:left-active"))
            .as_deref(),
        Some("monitor:left")
    );
    assert_eq!(
        policy
            .return_monitor_address(&identity("workspace:right-active"))
            .as_deref(),
        Some("monitor:right")
    );

    context.monitors.push(monitor("monitor:right", None, false));
    context.default_candidates.insert(
        "monitor:right".to_string(),
        vec![candidate("workspace:right-default", None)],
    );
    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context
            .workspace(&identity("workspace:right-active"))
            .monitor_address
            .as_deref(),
        Some("monitor:right")
    );
    assert_eq!(
        context
            .workspace(&identity("workspace:left-active"))
            .monitor_address
            .as_deref(),
        Some("monitor:fallback")
    );
    assert!(
        policy
            .return_monitor_address(&identity("workspace:right-active"))
            .is_none()
    );

    context.monitors.push(monitor("monitor:left", None, false));
    context.default_candidates.insert(
        "monitor:left".to_string(),
        vec![candidate("workspace:left-default", None)],
    );
    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context
            .workspace(&identity("workspace:left-active"))
            .monitor_address
            .as_deref(),
        Some("monitor:left")
    );
    assert_eq!(
        context
            .workspace(&identity("workspace:left-extra"))
            .monitor_address
            .as_deref(),
        Some("monitor:left")
    );
    assert!(
        policy
            .return_monitor_address(&identity("workspace:left-active"))
            .is_none()
    );
    assert!(
        policy
            .return_monitor_address(&identity("workspace:left-extra"))
            .is_none()
    );
    assert_eq!(
        context.monitors.last().unwrap().active_workspace,
        Some(identity("workspace:left-active"))
    );

    let fallback = context.monitors[0].clone();
    policy.monitor_disconnected(&fallback, &mut context);
    assert!(
        policy
            .return_monitor_address(&identity("workspace:fallback-default"))
            .is_none()
    );
}

#[test]
fn workspace_lifecycle_policy_destroyed_workspace_forgets_provenance_and_remembered_activity() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![monitor("monitor:left", Some("workspace:left"), false)];
    context.workspaces = vec![workspace("workspace:left", Some("monitor:left"))];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    policy.workspace_destroyed(&identity("workspace:left"));

    assert!(
        policy
            .return_monitor_address(&identity("workspace:left"))
            .is_none()
    );
    assert!(policy.remembered_active_workspace("monitor:left").is_none());

    context.remove_workspace(&identity("workspace:left"));
    context.remove_monitor("monitor:left");
    context.monitors.push(monitor("monitor:left", None, false));
    context.default_candidates.insert(
        "monitor:left".to_string(),
        vec![candidate("workspace:default", None)],
    );
    context.actions.clear();
    let event = context.monitors.last().unwrap().clone();
    policy.monitor_connected(&event, &mut context);

    assert_eq!(
        context.actions,
        vec![
            action(ActionType::Create, "workspace:default", "monitor:left"),
            action(ActionType::Activate, "workspace:default", "monitor:left"),
        ]
    );
}

#[test]
fn workspace_lifecycle_policy_identity_change_migrates_provenance_and_remembered_activity() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![
        monitor("monitor:left", Some("1"), false),
        monitor("monitor:right", None, false),
    ];
    context.workspaces = vec![workspace("1", Some("monitor:left"))];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    policy.workspace_identity_changed(&identity("1"), &identity("2"));

    assert!(policy.return_monitor_address(&identity("1")).is_none());
    assert_eq!(
        policy.return_monitor_address(&identity("2")).as_deref(),
        Some("monitor:left")
    );
    assert_eq!(
        policy.remembered_active_workspace("monitor:left"),
        Some(identity("2"))
    );
}

#[test]
fn workspace_lifecycle_policy_provenance_distinguishes_typed_identity_collisions() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    let named = identity("1");
    let numbered = identity_typed(
        "1",
        WorkspaceId::Numbered(WorkspaceNumberedId::new(1)),
        WorkspaceType::Normal,
    );

    context.monitors = vec![
        monitor("monitor:left", Some("1"), false),
        monitor("monitor:right", None, false),
    ];
    context.workspaces = vec![
        WorkspaceSnapshot {
            identity: named.clone(),
            monitor_address: Some("monitor:left".to_string()),
        },
        WorkspaceSnapshot {
            identity: numbered.clone(),
            monitor_address: Some("monitor:left".to_string()),
        },
    ];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    policy.workspace_destroyed(&named);

    assert!(policy.return_monitor_address(&named).is_none());
    assert_eq!(
        policy.return_monitor_address(&numbered).as_deref(),
        Some("monitor:left")
    );
}

#[test]
fn workspace_lifecycle_policy_provenance_distinguishes_named_and_special_address_collisions() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    let named = identity("special:term");
    let special = identity_typed(
        "special:term",
        WorkspaceId::Special(WorkspaceSpecialId),
        WorkspaceType::Special,
    );

    context.monitors = vec![
        monitor("monitor:left", Some("special:term"), false),
        monitor("monitor:right", None, false),
    ];
    context.workspaces = vec![
        WorkspaceSnapshot {
            identity: named.clone(),
            monitor_address: Some("monitor:left".to_string()),
        },
        WorkspaceSnapshot {
            identity: special.clone(),
            monitor_address: Some("monitor:left".to_string()),
        },
    ];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    policy.workspace_destroyed(&named);

    assert!(policy.return_monitor_address(&named).is_none());
    assert_eq!(
        policy.return_monitor_address(&special).as_deref(),
        Some("monitor:left")
    );
}

// Further tests (expected values from the lifecycle policy's rules).

#[test]
fn workspace_lifecycle_policy_empty_monitor_address_is_ignored() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![monitor("", Some("1"), false)];
    context.workspaces = vec![workspace("1", Some(""))];
    context
        .default_candidates
        .insert(String::new(), vec![candidate("workspace:first", None)]);

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    policy.monitor_connected(&event, &mut context);

    assert!(context.actions.is_empty());
    assert!(policy.remembered_active_workspace("").is_none());
}

#[test]
fn workspace_lifecycle_policy_connected_monitor_with_an_active_workspace_keeps_it() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![monitor("monitor:left", Some("1"), false)];
    context.workspaces = vec![workspace("1", Some("monitor:left"))];
    context
        .default_candidates
        .insert("monitor:left".to_string(), vec![candidate("2", None)]);

    let event = context.monitors[0].clone();
    policy.monitor_connected(&event, &mut context);

    assert!(context.actions.is_empty());
}

#[test]
fn workspace_lifecycle_policy_select_default_prefers_a_configured_address() {
    let configured = Some(identity("configured"));
    let empty_configured = Some(identity(""));
    let candidates = vec![candidate("", None), candidate("free", None)];

    assert_eq!(
        MonitorLifecyclePolicy::select_default_workspace(
            "monitor:left",
            &configured,
            &candidates,
            &[]
        ),
        configured
    );
    assert_eq!(
        MonitorLifecyclePolicy::select_default_workspace(
            "monitor:left",
            &empty_configured,
            &candidates,
            &[]
        ),
        Some(identity("free"))
    );
    assert_eq!(
        MonitorLifecyclePolicy::select_default_workspace("monitor:left", &None, &[], &[]),
        None
    );
}

#[test]
fn workspace_lifecycle_policy_clear_forgets_everything() {
    let policy = MonitorLifecyclePolicy::default();
    let mut context = FakePolicyContext::default();
    context.monitors = vec![
        monitor("monitor:left", Some("1"), false),
        monitor("monitor:right", None, false),
    ];
    context.workspaces = vec![workspace("1", Some("monitor:left"))];

    let event = context.monitors[0].clone();
    policy.monitor_disconnected(&event, &mut context);
    assert!(policy.remembered_active_workspace("monitor:left").is_some());

    policy.clear();

    assert!(policy.remembered_active_workspace("monitor:left").is_none());
    assert!(policy.return_monitor_address(&identity("1")).is_none());
}
