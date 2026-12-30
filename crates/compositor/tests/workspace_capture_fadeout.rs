// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section 7.
//
// A failure reported by the test framebuffer is a panic. Float comparisons are
// within four ULPs of f32 through `float_eq`. `IFadeout` derives from
// `IGeometric` here (its geometry is unused by these checks and answers zero).

use hyperwm_compositor::desktop::desktop_types::MonitorWp;
use hyperwm_compositor::desktop::state::fadeout::{
    FadeoutBase, FadeoutPlane, FadeoutSource, FadeoutSourceInfo, IFadeout,
};
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::scene::scene_selection::{SceneMode, scene_selects_fadeout};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::window_render_presentation::{
    WindowPresentationState, resolve_window_presentation, resolve_window_presentation_mode,
    resolve_window_snapshot_presentation,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::upcast;

/// gtest's `EXPECT_FLOAT_EQ`: equal within four units in the last place.
fn float_eq(a: f32, b: f32) -> bool {
    if a == b {
        return true;
    }
    let (ia, ib) = (a.to_bits() as i32, b.to_bits() as i32);
    let (ia, ib) = (
        if ia < 0 { i32::MIN - ia } else { ia },
        if ib < 0 { i32::MIN - ib } else { ib },
    );
    (ia as i64 - ib as i64).abs() <= 4
}

/// The test framebuffer of the fadeout tests.
#[derive(Default)]
struct WorkspaceFadeoutTestFramebuffer {
    base: FramebufferBase,
}

impl Object for WorkspaceFadeoutTestFramebuffer {}
hyperwm_utils::impl_castable!(WorkspaceFadeoutTestFramebuffer: dyn IFramebuffer);

impl IFramebuffer for WorkspaceFadeoutTestFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }
    fn release(&self) {}
    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        panic!("Unexpected snapshot readback");
    }
    fn bind(&self) {
        panic!("Unexpected snapshot bind");
    }
    fn add_stencil(&self, _: Sp<dyn ITexture>) {
        panic!("Unexpected stencil allocation");
    }
    fn internal_alloc(&self, _: i32, _: i32, _: DrmFormatCode) -> bool {
        panic!("Unexpected snapshot allocation");
    }
}

fn framebuffer() -> Sp<dyn IFramebuffer> {
    upcast!(
        make_shared(WorkspaceFadeoutTestFramebuffer::default()),
        dyn IFramebuffer
    )
}

/// A test fadeout of a workspace capture.
struct WorkspaceCaptureTestFadeout {
    base: FadeoutBase,
    plane: FadeoutPlane,
}

impl WorkspaceCaptureTestFadeout {
    fn new(
        plane: FadeoutPlane,
        source: FadeoutSourceInfo,
        monitor_snapshot: Sp<dyn IFramebuffer>,
        workspace_snapshot: Sp<dyn IFramebuffer>,
    ) -> WorkspaceCaptureTestFadeout {
        let base = FadeoutBase::default();
        base.source.set(source);
        base.framebuffer.set(monitor_snapshot);
        base.workspace_framebuffer.set(workspace_snapshot);
        WorkspaceCaptureTestFadeout { base, plane }
    }
}

impl Object for WorkspaceCaptureTestFadeout {}
hyperwm_utils::impl_castable!(WorkspaceCaptureTestFadeout: dyn IFadeout, dyn IGeometric);

impl IGeometric for WorkspaceCaptureTestFadeout {
    fn position(&self, _: GeometricValueType) -> Vector2D {
        Vector2D::default()
    }
    fn size(&self, _: GeometricValueType) -> Vector2D {
        Vector2D::default()
    }
    fn geometric_box(&self, _: GeometricValueType) -> CBox {
        CBox::default()
    }
}

impl IFadeout for WorkspaceCaptureTestFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }
    fn monitor(&self) -> MonitorWp {
        Wp::null()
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
        0.5
    }
    fn done(&self) -> bool {
        false
    }
}

fn window_source() -> FadeoutSourceInfo {
    FadeoutSourceInfo {
        type_: FadeoutSource::Window,
        ..FadeoutSourceInfo::default()
    }
}

