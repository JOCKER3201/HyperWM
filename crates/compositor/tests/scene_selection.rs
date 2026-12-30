// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.
//
// `scene_selects_fadeout` takes its `pinned_on_monitor` argument (false by
// default) explicitly. The test fadeout implements `IFadeout` with an embedded
// `GeometricAnimated` (the fadeout's base); its constructor stores the source in
// `FadeoutBase::source`.

use hyperwm_compositor::desktop::desktop_types::MonitorWp;
use hyperwm_compositor::desktop::state::fadeout::{
    FadeoutBase, FadeoutPlane, FadeoutSource, FadeoutSourceInfo, IFadeout,
};
use hyperwm_compositor::desktop::view::types::geometric_animated::GeometricAnimated;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::scene::scene_selection::{
    SceneMode, SceneWindowState, scene_fadeout_plane, scene_includes_shell, scene_selects_fadeout,
    scene_selects_window,
};
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::Object;

#[test]
fn scene_selection_shell_is_independent_of_workspace_membership() {
    assert!(scene_includes_shell(SceneMode::Monitor));
    assert!(!scene_includes_shell(SceneMode::WorkspaceWindows));
    assert!(scene_includes_shell(SceneMode::WorkspaceWithShell));
}

#[test]
fn scene_selection_workspace_modes_require_mapped_non_hidden_members() {
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        for mapped in [false, true] {
            for hidden in [false, true] {
                for member in [false, true] {
                    for visible in [false, true] {
                        let window = SceneWindowState {
                            mapped,
                            hidden,
                            belongs_to_workspace: member,
                            monitor_visible: visible,
                            ..SceneWindowState::default()
                        };
                        assert_eq!(
                            scene_selects_window(mode, &window),
                            mapped && !hidden && member,
                            "shell={} mapped={mapped} hidden={hidden} member={member} visible={visible}",
                            scene_includes_shell(mode)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn scene_selection_monitor_mode_preserves_visibility_selection() {
    for mapped in [false, true] {
        for hidden in [false, true] {
            for member in [false, true] {
                for visible in [false, true] {
                    let window = SceneWindowState {
                        mapped,
                        hidden,
                        belongs_to_workspace: member,
                        monitor_visible: visible,
                        ..SceneWindowState::default()
                    };
                    assert_eq!(scene_selects_window(SceneMode::Monitor, &window), visible);
                }
            }
        }
    }
}

#[test]
fn scene_selection_missing_membership_is_not_eligible() {
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        assert!(!scene_selects_window(mode, &SceneWindowState::default()));
        assert!(!scene_selects_window(
            mode,
            &SceneWindowState {
                mapped: true,
                monitor_visible: true,
                ..SceneWindowState::default()
            }
        ));
    }
}

#[test]
fn scene_selection_shell_includes_only_mapped_non_hidden_floating_pinned_windows_on_their_owner_monitor()
 {
    for mapped in [false, true] {
        for hidden in [false, true] {
            for floating in [false, true] {
                for pinned in [false, true] {
                    for owner_monitor in [false, true] {
                        let window = SceneWindowState {
                            mapped,
                            hidden,
                            floating,
                            pinned,
                            on_owner_monitor: owner_monitor,
                            ..SceneWindowState::default()
                        };
                        assert_eq!(
                            scene_selects_window(SceneMode::WorkspaceWithShell, &window),
                            mapped && !hidden && floating && pinned && owner_monitor
                        );
                        assert!(!scene_selects_window(SceneMode::WorkspaceWindows, &window));
                        assert!(!scene_selects_window(SceneMode::Monitor, &window));
                    }
                }
            }
        }
    }
}

#[test]
fn scene_selection_pinned_workspace_members_still_require_mapping_and_non_hidden_state() {
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        for mapped in [false, true] {
            for hidden in [false, true] {
                let window = SceneWindowState {
                    mapped,
                    hidden,
                    belongs_to_workspace: true,
                    floating: true,
                    pinned: true,
                    on_owner_monitor: true,
                    ..SceneWindowState::default()
                };
                assert_eq!(scene_selects_window(mode, &window), mapped && !hidden);
            }
        }
    }
}

#[test]
fn scene_selection_pinned_window_and_popup_origins_survive_workspace_changes() {
    for member in [false, true] {
        assert!(scene_selects_fadeout(
            SceneMode::WorkspaceWithShell,
            FadeoutSource::Window,
            member,
            true
        ));
        assert_eq!(
            scene_selects_fadeout(
                SceneMode::WorkspaceWindows,
                FadeoutSource::Window,
                member,
                true
            ),
            member
        );
        assert!(scene_selects_fadeout(
            SceneMode::Monitor,
            FadeoutSource::Window,
            member,
            true
        ));
        assert!(!scene_selects_fadeout(
            SceneMode::WorkspaceWithShell,
            FadeoutSource::Unknown,
            member,
            true
        ));
    }
}

#[test]
fn scene_selection_pinned_fadeouts_use_one_pass_regardless_of_source_or_target_fullscreen_state() {
    for plane in [
        FadeoutPlane::WindowFloating,
        FadeoutPlane::WindowOverFullscreen,
    ] {
        for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
            assert_eq!(
                scene_fadeout_plane(mode, plane, true),
                FadeoutPlane::WindowPinned
            );
            assert_eq!(scene_fadeout_plane(mode, plane, false), plane);
        }
        assert_eq!(scene_fadeout_plane(SceneMode::Monitor, plane, true), plane);
    }
    for mode in [
        SceneMode::Monitor,
        SceneMode::WorkspaceWindows,
        SceneMode::WorkspaceWithShell,
    ] {
        assert_eq!(
            scene_fadeout_plane(mode, FadeoutPlane::Popup, true),
            FadeoutPlane::Popup
        );
        assert_eq!(
            scene_fadeout_plane(mode, FadeoutPlane::WindowTiled, true),
            FadeoutPlane::WindowTiled
        );
    }
}

#[test]
fn scene_selection_window_fadeouts_require_matching_workspace_in_both_modes() {
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        assert!(scene_selects_fadeout(
            mode,
            FadeoutSource::Window,
            true,
            false
        ));
        assert!(!scene_selects_fadeout(
            mode,
            FadeoutSource::Window,
            false,
            false
        ));
    }
}

#[test]
fn scene_selection_layer_fadeouts_require_shell_mode() {
    for member in [false, true] {
        assert!(!scene_selects_fadeout(
            SceneMode::WorkspaceWindows,
            FadeoutSource::Layer,
            member,
            false
        ));
        assert!(scene_selects_fadeout(
            SceneMode::WorkspaceWithShell,
            FadeoutSource::Layer,
            member,
            false
        ));
    }
}

#[test]
fn scene_selection_unknown_fadeout_sources_are_excluded() {
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        for member in [false, true] {
            assert!(!scene_selects_fadeout(
                mode,
                FadeoutSource::Unknown,
                member,
                false
            ));
        }
    }
}

#[test]
fn scene_selection_monitor_fadeout_policy_adds_no_restrictions() {
    for source in [
        FadeoutSource::Unknown,
        FadeoutSource::Window,
        FadeoutSource::Layer,
    ] {
        for member in [false, true] {
            assert!(scene_selects_fadeout(
                SceneMode::Monitor,
                source,
                member,
                false
            ));
        }
    }
}

/// A test fadeout that carries its source.
struct SourceTestFadeout {
    base: FadeoutBase,
    geometric: GeometricAnimated,
    plane: FadeoutPlane,
}

impl SourceTestFadeout {
    /// Creates a fadeout on `plane` with `source` (an empty source by default).
    fn new(plane: FadeoutPlane, source: &FadeoutSourceInfo) -> SourceTestFadeout {
        let fadeout = SourceTestFadeout {
            base: FadeoutBase::default(),
            geometric: GeometricAnimated::new(),
            plane,
        };
        fadeout.base.source.set(source.clone());
        fadeout
    }
}

impl Object for SourceTestFadeout {}
hyperwm_compositor::impl_geometric_animated!(SourceTestFadeout, geometric);
hyperwm_utils::impl_castable!(
    SourceTestFadeout: dyn IFadeout,
    dyn hyperwm_compositor::desktop::view::types::geometric::IGeometric
);

impl IFadeout for SourceTestFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }
    fn monitor(&self) -> MonitorWp {
        MonitorWp::null()
    }
    fn plane(&self) -> FadeoutPlane {
        self.plane
    }
    fn z_index(&self) -> i32 {
        0
    }
    fn render_box(&self) -> CBox {
        CBox::default()
    }
    fn alpha(&self) -> f32 {
        1.0
    }
    fn done(&self) -> bool {
        false
    }
}

