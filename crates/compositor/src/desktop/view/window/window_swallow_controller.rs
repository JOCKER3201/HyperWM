// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The window is a `Wp<Window>` to the window that holds this member, valid from the end of the window's construction on.
// A full match is the regex crate anchored on both ends; an invalid pattern matches nothing.

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{WindowSp, WindowWp, WorkspaceSp};
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::state::focus_state::{FOCUS_REASON_KEYBIND, focus_state};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::group::Group;
use crate::desktop::view::window::window::Window;
use crate::helpers::misc_functions::get_ppid_of;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::layout::target::target::ITarget;
use crate::macros::STRVAL_EMPTY;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_utils::upcast;

/// Whether the pattern matches the whole text.
fn full_match(text: &str, pattern: &str) -> bool {
    match regex::Regex::new(&format!("^(?:{pattern})$")) {
        Ok(re) => re.is_match(text),
        Err(_) => false,
    }
}

/// The relation state.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RelationState {
    #[default]
    Pending,
    Active,
    Revealed,
}

/// The relation placement.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RelationPlacement {
    #[default]
    Standalone,
    GroupSlot,
}

/// The relation.
#[derive(Default)]
struct Relation {
    swallower: Mut<WindowWp>,
    swallowee: Mut<WindowWp>,
    group: Mut<Wp<Group>>,
    state: Mut<RelationState>,
    placement: Mut<RelationPlacement>,
}

impl Object for Relation {}
hyperwm_utils::impl_castable!(Relation);

/// The unmap result.
#[derive(Clone, Default)]
pub struct UnmapResult {
    pub restored_window: WindowSp,
    pub transferred_internal_fullscreen: bool,
}

/// The window swallow controller.
pub struct WindowSwallowController {
    /// The window.
    window: Wp<Window>,
    /// The outgoing relation.
    outgoing_relation: Mut<Sp<Relation>>,
    /// The incoming relation.
    incoming_relation: Mut<Sp<Relation>>,
}

impl Object for WindowSwallowController {}
hyperwm_utils::impl_castable!(WindowSwallowController);

/// The window's layout target as the target the layout
/// manager takes.
fn window_target_of(w: &WindowSp) -> Sp<dyn crate::layout::target::target::ITarget> {
    upcast!(
        w.window_target(),
        dyn crate::layout::target::target::ITarget
    )
}

impl WindowSwallowController {
    /// Creates the window swallow controller.
    pub fn new(window: Wp<Window>) -> WindowSwallowController {
        WindowSwallowController {
            window,
            outgoing_relation: Mut::new(Sp::null()),
            incoming_relation: Mut::new(Sp::null()),
        }
    }

    /// Finds the candidate.
    fn find_candidate(&self) -> WindowSp {
        thread_local! {
            static PSWALLOWREGEX: ConfigValue<String> = ConfigValue::new("misc:swallow_regex");
            static PSWALLOWEXREGEX: ConfigValue<String> = ConfigValue::new("misc:swallow_exception_regex");
            static PSWALLOW: ConfigValue<i64> = ConfigValue::new("misc:enable_swallow");
        }

        let swallow_regex = PSWALLOWREGEX.with(|v| v.get());
        if PSWALLOW.with(|v| v.get()) == 0
            || swallow_regex == STRVAL_EMPTY
            || swallow_regex.is_empty()
        {
            return Sp::null();
        }

        let mut candidates: Vec<WindowSp> = Vec::new();
        let mut current_pid = i64::from(self.window.pin().backend().pid());

        for _ in 0..25 {
            current_pid = get_ppid_of(current_pid);

            if current_pid == 0 {
                break;
            }

            for w in window_state().windows() {
                if !w.mapped() || !w.accepts_input() {
                    continue;
                }

                if i64::from(w.backend().pid()) == current_pid {
                    candidates.push(w);
                }
            }
        }

        if !swallow_regex.is_empty() {
            hyperwm_utils::memory::erase_if(&mut candidates, |other| {
                !full_match(&other.metadata().app_id(), &swallow_regex)
            });
        }

        if candidates.is_empty() {
            return Sp::null();
        }

        let swallow_ex_regex = PSWALLOWEXREGEX.with(|v| v.get());
        if !swallow_ex_regex.is_empty() {
            hyperwm_utils::memory::erase_if(&mut candidates, |other| {
                full_match(&other.metadata().title(), &swallow_ex_regex)
            });
        }

        if candidates.is_empty() {
            return Sp::null();
        }

        if candidates.len() == 1 {
            return candidates[0].clone();
        }

        for w in window_tracker().full_history().iter().rev() {
            if w.valid() && candidates.iter().any(|c| *c == w.lock()) {
                return w.lock();
            }
        }

        candidates[0].clone()
    }

