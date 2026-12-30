// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `state()` returns an `Sp` to the state, created on first use (docs/CONVENTIONS.md section 5); the state keeps a `self_` for the destroy listeners it registers.
// `workspaces()` (a filtered view) returns the valid references by value.
// `filter`'s error out parameter is `Option<&mut String>`; the `create*` defaults are written at the call sites.

use std::cell::RefCell;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};

use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp, WorkspaceWp};
use crate::log;
use crate::state::workspace::lifecycle_policy_adapter::clear_lifecycle_policy;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::state::workspace::target::Target;
use crate::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};
use crate::workspace::filter::workspace_filter::WorkspaceFilter;
use crate::workspace::filter::workspace_filter_source::workspace_data_source;
use crate::workspace::regular_workspace::RegularWorkspace;
use crate::workspace::special_workspace::SpecialWorkspace;

/// The state of the workspaces.
#[derive(Default)]
pub struct State {
    self_: Mut<Wp<State>>,
    workspaces: Mut<Vec<WorkspaceWp>>,
}

impl Object for State {}
hyperwm_utils::impl_castable!(State);

impl IStateTracker for State {
    fn workspace_refs(&self) -> Vec<WorkspaceWp> {
        self.workspaces.snapshot()
    }
}

impl State {
    /// The workspaces that are still valid.
    pub fn workspaces(&self) -> Vec<WorkspaceWp> {
        self.workspaces
            .snapshot()
            .into_iter()
            .filter(|workspace| workspace.valid())
            .collect()
    }

    /// A copy of the workspaces.
    pub fn workspaces_copy(&self) -> Vec<WorkspaceSp> {
        self.workspaces()
            .iter()
            .map(|workspace| workspace.lock())
            .collect()
    }

    /// Filters the workspaces by a selector; a parse error is written to `error`.
    pub fn filter(&self, selector: &str, error: Option<&mut String>) -> Vec<WorkspaceSp> {
        let mut result = self.workspaces_copy();
        let filter = WorkspaceFilter::new(selector, Some(workspace_data_source()));

        if let Some(error) = error {
            *error = filter.error().to_string();
        }

        filter.transform(&mut result);
        result
    }

    /// Adds a workspace.
    pub fn add(&self, workspace: WorkspaceSp) -> bool {
        let mut duplicate = false;
        if workspace.valid() {
            let id = workspace.id();
            if let WorkspaceId::Numbered(numbered) = id {
                duplicate = self.query().numbered(numbered).run().valid();
            } else {
                duplicate = self
                    .query()
                    .identity(id, &workspace.addressable_name(), workspace.type_())
                    .run()
                    .valid();
            }
        }

        if !workspace.valid() || duplicate {
            log!(
                Err,
                "Refusing duplicate workspace identity {}",
                if workspace.valid() {
                    workspace.addressable_name()
                } else {
                    "<null>".to_string()
                }
            );
            return false;
        }

        self.workspaces.push(workspace.downgrade());
        let this = self.self_.get();
        let weak = workspace.downgrade();
        workspace.events.destroy.listen_static(move |_| {
            if let Some(this) = this.try_pin() {
                this.workspaces.erase_if(|w| *w == weak);
            }
        });
        true
    }

    /// Clears it.
    pub fn clear(&self) {
        let workspaces = self.workspaces_copy();
        for workspace in &workspaces {
            if let Some(regular) = workspace.try_deref().and_then(|w| w.regular()) {
                regular.set_persistent(false);
            }
        }

        self.workspaces.clear();
        clear_lifecycle_policy();
    }

    /// Finds the workspace of a target.
    pub fn find(&self, target: &Target) -> WorkspaceSp {
        if !target.valid() {
            return Sp::null();
        }
        let id = target.id.expect("a valid target has an id");
        if let WorkspaceId::Numbered(numbered) = id {
            return self.query().numbered(numbered).run();
        }
        self.query()
            .identity(id, &target.address, target.type_)
            .run()
    }

    /// Creates a workspace for a target on a monitor.
    #[must_use]
    pub fn create(&self, target: &Target, monitor: MonitorSp, is_empty: bool) -> WorkspaceSp {
        if !target.valid() || !monitor.valid() {
            return Sp::null();
        }

        let id = target.id.expect("a valid target has an id");
        if let WorkspaceId::Numbered(numbered) = id {
            return self.create_numbered(numbered, monitor, target.display_name.clone(), is_empty);
        }
        if target.type_ == WorkspaceType::Special {
            return self.create_special(target.address.clone(), monitor, is_empty);
        }
        self.create_named(
            target.address.clone(),
            monitor,
            target.display_name.clone(),
            is_empty,
        )
    }

