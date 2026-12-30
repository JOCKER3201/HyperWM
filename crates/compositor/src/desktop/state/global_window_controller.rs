// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `global_window_controller()` returns an `Sp<GlobalWindowController>`, a thread-local created on first use (docs/CONVENTIONS.md, section 5).
// `move_window_to_workspace` takes its arguments by reference.

use std::mem::ManuallyDrop;

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{WindowSp, WorkspaceSp};
use crate::desktop::rule::rule::RULE_PROP_ON_WORKSPACE;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::{WindowAlpha, WindowState};
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::workspace::abstract_workspace::WorkspaceType;

/// The global window controller.
#[derive(Default)]
pub struct GlobalWindowController {}

impl Object for GlobalWindowController {}
hyperwm_utils::impl_castable!(GlobalWindowController);

thread_local! {
    static PGROUPONMOVETOWORKSPACE: ConfigValue<Integer> = ConfigValue::new("group:group_on_movetoworkspace");
}

impl GlobalWindowController {
    /// Updates the decorations of all windows.
    pub fn update_all_windows_decorations(&self) {
        for w in window_state().windows() {
            if !w.mapped() {
                continue;
            }

            w.presentation().refresh_values();
        }
    }

    /// Updates the suspended states.
    pub fn update_suspended_states(&self) {
        for w in window_state().windows() {
            if !w.mapped() {
                continue;
            }

            // HyperWM: a window hidden under the desktop or in the background is suspended too (docs/HOME.md section 2.2).
            w.set_suspended(
                w.is_hidden()
                    || !w.workspace.valid()
                    || !w.workspace.pin().visible()
                    || crate::home::hidden_state::suspends(&w),
            );
        }
    }

    /// Moves a window to a workspace.
    pub fn move_window_to_workspace(&self, p_window: &WindowSp, p_workspace: &WorkspaceSp) {
        if !p_window.valid() || !p_workspace.valid() {
            return;
        }

        // HyperWM: a kiosk window stays on its output and nothing moves onto a kiosk output's workspace (docs/KIOSK.md section 3)
        if crate::kiosk::kiosk_manager::is_kiosk_window(p_window)
            || crate::kiosk::kiosk_manager::is_kiosk_workspace(p_workspace)
        {
            return;
        }

        if (p_window.state.get() & WindowState::PINNED).any()
            && p_workspace.type_() == WorkspaceType::Special
        {
            return;
        }

        if p_window.workspace.get() == *p_workspace {
            return;
        }

        let fs = fullscreen_controller();
        let fullscreen = fs.is_fullscreen(p_window);
        let fullscreenmode = fs.get_fullscreen_modes(p_window).internal;
        let layout_aware = if fullscreen {
            fs.layout_managed_fs(p_window)
        } else {
            false
        };
        let wasvisible = p_window.workspace.valid() && p_window.workspace.pin().visible();

        if fullscreen {
            fs.set_fullscreen_mode(p_window, Some(FullscreenMode::None), None, None);
        }

        let p_first_window_on_workspace: WindowSp = p_workspace.get_first_window();
        let visible_windows_on_workspace: i32 =
            p_workspace.get_window_count(Some(true), None, Some(true));
        let monitor = p_window.monitor.get().lock();
        let postomon = p_window.position(GeometricValueType::Goal)
            - if monitor.valid() {
                monitor.position.get()
            } else {
                Vector2D::default()
            };
        let pworkspacemonitor = p_workspace.monitor.get().lock();

        p_window.move_to_workspace(p_workspace.clone());
        p_window.monitor.set(p_workspace.monitor.get());

        let pgrouponmovetoworkspace = PGROUPONMOVETOWORKSPACE.with(|p| p.get());
        if pgrouponmovetoworkspace != 0
            && visible_windows_on_workspace == 1
            && p_first_window_on_workspace.valid()
            && p_first_window_on_workspace != *p_window
            && p_first_window_on_workspace.grouping().group().valid()
            && p_window
                .grouping()
                .can_be_grouped_into(&p_first_window_on_workspace.grouping().group())
        {
            p_first_window_on_workspace
                .grouping()
                .group()
                .add(p_window, None);
        } else if p_window.is_floating() {
            let target = p_window.layout_target();
            target.set_position_global_box(
                CBox::from_pos_size(
                    postomon + pworkspacemonitor.position.get(),
                    target.position().size(),
                ),
                crate::layout::target::target::TARGET_UPDATE_NONE,
            );
        }

        p_window.update_toplevel();
        p_window
            .rule_applicator
            .properties_changed(RULE_PROP_ON_WORKSPACE);
        p_window.presentation().uncache_decorations();

        if p_window.grouping().group().valid() {
            p_window
                .grouping()
                .group()
                .update_workspace(p_workspace.clone());
        }

        G_LAYOUT_MANAGER
            .pin()
            .new_target(p_window.layout_target(), p_workspace.space());

        if fullscreen {
            fs.set_fullscreen_mode(p_window, Some(fullscreenmode), None, Some(layout_aware));
        }

        p_workspace.update_windows();
        if p_window.workspace.valid() {
            p_window.workspace.pin().update_windows();
        }
        self.update_suspended_states();

        if !wasvisible && p_window.workspace.valid() && p_window.workspace.pin().visible() {
            p_window
                .presentation()
                .alpha(WindowAlpha::MoveFromWorkspace)
                .pin()
                .set_value_and_warp(0.0);
            p_window
                .presentation()
                .alpha(WindowAlpha::MoveFromWorkspace)
                .pin()
                .assign(1.0);
        }
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static CONTROLLER: ManuallyDrop<Sp<GlobalWindowController>> = ManuallyDrop::new(make_shared(GlobalWindowController::default()));
}

/// The global window controller.
pub fn global_window_controller() -> Sp<GlobalWindowController> {
    CONTROLLER.with(|c| Sp::clone(c))
}