    /// The reserve candidate.
    pub fn reserve_candidate(&self) {
        if self.outgoing_relation.valid() {
            return;
        }

        let swallowee = self.find_candidate();
        if !swallowee.valid() || swallowee.swallowing().incoming_relation.valid() {
            return;
        }

        let group = swallowee.grouping().group();
        if group.valid()
            && (group.denied() || !self.window.pin().grouping().can_be_grouped_into(&group))
        {
            return;
        }

        let relation = make_shared(Relation::default());
        relation.swallower.set(self.window.pin().self_.get());
        relation.swallowee.set(swallowee.downgrade());
        relation.group.set(group.downgrade());
        relation.placement.set(if group.valid() {
            RelationPlacement::GroupSlot
        } else {
            RelationPlacement::Standalone
        });
        self.outgoing_relation.set(relation.clone());
        swallowee.swallowing().incoming_relation.set(relation);
    }

    /// The activate standalone.
    fn activate_standalone(&self, relation: &Sp<Relation>) -> bool {
        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        if !swallower.valid() || !swallowee.valid() || swallowee.grouping().group().valid() {
            return false;
        }

        if !swallower.window_target().space().valid() {
            G_LAYOUT_MANAGER.pin().new_target(
                window_target_of(&swallower),
                swallower.workspace.get().space(),
            );
        }

        if swallowee.window_target().space().valid() {
            G_LAYOUT_MANAGER
                .pin()
                .remove_target(window_target_of(&swallowee));
        }

        swallowee.set_hidden(true);
        relation.state.set(RelationState::Active);
        true
    }

    /// The activate group slot.
    fn activate_group_slot(&self, relation: &Sp<Relation>) -> bool {
        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        let group = relation.group.lock();
        if !swallower.valid()
            || !swallowee.valid()
            || !group.valid()
            || swallowee.grouping().group() != group
            || !group.has(&swallowee)
            || swallower.grouping().group().valid()
            || group.denied()
            || !swallower.grouping().can_be_grouped_into(&group)
        {
            return false;
        }

        group.replace_member(&swallowee, &swallower, None, false);
        if swallower.grouping().group() != group || !group.has(&swallower) {
            return false;
        }

        swallower.set_hidden(false);
        swallowee.set_hidden(true);
        relation.state.set(RelationState::Active);
        true
    }

    /// The activate.
    pub fn activate(&self) -> bool {
        let relation = self.outgoing_relation.get();
        if !relation.valid()
            || relation.swallower.get() != self.window.pin().self_.get()
            || relation.state.get() != RelationState::Pending
        {
            return false;
        }

        let activated = if relation.placement.get() == RelationPlacement::GroupSlot {
            self.activate_group_slot(&relation)
        } else {
            self.activate_standalone(&relation)
        };
        if !activated {
            self.clear(&relation);
        }

        activated
    }

    /// The restore standalone.
    fn restore_standalone(&self, relation: &Sp<Relation>) -> bool {
        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        if !swallower.valid() || !swallowee.valid() {
            return false;
        }

        relation.placement.set(RelationPlacement::Standalone);
        relation.group.reset();
        swallower.set_hidden(false);
        if !swallower.grouping().group().valid()
            && !swallower.window_target().space().valid()
            && swallower.mapped()
            && swallower.workspace.valid()
        {
            G_LAYOUT_MANAGER.pin().new_target(
                window_target_of(&swallower),
                swallower.workspace.get().space(),
            );
        }

        if relation.state.get() == RelationState::Active {
            if swallowee.grouping().group().valid() {
                swallowee.set_hidden(false);
                self.clear(relation);
                return false;
            }

            swallowee.set_hidden(true);
            return true;
        }

        swallowee.set_hidden(false);
        if !swallowee.grouping().group().valid()
            && !swallowee.window_target().space().valid()
            && swallowee.mapped()
        {
            G_LAYOUT_MANAGER.pin().new_target(
                window_target_of(&swallowee),
                swallower.workspace.get().space(),
            );
        }

        true
    }

