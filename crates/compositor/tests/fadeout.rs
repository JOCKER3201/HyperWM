// HyperWM's tests of src/desktop/state/fadeout and the window, layer
// and popup fadeouts (the fading-out state has its own tests in
// `fading_out_state.rs`).
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// Expected values are read off the fadeout, window fadeout, layer fadeout
// and popup fadeout implementations.

use std::cell::Cell;

use hyperwm_compositor::desktop::desktop_types::MonitorWp;
use hyperwm_compositor::desktop::state::fadeout::*;
use hyperwm_compositor::desktop::state::layer_fadeout::LayerFadeout;
use hyperwm_compositor::desktop::state::popup_fadeout::PopupFadeout;
use hyperwm_compositor::desktop::state::window_fadeout::WindowFadeout;
use hyperwm_compositor::desktop::view::types::geometric_animated::GeometricAnimated;
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::scene::scene_selection::SceneMode;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::upcast;

#[derive(Default)]
struct TestFramebuffer {
    base: FramebufferBase,
    allocs: Cell<u32>,
}

impl Object for TestFramebuffer {}
hyperwm_utils::impl_castable!(TestFramebuffer: dyn IFramebuffer);

impl IFramebuffer for TestFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }
    fn release(&self) {}
    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        false
    }
    fn bind(&self) {}
    fn add_stencil(&self, _: Sp<dyn ITexture>) {}
    fn internal_alloc(&self, _: i32, _: i32, _: DrmFormatCode) -> bool {
        self.allocs.set(self.allocs.get() + 1);
        true
    }
}

fn framebuffer() -> Sp<dyn IFramebuffer> {
    upcast!(make_shared(TestFramebuffer::default()), dyn IFramebuffer)
}

/// A fadeout whose plane and source the test chooses.
struct PlaneFadeout {
    base: FadeoutBase,
    geometric: GeometricAnimated,
    plane: FadeoutPlane,
    monitor: MonitorWp,
}

impl Object for PlaneFadeout {}
hyperwm_compositor::impl_geometric_animated!(PlaneFadeout, geometric);
hyperwm_utils::impl_castable!(
    PlaneFadeout: dyn IFadeout,
    dyn hyperwm_compositor::desktop::view::types::geometric::IGeometric
);

