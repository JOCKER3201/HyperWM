// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `resolver()` returns an `Sp` to the resolver, created on first use (docs/CONVENTIONS.md section 5).
// The default (no) base monitor of `get_workspace_target_from_string` is written at the call sites.
// Parsing an `i64` is hyperwm-utils' `Numeric::from_chars` (no leading '+', the whole input must be consumed).

use std::collections::BTreeSet;

use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::string::numeric::{Numeric, str_to_number};
use hyperwm_utils::string::string::{is_number, is_number2};

use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use crate::desktop::history::workspace_history_tracker::workspace_tracker;
use crate::desktop::state::focus_state::focus_state;
use crate::log;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::state::state;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::state::workspace::target::Target;
use crate::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceIdContainer, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};
use crate::workspace::workspace::valid;

const UINT32_MAX: i64 = u32::MAX as i64;

/// The resolver of workspace targets.
#[derive(Default)]
pub struct Resolver {}

impl Object for Resolver {}
hyperwm_utils::impl_castable!(Resolver);

/// The target for.
fn target_for(workspace: &WorkspaceSp) -> Target {
    if !workspace.valid() {
        return Target::default();
    }

    Target {
        id: Some(workspace.id()),
        address: workspace.addressable_name(),
        display_name: workspace.display_name(),
        type_: workspace.type_(),
    }
}

/// The numbered target.
fn numbered_target(id: i64) -> Target {
    if id <= 0 || id > UINT32_MAX {
        return Target::default();
    }

    let address = id.to_string();
    Target {
        id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(
            id as WorkspaceIdContainer,
        ))),
        address: address.clone(),
        display_name: address,
        type_: WorkspaceType::Normal,
    }
}

/// The workspace offset.
fn workspace_offset(value: &str) -> Option<i64> {
    let value = value.strip_prefix('+').unwrap_or(value);
    if value.is_empty() {
        return None;
    }

    let (result, end) = <i64 as Numeric>::from_chars(value, 10);
    let Ok(result) = result else {
        return None;
    };
    if end != value.len() || !(-UINT32_MAX..=UINT32_MAX).contains(&result) {
        return None;
    }

    Some(result)
}

/// The available workspace at.
fn available_workspace_at(position: u64, unavailable: &BTreeSet<i64>) -> Option<i64> {
    let mut result = position;
    for &blocked in unavailable {
        if blocked <= 0 {
            continue;
        }
        if blocked as u64 > result {
            break;
        }
        result += 1;
        if result > u32::MAX as u64 {
            return None;
        }
    }

    Some(result as i64)
}

/// The offset available workspace.
fn offset_available_workspace(
    current: u32,
    offset: i64,
    unavailable: &BTreeSet<i64>,
) -> Option<i64> {
    if offset >= 0 {
        let mut result = current as u64 + offset as u64;
        if result > u32::MAX as u64 {
            return None;
        }

        for &blocked in unavailable {
            if blocked <= current as i64 {
                continue;
            }
            if blocked as u64 > result {
                break;
            }
            result += 1;
            if result > u32::MAX as u64 {
                return None;
            }
        }

        return Some(result as i64);
    }

    let distance = offset.unsigned_abs();
    let blocked_before = unavailable
        .iter()
        .filter(|&&blocked| blocked > 0 && blocked < current as i64)
        .count();
    // `current - 1` wraps for current == 0 as unsigned arithmetic does.
    let available_before = (current.wrapping_sub(1) as u64).wrapping_sub(blocked_before as u64);
    if distance > available_before {
        return None;
    }

    let mut result = current as i64 - distance as i64;
    for &blocked in unavailable.iter().rev() {
        if blocked >= current as i64 {
            continue;
        }
        if blocked < result {
            break;
        }
        result -= 1;
    }

    Some(result)
}

/// The numbered workspaces of enabled rules bound to a monitor other than
/// `base` (the `unavailable` loops of the resolver).
fn rule_ids_bound_elsewhere(base: &MonitorSp, unavailable: &mut BTreeSet<i64>) {
    for rule in workspace_rule_mgr().pin().get_all_workspace_rules() {
        let rule = rule.borrow().clone();
        let id = str_to_number::<WorkspaceIdContainer>(&rule.workspace_string);
        let Ok(id) = id else {
            continue;
        };
        if !rule.is_enabled() || id == 0 {
            continue;
        }

        let monitor = monitor_state()
            .query()
            .relative_to(base.clone())
            .config_string(&rule.monitor)
            .run();
        if monitor.valid() && monitor != *base {
            unavailable.insert(id as i64);
        }
    }
}

