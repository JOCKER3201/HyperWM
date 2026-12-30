// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
//
// Float comparisons are within four ULPs. The alpha channel of the presentation
// state under test (one at a time) is selected with a setter closure.

use hyperwm_compositor::helpers::motion_blur::Tracker;
use hyperwm_compositor::render::pass::shadow_pass_element::ShadowData;
use hyperwm_compositor::render::pass::surface_pass_element::SurfaceRenderData;
use hyperwm_compositor::render::pass::transformed_window_pass_element::TransformedWindowData;
use hyperwm_compositor::render::scene::scene_selection::SceneMode;
use hyperwm_compositor::render::window_render_presentation::{
    WindowPresentationState, resolve_window_presentation, resolve_window_presentation_mode,
};
use hyperwm_utils::math::{CBox, Vector2D};

/// gtest's `EXPECT_FLOAT_EQ`: equal within four units in the last place.
fn float_eq(a: f32, b: f32) -> bool {
    if a == b {
        return true;
    }
    if a.is_nan() || b.is_nan() || a.signum() != b.signum() {
        return false;
    }
    (a.to_bits() as i64 - b.to_bits() as i64).abs() <= 4
}

macro_rules! assert_float_eq {
    ($a:expr, $b:expr) => {{
        let (a, b): (f32, f32) = ($a, $b);
        assert!(float_eq(a, b), "{a} != {b}");
    }};
}

#[test]
fn window_render_presentation_monitor_preserves_workspace_and_transfer_alpha_rules() {
    for present in [false, true] {
        for pinned in [false, true] {
            for moving in [false, true] {
                for visible in [false, true] {
                    let state = WindowPresentationState {
                        workspace_offset: Vector2D::new(37.0, 23.0),
                        floating_offset: Vector2D::new(7.0, 11.0),
                        workspace_alpha: 0.25,
                        fade: 0.8,
                        active: 0.75,
                        fullscreen: 0.6,
                        layout: 0.5,
                        move_to_workspace: 0.4,
                        move_from_workspace: 0.3,
                        has_workspace_presentation: present,
                        workspace_offset_animating: true,
                        pinned,
                        moving_from_monitor: moving,
                        workspace_visible: visible,
                        ..WindowPresentationState::default()
                    };
                    let result = resolve_window_presentation(&state);
                    let transfer = moving && !visible;
                    assert_eq!(
                        result.workspace_offset,
                        if present && !pinned {
                            state.workspace_offset
                        } else {
                            Vector2D::default()
                        }
                    );
                    assert_eq!(
                        result.floating_offset,
                        if present {
                            state.floating_offset
                        } else {
                            Vector2D::default()
                        }
                    );
                    assert_float_eq!(result.workspace_alpha, if present { 0.25 } else { 1.0 });
                    assert_float_eq!(result.alpha, 0.75);
                    assert_float_eq!(
                        result.fade_alpha,
                        0.8 * 0.6
                            * 0.5
                            * (if !present || pinned || transfer {
                                1.0
                            } else {
                                0.25
                            })
                            * (if transfer { 0.4 } else { 1.0 })
                            * 0.3
                    );
                    assert_eq!(result.workspace_offset_animating, present);
                    assert!(result.alpha_visible);
                }
            }
        }
    }
}

#[test]
fn window_render_presentation_monitor_retains_early_window_alpha_rejection() {
    let mut state = WindowPresentationState {
        move_to_workspace: 0.0,
        ..WindowPresentationState::default()
    };
    // The monitor guard includes transfer channels even when the draw's fade does not.
    let result = resolve_window_presentation(&state);
    assert!(!result.alpha_visible);
    assert_float_eq!(result.fade_alpha, 1.0);
    state.alpha_animating = true;
    assert!(resolve_window_presentation(&state).alpha_visible);

    let state = WindowPresentationState {
        workspace_alpha: 0.0,
        has_workspace_presentation: true,
        ..WindowPresentationState::default()
    };
    let result = resolve_window_presentation(&state);
    assert!(result.alpha_visible);
    assert_float_eq!(result.fade_alpha, 0.0);
}