    /// Toggles the standalone.
    fn toggle_standalone(&self, relation: &Sp<Relation>) -> bool {
        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        if !swallower.valid() || !swallowee.valid() {
            return false;
        }

        if relation.state.get() == RelationState::Active {
            if swallowee.grouping().group().valid() {
                return false;
            }

            swallowee.move_to_workspace(swallower.workspace.get());
            swallowee.monitor.set(swallower.monitor.get());
            swallowee.set_hidden(false);
            if !swallowee.window_target().space().valid() {
                G_LAYOUT_MANAGER.pin().new_target(
                    window_target_of(&swallowee),
                    swallower.workspace.get().space(),
                );
            }
            relation.state.set(RelationState::Revealed);
            return true;
        }

        if swallowee.grouping().group().valid() {
            return false;
        }

        let was_focused = focus_state().window() == swallowee;

        if swallowee.window_target().space().valid() {
            G_LAYOUT_MANAGER
                .pin()
                .remove_target(window_target_of(&swallowee));
        }
        swallowee.set_hidden(true);
        relation.state.set(RelationState::Active);
        if was_focused {
            focus_state().full_window_focus(swallower, FOCUS_REASON_KEYBIND, Sp::null(), false);
        }
        true
    }

    /// Toggles the group slot.
    fn toggle_group_slot(&self, relation: &Sp<Relation>) -> bool {
        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        let group = relation.group.lock();
        let active = relation.state.get() == RelationState::Active;
        let current = if active {
            swallower.clone()
        } else {
            swallowee.clone()
        };
        let next = if active {
            swallowee.clone()
        } else {
            swallower.clone()
        };

        if !swallower.valid()
            || !swallowee.valid()
            || !group.valid()
            || !current.valid()
            || !next.valid()
            || current.grouping().group() != group
            || !group.has(&current)
            || next.grouping().group().valid()
        {
            return false;
        }

        let was_focused = focus_state().window() == current;

        group.replace_member(&current, &next, None, false);
        if next.grouping().group() != group || !group.has(&next) {
            return false;
        }

        current.set_hidden(true);
        next.set_hidden(false);
        relation.state.set(if active {
            RelationState::Revealed
        } else {
            RelationState::Active
        });
        if was_focused {
            focus_state().full_window_focus(next, FOCUS_REASON_KEYBIND, Sp::null(), false);
        }
        true
    }

    /// Toggles it.
    pub fn toggle(&self) {
        let relation = if self.outgoing_relation.valid() {
            self.outgoing_relation.get()
        } else {
            self.incoming_relation.get()
        };
        if !relation.valid() || relation.state.get() == RelationState::Pending {
            return;
        }

        if relation.placement.get() == RelationPlacement::GroupSlot
            && !self.toggle_group_slot(&relation)
        {
            if !self.restore_standalone(&relation) {
                return;
            }
            if !self.toggle_standalone(&relation) {
                self.clear(&relation);
            }
            return;
        }

        if relation.placement.get() == RelationPlacement::Standalone
            && !self.toggle_standalone(&relation)
        {
            self.clear(&relation);
        }
    }

    /// Moves the to workspace.
    pub fn move_to_workspace(&self, workspace: WorkspaceSp) {
        let relation = self.outgoing_relation.get();
        if !relation.valid()
            || relation.swallower.get() != self.window.pin().self_.get()
            || relation.state.get() != RelationState::Active
        {
            return;
        }

        let swallowee = relation.swallowee.lock();
        if !swallowee.valid() || swallowee.workspace.get() == workspace {
            return;
        }

        swallowee.move_to_workspace(workspace);
        swallowee.monitor.set(self.window.pin().monitor.get());
    }

    /// The restore after swallower.
    fn restore_after_swallower(
        &self,
        relation: &Sp<Relation>,
        internal_mode: Option<FullscreenMode>,
        layout_managed: bool,
    ) -> UnmapResult {
        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        if !swallowee.valid() || !swallowee.mapped() {
            return UnmapResult::default();
        }

        if relation.placement.get() == RelationPlacement::GroupSlot {
            let group = relation.group.lock();
            if relation.state.get() == RelationState::Revealed
                && group.valid()
                && swallowee.grouping().group() == group
                && group.has(&swallowee)
            {
                swallowee.set_hidden(false);
                return UnmapResult {
                    restored_window: swallowee,
                    transferred_internal_fullscreen: false,
                };
            }

            if relation.state.get() == RelationState::Active
                && swallower.valid()
                && group.valid()
                && swallower.grouping().group() == group
                && group.has(&swallower)
                && !swallowee.grouping().group().valid()
            {
                group.replace_member(&swallower, &swallowee, internal_mode, layout_managed);
                if swallowee.grouping().group() == group && group.has(&swallowee) {
                    swallowee.set_hidden(false);
                    return UnmapResult {
                        restored_window: swallowee,
                        transferred_internal_fullscreen: internal_mode
                            .unwrap_or(FullscreenMode::None)
                            != FullscreenMode::None,
                    };
                }
            }

            self.restore_standalone(relation);
        }

        swallowee.set_hidden(false);
        if !swallowee.grouping().group().valid() && !swallowee.window_target().space().valid() {
            let workspace = if swallower.valid() && swallower.workspace.valid() {
                swallower.workspace.get()
            } else {
                swallowee.workspace.get()
            };
            if workspace.valid() {
                G_LAYOUT_MANAGER
                    .pin()
                    .new_target(window_target_of(&swallowee), workspace.space());
            }
        }

        UnmapResult {
            restored_window: swallowee,
            transferred_internal_fullscreen: false,
        }
    }

