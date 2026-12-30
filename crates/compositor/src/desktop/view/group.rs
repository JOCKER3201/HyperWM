// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// `set_current` takes an index and `set_current_window` a window.
// `groups()` returns a snapshot of the global list; only `Group` changes it (`create` and the destructor).
// The decoration positioner goes through `try_pin` (the compositor creates it at startup; code that runs without it positions nothing).
// The event socket goes through `try_pin`: the compositor creates the socket at startup, and code that runs without one (tests) posts nothing.
// `set_fullscreen_mode_full` is `set_fullscreen_mode` with its fifth argument (the mutation context).

use std::cell::RefCell;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, erase_if, make_shared};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{WindowSp, WindowWp, WorkspaceSp};
use crate::desktop::rule::rule::{RULE_PROP_GROUP, RULE_PROP_ON_WORKSPACE};
use crate::desktop::state::focus_state::{
    FOCUS_REASON_DESKTOP_STATE_CHANGE, FOCUS_REASON_GROUP_CURRENT_WINDOW_CHANGE, focus_state,
};
use crate::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::window::window::WindowAlpha;
use crate::desktop::view::window::window_group_membership::{GROUP_DENY, GROUP_LOCK};
use crate::helpers::math::direction::Direction;
use crate::ipc::s2::s2::{self as socket2, Event as S2Event};
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::layout::target::target::ITarget;
use crate::layout::target::window_group_target::WindowGroupTarget;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::{FullscreenMode, FullscreenMutationContext};
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::rassert;
use crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER;
use crate::render::decorations::group_bar_decoration::GroupBarDecoration;
use crate::render::decorations::i_window_decoration::{DecorationType, IWindowDecoration};

/// The remove from group reason.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RemoveFromGroupReason {
    /// when the remove from group reason is unknown or not important to
    /// preserve
    #[default]
    Unknown = 0,
    UnmapWindow,
}

thread_local! {
    /// The list of groups.
    static GROUPS: RefCell<Vec<Wp<Group>>> = const { RefCell::new(Vec::new()) };
}

/// The groups.
pub fn groups() -> Vec<Wp<Group>> {
    GROUPS.with(|g| g.borrow().clone())
}

/// Posts an event on the event socket while the socket exists.
fn post_event(event: &str, data: String) {
    if let Some(sock) = socket2::sock().try_pin() {
        sock.post_event(S2Event {
            event: event.to_string(),
            data,
        });
    }
}

/// Forces the decoration positioner to recalculate for a window while the positioner
/// exists.
fn force_recalc_for(window: &WindowSp) {
    if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
        positioner.force_recalc_for(window);
    }
}

/// The group.
pub struct Group {
    /// The self.
    self_: Mut<Wp<Group>>,
    /// The target.
    target: Mut<Sp<WindowGroupTarget>>,
    /// The windows.
    windows: Mut<Vec<WindowWp>>,
    /// The current.
    current: Mut<usize>,
    /// The group policy flags.
    group_policy_flags: Mut<u32>,
}

impl Object for Group {
    /// Cleans up when it is dropped.
    fn destructor(&self) {
        let target = self.target.get();
        if target.valid() && target.space().valid() {
            target.assign_to_space(&Sp::null(), None);
        }
        let self_ref = self.self_.get();
        GROUPS.with(|g| {
            // Removing `Wp`s runs no destructor, so the borrow may span the erase.
            erase_if(&mut g.borrow_mut(), |e| !e.valid() || *e == self_ref);
        });
    }
}
hyperwm_utils::impl_castable!(Group);

impl Group {
    /// Creates the group.
    fn new(windows: Vec<WindowWp>) -> Group {
        Group {
            self_: Mut::new(Wp::null()),
            target: Mut::new(Sp::null()),
            windows: Mut::new(windows),
            current: Mut::new(0),
            group_policy_flags: Mut::new(0),
        }
    }

    /// Creates the group.
    pub fn create(windows: Vec<WindowWp>) -> Sp<Group> {
        let x = make_shared(Group::new(windows));
        x.self_.set(x.downgrade());
        x.target.set(WindowGroupTarget::create(x.clone()));
        GROUPS.with(|g| g.borrow_mut().push(x.downgrade()));

        x.init();

        x
    }

