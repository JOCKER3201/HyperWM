// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `workspace_rule_mgr()` is the thread-local global slot filled on the first call.
// A workspace rule is a `Sp<Mut<WorkspaceRule>>` (the rules are shared and changed through the pointer).
// The bound-monitor lookups by id are `get_bound_monitor_for_ws_id` and `get_bound_monitor_string_for_ws_id`.
// `get_all_workspace_rules` returns a copy of the list of pointers.
// HyperWM: the embedded shell's output overrides (contract 1.6 of hyperwm-embed, `Host::set_output_overrides`) are
// partial rules per monitor id, kept beside the rules and never listed with them; `get_workspace_rule_for` merges the
// override of the workspace's monitor last, so that it wins over every rule (and, through the rule, over the options).

use std::cell::Cell;
use std::collections::BTreeMap;

use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Mut, Object, Sp, make_shared, make_unique};
use hyperwm_utils::string::{is_number, is_number2, str_to_number, trim};

use super::workspace_rule::WorkspaceRule;
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use crate::output::i_monitor_addressable::IMonitorAddressable;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceIdContainer, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};

pub type SpWorkspaceRule = Sp<Mut<WorkspaceRule>>;

/// Holds the workspace rules and answers queries about them.
#[derive(Default)]
pub struct WorkspaceRuleManager {
    rules: Mut<Vec<SpWorkspaceRule>>,
    /// The embedded shell's overrides by monitor id (HyperWM; see the file header).
    output_overrides: Mut<BTreeMap<i64, WorkspaceRule>>,
}

impl Object for WorkspaceRuleManager {}
hyperwm_utils::impl_castable!(WorkspaceRuleManager);

impl WorkspaceRuleManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&self) {
        self.rules.clear();
    }

    pub fn add(&self, x: WorkspaceRule) -> SpWorkspaceRule {
        let r = make_shared(Mut::new(x));
        self.rules.push(r.clone());
        r
    }

    pub fn replace_or_add(&self, x: WorkspaceRule) -> SpWorkspaceRule {
        let it = self.rules.find(|r| {
            let r = r.borrow();
            r.is_enabled() && r.workspace_string == x.workspace_string
        });
        let Some(it) = it else {
            return self.add(x);
        };

        it.borrow_mut().merge_left(&x);
        it
    }

    pub fn get_workspace_rule_for(&self, workspace: &WorkspaceSp) -> Option<WorkspaceRule> {
        let mut any = false;

        let mut merged_rule = WorkspaceRule::default();
        for rule in self.rules.get() {
            let rule = rule.borrow().clone();
            if !rule.is_enabled() {
                continue;
            }

            if !workspace.matches_static_selector(&rule.workspace_string) {
                continue;
            }

            merged_rule.merge_left(&rule);
            any = true;
        }

        // HyperWM: the shell's override of the workspace's monitor wins over the rules.
        if let Some(monitor_id) = workspace.monitor.get().try_pin().map(|m| m.id.get())
            && let Some(over) = self.output_overrides.borrow().get(&monitor_id)
        {
            merged_rule.merge_left(over);
            any = true;
        }

        if !any {
            return None;
        }

        Some(merged_rule)
    }

    pub fn get_default_workspace_for(&self, monitor: &dyn IMonitorAddressable) -> String {
        for rule in self.rules.get() {
            let rule = rule.borrow().clone();
            if !rule.is_enabled() {
                continue;
            }

            if !rule.is_default.unwrap_or(false) {
                continue;
            }

            if monitor.matches_static_selector(&rule.monitor) {
                return rule.workspace_string;
            }
        }
        String::new()
    }

    pub fn get_bound_monitor_for_ws(&self, wsname: &str) -> MonitorSp {
        let monitor = self.get_bound_monitor_string_for_ws(wsname);
        if let Some(desc) = monitor.strip_prefix("desc:") {
            monitor_state().query().description(trim(desc)).run()
        } else {
            monitor_state().query().name(&monitor).run()
        }
    }

    pub fn get_bound_monitor_for_ws_id(
        &self,
        id: &WorkspaceId,
        type_: WorkspaceType,
        address: &str,
    ) -> Option<MonitorSp> {
        let monitor = self.get_bound_monitor_string_for_ws_id(id, type_, address);
        if monitor.is_empty() {
            return None;
        }
        let result = if let Some(desc) = monitor.strip_prefix("desc:") {
            monitor_state().query().description(trim(desc)).run()
        } else {
            monitor_state().query().name(&monitor).run()
        };
        if result.valid() { Some(result) } else { None }
    }

    pub fn get_bound_monitor_string_for_ws(&self, wsname: &str) -> String {
        if wsname == "special" || wsname.starts_with("special:") {
            return self.get_bound_monitor_string_for_ws_id(
                &WorkspaceId::Special(WorkspaceSpecialId),
                WorkspaceType::Special,
                if wsname == "special" {
                    "special:special"
                } else {
                    wsname
                },
            );
        }
        if is_number(wsname, false) {
            let id = str_to_number::<WorkspaceIdContainer>(wsname);
            let Ok(id) = id.and_then(|id| {
                if id == 0 {
                    Err(hyperwm_utils::string::NumericParseResult::Bad)
                } else {
                    Ok(id)
                }
            }) else {
                return String::new();
            };
            return self.get_bound_monitor_string_for_ws_id(
                &WorkspaceId::Numbered(WorkspaceNumberedId::new(id)),
                WorkspaceType::Normal,
                wsname,
            );
        }
        if let Some(name) = wsname.strip_prefix("name:") {
            if is_number2(name, false) {
                return String::new();
            }
        }
        self.get_bound_monitor_string_for_ws_id(
            &WorkspaceId::Special(WorkspaceSpecialId),
            WorkspaceType::Normal,
            wsname.strip_prefix("name:").unwrap_or(wsname),
        )
    }

    pub fn get_bound_monitor_string_for_ws_id(
        &self,
        id: &WorkspaceId,
        type_: WorkspaceType,
        wsname: &str,
    ) -> String {
        for wr in self.rules.get() {
            let wr = wr.borrow().clone();
            if !wr.is_enabled() {
                continue;
            }

            let selector = wr.workspace_string.as_str();
            if selector.contains('[')
                && !selector.starts_with("name:")
                && !selector.starts_with("special:")
            {
                continue;
            }

            let mut rule_id = WorkspaceId::Special(WorkspaceSpecialId);
            let mut rule_type = WorkspaceType::Normal;
            let mut address = selector;
            if let Some(name) = selector.strip_prefix("name:") {
                if is_number2(name, false) {
                    continue;
                }
                address = name;
            } else if selector == "special" {
                rule_type = WorkspaceType::Special;
                address = "special:special";
            } else if selector.starts_with("special:") {
                rule_type = WorkspaceType::Special;
            } else if is_number(selector, false) {
                match str_to_number::<WorkspaceIdContainer>(selector) {
                    Ok(number) if number != 0 => {
                        rule_id = WorkspaceId::Numbered(WorkspaceNumberedId::new(number));
                    }
                    _ => continue,
                }
            }

            let numbered = matches!(rule_id, WorkspaceId::Numbered(_));
            if rule_id == *id && rule_type == type_ && (numbered || address == wsname) {
                return wr.monitor.clone();
            }
        }

        String::new()
    }

    pub fn get_all_workspace_rules(&self) -> Vec<SpWorkspaceRule> {
        self.rules.get()
    }
}

