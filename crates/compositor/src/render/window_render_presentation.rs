// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The unit window of fleet Desktop wrote the presentation values that the
// window's presentation resolves and the renderer
// reads; no drawing here (the renderer draws with these values). Owned by
// fleet Picture and tools (unit render-core).
//
// The two resolve overloads are `resolve_window_presentation` and `resolve_window_presentation_mode`.

use hyperwm_utils::math::Vector2D;

use crate::render::scene::scene_selection::SceneMode;

/// Owned by draw data, no animation objects or references to live workspace state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowRenderPresentation {
    pub workspace_offset: Vector2D,
    pub floating_offset: Vector2D,
    pub workspace_alpha: f32,
    pub alpha: f32,
    pub fade_alpha: f32,
    pub workspace_offset_animating: bool,
    pub alpha_visible: bool,
    pub workspace_scene: bool,
}

impl Default for WindowRenderPresentation {
    fn default() -> Self {
        WindowRenderPresentation {
            workspace_offset: Vector2D::default(),
            floating_offset: Vector2D::default(),
            workspace_alpha: 1.0,
            alpha: 1.0,
            fade_alpha: 1.0,
            workspace_offset_animating: false,
            alpha_visible: true,
            workspace_scene: false,
        }
    }
}

/// The window presentation state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowPresentationState {
    pub workspace_offset: Vector2D,
    pub floating_offset: Vector2D,
    pub workspace_alpha: f32,
    pub fade: f32,
    pub active: f32,
    pub fullscreen: f32,
    pub layout: f32,
    pub move_to_workspace: f32,
    pub move_from_workspace: f32,
    pub has_workspace_presentation: bool,
    pub workspace_offset_animating: bool,
    pub pinned: bool,
    pub moving_from_monitor: bool,
    pub workspace_visible: bool,
    pub alpha_animating: bool,
    pub floating_offset_from_workspace: bool,
}

impl Default for WindowPresentationState {
    fn default() -> Self {
        WindowPresentationState {
            workspace_offset: Vector2D::default(),
            floating_offset: Vector2D::default(),
            workspace_alpha: 1.0,
            fade: 1.0,
            active: 1.0,
            fullscreen: 1.0,
            layout: 1.0,
            move_to_workspace: 1.0,
            move_from_workspace: 1.0,
            has_workspace_presentation: false,
            workspace_offset_animating: false,
            pinned: false,
            moving_from_monitor: false,
            workspace_visible: false,
            alpha_animating: false,
            floating_offset_from_workspace: false,
        }
    }
}

pub fn resolve_window_presentation(state: &WindowPresentationState) -> WindowRenderPresentation {
    resolve_window_presentation_mode(state, SceneMode::Monitor)
}

pub fn resolve_window_presentation_mode(
    state: &WindowPresentationState,
    mode: SceneMode,
) -> WindowRenderPresentation {
    if mode != SceneMode::Monitor {
        let fade = state.fade * state.fullscreen * state.layout;
        return WindowRenderPresentation {
            floating_offset: if state.floating_offset_from_workspace {
                Vector2D::default()
            } else {
                state.floating_offset
            },
            alpha: state.active,
            fade_alpha: fade,
            alpha_visible: state.fade * state.active * state.fullscreen * state.layout != 0.0
                || state.alpha_animating,
            workspace_scene: true,
            ..WindowRenderPresentation::default()
        };
    }

    let transferring = state.moving_from_monitor && !state.workspace_visible;
    let total_alpha = state.fade
        * state.active
        * state.fullscreen
        * state.layout
        * state.move_to_workspace
        * state.move_from_workspace;

    WindowRenderPresentation {
        workspace_offset: if state.has_workspace_presentation && !state.pinned {
            state.workspace_offset
        } else {
            Vector2D::default()
        },
        floating_offset: if state.has_workspace_presentation {
            state.floating_offset
        } else {
            Vector2D::default()
        },
        workspace_alpha: if state.has_workspace_presentation {
            state.workspace_alpha
        } else {
            1.0
        },
        alpha: state.active,
        fade_alpha: state.fade
            * state.fullscreen
            * state.layout
            * (if !state.has_workspace_presentation || state.pinned || transferring {
                1.0
            } else {
                state.workspace_alpha
            })
            * (if transferring {
                state.move_to_workspace
            } else {
                1.0
            })
            * state.move_from_workspace,
        workspace_offset_animating: state.has_workspace_presentation
            && state.workspace_offset_animating,
        alpha_visible: total_alpha != 0.0 || state.alpha_animating,
        workspace_scene: false,
    }
}