    /// Initializes it.
    fn init(&self) {
        // for proper group logic:
        //  - add all windows to us
        //  - replace the first window with our target
        //  - remove all window targets from layout
        //  - apply updates

        // FIXME: what if some windows are grouped? For now we only do 1-window but YNK
        for w in self.windows.snapshot() {
            let w = w.pin();
            rassert!(
                !w.grouping().group().valid(),
                "Group: windows cannot contain grouped in init, this will explode"
            );
            w.grouping().attach(&self.self_.lock());
            *self.group_policy_flags.borrow_mut() |= w.grouping().rules() as u32;
        }

        let target = self.target.get();
        G_LAYOUT_MANAGER.pin().switch_targets(
            upcast!(self.windows.at(0).pin().window_target(), dyn ITarget),
            upcast!(target.clone(), dyn ITarget),
            true,
        );

        for w in self.windows.snapshot() {
            w.pin().window_target().set_space_ghost(&target.space());
        }

        for w in self.windows.snapshot() {
            self.apply_window_decos_and_updates(&w.lock());
        }

        self.update_window_visibility();

        post_event("togglegroup", format!("1,{:x}", self.windows.at(0).addr()));
    }

    /// Destroys it.
    pub fn destroy(&self) {
        let powner = self.head();

        while !self.windows.is_empty() {
            if self.windows.len() == 1 {
                self.remove(
                    &self.windows.at(0).lock(),
                    Direction::Default,
                    RemoveFromGroupReason::Unknown,
                );
                break;
            }

            self.remove(
                &self.windows.at(0).lock(),
                Direction::Default,
                RemoveFromGroupReason::Unknown,
            );
        }

        if powner.valid() {
            post_event("togglegroup", format!("0,{:x}", powner.addr()));
        }
    }

    /// Whether has.
    pub fn has(&self, w: &WindowSp) -> bool {
        self.windows.any(|x| x == w)
    }

    /// Adds it.
    pub fn add(&self, w: &WindowSp, index: Option<usize>) {
        thread_local! {
            static INSERT_AFTER_CURRENT: ConfigValue<i64> = ConfigValue::new("group:insert_after_current");
            static PDISABLE: ConfigValue<bool> = ConfigValue::new("group:groupbar:disable_when_only");
        }
        let groupbar_disabled_only_member = if PDISABLE.with(|p| p.get()) && self.windows.len() == 1
        {
            self.windows.at(0).lock()
        } else {
            Sp::null()
        };

        let current_group = w.grouping().group();
        if current_group.valid() {
            if current_group.points_to(self) {
                return;
            }

            let windows = current_group.windows();
            for (i, wr) in windows.iter().enumerate() {
                let window = wr.lock();
                if !window.valid() {
                    continue;
                }

                window.grouping().group().remove(
                    &window,
                    Direction::Default,
                    RemoveFromGroupReason::Unknown,
                );
                self.add(&window, index.map(|idx| idx + i));
            }

            return;
        }

        let target = self.target.get();
        let target_window = target.window();
        let fs_internal_mode = if target_window.valid() {
            fullscreen_controller()
                .get_fullscreen_modes(&target_window)
                .internal
        } else {
            FullscreenMode::None
        };
        let old_fullscreen_window = if fs_internal_mode != FullscreenMode::None {
            self.current()
        } else {
            Sp::null()
        };
        let fs_window_is_layout_handled = if fs_internal_mode != FullscreenMode::None {
            fullscreen_controller().layout_managed_fs(&target_window)
        } else {
            false
        };

        if fullscreen_controller().is_fullscreen(w) {
            fullscreen_controller().set_fullscreen_mode_full(
                w,
                Some(FullscreenMode::None),
                None,
                None,
                FullscreenMutationContext::Normal,
            );
        }

        if old_fullscreen_window.valid() {
            fullscreen_controller().set_fullscreen_mode_full(
                &old_fullscreen_window,
                Some(FullscreenMode::None),
                None,
                None,
                FullscreenMutationContext::Normal,
            );
        }

        if w.layout_target().space().valid() {
            // remove the target from a space if it is in one
            G_LAYOUT_MANAGER.pin().remove_target(w.layout_target());
        }

        w.grouping().attach(&self.self_.lock());
        *self.group_policy_flags.borrow_mut() |= w.grouping().rules() as u32;
        w.window_target().set_space_ghost(&target.space());
        w.window_target().set_floating(target.floating());

        // a window in a group lives on the group's monitor/workspace
        let ws = target.workspace();
        if ws.valid() && w.workspace.get() != ws {
            w.monitor.set(ws.monitor.get());
            w.move_to_workspace(ws);
        }

        if let Some(idx) = index {
            let current = idx.min(self.windows.len());
            self.current.set(current);
            self.windows.borrow_mut().insert(current, w.downgrade());
        } else if INSERT_AFTER_CURRENT.with(|p| p.get()) != 0 {
            let current = self.current.get();
            self.windows.borrow_mut().insert(current + 1, w.downgrade());
            self.current.set(current + 1);
        } else {
            self.windows.push(w.downgrade());
            self.current.set(self.windows.len() - 1);
        }

        self.apply_window_decos_and_updates(w);

        // when groupbar:disable_when_only = true, after adding the second member of a group, update the size and position for the first member because it will get its groupbar and we don't want visual glitches.
        if groupbar_disabled_only_member.valid() {
            force_recalc_for(&groupbar_disabled_only_member);
        }

        self.update_window_visibility();

        if fs_internal_mode != FullscreenMode::None {
            fullscreen_controller().set_fullscreen_mode_full(
                w,
                Some(fs_internal_mode),
                None,
                Some(fs_window_is_layout_handled),
                FullscreenMutationContext::Normal,
            );
            w.window_target().warp_position_size();

            if old_fullscreen_window.valid() {
                old_fullscreen_window
                    .window_target()
                    .set_position_global_box(w.window_target().position(), 0);
            }
        }

        target.recalc();
        G_INPUT_MANAGER.pin().send_motion_events_to_focused();
    }