#[test]
fn window_render_presentation_absent_and_neutral_workspace_retain_different_displacement() {
    let mut state = WindowPresentationState {
        floating_offset: Vector2D::new(7.0, 11.0),
        ..WindowPresentationState::default()
    };
    assert_eq!(
        resolve_window_presentation(&state).floating_offset,
        Vector2D::default()
    );
    state.has_workspace_presentation = true;
    assert_eq!(
        resolve_window_presentation(&state).floating_offset,
        state.floating_offset
    );
}

#[test]
fn window_render_presentation_deferred_carriers_own_resolved_values() {
    let mut state = WindowPresentationState {
        workspace_offset: Vector2D::new(37.0, 23.0),
        floating_offset: Vector2D::new(7.0, 11.0),
        workspace_alpha: 0.25,
        has_workspace_presentation: true,
        workspace_offset_animating: true,
        ..WindowPresentationState::default()
    };
    let mut presentation = resolve_window_presentation(&state);
    let original = presentation;
    let mut surface = SurfaceRenderData::default();
    let mut shadow = ShadowData::default();
    let mut transformed = TransformedWindowData::default();
    surface.workspace_presentation = presentation;
    shadow.presentation = presentation;
    transformed.workspace_presentation = presentation;

    state = WindowPresentationState::default();
    presentation = resolve_window_presentation(&state);
    assert_ne!(presentation, original);
    assert_eq!(surface.workspace_presentation, original);
    assert_eq!(shadow.presentation, original);
    assert_eq!(transformed.workspace_presentation, original);
}

#[test]
fn window_render_presentation_isolated_modes_ignore_switch_and_transfer_state() {
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        for workspace_alpha in [0.0f32, 0.25, 1.0] {
            for move_to in [0.0f32, 0.4, 1.0] {
                for move_from in [0.0f32, 0.3, 1.0] {
                    for visible in [false, true] {
                        let state = WindowPresentationState {
                            workspace_offset: Vector2D::new(1920.0, -1080.0),
                            floating_offset: Vector2D::new(37.0, 23.0),
                            workspace_alpha,
                            fade: 0.8,
                            active: 0.75,
                            fullscreen: 0.6,
                            layout: 0.5,
                            move_to_workspace: move_to,
                            move_from_workspace: move_from,
                            has_workspace_presentation: true,
                            workspace_offset_animating: true,
                            moving_from_monitor: true,
                            workspace_visible: visible,
                            floating_offset_from_workspace: true,
                            ..WindowPresentationState::default()
                        };
                        let result = resolve_window_presentation_mode(&state, mode);
                        assert_eq!(result.workspace_offset, Vector2D::default());
                        assert_eq!(result.floating_offset, Vector2D::default());
                        assert_float_eq!(result.workspace_alpha, 1.0);
                        assert_float_eq!(result.alpha, 0.75);
                        assert_float_eq!(result.fade_alpha, 0.8 * 0.6 * 0.5);
                        assert!(!result.workspace_offset_animating);
                        assert!(result.alpha_visible);
                    }
                }
            }
        }
    }
}

#[test]
fn window_render_presentation_isolated_modes_retain_each_window_alpha_channel() {
    let channels: [fn(&mut WindowPresentationState, f32); 4] = [
        |s, v| s.fade = v,
        |s, v| s.active = v,
        |s, v| s.fullscreen = v,
        |s, v| s.layout = v,
    ];
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        for channel in channels {
            for alpha in [0.0f32, 0.25, 1.0] {
                let mut state = WindowPresentationState {
                    workspace_alpha: 0.0,
                    move_to_workspace: 0.0,
                    move_from_workspace: 0.0,
                    has_workspace_presentation: true,
                    ..WindowPresentationState::default()
                };
                channel(&mut state, alpha);
                let result = resolve_window_presentation_mode(&state, mode);
                assert_float_eq!(result.alpha * result.fade_alpha, alpha);
                assert_eq!(result.alpha_visible, alpha != 0.0);
                state.alpha_animating = true;
                assert!(resolve_window_presentation_mode(&state, mode).alpha_visible);
            }
        }
    }
}

