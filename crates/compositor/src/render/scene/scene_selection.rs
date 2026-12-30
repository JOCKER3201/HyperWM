// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md. The unit
// window of fleet Desktop wrote the scene mode and the window and popup
// selection (pure functions the window's presentation and the renderer
// share); pass-scene added `scene_selects_fadeout` and `scene_fadeout_plane`
// (Desktop's fadeouts in the renderer's scenes). Every unit may add items
// with fixed names and signatures; never change or remove an existing
// item.
//
// `scene_selects_fadeout`'s default argument (`pinned_on_monitor = false`) is written at the call sites.

use crate::desktop::state::fadeout::{FadeoutPlane, FadeoutSource};

/// The scene mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SceneMode {
    #[default]
    Monitor = 0,
    WorkspaceWindows,
    WorkspaceWithShell,
}

/// The scene window state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneWindowState {
    pub mapped: bool,
    pub hidden: bool,
    pub belongs_to_workspace: bool,
    pub monitor_visible: bool,
    pub floating: bool,
    pub pinned: bool,
    pub on_owner_monitor: bool,
}

/// The scene popup state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScenePopupState {
    pub mapped: bool,
    pub has_resource: bool,
    pub alpha_visible: bool,
    pub inert: bool,
    pub accepts_input: bool,
}

pub fn scene_includes_shell(mode: SceneMode) -> bool {
    mode != SceneMode::WorkspaceWindows
}

pub fn scene_selects_window(mode: SceneMode, window: &SceneWindowState) -> bool {
    if mode == SceneMode::Monitor {
        return window.monitor_visible;
    }

    let output_global = mode == SceneMode::WorkspaceWithShell
        && window.floating
        && window.pinned
        && window.on_owner_monitor;
    window.mapped && !window.hidden && (window.belongs_to_workspace || output_global)
}

pub fn scene_selects_popup(workspace_scene: bool, popup: &ScenePopupState) -> bool {
    popup.mapped
        && popup.has_resource
        && popup.alpha_visible
        && (if workspace_scene {
            !popup.inert
        } else {
            popup.accepts_input
        })
}

pub fn scene_selects_fadeout(
    mode: SceneMode,
    source: FadeoutSource,
    belongs_to_workspace: bool,
    pinned_on_monitor: bool,
) -> bool {
    if mode == SceneMode::Monitor {
        return true;
    }

    match source {
        FadeoutSource::Window => {
            belongs_to_workspace || (mode == SceneMode::WorkspaceWithShell && pinned_on_monitor)
        }
        FadeoutSource::Layer => scene_includes_shell(mode),
        _ => false,
    }
}

pub fn scene_fadeout_plane(mode: SceneMode, plane: FadeoutPlane, pinned: bool) -> FadeoutPlane {
    if mode != SceneMode::Monitor
        && pinned
        && (plane == FadeoutPlane::WindowFloating || plane == FadeoutPlane::WindowOverFullscreen)
    {
        return FadeoutPlane::WindowPinned;
    }

    plane
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_windows_scene_excludes_the_shell() {
        assert!(scene_includes_shell(SceneMode::Monitor));
        assert!(!scene_includes_shell(SceneMode::WorkspaceWindows));
        assert!(scene_includes_shell(SceneMode::WorkspaceWithShell));
    }

    #[test]
    fn window_selection_per_mode() {
        let visible = SceneWindowState {
            monitor_visible: true,
            ..SceneWindowState::default()
        };
        assert!(scene_selects_window(SceneMode::Monitor, &visible));
        assert!(!scene_selects_window(SceneMode::WorkspaceWindows, &visible));

        let pinned_float = SceneWindowState {
            mapped: true,
            floating: true,
            pinned: true,
            on_owner_monitor: true,
            ..SceneWindowState::default()
        };
        assert!(!scene_selects_window(
            SceneMode::WorkspaceWindows,
            &pinned_float
        ));
        assert!(scene_selects_window(
            SceneMode::WorkspaceWithShell,
            &pinned_float
        ));

        let hidden = SceneWindowState {
            mapped: true,
            hidden: true,
            belongs_to_workspace: true,
            ..SceneWindowState::default()
        };
        assert!(!scene_selects_window(SceneMode::WorkspaceWindows, &hidden));
    }

    #[test]
    fn popup_selection_depends_on_the_scene() {
        let popup = ScenePopupState {
            mapped: true,
            has_resource: true,
            alpha_visible: true,
            inert: false,
            accepts_input: false,
        };
        assert!(scene_selects_popup(true, &popup));
        assert!(!scene_selects_popup(false, &popup));
    }
}