#[test]
fn scene_selection_unowned_window_fadeouts_do_not_become_shell() {
    for plane in [
        FadeoutPlane::WindowTiled,
        FadeoutPlane::WindowFloating,
        FadeoutPlane::WindowOverFullscreen,
    ] {
        let fadeout = SourceTestFadeout::new(plane, &FadeoutSourceInfo::default());
        let source = fadeout.source();
        assert_eq!(source.type_, FadeoutSource::Window);
        assert!(!source.workspace.valid());
        assert!(!scene_selects_fadeout(
            SceneMode::WorkspaceWithShell,
            source.type_,
            false,
            false
        ));
    }
}

#[test]
fn scene_selection_fadeout_planes_distinguish_layers_from_unclassified_popups() {
    for plane in [
        FadeoutPlane::LayerBackground,
        FadeoutPlane::LayerBottom,
        FadeoutPlane::LayerTop,
        FadeoutPlane::LayerOverlay,
    ] {
        let fadeout = SourceTestFadeout::new(plane, &FadeoutSourceInfo::default());
        assert_eq!(fadeout.source().type_, FadeoutSource::Layer);
    }

    let popup = SourceTestFadeout::new(FadeoutPlane::Popup, &FadeoutSourceInfo::default());
    assert_eq!(popup.source().type_, FadeoutSource::Unknown);
    assert!(!popup.source().workspace.valid());
}

