// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The workspace is `Sp<Workspace>`; the type-specific part is `kind` (`WorkspaceKind`), reached with `regular()`/`special()`, and `apply_type_specific_rules` dispatches on it.
// The presentable part of a workspace is the embedded `presentable`, reached through `Deref` (`ws.alpha`, `ws.render_offset`).
// The constructor builds the workspace with `make_shared_cyclic`: the focus tracker member captures its parent.
// `get_window_count` and `get_groups` take their three optional filters explicitly; `rename`'s default "" is written at the call sites.
// The event socket is reached through `try_pin`: the compositor creates the socket at startup, and code that runs without one (tests) posts nothing.

use std::ops::Deref;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, dynamic_pointer_cast};
use hyperwm_utils::signal::SignalT;

use crate::animation::animation_manager;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::config::shared::workspace::workspace_rule::WorkspaceRule;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::config::supplementary::executor::executor::executor;
use crate::config::supplementary::prop_refresher::prop_refresher::{REFRESH_ALL, refresher};
use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WindowSp, WorkspaceSp, WorkspaceWp};
use crate::desktop::history::workspace_history_tracker::workspace_tracker;
use crate::desktop::rule::rule::RULE_PROP_ON_WORKSPACE;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::group;
use crate::desktop::view::window::window::{WindowHints, WindowState, valid_mapped};
use crate::event::event_bus::bus;
use crate::helpers::animated_variable::AVarDamagePolicy;
use crate::ipc::s2::s2 as socket2;
use crate::layout::space::space::Space;
use crate::layout::supplementary::workspace_algo_matcher::algo_matcher;
use crate::output::i_monitor_addressable::IMonitorAddressable;
use crate::shared_defs::MonitorId;
use crate::state::workspace::lifecycle_policy::WorkspaceIdentity;
use crate::state::workspace::lifecycle_policy_adapter;
use crate::workspace::abstract_workspace::{
    IAbstractWorkspace, WorkspaceId, WorkspaceIdContainer, WorkspaceNumberedId, WorkspaceType,
};
use crate::workspace::filter::workspace_filter::WorkspaceFilter;
use crate::workspace::filter::workspace_filter_source::workspace_data_source;
use crate::workspace::presentation::workspace_presentable::WorkspacePresentable;
use crate::workspace::regular_workspace::RegularWorkspace;
use crate::workspace::special_workspace::SpecialWorkspace;
use crate::workspace::workspace_window_focus_tracker::WorkspaceWindowFocusTracker;
use crate::{log, macros::MONITOR_INVALID};

/// Posts an event on the event socket.
fn post_event(event: &str, data: String) {
    // The event socket is created at startup; `try_pin()` posts nothing where there is none (tests).
    if let Some(s) = socket2::sock().try_pin() {
        s.post_event(socket2::Event {
            event: event.to_string(),
            data,
        });
    }
}

/// The type-specific part of a workspace (regular or special).
pub enum WorkspaceKind {
    Regular(RegularWorkspace),
    Special(SpecialWorkspace),
}

/// The events of a workspace.
#[derive(Default)]
pub struct WorkspaceEvents {
    pub destroy: SignalT<()>,
    pub renamed: SignalT<()>,
    pub id_changed: SignalT<()>,
    pub monitor_changed: SignalT<()>,
    pub active_changed: SignalT<()>,
}

/// A workspace.
pub struct Workspace {
    /// The type of the workspace.
    type_: WorkspaceType,
    /// The presentable part of the workspace.
    pub presentable: WorkspacePresentable,

    /// A weak reference to the workspace itself.
    pub self_: Mut<WorkspaceWp>,

    /// The monitor the workspace is on.
    pub monitor: Mut<MonitorWp>,
    /// Whether the workspace is rendered even when it is not visible.
    pub force_rendering: Mut<bool>,
    /// Whether the workspace was created empty.
    pub was_created_empty: Mut<bool>,

    /// The events of the workspace.
    pub events: WorkspaceEvents,

    space: Mut<Sp<Space>>,
    focus_tracker: WorkspaceWindowFocusTracker,
    name: Mut<String>,
    visible: Mut<bool>,
    was_renamed: Mut<bool>,
    ready: Mut<bool>,
    id: Mut<WorkspaceId>,
    addressable_name: Mut<String>,
    /// HyperWM: the workspace is a kiosk output's hidden workspace (docs/KIOSK.md section 3): it is in no workspace list, announces no event and is never handed to another monitor.
    kiosk: Mut<bool>,

