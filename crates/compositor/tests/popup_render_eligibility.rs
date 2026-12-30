// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.

use hyperwm_compositor::render::scene::scene_selection::{
    SceneMode, ScenePopupState, scene_selects_popup,
};
use hyperwm_compositor::render::window_render_presentation::{
    WindowPresentationState, WindowRenderPresentation, resolve_window_presentation,
    resolve_window_presentation_mode,
};

#[test]
fn popup_render_eligibility_workspace_rendering_does_not_require_input_eligibility() {
    let popup = ScenePopupState {
        mapped: true,
        has_resource: true,
        alpha_visible: true,
        accepts_input: false,
        ..ScenePopupState::default()
    };
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        let presentation = resolve_window_presentation_mode(
            &WindowPresentationState {
                workspace_alpha: 0.0,
                has_workspace_presentation: true,
                workspace_visible: false,
                ..WindowPresentationState::default()
            },
            mode,
        );
        assert!(presentation.workspace_scene);
        assert!(scene_selects_popup(presentation.workspace_scene, &popup));
    }
    let monitor = resolve_window_presentation(&WindowPresentationState::default());
    assert!(!monitor.workspace_scene);
    assert!(!scene_selects_popup(monitor.workspace_scene, &popup));
}

#[test]
fn popup_render_eligibility_workspace_rendering_still_requires_mapped_resource_alpha_and_non_inert_popup()
 {
    for mapped in [false, true] {
        for resource in [false, true] {
            for alpha in [false, true] {
                for inert in [false, true] {
                    for input in [false, true] {
                        let popup = ScenePopupState {
                            mapped,
                            has_resource: resource,
                            alpha_visible: alpha,
                            inert,
                            accepts_input: input,
                        };
                        assert_eq!(
                            scene_selects_popup(true, &popup),
                            mapped && resource && alpha && !inert
                        );
                        assert_eq!(
                            scene_selects_popup(false, &popup),
                            mapped && resource && alpha && input
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn popup_render_eligibility_default_presentation_keeps_monitor_policy() {
    assert!(!WindowRenderPresentation::default().workspace_scene);
    assert!(!resolve_window_presentation(&WindowPresentationState::default()).workspace_scene);
    assert!(
        !resolve_window_presentation_mode(&WindowPresentationState::default(), SceneMode::Monitor)
            .workspace_scene
    );
}
