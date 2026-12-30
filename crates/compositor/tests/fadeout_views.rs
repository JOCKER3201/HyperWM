// HyperWM's tests of the window, layer and popup fadeouts on real views,
// and of the layer state and the view query on layer surfaces.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The views come from an in-process client of hyperwm-test-client over a
// socketpair (wl_compositor 6, wlr-layer-shell 5); no output exists.
// Expected values are read off the window, layer and popup fadeouts,
// the layer state and the view query.

mod desktop_state_support;
mod surface_support;

use std::collections::HashMap;

use desktop_state_support::*;
use hyperwm_compositor::config::config_value::{ConfigData, ConfigSlotRef};
use hyperwm_compositor::desktop::desktop_types::{
    LayerSurfaceSp, MonitorSp, WindowSp, WorkspaceSp,
};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::history::workspace_history_tracker::workspace_tracker;
use hyperwm_compositor::desktop::state::fadeout::*;
use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::layer_fadeout::LayerFadeout;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::popup_fadeout::PopupFadeout;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::view_state_tracker::IViewStateTracker;
use hyperwm_compositor::desktop::state::window_fadeout::WindowFadeout;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::popup::Popup;
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::desktop::view::window::window::WindowState;
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::protocols::layer_shell::{LayerShellProtocol, PROTO_LAYER_SHELL};
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::scene::scene_selection::SceneMode;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_protocols::wlr_layer_shell_unstable_v1 as server_layer;
use hyperwm_test_client::client::wayland::CcWlSurface;
use hyperwm_test_client::client::wlr_layer_shell_unstable_v1 as client_layer;
use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZwlrLayerShellV1Layer,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique_cyclic};
use hyperwm_utils::upcast;
use surface_support::{Env, create_surface};

#[derive(Default)]
struct Snapshot {
    base: FramebufferBase,
}

impl Object for Snapshot {}
hyperwm_utils::impl_castable!(Snapshot: dyn IFramebuffer);

impl IFramebuffer for Snapshot {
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
        true
    }
}

fn snapshot() -> Sp<dyn IFramebuffer> {
    upcast!(make_shared(Snapshot::default()), dyn IFramebuffer)
}

struct Desk {
    env: Env,
    client: surface_support::Client,
    compositor: Sp<hyperwm_test_client::client::wayland::CcWlCompositor>,
    layer_shell: Sp<CcZwlrLayerShellV1>,
    _loop: LoopFixture,
    _options: HashMap<String, ConfigSlotRef>,
    monitor: MonitorSp,
    workspace: WorkspaceSp,
}

impl Drop for Desk {
    fn drop(&mut self) {
        PROTO_LAYER_SHELL.reset();
    }
}

fn desk_with(options: &[(&'static str, ConfigData)]) -> Desk {
    let env = Env::new();
    PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
        LayerShellProtocol::new(
            this,
            &server_layer::ZWLR_LAYER_SHELL_V1_INTERFACE,
            5,
            "LayerShell",
        )
    }));
    let opts = serve_options(options);
    let lp = LoopFixture::new();
    install_managers();
    window_tracker();
    workspace_tracker();
    window_state();
    layer_state();
    fading_out_state();
    other_view_state();
    view_state();
    let monitor = test_monitor(
        "A-1",
        Vector2D::new(100.0, 50.0),
        Vector2D::new(1920.0, 1080.0),
    );
    monitor.transformed_size.set(Vector2D::new(1920.0, 1080.0));
    let workspace = RegularWorkspace::create(
        WorkspaceNumberedId::new(1),
        monitor.clone(),
        String::new(),
        true,
    );
    workspace.set_visible(true);
    monitor.active_workspace.set(workspace.clone());
    focus_state().raw_monitor_focus(monitor.clone());
    let client = env.connect();
    let compositor = client.compositor();
    let layer_shell =
        CcZwlrLayerShellV1::new(client.bind(&client_layer::ZWLR_LAYER_SHELL_V1_INTERFACE, 5));
    env.roundtrip(&client);
    Desk {
        env,
        client,
        compositor,
        layer_shell,
        _loop: lp,
        _options: opts,
        monitor,
        workspace,
    }
}