pub fn resolve_window_snapshot_presentation(
    mut presentation: WindowRenderPresentation,
) -> WindowRenderPresentation {
    // Neutral window fadeouts apply these channels on replay. Keep the original visibility decision.
    if presentation.workspace_scene {
        presentation.fade_alpha = 1.0;
    }

    presentation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_scene_without_workspace_presentation() {
        let state = WindowPresentationState {
            fade: 0.5,
            active: 0.8,
            workspace_offset: Vector2D::new(10.0, 0.0),
            floating_offset: Vector2D::new(3.0, 4.0),
            workspace_alpha: 0.25,
            ..WindowPresentationState::default()
        };
        let p = resolve_window_presentation(&state);
        assert_eq!(p.workspace_offset, Vector2D::default());
        assert_eq!(p.floating_offset, Vector2D::default());
        assert_eq!(p.workspace_alpha, 1.0);
        assert_eq!(p.alpha, 0.8);
        assert_eq!(p.fade_alpha, 0.5);
        assert!(p.alpha_visible);
        assert!(!p.workspace_scene);
    }

    #[test]
    fn monitor_scene_with_workspace_presentation() {
        let state = WindowPresentationState {
            has_workspace_presentation: true,
            workspace_offset: Vector2D::new(10.0, 0.0),
            floating_offset: Vector2D::new(3.0, 4.0),
            workspace_alpha: 0.5,
            workspace_offset_animating: true,
            ..WindowPresentationState::default()
        };
        let p = resolve_window_presentation(&state);
        assert_eq!(p.workspace_offset, Vector2D::new(10.0, 0.0));
        assert_eq!(p.floating_offset, Vector2D::new(3.0, 4.0));
        assert_eq!(p.workspace_alpha, 0.5);
        assert_eq!(p.fade_alpha, 0.5);
        assert!(p.workspace_offset_animating);

        // a pinned window ignores the workspace offset and alpha
        let pinned = WindowPresentationState {
            pinned: true,
            ..state
        };
        let p = resolve_window_presentation(&pinned);
        assert_eq!(p.workspace_offset, Vector2D::default());
        assert_eq!(p.fade_alpha, 1.0);
    }

    #[test]
    fn transferring_window_uses_the_move_alpha() {
        let state = WindowPresentationState {
            has_workspace_presentation: true,
            workspace_alpha: 0.5,
            moving_from_monitor: true,
            workspace_visible: false,
            move_to_workspace: 0.25,
            ..WindowPresentationState::default()
        };
        let p = resolve_window_presentation(&state);
        assert_eq!(p.fade_alpha, 0.25);
    }

    #[test]
    fn invisible_unless_animating() {
        let state = WindowPresentationState {
            fade: 0.0,
            ..WindowPresentationState::default()
        };
        assert!(!resolve_window_presentation(&state).alpha_visible);
        let animating = WindowPresentationState {
            alpha_animating: true,
            ..state
        };
        assert!(resolve_window_presentation(&animating).alpha_visible);
    }

    #[test]
    fn workspace_scene_and_snapshot() {
        let state = WindowPresentationState {
            fade: 0.5,
            fullscreen: 0.5,
            floating_offset: Vector2D::new(1.0, 2.0),
            floating_offset_from_workspace: true,
            ..WindowPresentationState::default()
        };
        let p = resolve_window_presentation_mode(&state, SceneMode::WorkspaceWindows);
        assert!(p.workspace_scene);
        assert_eq!(p.floating_offset, Vector2D::default());
        assert_eq!(p.fade_alpha, 0.25);
        let snap = resolve_window_snapshot_presentation(p);
        assert_eq!(snap.fade_alpha, 1.0);
        let monitor = resolve_window_snapshot_presentation(resolve_window_presentation(&state));
        assert_eq!(monitor.fade_alpha, 0.25);
    }
}