    /// The replace member.
    pub fn replace_member(
        &self,
        old_window: &WindowSp,
        new_window: &WindowSp,
        internal_mode: Option<FullscreenMode>,
        layout_managed: bool,
    ) {
        if !old_window.valid() || !new_window.valid() || old_window == new_window {
            return;
        }

        let Some(idx) = self.windows.position(|x| x == old_window) else {
            return;
        };
        if new_window.grouping().group() == self.self_.get() {
            return;
        }

        let self_ = self.self_.lock();

        let source_group = new_window.grouping().group();
        if source_group.valid() {
            source_group.remove(
                new_window,
                Direction::Default,
                RemoveFromGroupReason::Unknown,
            );
        }

        let fs_internal_mode = internal_mode.unwrap_or_else(|| {
            fullscreen_controller()
                .get_fullscreen_modes(old_window)
                .internal
        });
        let had_fullscreen = fs_internal_mode != FullscreenMode::None;
        let layout_managed = had_fullscreen
            && (if internal_mode.is_some() {
                layout_managed
            } else {
                fullscreen_controller().layout_managed_fs(old_window)
            });
        let target = self.target.get();
        let group_floating = target.floating();
        let group_space = target.space();
        let group_workspace = if group_space.valid() {
            group_space.workspace()
        } else {
            Sp::null()
        };

        if had_fullscreen {
            fullscreen_controller().set_fullscreen_mode_full(
                old_window,
                Some(FullscreenMode::None),
                None,
                Some(layout_managed),
                FullscreenMutationContext::Transfer,
            );
        }

        let new_fs_internal_mode = fullscreen_controller()
            .get_fullscreen_modes(new_window)
            .internal;
        if new_fs_internal_mode != FullscreenMode::None {
            fullscreen_controller().set_fullscreen_mode_full(
                new_window,
                Some(FullscreenMode::None),
                None,
                Some(fullscreen_controller().layout_managed_fs(new_window)),
                FullscreenMutationContext::Transfer,
            );
        }

        if new_window.layout_target().space().valid() {
            G_LAYOUT_MANAGER
                .pin()
                .remove_target(new_window.layout_target());
        }

        old_window.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, false);
        old_window
            .presentation()
            .alpha(WindowAlpha::Layout)
            .pin()
            .assign(1.0);
        old_window.window_target().set_space_ghost(&Sp::null());
        old_window.grouping().detach();
        self.remove_window_decos(old_window);