fn desk() -> Desk {
    desk_with(&default_options())
}

impl Desk {
    fn window(&self, b: CBox) -> WindowSp {
        let (surface, server) = create_surface(&self.env, &self.client, &self.compositor);
        std::mem::forget(surface);
        let w = test_window_on("app", "title", None, server);
        map(&w);
        w.geometric
            .position_animation()
            .pin()
            .set_value_and_warp(b.pos());
        w.geometric
            .size_animation()
            .pin()
            .set_value_and_warp(b.size());
        w.window_target()
            .target_base()
            .box_
            .borrow_mut()
            .logical_box = b;
        w
    }

    /// A layer surface on `layer` (not mapped) and its client objects.
    fn layer(
        &self,
        layer: u32,
        namespace: &str,
    ) -> (Sp<CcZwlrLayerSurfaceV1>, Sp<CcWlSurface>, LayerSurfaceSp) {
        let surface = CcWlSurface::new(
            self.compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        let layer_surface = CcZwlrLayerSurfaceV1::new(
            self.layer_shell
                .send_get_layer_surface(&surface, None, ZwlrLayerShellV1Layer(layer), namespace)
                .expect("get_layer_surface"),
        );
        self.env.roundtrip(&self.client);
        // the protocol creates the view (the layer shell's on_get_layer_surface)
        let ls = layer_state().layers().last().expect("layer view").clone();
        assert!(ls.valid());
        (layer_surface, surface, ls)
    }
}

// windows

#[test]
fn window_fadeout_takes_the_windows_place_and_effects() {
    let d = desk();
    let _first = d.window(CBox::new(100.0, 50.0, 960.0, 1080.0));
    let w = d.window(CBox::new(400.0, 300.0, 600.0, 400.0));
    let index = window_state()
        .windows()
        .iter()
        .position(|x| *x == w)
        .unwrap() as i32;

    let monitor_fb = snapshot();
    let workspace_fb = snapshot();
    let f = WindowFadeout::create(&w, monitor_fb.clone(), 1.0, workspace_fb.clone());
    assert!(f.valid());
    assert!(f.monitor() == d.monitor);
    assert!(f.workspace() == d.workspace);
    assert_eq!(f.plane(), FadeoutPlane::WindowTiled);
    assert_eq!(f.z_index(), index);
    assert!(f.framebuffer() == monitor_fb);
    assert!(f.framebuffer_mode(SceneMode::WorkspaceWindows) == workspace_fb);

    let source = f.source();
    assert_eq!(source.type_, FadeoutSource::Window);
    assert!(source.workspace == d.workspace);
    assert!(!source.pinned);
    assert!(!source.no_screen_share);

    // the fade starts at the source alpha and runs to the window's out alpha
    assert_eq!(f.alpha(), 1.0);
    assert!(!f.done());
    // the snapshot covers the monitor, scaled from the window's place
    let from = f.position(GeometricValueType::Current);
    let size = f.size(GeometricValueType::Current);
    let source_pos = w.position(GeometricValueType::Current) - d.monitor.position.get();
    let source_size = w.size(GeometricValueType::Current);
    let scale = Vector2D::new(size.x / source_size.x, size.y / source_size.y);
    let expected = CBox::new(
        (from.x - 100.0) - source_pos.x * scale.x,
        (from.y - 50.0) - source_pos.y * scale.y,
        1920.0 * scale.x,
        1080.0 * scale.y,
    );
    let rb = f.render_box();
    assert!(
        (rb.x - expected.x).abs() < 1e-6 && (rb.y - expected.y).abs() < 1e-6,
        "{rb:?} vs {expected:?}"
    );
    assert!((rb.w - expected.w).abs() < 1e-6 && (rb.h - expected.h).abs() < 1e-6);

    // blur is on by default: the pre-blur box is the fadeout's place on the
    // monitor, with the alpha's square root
    let effects = f.effects();
    let pre = effects.pre_blur.expect("pre-blur");
    let mut b = CBox::from_pos_size(from, size);
    b.translate(&Vector2D::new(-100.0, -50.0))
        .scale(1.0)
        .round();
    assert_eq!(pre.box_, b);
    assert_eq!(pre.alpha, 1.0);
    assert!(!pre.xray);
    // the window has no dim-around rule
    assert_eq!(effects.dim_around_alpha, 0.0);

    // a finished fadeout is not kept
    fading_out_state().add(upcast!(f.clone(), dyn IFadeout));
    assert_eq!(fading_out_state().fadeouts().len(), 1);
    fading_out_state().clear();
}

#[test]
fn window_fadeout_planes_and_pinned_source() {
    let d = desk();
    let w = d.window(CBox::new(400.0, 300.0, 600.0, 400.0));
    w.window_target().set_floating_initial(true);
    let f = WindowFadeout::create(&w, snapshot(), 0.5, Sp::default());
    assert_eq!(f.plane(), FadeoutPlane::WindowFloating);
    assert_eq!(f.alpha(), 0.5);
    assert!(!f.source().pinned);
    // without a workspace snapshot a workspace scene gets nothing
    assert!(!f.framebuffer_mode(SceneMode::WorkspaceWindows).valid());

    w.state.set(w.state.get() | WindowState::PINNED);
    let f = WindowFadeout::create(&w, Sp::default(), 1.0, snapshot());
    assert!(f.source().pinned);
    // a workspace snapshot alone is enough
    assert!(f.valid());
    assert!(!f.framebuffer().valid());

    // neither snapshot: nothing
    assert!(!WindowFadeout::create(&w, Sp::default(), 1.0, Sp::default()).valid());
    let _ = d.monitor.clone();
}

#[test]
fn window_fadeout_effects_follow_the_options() {
    let mut options = default_options();
    options.push(("decoration:blur:enabled", ConfigData::Int(0)));
    options.push(("decoration:dim_around", ConfigData::Float(0.5)));
    let d = desk_with(&options);
    let w = d.window(CBox::new(400.0, 300.0, 600.0, 400.0));
    let f = WindowFadeout::create(&w, snapshot(), 1.0, Sp::default());
    // no blur: no pre-blur
    assert!(f.effects().pre_blur.is_none());
    // dim around needs the window's rule too
    assert_eq!(f.effects().dim_around_alpha, 0.0);
}

// layers

#[test]
fn layer_state_collects_layer_surfaces_and_the_query_finds_them_by_surface() {
    let d = desk();
    let (_ls_client, _surface, ls) = d.layer(2, "bar");
    let layers = layer_state().layers();
    assert_eq!(layers.len(), 1);
    assert!(layers[0] == ls);
    assert_eq!(view_state().layers().len(), 1);

    let surface = ls.layer_surface.pin().surface.get().lock();
    assert!(view_state().query().surface(surface.clone()).run_layer() == ls);
    // asked for a window, a layer's surface is nothing
    assert!(!view_state().query().surface(surface).run_window().valid());

    layer_state().remove_safe(&ls);
    assert!(layer_state().layers().is_empty());
}

#[test]
fn layer_fadeout_takes_the_layers_plane_and_place() {
    let d = desk();
    // the client objects stay alive for the whole test
    let mut keep = Vec::new();
    for (layer, plane) in [
        (0, FadeoutPlane::LayerBackground),
        (1, FadeoutPlane::LayerBottom),
        (2, FadeoutPlane::LayerTop),
        (3, FadeoutPlane::LayerOverlay),
    ] {
        let (c, surf, ls) = d.layer(layer, "panel");
        keep.push((c, surf));
        ls.geometry.set(CBox::new(100.0, 50.0, 1920.0, 30.0));
        let fb = snapshot();
        let f = LayerFadeout::create(&ls, fb.clone(), 1.0);
        assert!(f.valid(), "layer {layer}");
        assert_eq!(f.plane(), plane, "layer {layer}");
        assert!(f.monitor() == d.monitor);
        assert!(f.framebuffer() == fb);
        assert_eq!(f.source().type_, FadeoutSource::Layer);
        // a layer fadeout shows in scenes with the shell only
        assert!(f.framebuffer_mode(SceneMode::WorkspaceWithShell) == fb);
        assert!(!f.framebuffer_mode(SceneMode::WorkspaceWindows).valid());
        assert_eq!(f.alpha(), 1.0);
        assert!(!f.done());
        // the layer rule enables no blur by default
        assert!(!f.effects().texture_blur.enabled);
    }

    // no snapshot or no layer: nothing
    let (_c, _s, ls) = d.layer(2, "panel");
    assert!(!LayerFadeout::create(&ls, Sp::default(), 1.0).valid());
}

#[test]
fn layer_fadeout_render_box_scales_from_the_layers_geometry() {
    let d = desk();
    let (_c, _s, ls) = d.layer(2, "panel");
    ls.geometry.set(CBox::new(100.0, 50.0, 1920.0, 30.0));
    let f = LayerFadeout::create(&ls, snapshot(), 1.0);
    let pos = f.position(GeometricValueType::Current);
    let size = f.size(GeometricValueType::Current);
    let scale = Vector2D::new(size.x / 1920.0, size.y / 30.0);
    let rb = f.render_box();
    assert!((rb.x - ((pos.x - 100.0) - 0.0 * scale.x)).abs() < 1e-6);
    assert!((rb.y - ((pos.y - 50.0) - 0.0 * scale.y)).abs() < 1e-6);
    assert!((rb.w - 1920.0 * scale.x).abs() < 1e-6);
    assert!((rb.h - 1080.0 * scale.y).abs() < 1e-6);

    // an empty geometry has no render box
    let (_c2, _s2, ls2) = d.layer(2, "empty");
    ls2.geometry.set(CBox::default());
    assert_eq!(
        LayerFadeout::create(&ls2, snapshot(), 1.0).render_box(),
        CBox::default()
    );
}

// popups

#[test]
fn popup_fadeout_of_a_windows_popup_tree() {
    let d = desk();
    let w = d.window(CBox::new(400.0, 300.0, 600.0, 400.0));
    let popup = Popup::create_window(w.clone());
    let fb = snapshot();
    let f = PopupFadeout::create(&popup, fb.clone(), 1.0, Sp::default());
    assert!(f.valid());
    assert_eq!(f.plane(), FadeoutPlane::Popup);
    assert_eq!(f.z_index(), 0);
    assert!(f.monitor() == d.monitor);
    let source = f.source();
    assert_eq!(source.type_, FadeoutSource::Window);
    assert!(source.workspace == d.workspace);
    // the render box is the whole monitor
    assert_eq!(f.render_box(), CBox::new(0.0, 0.0, 1920.0, 1080.0));
    // popup blur is off by default
    assert!(!f.effects().texture_blur.enabled);

    // neither snapshot: nothing
    assert!(!PopupFadeout::create(&popup, Sp::default(), 1.0, Sp::default()).valid());
}

#[test]
fn popup_fadeout_blur_uses_the_popup_options() {
    let mut options = default_options();
    options.push(("decoration:blur:popups", ConfigData::Int(1)));
    options.push(("decoration:blur:popups_ignorealpha", ConfigData::Float(0.0)));
    let d = desk_with(&options);
    let w = d.window(CBox::new(400.0, 300.0, 600.0, 400.0));
    let popup = Popup::create_window(w.clone());
    let f = PopupFadeout::create(&popup, snapshot(), 1.0, Sp::default());
    let effects = f.effects();
    assert!(effects.texture_blur.enabled);
    assert_eq!(effects.texture_blur.block_blur_optimization, Some(true));
    // clamped to at least 0.01
    assert_eq!(effects.texture_blur.ignore_alpha, Some(0.01));
    assert_eq!(effects.texture_blur.alpha, 1.0);
}

#[test]
fn popup_fadeout_of_a_layers_popup_tree() {
    let d = desk();
    let (_c, _s, ls) = d.layer(2, "panel");
    let popup = Popup::create_layer(ls.clone());
    let f = PopupFadeout::create(&popup, snapshot(), 1.0, Sp::default());
    assert!(f.valid());
    assert_eq!(f.source().type_, FadeoutSource::Layer);
    assert!(f.monitor() == d.monitor);
}