impl Resolver {
    /// Resolves a workspace target from a string.
    ///
    /// Resolution here is done in stages, to support all resolution modes.
    /// prefix special / special: / name: -> shortcuts
    /// prefix empty -> shortcut for empty matching.
    /// prev / previous / next -> cycling
    /// selectors + (+/-/~) + number -> relative selectors
    /// (+/-) + number -> relative moves
    /// contains [] -> workspace filters, this is bad input for the resolver
    /// fallback: named or ID'd workspace
    pub fn get_workspace_target_from_string(
        &self,
        in_: &str,
        base_mon: Option<MonitorSp>,
    ) -> Target {
        let basemonitor = base_mon.unwrap_or_else(|| focus_state().monitor());
        if in_.is_empty() {
            return Target::default();
        }

        if in_ == "special" {
            return Target {
                id: Some(WorkspaceId::Special(WorkspaceSpecialId)),
                address: "special:special".to_string(),
                display_name: "special:special".to_string(),
                type_: WorkspaceType::Special,
            };
        }

        if in_.starts_with("special:") {
            if in_.len() == 8 {
                return Target::default();
            }
            return Target {
                id: Some(WorkspaceId::Special(WorkspaceSpecialId)),
                address: in_.to_string(),
                display_name: in_.to_string(),
                type_: WorkspaceType::Special,
            };
        }

        if let Some(address) = in_.strip_prefix("name:") {
            if address.is_empty() {
                return Target::default();
            }
            if is_number2(address, false) {
                log!(Err, "name: cannot name a workspace with a number");
                return Target::default();
            }
            return Target {
                id: Some(WorkspaceId::Special(WorkspaceSpecialId)),
                address: address.to_string(),
                display_name: address.to_string(),
                type_: WorkspaceType::Normal,
            };
        }

        if let Some(rest) = in_.strip_prefix("empty") {
            let same_monitor = rest.contains('m');
            let next = rest.contains('n');
            if (same_monitor || next) && !basemonitor.valid() {
                log!(Err, "Empty monitor workspace on monitor null!");
                return Target::default();
            }

            let mut unavailable = BTreeSet::new();
            if same_monitor {
                rule_ids_bound_elsewhere(&basemonitor, &mut unavailable);
            }

            let active = if basemonitor.valid() {
                basemonitor.active_workspace.get()
            } else {
                Sp::null()
            };
            let mut id: i64 = if next && active.valid() && active.numbered_id().is_some() {
                active.numbered_id().unwrap() as i64
            } else {
                0
            };
            loop {
                id += 1;
                if id > UINT32_MAX {
                    break;
                }
                let workspace = state()
                    .query()
                    .numbered(WorkspaceNumberedId::new(id as u32))
                    .run();
                if !unavailable.contains(&id)
                    && (!workspace.valid() || workspace.get_window_count(None, None, None) == 0)
                {
                    return numbered_target(id);
                }
            }
            return Target::default();
        }

        if in_ == "prev" || in_ == "previous" {
            if !basemonitor.valid() || !valid(&basemonitor.active_workspace.get()) {
                return Target::default();
            }
            return workspace_tracker()
                .previous_workspace(&basemonitor.active_workspace.get())
                .target;
        }

        if in_ == "previous_per_monitor" {
            if !basemonitor.valid() || !valid(&basemonitor.active_workspace.get()) {
                return Target::default();
            }
            return workspace_tracker()
                .previous_workspace_monitor(&basemonitor.active_workspace.get(), &basemonitor)
                .target;
        }

        if in_ == "next" {
            if !basemonitor.valid() || !basemonitor.active_workspace.get().valid() {
                log!(Err, "no active monitor or workspace for 'next'");
                return Target::default();
            }

            let current = basemonitor.active_workspace.get().numbered_id();
            return match current {
                Some(current) if (current as i64) < UINT32_MAX => {
                    numbered_target(current as i64 + 1)
                }
                _ => Target::default(),
            };
        }

        let bytes = in_.as_bytes();
        if bytes.len() > 2
            && bytes[0] == b'r'
            && (bytes[1] == b'-' || bytes[1] == b'+' || bytes[1] == b'~')
            && is_number(&in_[2..], false)
        {
            let absolute = bytes[1] == b'~';
            if !basemonitor.valid() {
                return Target::default();
            }

            let offset = workspace_offset(&in_[if absolute { 2 } else { 1 }..]);
            let Some(offset) = offset else {
                return Target::default();
            };

            let mut remains: i64 = offset;
            let mut unavailable = BTreeSet::new();
            let mut named: Vec<WorkspaceSp> = Vec::new();

            for weak in state().workspaces() {
                let workspace = weak.lock();
                let numbered = workspace.numbered_id();
                if let Some(numbered) = numbered
                    && (workspace.type_() == WorkspaceType::Special
                        || workspace.monitor.get() != basemonitor)
                {
                    unavailable.insert(numbered as i64);
                } else if numbered.is_none()
                    && workspace.type_() != WorkspaceType::Special
                    && workspace.monitor.get() == basemonitor
                {
                    named.push(workspace);
                }
            }
            named.reverse();

            rule_ids_bound_elsewhere(&basemonitor, &mut unavailable);

            if absolute {
                remains -= 1;
                if remains >= 0 && (remains as usize) < named.len() {
                    return target_for(&named[remains as usize]);
                }

                remains -= named.len() as i64;
                if remains < 0 {
                    return Target::default();
                }
                let id = available_workspace_at(remains as u64 + 1, &unavailable);
                return id.map_or_else(Target::default, numbered_target);
            }

            let active = basemonitor.active_workspace.get();
            let active_numbered: Option<WorkspaceIdContainer> = if active.valid() {
                active.numbered_id()
            } else {
                Some(1)
            };
            if active_numbered.is_none() {
                let current = named.iter().position(|w| *w == active);
                let mut index = current.map_or(named.len() as i64, |c| c as i64);
                index += remains;
                if index < 0 {
                    index = 0;
                }
                if index < named.len() as i64 {
                    return target_for(&named[index as usize]);
                }

                remains = index - named.len() as i64 + 1;
            }

            let id =
                offset_available_workspace(active_numbered.unwrap_or(0), remains, &unavailable);

            if let Some(id) = id {
                return numbered_target(id);
            }

            if remains < 0 && !named.is_empty() {
                return target_for(named.last().unwrap());
            }

            if remains < 0 {
                let first = available_workspace_at(1, &unavailable);
                return first.map_or_else(Target::default, numbered_target);
            }

            return Target::default();
        }

        if bytes.len() > 2
            && (bytes[0] == b'm' || bytes[0] == b'e')
            && (bytes[1] == b'-' || bytes[1] == b'+' || bytes[1] == b'~')
            && is_number(&in_[2..], false)
        {
            let all_monitors = bytes[0] == b'e';
            let absolute = bytes[1] == b'~';
            if !basemonitor.valid() {
                return Target::default();
            }

            let offset = workspace_offset(&in_[if absolute { 2 } else { 1 }..]);
            let Some(offset) = offset else {
                return Target::default();
            };

            let mut named: Vec<WorkspaceSp> = Vec::new();
            let mut numbered: Vec<WorkspaceSp> = Vec::new();
            for weak in state().workspaces() {
                let workspace = weak.lock();
                if workspace.type_() == WorkspaceType::Special
                    || (workspace.monitor.get() != basemonitor && !all_monitors)
                {
                    continue;
                }
                if workspace.numbered_id().is_some() {
                    numbered.push(workspace);
                } else {
                    named.push(workspace);
                }
            }
            named.reverse();
            numbered.sort_by_key(|workspace| workspace.numbered_id().unwrap());
            named.extend(numbered);
            if named.is_empty() {
                return Target::default();
            }

            let mut index = offset - if absolute { 1 } else { 0 };
            if !absolute {
                let active = basemonitor.active_workspace.get();
                let current = named.iter().position(|w| *w == active);
                index += current.map_or(0, |c| c as i64);
                index %= named.len() as i64;
                if index < 0 {
                    index += named.len() as i64;
                }
            } else {
                index = index.clamp(0, named.len() as i64 - 1);
            }

            return target_for(&named[index as usize]);
        }

        if bytes[0] == b'+' || bytes[0] == b'-' {
            let active = if basemonitor.valid() {
                basemonitor.active_workspace.get()
            } else {
                Sp::null()
            };
            if !basemonitor.valid() || !active.valid() || active.numbered_id().is_none() {
                log!(Err, "Relative workspace on no numbered workspace!");
                return Target::default();
            }

            let offset = workspace_offset(in_);
            let Some(offset) = offset else {
                return Target::default();
            };
            let value = active.numbered_id().unwrap() as i64 + offset;
            return numbered_target(value.max(1));
        }

        if in_.contains('[') || in_.contains(']') {
            log!(Err, "Resolver cannot take workspace filters");
            return Target::default();
        }

        // if it's a number, it's either valid (1 to 32b limit) or invalid
        // signed 32b limit is documented on the wiki, our internal storage is irrelevant
        if is_number(in_, false) {
            let id = str_to_number::<i64>(in_);
            let id = match id {
                Ok(id) if id != 0 && id <= i32::MAX as i64 => id,
                _ => {
                    log!(Err, "Invalid workspace ID for resolving: {}", in_);
                    return Target::default();
                }
            };
            return numbered_target(id.max(1));
        }

        // return a named workspace, e.g. "amongus"
        Target {
            id: Some(WorkspaceId::Special(WorkspaceSpecialId)),
            address: in_.to_string(),
            display_name: in_.to_string(),
            type_: WorkspaceType::Normal,
        }
    }
}

thread_local! {
    static RESOLVER: Sp<Resolver> = make_shared(Resolver::default());
}

/// The resolver.
pub fn resolver() -> Sp<Resolver> {
    RESOLVER.with(|r| r.clone())
}