    /// The type-specific part (regular or special).
    kind: WorkspaceKind,
}

impl Deref for Workspace {
    type Target = WorkspacePresentable;

    fn deref(&self) -> &WorkspacePresentable {
        &self.presentable
    }
}

impl Workspace {
    /// Creates the workspace (the constructors of the regular and special
    /// parts call it with their part).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        this: &Wp<Workspace>,
        id: WorkspaceId,
        monitor: MonitorSp,
        display_name: String,
        addressable_name: String,
        type_: WorkspaceType,
        is_empty: bool,
        kind: WorkspaceKind,
    ) -> Workspace {
        Workspace {
            type_,
            presentable: WorkspacePresentable::new(),
            self_: Mut::new(Wp::null()),
            monitor: Mut::new(monitor.downgrade()),
            force_rendering: Mut::new(false),
            was_created_empty: Mut::new(is_empty),
            events: WorkspaceEvents::default(),
            space: Mut::new(Sp::null()),
            focus_tracker: WorkspaceWindowFocusTracker::new(this.clone()),
            name: Mut::new(display_name),
            visible: Mut::new(false),
            was_renamed: Mut::new(false),
            ready: Mut::new(false),
            id: Mut::new(id),
            addressable_name: Mut::new(addressable_name),
            kiosk: Mut::new(false),
            kind,
        }
    }

    /// The id of the workspace.
    pub fn id(&self) -> WorkspaceId {
        self.id.get()
    }

    /// The display name of the workspace.
    pub fn display_name(&self) -> String {
        self.name.get()
    }

    /// The addressable name of the workspace.
    pub fn addressable_name(&self) -> String {
        self.addressable_name.get()
    }

    /// The monitor of the workspace.
    pub fn monitor(&self) -> Sp<dyn IMonitorAddressable> {
        dynamic_pointer_cast::<dyn IMonitorAddressable, _>(&self.monitor.get().lock())
    }

    /// The type of the workspace.
    pub fn type_(&self) -> WorkspaceType {
        self.type_
    }

    /// The space of the workspace.
    pub fn space(&self) -> Sp<Space> {
        self.space.get()
    }

    /// The numbered id of the workspace, if it is numbered.
    pub fn numbered_id(&self) -> Option<WorkspaceIdContainer> {
        match self.id.get() {
            WorkspaceId::Numbered(numbered) => Some(numbered.value),
            WorkspaceId::Special(_) => None,
        }
    }

    /// HyperWM: whether this is a kiosk output's hidden workspace.
    pub fn is_kiosk(&self) -> bool {
        self.kiosk.get()
    }

    /// Whether the workspace is visible.
    pub fn visible(&self) -> bool {
        self.visible.get()
    }

    /// Sets whether the workspace is visible.
    pub fn set_visible(&self, visible: bool) {
        self.visible.set(visible);
    }

    /// Initializes the workspace once it is held by its owner.
    pub(crate) fn init(self_: &WorkspaceSp) {
        self_.self_.set(self_.downgrade());
        // HyperWM: a kiosk output's workspace is hidden from the desktop (docs/KIOSK.md section 3)
        self_
            .kiosk
            .set(crate::kiosk::kiosk_manager::is_kiosk_output(
                &self_.monitor.get().lock(),
            ));

        let name = if self_.type_() == WorkspaceType::Special {
            "specialWorkspaceIn"
        } else {
            "workspacesIn"
        };
        animation_manager::mgr().pin().create_animation_workspace(
            &Vector2D::new(0.0, 0.0),
            &self_.render_offset,
            animation_tree().pin().get_animation_property_config(name),
            self_.clone(),
            AVarDamagePolicy::Entire,
        );
        animation_manager::mgr().pin().create_animation_workspace(
            &1.0f32,
            &self_.alpha,
            animation_tree().pin().get_animation_property_config(name),
            self_.clone(),
            AVarDamagePolicy::Entire,
        );

        let rulefor_this = workspace_rule_mgr()
            .pin()
            .get_workspace_rule_for(self_)
            .unwrap_or_default();
        if let Some(default_name) = &rulefor_this.default_name {
            self_.name.set(default_name.clone());
        }
        if let Some(animation_style) = &rulefor_this.animation_style {
            self_.animation_style.set(Some(animation_style.clone()));
        }

        self_.space.set(Space::create(self_.self_.get().lock()));
        self_.space.get().set_algorithm_provider(
            algo_matcher().create_algorithm_for_workspace(self_.self_.get().lock()),
        );

        self_.apply_type_specific_rules(&rulefor_this);

        if self_.was_created_empty.get()
            && let Some(cmd) = rulefor_this.on_created_empty_run_cmd.clone()
        {
            executor().pin().spawn_with_rules(cmd, Some(self_.clone()));
        }

        log!(Debug, "Creating workspace {}", self_.addressable_name());
        if self_.kiosk.get() {
            return;
        }
        post_event("createworkspace", self_.addressable_name());
        post_event(
            "createworkspacev2",
            format!("{},{}", self_.addressable_name(), self_.display_name()),
        );
        bus().events.workspace.created_early.emit(self_.downgrade());
    }

    /// Applies the type-specific rules of a workspace rule: the base body is empty, the regular workspace overrides it.
    pub(crate) fn apply_type_specific_rules(&self, rule: &WorkspaceRule) {
        match &self.kind {
            WorkspaceKind::Regular(regular) => regular.apply_type_specific_rules(rule),
            WorkspaceKind::Special(_) => {}
        }
    }

    /// Fire events and such, after a new workspace has been fully set up. Safe to call multiple times if unsure.
    pub fn ready(&self) {
        if !self.ready.get() {
            self.ready.set(true);
            log!(Debug, "Workspace {} ready", self.name.get());
            if self.kiosk.get() {
                return;
            }
            bus().events.workspace.created_late.emit(self.self_.get());
        }
    }

    /// The window that had the focus last.
    pub fn get_last_focused_window(&self) -> WindowSp {
        let last = self.focus_tracker.last();
        if !valid_mapped(&last) || !last.workspace.get().points_to(self) {
            return Sp::null();
        }

        last
    }

    /// Remembers the window as the last focused one.
    pub fn remember_focused_window(&self, window: WindowSp) {
        self.focus_tracker.remember(window);
    }

    /// The window that gets the focus when the workspace is focused.
    pub fn get_focus_candidate(&self) -> WindowSp {
        let mut p_window = self.get_last_focused_window();

        if !p_window.valid() {
            p_window = self.get_top_left_window();
        }

        if !p_window.valid() {
            p_window = self.get_first_window();
        }

        p_window
    }

    /// Whether the workspace matches a static selector.
    pub fn matches_static_selector(&self, selector: &str) -> bool {
        let filter = WorkspaceFilter::new(selector, Some(workspace_data_source()));
        if !filter.error().is_empty() {
            log!(
                Err,
                "Invalid workspace filter '{}': {}",
                selector,
                filter.error()
            );
            return false;
        }

        filter.matches(self)
    }

    /// The id of the monitor of the workspace.
    pub fn monitor_id(&self) -> MonitorId {
        let m = self.monitor.get().lock();
        if m.valid() {
            m.id.get()
        } else {
            MONITOR_INVALID
        }
    }

    /// Whether the workspace is visible and not covered.
    pub fn is_visible_not_covered(&self) -> bool {
        let pmonitor = self.monitor.get().lock();
        if !pmonitor.valid() {
            return false;
        }

        let special = pmonitor.active_special_workspace.get();
        if special.valid() {
            return special.points_to(self);
        }

        pmonitor.active_workspace.get().points_to(self)
    }

    /// The number of windows, optionally only tiled, pinned or visible ones.
    pub fn get_window_count(
        &self,
        only_tiled: Option<bool>,
        only_pinned: Option<bool>,
        only_visible: Option<bool>,
    ) -> i32 {
        let mut no = 0;

        let space = self.space.get();
        if !space.valid() {
            return 0;
        }

        for t in space.targets() {
            let Some(t) = t.try_pin() else {
                continue;
            };

            let window = t.window();
            let visibility_fulfilled = window.valid()
                && !window.is_hidden()
                && !window.is_input_blocked_reason_any_of(
                    FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE
                        | FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE
                        | FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN,
                );

            if let Some(only_tiled) = only_tiled
                && t.floating() == only_tiled
            {
                continue;
            }
            if let Some(only_pinned) = only_pinned
                && (!window.valid()
                    || (window.state.get() & WindowState::PINNED).any() != only_pinned)
            {
                continue;
            }
            if let Some(only_visible) = only_visible
                && (!window.valid() || visibility_fulfilled != only_visible)
            {
                continue;
            }
            no += 1;
        }

        no
    }

    /// The groups, optionally only tiled, pinned or visible ones.
    pub fn get_groups(
        &self,
        only_tiled: Option<bool>,
        only_pinned: Option<bool>,
        only_visible: Option<bool>,
    ) -> i32 {
        let mut no = 0;
        for g in group::groups() {
            let Some(g) = g.try_pin() else {
                // Every entry is dereferenced; expired groups are erased on destruction.
                continue;
            };
            let head = g.head();

            let current = g.current();
            let visibility_fulfilled = current.valid()
                && !current.is_hidden()
                && !current.is_input_blocked_reason_any_of(
                    FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE
                        | FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE
                        | FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN,
                );

            if !head.workspace.get().points_to(self) || !head.mapped() {
                continue;
            }
            if let Some(only_tiled) = only_tiled
                && head.is_floating() == only_tiled
            {
                continue;
            }
            if let Some(only_pinned) = only_pinned
                && (head.state.get() & WindowState::PINNED).any() != only_pinned
            {
                continue;
            }
            if let Some(only_visible) = only_visible
                && visibility_fulfilled != only_visible
            {
                continue;
            }
            no += 1;
        }
        no
    }

    /// The first window of the workspace.
    pub fn get_first_window(&self) -> WindowSp {
        let self_ = self.self_.get();
        for w in window_state().windows() {
            if w.workspace.get() == self_ && w.mapped() && w.accepts_input() {
                return w;
            }
        }

        Sp::null()
    }

    /// The top-left window of the workspace.
    pub fn get_top_left_window(&self) -> WindowSp {
        let pmonitor = self.monitor.get().lock();
        let self_ = self.self_.get();

        for w in window_state().windows() {
            if w.workspace.get() != self_ || !w.mapped() || !w.accepts_input() {
                continue;
            }

            let windowidealbb = w.get_window_ideal_bounding_box_ignore_reserved();

            if windowidealbb.x <= pmonitor.position.get().x + 1.0
                && windowidealbb.y <= pmonitor.position.get().y + 1.0
            {
                return w;
            }
        }
        Sp::null()
    }

    /// Whether the workspace has an urgent window.
    pub fn has_urgent_window(&self) -> bool {
        let self_ = self.self_.get();
        window_state().windows().iter().any(|w| {
            w.workspace.get() == self_ && w.mapped() && (w.hints.get() & WindowHints::URGENT).any()
        })
    }

    /// Updates the decorations of the windows.
    pub fn update_window_decos(&self) {
        let self_ = self.self_.get();
        for w in window_state().windows() {
            if w.workspace.get() != self_ {
                continue;
            }

            w.presentation().update_decorations();
        }
    }

    /// Updates the window data of the windows.
    pub fn update_window_data(&self) {
        let workspacerule = workspace_rule_mgr()
            .pin()
            .get_workspace_rule_for(&self.self_.get().lock());
        let self_ = self.self_.get();

        for w in window_state().windows() {
            if w.workspace.get() != self_ {
                continue;
            }

            w.update_window_data_rule(&workspacerule.clone().unwrap_or_default());
        }
    }

    /// Reports the sizes to the windows again.
    pub fn force_report_sizes_to_windows(&self) {
        let self_ = self.self_.get();
        for w in window_state().windows() {
            if w.workspace.get() != self_ || !w.mapped() || w.is_hidden() {
                continue;
            }

            w.send_window_size(true);
        }
    }

    /// Renames the workspace; an empty name restores the default.
    pub fn rename(&self, name: &str) {
        if self.type_() == WorkspaceType::Special {
            return;
        }

        log!(
            Debug,
            "Workspace::rename: Renaming workspace {} to '{}'",
            self.addressable_name(),
            name
        );
        self.name.set(name.to_string());

        refresher().pin().schedule_refresh(REFRESH_ALL);

        self.was_renamed.set(true);

        post_event(
            "renameworkspace",
            format!("{},{}", self.addressable_name(), self.display_name()),
        );
        self.events.renamed.emit(());
        bus().events.workspace.renamed.emit(self.self_.get());
    }

    /// Changes the numbered id of the workspace.
    pub fn change_id(&self, id: WorkspaceNumberedId) {
        let Some(old_id) = self.numbered_id() else {
            return; // invalid
        };
        if id.value == 0 {
            return; // invalid
        }

        let old_identity = WorkspaceIdentity {
            id: self.id.get(),
            address: self.addressable_name(),
            type_: self.type_(),
        };
        log!(
            Debug,
            "Workspace::change_id: Changing workspace id {} to {}",
            old_id,
            id.value
        );
        self.id.set(WorkspaceId::Numbered(id));
        self.addressable_name.set(id.value.to_string());

        if !self.was_renamed.get() {
            self.name.set(format!("{}", id.value));
        }

        refresher().pin().schedule_refresh(REFRESH_ALL);

        lifecycle_policy_adapter::workspace_identity_changed(
            &old_identity,
            &WorkspaceIdentity {
                id: self.id.get(),
                address: self.addressable_name(),
                type_: self.type_(),
            },
        );
        workspace_tracker().workspace_identity_changed(&self.self_.get().lock());

        post_event("changeworkspaceid", format!("{},{}", old_id, id.value));
        self.events.id_changed.emit(());
    }

    /// Updates the windows of the workspace.
    pub fn update_windows(&self) {
        for t in self.space.get().targets() {
            let Some(t) = t.try_pin() else {
                // Every target is dereferenced; a space holds weak targets.
                continue;
            };
            let window = t.window();
            if window.valid() {
                window
                    .rule_applicator
                    .properties_changed(RULE_PROP_ON_WORKSPACE);
            }
        }
    }

    /// The focus tracker of the workspace (the tracker's listener reaches it).
    pub(crate) fn focus_tracker(&self) -> &WorkspaceWindowFocusTracker {
        &self.focus_tracker
    }

    /// The regular part of the workspace, if it is a regular workspace.
    pub fn regular(&self) -> Option<&RegularWorkspace> {
        match &self.kind {
            WorkspaceKind::Regular(regular) => Some(regular),
            WorkspaceKind::Special(_) => None,
        }
    }

    /// The special part of the workspace, if it is a special workspace.
    pub fn special(&self) -> Option<&SpecialWorkspace> {
        match &self.kind {
            WorkspaceKind::Special(special) => Some(special),
            WorkspaceKind::Regular(_) => None,
        }
    }
}

