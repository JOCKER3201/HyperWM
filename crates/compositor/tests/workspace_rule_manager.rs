// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::WorkspaceRuleManager;
use hyperwm_compositor::output::i_monitor_addressable::IMonitorAddressable;
use hyperwm_compositor::output::i_monitor_identifiable::IMonitorIdentifiable;
use hyperwm_compositor::shared_defs::MonitorId;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};
use hyperwm_utils::memory::Object;

#[derive(Default)]
struct WorkspaceRuleTestMonitor {
    name: String,
    description: String,
    short_description: String,
}

impl Object for WorkspaceRuleTestMonitor {}
hyperwm_utils::impl_castable!(WorkspaceRuleTestMonitor: dyn IMonitorAddressable);

impl IMonitorAddressable for WorkspaceRuleTestMonitor {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn description(&self) -> String {
        self.description.clone()
    }

    fn short_description(&self) -> String {
        self.short_description.clone()
    }

    fn matches_static_selector(&self, selector: &str) -> bool {
        if let Some(desc) = selector.strip_prefix("desc:") {
            let description = hyperwm_utils::string::trim(desc);
            return self.description.starts_with(description)
                || self.short_description.starts_with(description);
        }

        selector == self.name
    }
}

impl IMonitorIdentifiable for WorkspaceRuleTestMonitor {
    fn id(&self) -> MonitorId {
        0
    }
}

fn default_workspace_rule(workspace: &str, monitor: &str) -> WorkspaceRule {
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = workspace.into();
    rule.monitor = monitor.into();
    rule.is_default = Some(true);
    rule
}

fn bound_workspace_rule(workspace: &str, monitor: &str) -> WorkspaceRule {
    let mut rule = WorkspaceRule::default();
    rule.workspace_string = workspace.into();
    rule.monitor = monitor.into();
    rule
}

#[test]
fn workspace_rule_manager_default_workspace_matches_monitor_name() {
    let manager = WorkspaceRuleManager::new();
    manager.add(default_workspace_rule("4", "DP-1"));

    let monitor = WorkspaceRuleTestMonitor {
        name: "DP-1".into(),
        ..Default::default()
    };

    assert_eq!(manager.get_default_workspace_for(&monitor), "4");
}

#[test]
fn workspace_rule_manager_default_workspace_matches_monitor_description() {
    let manager = WorkspaceRuleManager::new();
    manager.add(default_workspace_rule("4", "desc:Microstep MPG321UX OLED"));

    let monitor = WorkspaceRuleTestMonitor {
        name: "DP-3".into(),
        description: "Microstep MPG321UX OLED 0x01010101".into(),
        ..Default::default()
    };

    assert_eq!(manager.get_default_workspace_for(&monitor), "4");
}

#[test]
fn workspace_rule_manager_default_workspace_matches_monitor_short_description() {
    let manager = WorkspaceRuleManager::new();
    manager.add(default_workspace_rule(
        "5",
        "desc:ASUSTek COMPUTER INC PA24ACRV",
    ));

    let monitor = WorkspaceRuleTestMonitor {
        name: "DP-2".into(),
        short_description: "ASUSTek COMPUTER INC PA24ACRV S5LMYX000514".into(),
        ..Default::default()
    };

    assert_eq!(manager.get_default_workspace_for(&monitor), "5");
}

#[test]
fn workspace_rule_manager_default_workspace_skips_non_matching_monitor() {
    let manager = WorkspaceRuleManager::new();
    manager.add(default_workspace_rule("4", "desc:Microstep MPG321UX OLED"));

    let monitor = WorkspaceRuleTestMonitor {
        name: "DP-1".into(),
        description: "ASUSTek COMPUTER INC PA24ACRV S1LMYX001494".into(),
        ..Default::default()
    };

    assert_eq!(manager.get_default_workspace_for(&monitor), "");
}

#[test]
fn workspace_rule_manager_disabled_default_workspace_is_skipped() {
    let manager = WorkspaceRuleManager::new();
    let rule = manager.add(default_workspace_rule("4", "DP-1"));
    rule.borrow_mut().set_enabled(false);

    let monitor = WorkspaceRuleTestMonitor {
        name: "DP-1".into(),
        ..Default::default()
    };

    assert_eq!(manager.get_default_workspace_for(&monitor), "");
}

#[test]
fn workspace_rule_manager_replace_or_add_keeps_existing_shared_rule() {
    let mut first = default_workspace_rule("4", "DP-1");
    first.is_persistent = Some(true);

    let mut second = default_workspace_rule("4", "DP-2");
    second.is_persistent = Some(false);

    let manager = WorkspaceRuleManager::new();
    let first_ptr = manager.replace_or_add(first);
    let second_ptr = manager.replace_or_add(second);

    assert!(first_ptr == second_ptr);
    assert_eq!(first_ptr.borrow().monitor, "DP-2");
    assert!(!first_ptr.borrow().is_persistent.unwrap_or(true));
}

#[test]
fn workspace_rule_manager_bound_rules_match_typed_workspace_identity() {
    let manager = WorkspaceRuleManager::new();
    manager.add(bound_workspace_rule("1", "numbered"));
    manager.add(bound_workspace_rule("special:term", "special"));
    manager.add(bound_workspace_rule("name:special:term", "named-special"));

    assert_eq!(
        manager.get_bound_monitor_string_for_ws_id(
            &WorkspaceId::Numbered(WorkspaceNumberedId::new(1)),
            WorkspaceType::Normal,
            "1"
        ),
        "numbered"
    );
    assert_eq!(
        manager.get_bound_monitor_string_for_ws_id(
            &WorkspaceId::Special(WorkspaceSpecialId),
            WorkspaceType::Special,
            "special:term"
        ),
        "special"
    );
    assert_eq!(
        manager.get_bound_monitor_string_for_ws_id(
            &WorkspaceId::Special(WorkspaceSpecialId),
            WorkspaceType::Normal,
            "special:term"
        ),
        "named-special"
    );
}

#[test]
fn workspace_rule_manager_numbered_rules_ignore_numeric_spelling() {
    let manager = WorkspaceRuleManager::new();
    manager.add(bound_workspace_rule("01", "DP-1"));

    assert_eq!(
        manager.get_bound_monitor_string_for_ws_id(
            &WorkspaceId::Numbered(WorkspaceNumberedId::new(1)),
            WorkspaceType::Normal,
            "1"
        ),
        "DP-1"
    );
}

#[test]
fn workspace_rule_manager_explicit_named_rule_treats_brackets_literally() {
    let manager = WorkspaceRuleManager::new();
    manager.add(bound_workspace_rule("name:dev[1]", "DP-1"));

    assert_eq!(
        manager.get_bound_monitor_string_for_ws_id(
            &WorkspaceId::Special(WorkspaceSpecialId),
            WorkspaceType::Normal,
            "dev[1]"
        ),
        "DP-1"
    );
}

#[test]
fn workspace_rule_manager_bare_named_rule_matches_addressable_name() {
    let manager = WorkspaceRuleManager::new();
    manager.add(bound_workspace_rule("alpha", "DP-1"));

    assert_eq!(manager.get_bound_monitor_string_for_ws("alpha"), "DP-1");
    assert_eq!(
        manager.get_bound_monitor_string_for_ws_id(
            &WorkspaceId::Special(WorkspaceSpecialId),
            WorkspaceType::Normal,
            "alpha"
        ),
        "DP-1"
    );
}