    /// The restore after swallowee.
    fn restore_after_swallowee(
        &self,
        relation: &Sp<Relation>,
        internal_mode: Option<FullscreenMode>,
        layout_managed: bool,
    ) -> UnmapResult {
        if relation.placement.get() != RelationPlacement::GroupSlot
            || relation.state.get() != RelationState::Revealed
        {
            return UnmapResult::default();
        }

        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        let group = relation.group.lock();
        if swallower.valid()
            && swallowee.valid()
            && group.valid()
            && swallowee.grouping().group() == group
            && group.has(&swallowee)
            && !swallower.grouping().group().valid()
        {
            group.replace_member(&swallowee, &swallower, internal_mode, layout_managed);
            if swallower.grouping().group() == group && group.has(&swallower) {
                swallower.set_hidden(false);
                return UnmapResult {
                    restored_window: swallower,
                    transferred_internal_fullscreen: internal_mode.unwrap_or(FullscreenMode::None)
                        != FullscreenMode::None,
                };
            }
        }

        self.restore_standalone(relation);
        UnmapResult {
            restored_window: swallower,
            transferred_internal_fullscreen: false,
        }
    }

    /// Clears it.
    fn clear(&self, relation: &Sp<Relation>) {
        if !relation.valid() {
            return;
        }

        let swallower = relation.swallower.lock();
        let swallowee = relation.swallowee.lock();
        if swallower.valid() && swallower.swallowing().outgoing_relation.get() == *relation {
            swallower.swallowing().outgoing_relation.reset();
        }
        if swallowee.valid() && swallowee.swallowing().incoming_relation.get() == *relation {
            swallowee.swallowing().incoming_relation.reset();
        }
        if self.outgoing_relation.get() == *relation {
            self.outgoing_relation.reset();
        }
        if self.incoming_relation.get() == *relation {
            self.incoming_relation.reset();
        }
    }

    /// Handles the view being unmapped.
    pub fn on_unmap(
        &self,
        internal_mode: Option<FullscreenMode>,
        layout_managed: bool,
    ) -> UnmapResult {
        let outgoing = self.outgoing_relation.get();
        let incoming = self.incoming_relation.get();
        if !outgoing.valid() && !incoming.valid() {
            return UnmapResult::default();
        }

        let mut result = UnmapResult::default();

        if incoming.valid() {
            if incoming.state.get() != RelationState::Pending {
                result = self.restore_after_swallowee(&incoming, internal_mode, layout_managed);
            }
            self.clear(&incoming);
        }

        if outgoing.valid() && outgoing != incoming {
            let incoming_restored = result.restored_window.valid();
            if outgoing.state.get() != RelationState::Pending {
                let outgoing_result = self.restore_after_swallower(
                    &outgoing,
                    if incoming_restored {
                        None
                    } else {
                        internal_mode
                    },
                    if incoming_restored {
                        false
                    } else {
                        layout_managed
                    },
                );
                if !result.restored_window.valid() {
                    result = outgoing_result;
                }
            }
            self.clear(&outgoing);
        }

        result
    }

    /// Handles the destruction of the object.
    pub fn on_destroy(&self) {
        self.on_unmap(None, false);
    }

    /// The swallowee.
    pub fn swallowee(&self) -> WindowSp {
        let outgoing = self.outgoing_relation.get();
        if !outgoing.valid() || outgoing.swallower.get() != self.window.pin().self_.get() {
            return Sp::null();
        }

        outgoing.swallowee.lock()
    }
}

#[cfg(test)]
mod tests {
    use super::full_match;

    #[test]
    fn full_match_is_anchored_on_both_ends() {
        assert!(full_match("kitty", "kitty"));
        assert!(full_match("kitty", "(kitty|foot)"));
        assert!(!full_match("kitty2", "kitty"));
        assert!(!full_match("my kitty", "kitty"));
        assert!(full_match(
            "org.wezfurlong.wezterm",
            "org\\.wezfurlong\\..*"
        ));
        // an invalid pattern matches nothing
        assert!(!full_match("kitty", "(kitty"));
    }
}