global!(static WORKSPACE_RULE_MGR: WorkspaceRuleManager);

thread_local! {
    static WORKSPACE_RULE_MGR_MADE: Cell<bool> = const { Cell::new(false) };
}

pub fn workspace_rule_mgr() -> &'static Global<WorkspaceRuleManager> {
    if !WORKSPACE_RULE_MGR_MADE.with(|m| m.replace(true)) {
        WORKSPACE_RULE_MGR.set(make_unique(WorkspaceRuleManager::new()));
    }
    &WORKSPACE_RULE_MGR
}

// Added by session-managers for the workspaces per monitor (HyperWM,
// managers/per_monitor_workspaces.rs; docs/DESKTOP.md section 4.10): their
// rules stand before the configured ones, as HyperDE's file of workspace
// rules was loaded before the user's configuration; config-manager keeps or
// completes it.
impl WorkspaceRuleManager {
    /// Puts `x` before every rule (HyperWM).
    pub fn add_front(&self, x: WorkspaceRule) -> SpWorkspaceRule {
        let r = make_shared(Mut::new(x));
        self.rules.with_mut(|rules| rules.insert(0, r.clone()));
        r
    }

    /// Removes the rule `x` points to, if it is there (HyperWM).
    pub fn remove(&self, x: &SpWorkspaceRule) {
        self.rules.erase_if(|r| r == x);
    }
}

// Added by embed-contract for the embedded shell's output overrides (HyperWM; contract 1.6 of hyperwm-embed, see the
// file header). Only `layout`, `gaps_in` and `gaps_out` of an override are meant to be set.
impl WorkspaceRuleManager {
    /// Sets (`Some`) or clears (`None`) the override of the monitor with id `monitor_id`; returns whether it changed.
    pub fn set_output_override(&self, monitor_id: i64, over: Option<WorkspaceRule>) -> bool {
        self.output_overrides.with_mut(|overrides| match over {
            Some(over) => overrides.insert(monitor_id, over.clone()) != Some(over),
            None => overrides.remove(&monitor_id).is_some(),
        })
    }

    /// The override of the monitor with id `monitor_id`, if any.
    pub fn output_override(&self, monitor_id: i64) -> Option<WorkspaceRule> {
        self.output_overrides.borrow().get(&monitor_id).cloned()
    }

    /// Whether any monitor has an override.
    pub fn has_output_overrides(&self) -> bool {
        !self.output_overrides.borrow().is_empty()
    }

    /// Clears every override; returns the ids of the monitors that had one.
    pub fn clear_output_overrides(&self) -> Vec<i64> {
        self.output_overrides
            .with_mut(|overrides| std::mem::take(overrides).into_keys().collect())
    }
}