#[test]
fn scene_selection_stored_origin_preserves_pinned_window_and_popup_selection_without_a_live_owner()
{
    for plane in [
        FadeoutPlane::WindowFloating,
        FadeoutPlane::WindowOverFullscreen,
        FadeoutPlane::Popup,
    ] {
        let fadeout = SourceTestFadeout::new(
            plane,
            &FadeoutSourceInfo {
                type_: FadeoutSource::Window,
                pinned: true,
                ..FadeoutSourceInfo::default()
            },
        );
        let source = fadeout.source();
        assert_eq!(source.type_, FadeoutSource::Window);
        assert!(source.pinned);
        assert!(!source.workspace.valid());
        assert!(scene_selects_fadeout(
            SceneMode::WorkspaceWithShell,
            source.type_,
            false,
            source.pinned
        ));
        assert!(!scene_selects_fadeout(
            SceneMode::WorkspaceWindows,
            source.type_,
            false,
            source.pinned
        ));
    }
}

#[test]
fn scene_selection_fadeout_privacy_persists_for_window_layer_and_popup_origins() {
    let ctx = RenderContext::new();
    for type_ in [FadeoutSource::Window, FadeoutSource::Layer] {
        for plane in [
            FadeoutPlane::WindowFloating,
            FadeoutPlane::LayerTop,
            FadeoutPlane::Popup,
        ] {
            for no_screen_share in [false, true] {
                let origin = FadeoutSourceInfo {
                    type_,
                    no_screen_share,
                    ..FadeoutSourceInfo::default()
                };
                let fadeout = SourceTestFadeout::new(plane, &origin);
                // the caller's origin is reset (`origin = {}`): the fadeout keeps its copy
                drop(origin);
                assert_eq!(fadeout.source().type_, type_);
                assert_eq!(fadeout.source().no_screen_share, no_screen_share);
                ctx.rendering_capture.set(true);
                assert_eq!(
                    ctx.should_render_content(fadeout.source().no_screen_share),
                    !no_screen_share
                );
                ctx.rendering_capture.set(false);
                assert!(ctx.should_render_content(fadeout.source().no_screen_share));
            }
        }
    }
}