        new_window.grouping().attach(&self_);
        *self.group_policy_flags.borrow_mut() |= new_window.grouping().rules() as u32;
        new_window.window_target().set_floating(group_floating);
        new_window.window_target().set_space_ghost(&group_space);

        if group_workspace.valid() && new_window.workspace.get() != group_workspace {
            new_window.monitor.set(group_workspace.monitor.get());
            new_window.move_to_workspace(group_workspace);
        }

        self.windows.borrow_mut()[idx] = new_window.downgrade();
        self.apply_window_decos_and_updates(new_window);
        self.update_window_visibility();

        if had_fullscreen {
            fullscreen_controller().set_fullscreen_mode_full(
                new_window,
                Some(fs_internal_mode),
                None,
                Some(layout_managed),
                FullscreenMutationContext::Transfer,
            );
            new_window.window_target().warp_position_size();
        }
    }

    /// Removes it.
    pub fn remove(&self, w: &WindowSp, dir: Direction, reason: RemoveFromGroupReason) {
        let Some(idx) = self.windows.position(|x| x == w) else {
            return;
        };

        let current = self.current.get();
        if (current >= idx && idx != 0) || (current >= self.windows.len() - 1 && current > 0) {
            self.current.set(current - 1);
        }

        let _g = self.self_.lock(); // keep ref to avoid uaf after membership is detached

        w.grouping().detach();
        self.remove_window_decos(w);

        w.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, false);
        w.presentation()
            .alpha(WindowAlpha::Layout)
            .pin()
            .assign(1.0);

        let removing_group = self.windows.len() <= 1;

        let target = self.target.get();
        if removing_group {
            w.window_target().assign_to_space(&Sp::null(), None);
            G_LAYOUT_MANAGER.pin().switch_targets(
                upcast!(target.clone(), dyn ITarget),
                upcast!(w.window_target(), dyn ITarget),
                true,
            );
        }

        // we do it after the above because switchTargets expects this to be a valid group
        let removed = self.windows.remove(idx);
        drop(removed);

        // if groupbar:disable_when_only is enabled and there is only one group member left, we need to fix its size because it will lose its groupbar.
        thread_local! {
            static PDISABLE: ConfigValue<bool> = ConfigValue::new("group:groupbar:disable_when_only");
        }
        if PDISABLE.with(|p| p.get()) && self.windows.len() == 1 {
            let remaining_member = self.windows.at(0).lock();
            if remaining_member.valid() {
                let groupbar = remaining_member
                    .presentation()
                    .decoration(DecorationType::Groupbar);
                groupbar.update_window(remaining_member.clone());
                force_recalc_for(&remaining_member);
            }
        }

        if !self.windows.is_empty() {
            self.update_window_visibility();
        }

        // do this here: otherwise the new current is hidden and workspace rules get wrong data
        if !removing_group {
            let mut focal_point: Option<Vector2D> = None;
            if dir != Direction::Default {
                let b = target.position();
                match dir {
                    Direction::Right => {
                        focal_point = Some(Vector2D::new(b.x + b.w, b.y + b.h / 2.0))
                    }
                    Direction::Left => focal_point = Some(Vector2D::new(b.x, b.y + b.h / 2.0)),
                    Direction::Down => {
                        focal_point = Some(Vector2D::new(b.x + b.w / 2.0, b.y + b.h))
                    }
                    Direction::Up => focal_point = Some(Vector2D::new(b.x + b.w / 2.0, b.y)),
                    _ => {}
                }
            }

            // We don't need to assign a window to a new space if we intend to unmap it
            if reason == RemoveFromGroupReason::UnmapWindow {
                return;
            }
            w.window_target()
                .assign_to_space(&target.space(), focal_point);
        }
    }

    /// Moves the current.
    pub fn move_current(&self, next: bool) {
        let mut idx = self.current.get();

        if next {
            idx += 1;
            if idx >= self.windows.len() {
                idx = 0;
            }
        } else if idx == 0 {
            idx = self.windows.len() - 1;
        } else {
            idx -= 1;
        }

        self.set_current(idx);
    }

    /// Sets the current.
    pub fn set_current(&self, idx: usize) {
        let target = self.target.get();
        if idx == self.current.get() || !target.window().valid() {
            return;
        }

        let target_window = target.window();
        let is_fullscreen = fullscreen_controller().is_fullscreen(&target_window);
        let fs_mode_internal = fullscreen_controller()
            .get_fullscreen_modes(&target_window)
            .internal;
        let is_layout_handled = fullscreen_controller().layout_managed_fs(&target_window);
        let wasfocus = focus_state().window() == self.current();
        let old_window = self.windows.at(self.current.get()).lock();

        if is_fullscreen {
            fullscreen_controller().set_fullscreen_mode_full(
                &old_window,
                Some(FullscreenMode::None),
                None,
                None,
                FullscreenMutationContext::Normal,
            );
        }

        self.current.set(idx.clamp(0, self.windows.len() - 1));
        self.update_window_visibility();

        let new_window = self.windows.at(self.current.get()).lock();

        if is_fullscreen {
            fullscreen_controller().set_fullscreen_mode_full(
                &new_window,
                Some(fs_mode_internal),
                None,
                Some(is_layout_handled),
                FullscreenMutationContext::Normal,
            );
            new_window.window_target().warp_position_size();
        }

        if wasfocus {
            focus_state()
                .raw_window_focus(self.current(), FOCUS_REASON_GROUP_CURRENT_WINDOW_CHANGE);
        }
    }

    /// Sets the current window.
    pub fn set_current_window(&self, w: &WindowSp) {
        if *w == self.current() {
            return;
        }

        for i in 0..self.windows.len() {
            if self.windows.at(i) == *w {
                self.set_current(i);
                return;
            }
        }
    }

    /// The current idx.
    pub fn get_current_idx(&self) -> usize {
        self.current.get()
    }

    /// The head.
    pub fn head(&self) -> WindowSp {
        self.windows
            .borrow()
            .first()
            .expect("Group::head on an empty group")
            .lock()
    }

    /// The tail.
    pub fn tail(&self) -> WindowSp {
        self.windows
            .borrow()
            .last()
            .expect("Group::tail on an empty group")
            .lock()
    }

    /// The current.
    pub fn current(&self) -> WindowSp {
        self.windows.at(self.current.get()).lock()
    }

    /// The next.
    pub fn next(&self) -> WindowSp {
        let current = self.current.get();
        let windows = self.windows.borrow();
        if current >= windows.len() - 1 {
            windows[0].lock()
        } else {
            windows[current + 1].lock()
        }
    }

    /// The from index.
    pub fn from_index(&self, idx: usize) -> WindowSp {
        if idx >= self.windows.len() {
            return Sp::null();
        }

        self.windows.at(idx).lock()
    }

    /// The windows.
    pub fn windows(&self) -> Vec<WindowWp> {
        self.windows.snapshot()
    }

    /// The target.
    pub fn target(&self) -> Sp<WindowGroupTarget> {
        self.target.get()
    }

    /// Applies the window decos and updates.
    fn apply_window_decos_and_updates(&self, x: &WindowSp) {
        thread_local! {
            static PDISABLE: ConfigValue<bool> = ConfigValue::new("group:groupbar:disable_when_only");
        }
        let groupbar = make_shared(GroupBarDecoration::new(x.clone()));
        let groupbar: Sp<dyn IWindowDecoration> = upcast!(groupbar, dyn IWindowDecoration);
        if PDISABLE.with(|p| p.get()) {
            groupbar.update_window(x.clone());
        }
        x.presentation().add_decoration(groupbar);

        x.rule_applicator
            .properties_changed(RULE_PROP_GROUP | RULE_PROP_ON_WORKSPACE);
        x.presentation().update_decorations();
        x.presentation().refresh_values();
    }

    /// Removes the window decos.
    fn remove_window_decos(&self, x: &WindowSp) {
        let groupbar = x.presentation().decoration(DecorationType::Groupbar);
        if groupbar.valid() {
            x.presentation().remove_decoration(&groupbar);
        }

        x.rule_applicator
            .properties_changed(RULE_PROP_GROUP | RULE_PROP_ON_WORKSPACE);
        x.presentation().update_decorations();
        x.presentation().refresh_values();
    }

    /// Updates the window visibility.
    fn update_window_visibility(&self) {
        let current = self.current.get();
        for i in 0..self.windows.len() {
            let x = self.windows.at(i).pin();
            if i == current {
                x.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, false);
                x.presentation()
                    .alpha(WindowAlpha::Layout)
                    .pin()
                    .assign(1.0);
                x.rule_applicator
                    .properties_changed(RULE_PROP_GROUP | RULE_PROP_ON_WORKSPACE);
                x.presentation().update_decorations();
                x.presentation().refresh_values();
            } else {
                x.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE, true);
                x.presentation()
                    .alpha(WindowAlpha::Layout)
                    .pin()
                    .assign(0.0);
            }
        }

        let target = self.target.get();
        target.recalc();

        target.damage_entire();
    }

    /// The size.
    pub fn size(&self) -> usize {
        self.windows.len()
    }

    /// The locked.
    pub fn locked(&self) -> bool {
        self.group_policy_flags.get() & GROUP_LOCK as u32 != 0
    }

    /// Sets the locked.
    pub fn set_locked(&self, x: bool) {
        if x {
            *self.group_policy_flags.borrow_mut() |= GROUP_LOCK as u32;
        } else {
            *self.group_policy_flags.borrow_mut() &= !(GROUP_LOCK as u32);
        }
    }

    /// The denied.
    pub fn denied(&self) -> bool {
        self.group_policy_flags.get() & GROUP_DENY as u32 != 0
    }

    /// Sets the denied.
    pub fn set_denied(&self, x: bool) {
        if x {
            *self.group_policy_flags.borrow_mut() |= GROUP_DENY as u32;
        } else {
            *self.group_policy_flags.borrow_mut() &= !(GROUP_DENY as u32);
        }
    }

    /// Updates the workspace.
    pub fn update_workspace(&self, ws: WorkspaceSp) {
        if !ws.valid() {
            return;
        }

        for w in self.windows.snapshot() {
            let w = w.pin();
            w.monitor.set(ws.monitor.get());
            w.move_to_workspace(ws.clone());
            w.update_toplevel();
            w.presentation().update_decorations();
            w.window_target().set_space_ghost(&ws.space());
        }
    }

    /// Swaps the with next.
    pub fn swap_with_next(&self) {
        let current = self.current.get();
        let had_focus = focus_state().window() == self.windows.at(current);

        let idx = if current + 1 >= self.windows.len() {
            0
        } else {
            current + 1
        };
        self.windows.borrow_mut().swap(current, idx);
        self.current.set(idx);

        self.update_window_visibility();

        if had_focus {
            focus_state().full_window_focus(
                self.windows.at(self.current.get()).lock(),
                FOCUS_REASON_DESKTOP_STATE_CHANGE,
                Sp::null(),
                false,
            );
        }
    }

    /// Swaps the with last.
    pub fn swap_with_last(&self) {
        let current = self.current.get();
        let had_focus = focus_state().window() == self.windows.at(current);

        let idx = if current == 0 {
            self.windows.len() - 1
        } else {
            current - 1
        };
        self.windows.borrow_mut().swap(current, idx);
        self.current.set(idx);

        self.update_window_visibility();

        if had_focus {
            focus_state().full_window_focus(
                self.windows.at(self.current.get()).lock(),
                FOCUS_REASON_DESKTOP_STATE_CHANGE,
                Sp::null(),
                false,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::space::space::Space;

    /// The destructor takes the group's target out of its space; the target's
    /// space update then reaches the dying group through its `Wp`
    /// (the group's windows), which must still lead to the group.
    #[test]
    fn the_destructor_reaches_the_dying_group_through_its_target() {
        let g = make_shared(Group::new(Vec::new()));
        g.self_.set(g.downgrade());
        g.target.set(WindowGroupTarget::create(g.clone()));
        GROUPS.with(|list| list.borrow_mut().push(g.downgrade()));

        // a ghost space: the target belongs to it without being in its layout
        let space = Space::create(Sp::null());
        let target = g.target.get();
        target.target_base().space.set(space.clone());
        target.target_base().ghost_space.set(true);

        drop(g);

        assert!(!target.space().valid());
        assert!(!target.get_group().valid());
        assert!(groups().is_empty());
    }
}