#[test]
fn window_render_presentation_isolated_modes_preserve_window_displacement_including_pinned_windows()
{
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        for pinned in [false, true] {
            let mut state = WindowPresentationState {
                workspace_offset: Vector2D::new(1920.0, 0.0),
                floating_offset: Vector2D::new(7.0, 11.0),
                workspace_alpha: 0.25,
                has_workspace_presentation: true,
                pinned,
                ..WindowPresentationState::default()
            };
            assert_eq!(
                resolve_window_presentation_mode(&state, mode).floating_offset,
                state.floating_offset
            );
            state.floating_offset_from_workspace = true;
            assert_eq!(
                resolve_window_presentation_mode(&state, mode).floating_offset,
                Vector2D::default()
            );
            assert_eq!(
                resolve_window_presentation(&state).floating_offset,
                state.floating_offset
            );
        }
    }
}

#[test]
fn window_render_presentation_isolated_resolution_does_not_change_live_presentation() {
    let state = WindowPresentationState {
        workspace_offset: Vector2D::new(37.0, 23.0),
        floating_offset: Vector2D::new(7.0, 11.0),
        workspace_alpha: 0.25,
        active: 0.75,
        move_to_workspace: 0.0,
        move_from_workspace: 0.0,
        has_workspace_presentation: true,
        workspace_offset_animating: true,
        floating_offset_from_workspace: true,
        ..WindowPresentationState::default()
    };
    let before = resolve_window_presentation(&state);
    let isolated = resolve_window_presentation_mode(&state, SceneMode::WorkspaceWindows);
    assert_ne!(before, isolated);
    assert_eq!(resolve_window_presentation(&state), before);
    assert_eq!(
        resolve_window_presentation_mode(&state, SceneMode::WorkspaceWithShell),
        isolated
    );
}

#[test]
fn window_render_presentation_motion_blur_keeps_window_motion_without_workspace_translation() {
    let mut tracker = Tracker::default();
    tracker.record(
        &CBox::new(100.0, 200.0, 300.0, 400.0),
        &CBox::new(120.0, 210.0, 300.0, 400.0),
    );
    let state = WindowPresentationState {
        workspace_offset: Vector2D::new(1920.0, 0.0),
        floating_offset: Vector2D::new(7.0, 11.0),
        has_workspace_presentation: true,
        ..WindowPresentationState::default()
    };
    let live = resolve_window_presentation(&state);
    let isolated = resolve_window_presentation_mode(&state, SceneMode::WorkspaceWindows);
    let live_motion = tracker.state(8, &(live.workspace_offset + live.floating_offset), true);
    let isolated_motion = tracker.state(
        8,
        &(isolated.workspace_offset + isolated.floating_offset),
        true,
    );
    let live_motion = live_motion.expect("live motion");
    let isolated_motion = isolated_motion.expect("isolated motion");
    assert_eq!(
        live_motion.current.pos() - live_motion.previous.pos(),
        isolated_motion.current.pos() - isolated_motion.previous.pos()
    );
    assert_eq!(
        isolated_motion.previous,
        CBox::new(107.0, 211.0, 300.0, 400.0)
    );
    assert_eq!(
        isolated_motion.current,
        CBox::new(127.0, 221.0, 300.0, 400.0)
    );
    let after = tracker
        .state(8, &(live.workspace_offset + live.floating_offset), true)
        .expect("motion after");
    assert_eq!(after.previous, live_motion.previous);
    assert_eq!(after.current, live_motion.current);
}