#[test]
fn workspace_capture_fadeout_window_and_window_popup_snapshots_never_cross_scenes() {
    let monitor_snapshot = framebuffer();
    let workspace_snapshot = framebuffer();

    for plane in [
        FadeoutPlane::WindowTiled,
        FadeoutPlane::WindowFloating,
        FadeoutPlane::WindowOverFullscreen,
        FadeoutPlane::Popup,
    ] {
        for monitor_available in [false, true] {
            for workspace_available in [false, true] {
                let fadeout = WorkspaceCaptureTestFadeout::new(
                    plane,
                    window_source(),
                    if monitor_available {
                        monitor_snapshot.clone()
                    } else {
                        Sp::null()
                    },
                    if workspace_available {
                        workspace_snapshot.clone()
                    } else {
                        Sp::null()
                    },
                );
                let expected_monitor = if monitor_available {
                    monitor_snapshot.clone()
                } else {
                    Sp::null()
                };
                assert!(fadeout.framebuffer() == expected_monitor);
                assert!(fadeout.framebuffer_mode(SceneMode::Monitor) == fadeout.framebuffer());
                for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
                    let expected = if workspace_available {
                        workspace_snapshot.clone()
                    } else {
                        Sp::null()
                    };
                    assert!(
                        fadeout.framebuffer_mode(mode) == expected,
                        "{plane:?} {mode:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn workspace_capture_fadeout_missing_neutral_snapshot_omits_pinned_window_and_popup_even_in_shell_mode()
 {
    let monitor_snapshot = framebuffer();
    for plane in [
        FadeoutPlane::WindowFloating,
        FadeoutPlane::WindowOverFullscreen,
        FadeoutPlane::Popup,
    ] {
        let fadeout = WorkspaceCaptureTestFadeout::new(
            plane,
            FadeoutSourceInfo {
                type_: FadeoutSource::Window,
                pinned: true,
                ..FadeoutSourceInfo::default()
            },
            monitor_snapshot.clone(),
            Sp::null(),
        );
        let source = fadeout.source();
        assert!(scene_selects_fadeout(
            SceneMode::WorkspaceWithShell,
            source.type_,
            false,
            source.pinned
        ));
        assert!(
            !fadeout
                .framebuffer_mode(SceneMode::WorkspaceWithShell)
                .valid()
        );
        assert!(fadeout.framebuffer_mode(SceneMode::Monitor) == monitor_snapshot);
    }
}

#[test]
fn workspace_capture_fadeout_shell_layers_and_layer_popups_keep_live_snapshots() {
    let monitor_snapshot = framebuffer();
    let workspace_snapshot = framebuffer();
    for plane in [
        FadeoutPlane::LayerBackground,
        FadeoutPlane::LayerBottom,
        FadeoutPlane::LayerTop,
        FadeoutPlane::LayerOverlay,
        FadeoutPlane::Popup,
    ] {
        let fadeout = WorkspaceCaptureTestFadeout::new(
            plane,
            FadeoutSourceInfo {
                type_: FadeoutSource::Layer,
                ..FadeoutSourceInfo::default()
            },
            monitor_snapshot.clone(),
            workspace_snapshot.clone(),
        );
        assert!(fadeout.framebuffer() == monitor_snapshot);
        assert!(fadeout.framebuffer_mode(SceneMode::Monitor) == monitor_snapshot);
        assert!(fadeout.framebuffer_mode(SceneMode::WorkspaceWithShell) == monitor_snapshot);
        assert!(
            !fadeout
                .framebuffer_mode(SceneMode::WorkspaceWindows)
                .valid()
        );
    }
}

#[test]
fn workspace_capture_fadeout_unclassified_popup_does_not_expose_either_snapshot_to_workspace_scenes()
 {
    let monitor_snapshot = framebuffer();
    let workspace_snapshot = framebuffer();
    let fadeout = WorkspaceCaptureTestFadeout::new(
        FadeoutPlane::Popup,
        FadeoutSourceInfo::default(),
        monitor_snapshot.clone(),
        workspace_snapshot,
    );
    assert!(fadeout.framebuffer_mode(SceneMode::Monitor) == monitor_snapshot);
    assert!(
        !fadeout
            .framebuffer_mode(SceneMode::WorkspaceWindows)
            .valid()
    );
    assert!(
        !fadeout
            .framebuffer_mode(SceneMode::WorkspaceWithShell)
            .valid()
    );
}

#[test]
fn workspace_capture_fadeout_snapshot_and_origin_survive_producer_lifetime() {
    for plane in [FadeoutPlane::WindowFloating, FadeoutPlane::Popup] {
        let monitor_snapshot: Wp<dyn IFramebuffer>;
        let workspace_snapshot: Wp<dyn IFramebuffer>;
        let mut fadeout: Up<WorkspaceCaptureTestFadeout>;
        {
            let monitor = framebuffer();
            let workspace = framebuffer();
            let mut source = FadeoutSourceInfo {
                type_: FadeoutSource::Window,
                pinned: true,
                no_screen_share: true,
                ..FadeoutSourceInfo::default()
            };
            monitor_snapshot = monitor.downgrade();
            workspace_snapshot = workspace.downgrade();
            fadeout = make_unique(WorkspaceCaptureTestFadeout::new(
                plane,
                source.clone(),
                monitor,
                workspace,
            ));
            source = FadeoutSourceInfo::default();
            drop(source);
        }

        assert!(!monitor_snapshot.expired());
        assert!(!workspace_snapshot.expired());
        assert!(fadeout.framebuffer_mode(SceneMode::Monitor) == monitor_snapshot.lock());
        assert!(
            fadeout.framebuffer_mode(SceneMode::WorkspaceWithShell) == workspace_snapshot.lock()
        );
        assert_eq!(fadeout.source().type_, FadeoutSource::Window);
        assert!(fadeout.source().pinned);
        assert!(fadeout.source().no_screen_share);

        let ctx = RenderContext::new();
        ctx.rendering_capture.set(true);
        assert!(!ctx.should_render_content(fadeout.source().no_screen_share));
        ctx.rendering_capture.set(false);
        assert!(ctx.should_render_content(fadeout.source().no_screen_share));

        fadeout.reset();
        assert!(monitor_snapshot.expired());
        assert!(workspace_snapshot.expired());
    }
}

#[test]
fn workspace_capture_fadeout_neutral_only_snapshot_is_retained_without_exposing_it_to_monitor_rendering()
 {
    let workspace_snapshot: Wp<dyn IFramebuffer>;
    {
        let mut snapshot = framebuffer();
        workspace_snapshot = snapshot.downgrade();
        let fadeout = WorkspaceCaptureTestFadeout::new(
            FadeoutPlane::Popup,
            window_source(),
            Sp::null(),
            snapshot.clone(),
        );
        snapshot.reset();
        assert!(!workspace_snapshot.expired());
        assert!(!fadeout.framebuffer().valid());
        assert!(!fadeout.framebuffer_mode(SceneMode::Monitor).valid());
        assert!(fadeout.framebuffer_mode(SceneMode::WorkspaceWindows) == workspace_snapshot.lock());
    }
    assert!(workspace_snapshot.expired());
}

#[test]
fn workspace_capture_fadeout_inactive_window_snapshot_applies_fade_only_on_replay() {
    let state = WindowPresentationState {
        workspace_offset: Vector2D::new(1920.0, -1080.0),
        floating_offset: Vector2D::new(37.0, 23.0),
        workspace_alpha: 0.0,
        fade: 0.8,
        active: 0.75,
        fullscreen: 0.6,
        layout: 0.5,
        move_to_workspace: 0.0,
        move_from_workspace: 0.0,
        has_workspace_presentation: true,
        workspace_offset_animating: true,
        workspace_visible: false,
        floating_offset_from_workspace: true,
        ..WindowPresentationState::default()
    };
    let monitor = resolve_window_presentation(&state);
    assert!(!monitor.alpha_visible);

    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        let live = resolve_window_presentation_mode(&state, mode);
        let snapshot = resolve_window_snapshot_presentation(live);
        assert!(snapshot.workspace_scene);
        assert!(snapshot.alpha_visible);
        assert_eq!(snapshot.workspace_offset, Vector2D::default());
        assert_eq!(snapshot.floating_offset, Vector2D::default());
        assert!(float_eq(snapshot.workspace_alpha, 1.0));
        assert!(float_eq(snapshot.alpha, state.active));
        assert!(float_eq(snapshot.fade_alpha, 1.0));
        assert!(!snapshot.workspace_offset_animating);
        // Replay starts at the window's fade/fullscreen/layout product (0.24), not its square.
        assert!(float_eq(live.fade_alpha, 0.24), "{}", live.fade_alpha);
        assert!(float_eq(
            snapshot.alpha * snapshot.fade_alpha * live.fade_alpha,
            0.18
        ));
        assert_eq!(resolve_window_presentation_mode(&state, mode), live);
        assert_eq!(resolve_window_presentation(&state), monitor);
    }
}

#[test]
fn workspace_capture_fadeout_snapshot_normalization_preserves_original_visibility_and_active_opacity()
 {
    type Channel = fn(&mut WindowPresentationState) -> &mut f32;
    let channels: [Channel; 4] = [
        |s| &mut s.fade,
        |s| &mut s.active,
        |s| &mut s.fullscreen,
        |s| &mut s.layout,
    ];
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        for channel in channels {
            for animating in [false, true] {
                let mut state = WindowPresentationState {
                    active: 0.75,
                    alpha_animating: animating,
                    ..WindowPresentationState::default()
                };
                *channel(&mut state) = 0.0;
                let live = resolve_window_presentation_mode(&state, mode);
                let snapshot = resolve_window_snapshot_presentation(live);
                assert_eq!(snapshot.alpha_visible, animating);
                assert_eq!(snapshot.alpha_visible, live.alpha_visible);
                assert!(float_eq(snapshot.alpha, state.active));
                assert!(float_eq(snapshot.fade_alpha, 1.0));
                assert_eq!(resolve_window_presentation_mode(&state, mode), live);
            }
        }
    }
}

#[test]
fn workspace_capture_fadeout_snapshot_normalization_preserves_window_local_presentation() {
    for mode in [SceneMode::WorkspaceWindows, SceneMode::WorkspaceWithShell] {
        let state = WindowPresentationState {
            workspace_offset: Vector2D::new(1920.0, -1080.0),
            floating_offset: Vector2D::new(37.0, 23.0),
            workspace_alpha: 0.25,
            fade: 0.8,
            active: 0.75,
            fullscreen: 0.6,
            layout: 0.5,
            has_workspace_presentation: true,
            workspace_offset_animating: true,
            ..WindowPresentationState::default()
        };
        let live = resolve_window_presentation_mode(&state, mode);
        let mut snapshot = resolve_window_snapshot_presentation(live);
        assert_eq!(snapshot.floating_offset, state.floating_offset);
        assert!(float_eq(snapshot.fade_alpha, 1.0));
        snapshot.fade_alpha = live.fade_alpha;
        assert_eq!(snapshot, live);
    }
}

#[test]
fn workspace_capture_fadeout_monitor_snapshot_presentation_is_unchanged() {
    for visible in [false, true] {
        for animating in [false, true] {
            let state = WindowPresentationState {
                workspace_offset: Vector2D::new(1920.0, -1080.0),
                floating_offset: Vector2D::new(37.0, 23.0),
                workspace_alpha: 0.25,
                fade: 0.8,
                active: 0.75,
                fullscreen: 0.6,
                layout: 0.5,
                move_to_workspace: 0.0,
                move_from_workspace: 0.3,
                has_workspace_presentation: true,
                workspace_offset_animating: true,
                moving_from_monitor: true,
                workspace_visible: visible,
                alpha_animating: animating,
                ..WindowPresentationState::default()
            };
            let monitor = resolve_window_presentation(&state);
            assert_eq!(resolve_window_snapshot_presentation(monitor), monitor);
        }
    }
}