impl IAbstractWorkspace for Workspace {
    fn id(&self) -> WorkspaceId {
        Workspace::id(self)
    }

    fn display_name(&self) -> String {
        Workspace::display_name(self)
    }

    fn addressable_name(&self) -> String {
        Workspace::addressable_name(self)
    }

    fn monitor(&self) -> Sp<dyn IMonitorAddressable> {
        Workspace::monitor(self)
    }

    fn type_(&self) -> WorkspaceType {
        Workspace::type_(self)
    }
}

impl Object for Workspace {
    /// Cleans up when it is dropped.
    fn destructor(&self) {
        log!(Debug, "Destroying workspace {}", self.addressable_name());

        if self.kiosk.get() {
            self.events.destroy.emit(());
            return;
        }

        lifecycle_policy_adapter::workspace_destroyed(&WorkspaceIdentity {
            id: self.id(),
            address: self.addressable_name(),
            type_: self.type_(),
        });

        if socket2::sock().valid() {
            post_event("destroyworkspace", self.addressable_name());
            post_event(
                "destroyworkspacev2",
                format!("{},{}", self.addressable_name(), self.display_name()),
            );
        }

        bus().events.workspace.removed.emit(self.self_.get());

        self.events.destroy.emit(());
    }
}

hyperwm_utils::impl_castable!(Workspace: dyn IAbstractWorkspace);

/// Whether the workspace reference is valid.
pub fn valid(r: &WorkspaceSp) -> bool {
    r.valid()
}