impl IFadeout for PlaneFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }
    fn monitor(&self) -> MonitorWp {
        self.monitor.clone()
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

fn plane_fadeout(plane: FadeoutPlane) -> PlaneFadeout {
    let f = PlaneFadeout {
        base: FadeoutBase::default(),
        geometric: GeometricAnimated::new(),
        plane,
        monitor: MonitorWp::default(),
    };
    f.base.framebuffer.set(framebuffer());
    f.base.workspace_framebuffer.set(framebuffer());
    f
}

#[test]
fn plane_order_is_the_documented_one() {
    use FadeoutPlane::*;
    let order = [
        LayerBackground,
        LayerBottom,
        WindowTiled,
        WindowFloating,
        LayerTop,
        WindowOverFullscreen,
        LayerOverlay,
        Popup,
        WindowPinned,
    ];
    for (i, p) in order.iter().enumerate() {
        assert_eq!(*p as u8, i as u8);
    }
    assert!(LayerBackground < Popup);
}

#[test]
fn effect_defaults_are_the_documented_ones() {
    let pre = FadeoutPreBlur::default();
    assert_eq!(pre.round, 0);
    assert_eq!(pre.rounding_power, 2.0);
    assert!(!pre.xray);
    assert_eq!(pre.alpha, 1.0);

    let tex = FadeoutTextureBlur::default();
    assert!(!tex.enabled);
    assert_eq!(tex.alpha, 1.0);
    assert!(!tex.force_blend);
    assert_eq!(tex.ignore_alpha, None);
    assert_eq!(tex.block_blur_optimization, None);

    let effects = FadeoutRenderEffects::default();
    assert_eq!(effects.dim_around_alpha, 0.0);
    assert!(effects.pre_blur.is_none());

    let source = FadeoutSourceInfo::default();
    assert_eq!(source.type_, FadeoutSource::Unknown);
    assert!(!source.pinned && !source.no_screen_share);
}

#[test]
fn source_falls_back_to_the_plane() {
    use FadeoutPlane::*;
    for plane in [WindowTiled, WindowFloating, WindowOverFullscreen] {
        let f = plane_fadeout(plane);
        assert_eq!(f.source().type_, FadeoutSource::Window, "{plane:?}");
    }
    for plane in [LayerBackground, LayerBottom, LayerTop, LayerOverlay] {
        let f = plane_fadeout(plane);
        assert_eq!(f.source().type_, FadeoutSource::Layer, "{plane:?}");
    }
    for plane in [Popup, WindowPinned] {
        let f = plane_fadeout(plane);
        assert_eq!(f.source().type_, FadeoutSource::Unknown, "{plane:?}");
    }
}

#[test]
fn an_explicit_source_wins_over_the_plane() {
    let f = plane_fadeout(FadeoutPlane::WindowTiled);
    f.base.source.set(FadeoutSourceInfo {
        type_: FadeoutSource::Layer,
        no_screen_share: true,
        ..FadeoutSourceInfo::default()
    });
    let source = f.source();
    assert_eq!(source.type_, FadeoutSource::Layer);
    assert!(source.no_screen_share);
}

#[test]
fn the_window_source_from_the_plane_carries_the_workspace() {
    let f = plane_fadeout(FadeoutPlane::WindowFloating);
    assert!(f.workspace().is_null());
    assert!(f.source().workspace.is_null());
}

#[test]
fn framebuffer_per_scene_mode() {
    // a window fadeout: the monitor scene gets the monitor snapshot, the
    // workspace scenes the neutral window pixels
    let w = plane_fadeout(FadeoutPlane::WindowTiled);
    assert!(w.framebuffer_mode(SceneMode::Monitor) == w.framebuffer());
    assert!(w.framebuffer_mode(SceneMode::WorkspaceWindows) == w.base.workspace_framebuffer.get());
    assert!(
        w.framebuffer_mode(SceneMode::WorkspaceWithShell) == w.base.workspace_framebuffer.get()
    );
    assert!(w.framebuffer() != w.base.workspace_framebuffer.get());

    // a layer fadeout only shows in scenes that include the shell
    let l = plane_fadeout(FadeoutPlane::LayerTop);
    assert!(l.framebuffer_mode(SceneMode::Monitor) == l.framebuffer());
    assert!(l.framebuffer_mode(SceneMode::WorkspaceWithShell) == l.framebuffer());
    assert!(!l.framebuffer_mode(SceneMode::WorkspaceWindows).valid());

    // a popup without an explicit source shows in the monitor scene only
    let p = plane_fadeout(FadeoutPlane::Popup);
    assert!(p.framebuffer_mode(SceneMode::Monitor) == p.framebuffer());
    assert!(!p.framebuffer_mode(SceneMode::WorkspaceWindows).valid());
    assert!(!p.framebuffer_mode(SceneMode::WorkspaceWithShell).valid());
}

#[test]
fn the_base_effects_are_the_stored_ones() {
    let f = plane_fadeout(FadeoutPlane::WindowTiled);
    f.base.effects.borrow_mut().dim_around_alpha = 0.4;
    assert_eq!(f.effects().dim_around_alpha, 0.4);
}

#[test]
fn creating_a_fadeout_needs_a_view_and_a_snapshot() {
    assert!(!WindowFadeout::create(&Sp::null(), framebuffer(), 1.0, Sp::default()).valid());
    assert!(!LayerFadeout::create(&Sp::null(), framebuffer(), 1.0).valid());
    assert!(!PopupFadeout::create(&Sp::null(), framebuffer(), 1.0, Sp::default()).valid());
}

#[test]
fn framebuffer_alloc_tracks_size_and_format() {
    let fb = make_shared(TestFramebuffer::default());
    assert!(!fb.is_allocated());
    assert!(fb.alloc(
        10,
        20,
        hyperwm_compositor::render::framebuffer::DEFAULT_ALLOC_FORMAT
    ));
    assert_eq!(fb.allocs.get(), 1);
    // same size and format: nothing reallocated
    assert!(fb.alloc(
        10,
        20,
        hyperwm_compositor::render::framebuffer::DEFAULT_ALLOC_FORMAT
    ));
    assert_eq!(fb.allocs.get(), 1);
    assert!(fb.alloc(
        11,
        20,
        hyperwm_compositor::render::framebuffer::DEFAULT_ALLOC_FORMAT
    ));
    assert_eq!(fb.allocs.get(), 2);
    assert_eq!(fb.framebuffer_base().size.get().x, 11.0);
    // no texture: not "allocated"
    assert!(!fb.is_allocated());
}