    /// Creates a numbered workspace.
    #[must_use]
    pub fn create_numbered(
        &self,
        id: WorkspaceNumberedId,
        monitor: MonitorSp,
        display_name: String,
        is_empty: bool,
    ) -> WorkspaceSp {
        let address = id.value.to_string();
        if self.query().numbered(id).run().valid() {
            log!(Err, "Refusing duplicate numbered workspace {}", id.value);
            return Sp::null();
        }

        let monitor = workspace_rule_mgr()
            .pin()
            .get_bound_monitor_for_ws_id(
                &WorkspaceId::Numbered(id),
                WorkspaceType::Normal,
                &address,
            )
            .unwrap_or(monitor);
        if !monitor.valid() {
            log!(Err, "No monitor for new numbered workspace {}", id.value);
            return Sp::null();
        }

        let workspace = RegularWorkspace::create(id, monitor, display_name, is_empty);
        if !workspace.valid() {
            return Sp::null();
        }

        if !self.add(workspace.clone()) {
            return Sp::null();
        }
        workspace.alpha.pin().set_value_and_warp(0.0);
        workspace
    }

    /// Creates a named workspace.
    #[must_use]
    pub fn create_named(
        &self,
        address: String,
        monitor: MonitorSp,
        display_name: String,
        is_empty: bool,
    ) -> WorkspaceSp {
        if self
            .query()
            .identity(
                WorkspaceId::Special(WorkspaceSpecialId),
                &address,
                WorkspaceType::Normal,
            )
            .run()
            .valid()
        {
            log!(Err, "Refusing duplicate named workspace {}", address);
            return Sp::null();
        }

        let monitor = workspace_rule_mgr()
            .pin()
            .get_bound_monitor_for_ws_id(
                &WorkspaceId::Special(WorkspaceSpecialId),
                WorkspaceType::Normal,
                &address,
            )
            .unwrap_or(monitor);
        if !monitor.valid() || address.is_empty() {
            log!(
                Err,
                "No monitor or address for new named workspace {}",
                address
            );
            return Sp::null();
        }

        let workspace = RegularWorkspace::create_named(monitor, address, display_name, is_empty);
        if !workspace.valid() {
            return Sp::null();
        }

        if !self.add(workspace.clone()) {
            return Sp::null();
        }
        workspace.alpha.pin().set_value_and_warp(0.0);
        workspace
    }

    /// Creates a special workspace.
    #[must_use]
    pub fn create_special(
        &self,
        address: String,
        monitor: MonitorSp,
        is_empty: bool,
    ) -> WorkspaceSp {
        let mut address = address;
        if address == "special" {
            address = "special:special".to_string();
        } else if !address.starts_with("special:") {
            address = format!("special:{address}");
        }

        if address.len() == 8
            || self
                .query()
                .identity(
                    WorkspaceId::Special(WorkspaceSpecialId),
                    &address,
                    WorkspaceType::Special,
                )
                .run()
                .valid()
        {
            return Sp::null();
        }

        let monitor = workspace_rule_mgr()
            .pin()
            .get_bound_monitor_for_ws_id(
                &WorkspaceId::Special(WorkspaceSpecialId),
                WorkspaceType::Special,
                &address,
            )
            .unwrap_or(monitor);
        if !monitor.valid() {
            return Sp::null();
        }

        let workspace = SpecialWorkspace::create(monitor, address, is_empty);
        if !workspace.valid() {
            return Sp::null();
        }

        if !self.add(workspace.clone()) {
            return Sp::null();
        }
        workspace.alpha.pin().set_value_and_warp(0.0);
        workspace
    }
}

thread_local! {
    static STATE: RefCell<Sp<State>> = const { RefCell::new(Sp::null()) };
}

/// The function-static state, created on first use.
pub fn state() -> Sp<State> {
    STATE.with(|s| {
        let existing = s.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let state = make_shared(State::default());
        state.self_.set(state.downgrade());
        *s.borrow_mut() = state.clone();
        state
    })
}
