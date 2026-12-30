// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit pass-scene): the render pass
// (src/render/pass) and the queries of its elements, on a renderer whose
// backend records what it is asked to draw.
//
// - Simplification: occlusion culling by opaque regions (scaled per
//   rectangle and rounded with CBox's rounding), discarding elements outside
//   the damage, elements without a bounding box, undiscardable elements, the
//   live-blur exception, no_simplify and disable_simplification.
// - Damage: empty damage, requires_full_damage, the live-blur expansion
//   (expand_blur_damage at 2, 1 and 1.5), conditional pre-blur in isolated
//   scenes, the blur-queued flag on scene resources and on the monitor.
// - Backdrop scopes planned from live-blur damage and entered while drawing.
// - debug:pass: everything redrawn, occluded regions drawn afterwards.
// - The pass's list: add, single, empty, clear, remove_all_of_type, elements
//   added while the pass draws.
// - Element queries: bounding boxes and opaque regions of the rectangle,
//   texture, transformed-window and surface elements, motion-blur extents.
//
// The backend's `expand_blur_damage(damage, m)` grows every rectangle by
// `EXPAND * m` pixels, so the pass's own use of it (which multipliers, on
// which regions) is what the expected values follow. Expected values are
// derived in the comments from the pass and the element sources.

mod surface_support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_backend::backend::DrmFormat;
use hyperwm_backend::buffer::buffer::{DmabufAttrs, IBuffer};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, MonitorWp};
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::render::blur::provider::BlurContext;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::element_renderer::IElementRenderer;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::backdrop_scope_pass_element::{
    BackdropScope, BackdropScopeAction, BackdropScopePassElement,
};
use hyperwm_compositor::render::pass::border_pass_element::BorderPassElement;
use hyperwm_compositor::render::pass::clear_pass_element::ClearPassElement;
use hyperwm_compositor::render::pass::framebuffer_element::FramebufferElement;
use hyperwm_compositor::render::pass::inner_glow_pass_element::InnerGlowPassElement;
use hyperwm_compositor::render::pass::pass::RenderPass;
use hyperwm_compositor::render::pass::pass_element::{
    IPassElement, PassElementBase, PassElementType,
};
use hyperwm_compositor::render::pass::pre_blur_element::PreBlurElement;
use hyperwm_compositor::render::pass::rect_pass_element::{RectData, RectPassElement};
use hyperwm_compositor::render::pass::shadow_pass_element::ShadowPassElement;
use hyperwm_compositor::render::pass::surface_pass_element::{
    SurfacePassElement, SurfaceRenderData,
};
use hyperwm_compositor::render::pass::tex_pass_element::{
    MotionBlurData, TexPassElement, TexRenderData,
};
use hyperwm_compositor::render::pass::texture_matte_element::TextureMatteElement;
use hyperwm_compositor::render::pass::transformed_window_pass_element::{
    TransformedWindowData, TransformedWindowPassElement,
};
use hyperwm_compositor::render::renderbuffer::IRenderbuffer;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer, RendererType};
use hyperwm_compositor::render::scene_resources::SceneResources;
use hyperwm_compositor::render::sync_fd_manager::ISyncFdManager;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::types::RenderResult;
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::upcast;

/// Pixels `expand_blur_damage` grows a region by per unit of its multiplier.
const EXPAND: f32 = 4.0;

fn region(x: f64, y: f64, w: f64, h: f64) -> Region {
    Region::from_rect(x, y, w, h)
}

fn union(regions: &[Region]) -> Region {
    let mut out = Region::default();
    for r in regions {
        out.add(r);
    }
    out
}

fn minus(a: &Region, b: &Region) -> Region {
    let mut out = a.copy();
    out.subtract(b);
    out
}

// ---------------------------------------------------------------------------
// What the backend and the probes record
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Event {
    /// An element was drawn with this damage (`ctx.data.damage`).
    Draw(String, Region),
    /// An element was discarded.
    Discard(String),
}

type Log = Rc<RefCell<Vec<Event>>>;

/// The element renderer of the recording backend: rectangles and pre-blurs
/// are logged under their pass names, everything else is unexpected.
struct RecordingElementRenderer {
    log: Log,
}

impl Object for RecordingElementRenderer {}
hyperwm_utils::impl_castable!(RecordingElementRenderer: dyn IElementRenderer);

impl IElementRenderer for RecordingElementRenderer {
    fn draw_border(&self, _: &RenderContext, _: Wp<BorderPassElement>, _: &Region) {
        panic!("unexpected border");
    }
    fn draw_clear(&self, _: &RenderContext, _: Wp<ClearPassElement>, _: &Region) {
        panic!("unexpected clear");
    }
    fn draw_framebuffer(&self, _: &RenderContext, _: Wp<FramebufferElement>, _: &Region) {
        panic!("unexpected framebuffer");
    }
    fn draw_pre_blur(&self, _: &RenderContext, _: Wp<PreBlurElement>, damage: &Region) {
        self.log
            .borrow_mut()
            .push(Event::Draw("PreBlurElement".into(), damage.copy()));
    }
    fn draw_rect(&self, _: &RenderContext, _: Wp<RectPassElement>, damage: &Region) {
        self.log
            .borrow_mut()
            .push(Event::Draw("RectPassElement".into(), damage.copy()));
    }
    fn draw_shadow(&self, _: &RenderContext, _: Wp<ShadowPassElement>, _: &Region) {
        panic!("unexpected shadow");
    }
    fn draw_inner_glow(&self, _: &RenderContext, _: Wp<InnerGlowPassElement>, _: &Region) {
        panic!("unexpected inner glow");
    }
    fn draw_tex(&self, _: &RenderContext, _: Wp<TexPassElement>, _: &Region) {
        panic!("unexpected texture");
    }
    fn draw_texture_matte(&self, _: &RenderContext, _: Wp<TextureMatteElement>, _: &Region) {
        panic!("unexpected texture matte");
    }
}

/// A renderer backend that draws nothing: its element renderer records, its
/// blur provider grows damage by `EXPAND` per unit and is not animated.
struct RecordingRenderer {
    element_renderer: Sp<dyn IElementRenderer>,
    requires_live_blur: Cell<bool>,
    expansions: Rc<RefCell<Vec<f32>>>,
}

impl Object for RecordingRenderer {}
hyperwm_utils::impl_castable!(RecordingRenderer: dyn IRendererImpl);

#[allow(clippy::too_many_arguments)]
impl IRendererImpl for RecordingRenderer {
    fn type_(&self) -> RendererType {
        RendererType::Vk
    }
    fn end_render(&self, _: &Renderer, _: Option<Box<dyn FnOnce()>>) -> RenderResult {
        RenderResult::default()
    }
    fn create_sync_fd_manager(&self, _: &Renderer) -> Up<dyn ISyncFdManager> {
        Up::null()
    }
    fn element_renderer(&self, _: &Renderer) -> Wp<dyn IElementRenderer> {
        self.element_renderer.downgrade()
    }
    fn create_stencil_texture(&self, _: &Renderer, _: i32, _: i32) -> Sp<dyn ITexture> {
        Sp::null()
    }
    fn create_texture_empty(&self, _: &Renderer, _: bool) -> Sp<dyn ITexture> {
        Sp::null()
    }
    fn create_texture_pixels(
        &self,
        _: &Renderer,
        _: u32,
        _: *mut u8,
        _: u32,
        _: &Vector2D,
        _: bool,
        _: bool,
    ) -> Sp<dyn ITexture> {
        Sp::null()
    }
    fn create_texture_dmabuf(&self, _: &Renderer, _: &DmabufAttrs, _: bool) -> Sp<dyn ITexture> {
        Sp::null()
    }
    fn create_texture_argb(&self, _: &Renderer, _: i32, _: i32, _: &[u8]) -> Sp<dyn ITexture> {
        Sp::null()
    }
    fn create_texture_lut3d(&self, _: &Renderer, _: &[f32], _: usize) -> Sp<dyn ITexture> {
        Sp::null()
    }
    fn explicit_sync_supported(&self, _: &Renderer) -> bool {
        false
    }
    fn fp16_supported(&self, _: &Renderer) -> bool {
        false
    }
    fn get_drm_formats(&self, _: &Renderer) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn get_drm_format_modifiers(&self, _: &Renderer, _: u32) -> Vec<u64> {
        Vec::new()
    }
    fn create_fb(&self, _: &Renderer, _: &str) -> Sp<dyn IFramebuffer> {
        Sp::null()
    }
    fn disable_scissor(&self, _: &Renderer) {}
    fn blend(&self, _: &Renderer, _: bool) {}
    fn draw_shadow(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: f32,
        _: &WindowRenderPresentation,
    ) {
    }
    fn draw_shadow_lerp(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: &GradientValueData,
        _: f32,
        _: f32,
        _: &WindowRenderPresentation,
    ) {
    }
    fn draw_glow(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: f32,
    ) {
    }
    fn draw_glow_lerp(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: &GradientValueData,
        _: f32,
        _: f32,
    ) {
    }
    fn set_viewport(&self, _: &Renderer, _: i32, _: i32, _: i32, _: i32) {}
    fn blur_framebuffer(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: Sp<dyn IFramebuffer>,
        _: f32,
        _: &Region,
        _: &BlurContext,
    ) -> Sp<dyn IFramebuffer> {
        Sp::null()
    }
    fn refresh_blur_provider(&self, _: &Renderer) {}
    fn expand_blur_damage(&self, _: &Renderer, damage: &mut Region, multiplier: f32) {
        self.expansions.borrow_mut().push(multiplier);
        damage.expand((EXPAND * multiplier) as f64);
    }
    fn blur_provider_is_animated(&self, _: &Renderer, _: &RenderContext) -> bool {
        false
    }
    fn blur_provider_requires_live_blur(&self, _: &Renderer) -> bool {
        self.requires_live_blur.get()
    }
    fn reload_shaders(&self, _: &Renderer, _: &str) -> bool {
        false
    }
    fn render_off_to_main(&self, _: &Renderer, _: &RenderContext, _: Sp<dyn IFramebuffer>) {}
    fn get_or_create_renderbuffer_internal(
        &self,
        _: &Renderer,
        _: Sp<dyn IBuffer>,
        _: u32,
    ) -> Sp<dyn IRenderbuffer> {
        Sp::null()
    }
}

// ---------------------------------------------------------------------------
// The probe element
// ---------------------------------------------------------------------------

/// A custom element whose answers the test chooses; it logs its draws (with
/// the damage the pass gave it) and its discards.
#[derive(Default)]
struct Probe {
    name: &'static str,
    bounding_box: Option<CBox>,
    opaque: Region,
    live_blur: bool,
    precompute_blur: bool,
    undiscardable: bool,
    disable_simplification: bool,
    requires_full_damage: bool,
}

struct ProbeElement {
    base: PassElementBase,
    probe: Probe,
    log: Log,
    /// Runs when the element is drawn.
    on_draw: RefCell<Option<OnDraw>>,
}

/// What a probe runs when it is drawn.
type OnDraw = Box<dyn Fn(&RenderContext)>;

impl Object for ProbeElement {}
hyperwm_utils::impl_castable!(ProbeElement: dyn IPassElement);

impl IPassElement for ProbeElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }
    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        let damage = ctx.data.borrow().damage.copy();
        self.log
            .borrow_mut()
            .push(Event::Draw(self.probe.name.into(), damage));
        if let Some(f) = self.on_draw.borrow().as_ref() {
            f(ctx);
        }
        Vec::new()
    }
    fn needs_live_blur(&self, _: &RenderContext) -> bool {
        self.probe.live_blur
    }
    fn needs_precompute_blur(&self, _: &RenderContext) -> bool {
        self.probe.precompute_blur
    }
    fn pass_name(&self) -> &'static str {
        self.probe.name
    }
    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }
    fn discard(&self, _: &RenderContext) {
        self.log
            .borrow_mut()
            .push(Event::Discard(self.probe.name.into()));
    }
    fn undiscardable(&self, _: &RenderContext) -> bool {
        self.probe.undiscardable
    }
    fn bounding_box(&self, _: &RenderContext) -> Option<CBox> {
        self.probe.bounding_box
    }
    fn opaque_region(&self, _: &RenderContext) -> Region {
        self.probe.opaque.copy()
    }
    fn disable_simplification(&self, _: &RenderContext) -> bool {
        self.probe.disable_simplification
    }
    fn requires_full_damage(&self, _: &RenderContext) -> bool {
        self.probe.requires_full_damage
    }
}

// ---------------------------------------------------------------------------
// The fixture
// ---------------------------------------------------------------------------

/// Every option at its default (`all_config_values()`), plus the overrides.
fn serve_options(overrides: &[(&str, ConfigData)]) {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    for (name, data) in overrides {
        slots.insert((*name).to_owned(), ConfigSlot::shared(data.clone(), false));
    }
    set_populate_hook(Some(Rc::new(move |name: &str| slots.get(name).cloned())));
    flush_caches();
}

/// The recording renderer installed as `G_RENDERER`, a monitor and a
/// context drawing for it.
struct Fixture {
    log: Log,
    expansions: Rc<RefCell<Vec<f32>>>,
    monitor: MonitorSp,
    ctx: RenderContext,
}

impl Fixture {
    /// A monitor of `w` x `h` logical pixels at `scale`.
    fn new(w: f64, h: f64, scale: f32) -> Fixture {
        Self::with_options(w, h, scale, &[])
    }

    fn with_options(w: f64, h: f64, scale: f32, overrides: &[(&str, ConfigData)]) -> Fixture {
        serve_options(overrides);
        let log: Log = Rc::default();
        let expansions: Rc<RefCell<Vec<f32>>> = Rc::default();
        let element_renderer = upcast!(
            make_shared(RecordingElementRenderer { log: log.clone() }),
            dyn IElementRenderer
        );
        let backend = upcast!(
            make_unique(RecordingRenderer {
                element_renderer,
                requires_live_blur: Cell::new(false),
                expansions: expansions.clone(),
            }),
            dyn IRendererImpl
        );
        let mut renderer = Renderer::default();
        renderer.backend = backend;
        G_RENDERER.set(make_unique(renderer));

        let monitor: MonitorSp = make_shared(Monitor::new(Sp::null()));
        monitor.self_.set(monitor.downgrade());
        monitor.size.set(Vector2D::new(w, h));
        monitor.scale.set(scale);
        let pixel = Vector2D::new(w * scale as f64, h * scale as f64);
        monitor.pixel_size.set(pixel);
        monitor.transformed_size.set(pixel);

        let ctx = RenderContext::new();
        ctx.data.borrow_mut().monitor = monitor.downgrade();
        Fixture {
            log,
            expansions,
            monitor,
            ctx,
        }
    }

    fn element(&self, probe: Probe) -> Up<dyn IPassElement> {
        upcast!(self.probe(probe), dyn IPassElement)
    }

    fn probe(&self, probe: Probe) -> Up<ProbeElement> {
        make_unique(ProbeElement {
            base: PassElementBase::default(),
            probe,
            log: self.log.clone(),
            on_draw: RefCell::new(None),
        })
    }

    fn events(&self) -> Vec<Event> {
        self.log.borrow().clone()
    }

    fn render(&self, damage: &Region) -> Region {
        self.ctx.pass.render(&self.ctx, damage)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.ctx.pass.clear();
        G_RENDERER.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

fn draw(name: &str, damage: Region) -> Event {
    Event::Draw(name.into(), damage)
}

fn discard(name: &str) -> Event {
    Event::Discard(name.into())
}

// ---------------------------------------------------------------------------
// The pass's list
// ---------------------------------------------------------------------------

#[test]
fn the_list_adds_counts_clears_and_removes_by_pass_name() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    let pass = make_unique(RenderPass::default());
    assert!(pass.empty());
    assert!(!pass.single());
    pass.add(f.element(Probe {
        name: "a",
        ..Probe::default()
    }));
    assert!(pass.single());
    assert!(!pass.empty());
    pass.add(f.element(Probe {
        name: "b",
        ..Probe::default()
    }));
    pass.add(f.element(Probe {
        name: "a",
        ..Probe::default()
    }));
    assert!(!pass.single());

    pass.remove_all_of_type("a");
    assert!(pass.single(), "both elements named a are gone");
    pass.render(&f.ctx, &region(0.0, 0.0, 100.0, 100.0));
    assert_eq!(f.events(), vec![draw("b", region(0.0, 0.0, 100.0, 100.0))]);

    pass.clear();
    assert!(pass.empty());
}

#[test]
fn elements_are_drawn_in_order_with_the_damage() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "below",
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "above",
        ..Probe::default()
    }));
    let damage = region(10.0, 20.0, 30.0, 40.0);
    let drawn = f.render(&damage);

    // No element has a bounding box: each gets the whole (monitor-clipped) damage.
    assert_eq!(drawn, damage);
    assert_eq!(
        f.events(),
        vec![draw("below", damage.copy()), draw("above", damage.copy())]
    );
    assert_eq!(f.ctx.data.borrow().damage, damage);
    assert_eq!(f.ctx.data.borrow().final_damage, damage);
}

#[test]
fn empty_damage_draws_and_discards_nothing() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.data.borrow_mut().damage = region(0.0, 0.0, 5.0, 5.0);
    f.ctx.pass.add(f.element(Probe {
        name: "a",
        ..Probe::default()
    }));
    let drawn = f.render(&Region::default());
    assert!(drawn.empty());
    assert!(f.events().is_empty());
    assert!(f.ctx.data.borrow().damage.empty());
    assert!(f.ctx.data.borrow().final_damage.empty());
}

// ---------------------------------------------------------------------------
// Simplification
// ---------------------------------------------------------------------------

#[test]
fn an_opaque_element_occludes_what_is_below_it() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "below",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "above",
        bounding_box: Some(CBox::new(0.0, 0.0, 50.0, 100.0)),
        opaque: region(0.0, 0.0, 50.0, 100.0),
        ..Probe::default()
    }));
    let full = region(0.0, 0.0, 100.0, 100.0);
    f.render(&full);

    // Walking from the top: `above` gets the full damage and removes its opaque
    // half; `below` only redraws the right half.
    assert_eq!(
        f.events(),
        vec![
            draw("below", region(50.0, 0.0, 50.0, 100.0)),
            draw("above", full)
        ]
    );
}

#[test]
fn fully_occluded_elements_are_discarded_unless_undiscardable() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "hint",
        undiscardable: true,
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "hidden",
        bounding_box: Some(CBox::new(10.0, 10.0, 20.0, 20.0)),
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "cover",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
        opaque: region(0.0, 0.0, 100.0, 100.0),
        ..Probe::default()
    }));
    f.render(&region(0.0, 0.0, 100.0, 100.0));

    // After `cover` nothing is left: `hidden` is discarded; `hint` is kept with
    // the empty remaining damage.
    assert_eq!(
        f.events(),
        vec![
            draw("hint", Region::default()),
            discard("hidden"),
            draw("cover", region(0.0, 0.0, 100.0, 100.0)),
        ]
    );
}

#[test]
fn elements_outside_the_damage_are_discarded() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "far",
        bounding_box: Some(CBox::new(50.0, 50.0, 10.0, 10.0)),
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "near",
        bounding_box: Some(CBox::new(0.0, 0.0, 20.0, 20.0)),
        ..Probe::default()
    }));
    let damage = region(0.0, 0.0, 10.0, 10.0);
    f.render(&damage);
    assert_eq!(f.events(), vec![discard("far"), draw("near", damage)]);
}

#[test]
fn elements_without_a_bounding_box_get_the_remaining_damage() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "background",
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "window",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 40.0)),
        opaque: region(0.0, 0.0, 100.0, 40.0),
        ..Probe::default()
    }));
    f.render(&region(0.0, 0.0, 100.0, 100.0));
    assert_eq!(
        f.events(),
        vec![
            draw("background", region(0.0, 40.0, 100.0, 60.0)),
            draw("window", region(0.0, 0.0, 100.0, 100.0)),
        ]
    );
}

#[test]
fn damage_is_clipped_to_the_monitor_before_simplification() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "window",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
        ..Probe::default()
    }));
    let drawn = f.render(&region(50.0, 50.0, 100.0, 100.0));
    // The element sees the damage inside the 100x100 monitor; the pass reports
    // the damage it was given (damage is not clipped).
    assert_eq!(
        f.events(),
        vec![draw("window", region(50.0, 50.0, 50.0, 50.0))]
    );
    assert_eq!(drawn, region(50.0, 50.0, 100.0, 100.0));
}

#[test]
fn bounding_boxes_and_opaque_regions_are_scaled_to_pixels() {
    // 100x100 logical at scale 2: 200x200 pixels.
    let f = Fixture::new(100.0, 100.0, 2.0);
    f.ctx.pass.add(f.element(Probe {
        name: "below",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "above",
        bounding_box: Some(CBox::new(0.0, 0.0, 50.0, 50.0)),
        opaque: region(0.0, 0.0, 50.0, 50.0),
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "outside",
        // logical (60, 60, 10, 10) is pixels (120, 120, 20, 20), outside the damage
        bounding_box: Some(CBox::new(60.0, 60.0, 10.0, 10.0)),
        ..Probe::default()
    }));
    let damage = region(0.0, 0.0, 110.0, 110.0);
    f.render(&damage);
    assert_eq!(
        f.events(),
        vec![
            draw("below", minus(&damage, &region(0.0, 0.0, 100.0, 100.0))),
            draw("above", damage.copy()),
            discard("outside"),
        ]
    );
}

#[test]
fn opaque_regions_round_like_boxes_one_rectangle_or_many() {
    // scale 1.25. One rectangle: its extents (1, 1, 3, 3) scale to
    // (1.25, 1.25, 3.75, 3.75); CBox::round gives x = 1, w = round(1.25 + 3.75 - 1) = 4.
    let f = Fixture::new(80.0, 80.0, 1.25);
    f.ctx.pass.add(f.element(Probe {
        name: "below",
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "one",
        bounding_box: Some(CBox::new(0.0, 0.0, 80.0, 80.0)),
        opaque: region(1.0, 1.0, 3.0, 3.0),
        ..Probe::default()
    }));
    let full = region(0.0, 0.0, 100.0, 100.0);
    f.render(&full);
    assert_eq!(
        f.events()[0],
        draw("below", minus(&full, &region(1.0, 1.0, 4.0, 4.0)))
    );

    // Two rectangles, each scaled and rounded: (10, 10, 3, 3) is
    // (12.5, 12.5, 3.75, 3.75) -> x = 13 (round half away from zero),
    // w = round(12.5 + 3.75 - 13) = round(3.25) = 3; (20, 0, 2, 2) is
    // (25, 0, 2.5, 2.5) -> (25, 0, 3, 3).
    let g = Fixture::new(80.0, 80.0, 1.25);
    g.ctx.pass.add(g.element(Probe {
        name: "below",
        ..Probe::default()
    }));
    g.ctx.pass.add(g.element(Probe {
        name: "two",
        bounding_box: Some(CBox::new(0.0, 0.0, 80.0, 80.0)),
        opaque: union(&[region(10.0, 10.0, 3.0, 3.0), region(20.0, 0.0, 2.0, 2.0)]),
        ..Probe::default()
    }));
    g.render(&full);
    let occluded = union(&[region(13.0, 13.0, 3.0, 3.0), region(25.0, 0.0, 3.0, 3.0)]);
    assert_eq!(g.events()[0], draw("below", minus(&full, &occluded)));
}

#[test]
fn no_simplify_and_disable_simplification_give_every_element_the_whole_damage() {
    let full = region(0.0, 0.0, 100.0, 100.0);
    for case in 0..2 {
        let f = Fixture::new(100.0, 100.0, 1.0);
        f.ctx.data.borrow_mut().no_simplify = case == 0;
        f.ctx.pass.add(f.element(Probe {
            name: "below",
            bounding_box: Some(CBox::new(0.0, 0.0, 10.0, 10.0)),
            ..Probe::default()
        }));
        f.ctx.pass.add(f.element(Probe {
            name: "cover",
            bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
            opaque: full.copy(),
            disable_simplification: case == 1,
            ..Probe::default()
        }));
        f.render(&full);
        assert_eq!(
            f.events(),
            vec![draw("below", full.copy()), draw("cover", full.copy())],
            "case {case}"
        );
    }
}

#[test]
fn transformed_windows_disable_simplification() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    let element = TransformedWindowPassElement::new(TransformedWindowData::default());
    assert!(element.disable_simplification(&f.ctx));
}

// ---------------------------------------------------------------------------
// Damage
// ---------------------------------------------------------------------------

#[test]
fn requires_full_damage_redraws_the_whole_monitor() {
    let f = Fixture::new(64.0, 32.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "full",
        requires_full_damage: true,
        ..Probe::default()
    }));
    let drawn = f.render(&region(1.0, 1.0, 2.0, 2.0));
    let monitor = region(0.0, 0.0, 64.0, 32.0);
    assert_eq!(drawn, monitor);
    assert_eq!(f.events(), vec![draw("full", monitor.copy())]);
    assert_eq!(f.ctx.data.borrow().final_damage, monitor);
}

#[test]
fn live_blur_expands_the_damage_around_the_blurred_area() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "glass",
        bounding_box: Some(CBox::new(50.0, 50.0, 20.0, 20.0)),
        live_blur: true,
        ..Probe::default()
    }));
    let damage = region(45.0, 45.0, 10.0, 10.0);
    let drawn = f.render(&damage);

    // blur_region = (50, 50, 20, 20); the live-blur region for simplify is it
    // grown by 2 * 4 = 8. blur_region ∩ damage = (50, 50, 5, 5), grown by 4:
    // (46, 46, 13, 13); final_damage = that ∪ damage. Grown again by 1.5 * 4 = 6:
    // (40, 40, 25, 25); damage = that ∪ damage = (40, 40, 25, 25).
    assert_eq!(*f.expansions.borrow(), vec![2.0, 1.0, 1.5]);
    assert_eq!(
        f.ctx.data.borrow().final_damage,
        union(&[region(46.0, 46.0, 13.0, 13.0), damage.copy()])
    );
    assert_eq!(drawn, region(40.0, 40.0, 25.0, 25.0));
    assert_eq!(
        f.events(),
        vec![draw("glass", region(40.0, 40.0, 25.0, 25.0))]
    );
    assert!(f.ctx.pass.single());
}

#[test]
fn live_blur_regions_are_kept_free_of_occluders() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "glass",
        bounding_box: Some(CBox::new(20.0, 20.0, 20.0, 20.0)),
        live_blur: true,
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "cover",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
        opaque: region(0.0, 0.0, 100.0, 100.0),
        ..Probe::default()
    }));
    f.render(&region(0.0, 0.0, 100.0, 100.0));

    // The live-blur region is (20, 20, 20, 20) grown by 2 * 4: (12, 12, 36, 36).
    // `cover` occludes everything but that, so `glass` still draws there.
    let events = f.events();
    assert_eq!(events[0], draw("glass", region(12.0, 12.0, 36.0, 36.0)));
    assert!(matches!(&events[1], Event::Draw(name, _) if name == "cover"));
}

#[test]
fn rectangles_ask_for_live_or_precomputed_blur_by_xray_and_provider() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    let rect = |alpha: f32, blur: bool, xray: bool| {
        RectPassElement::new(RectData {
            box_: CBox::new(0.0, 0.0, 10.0, 10.0),
            color: ColorRgba::new(1.0, 1.0, 1.0, alpha),
            blur,
            xray,
            ..RectData::default()
        })
    };
    // The rectangle pass element: live = a < 1 && blur && (!xray || requires_live);
    // precompute = a < 1 && xray && blur && !requires_live.
    for (alpha, blur, xray, live, pre) in [
        (1.0, true, false, false, false),
        (0.5, false, false, false, false),
        (0.5, true, false, true, false),
        (0.5, true, true, false, true),
    ] {
        let r = rect(alpha, blur, xray);
        assert_eq!(
            r.needs_live_blur(&f.ctx),
            live,
            "a={alpha} blur={blur} xray={xray}"
        );
        assert_eq!(
            r.needs_precompute_blur(&f.ctx),
            pre,
            "a={alpha} blur={blur} xray={xray}"
        );
    }
    let renderer = G_RENDERER.pin();
    let backend = hyperwm_utils::memory::dynamic_pointer_cast::<RecordingRenderer, _>(
        &renderer.backend.downgrade(),
    );
    backend.pin().requires_live_blur.set(true);
    let xray = rect(0.5, true, true);
    assert!(xray.needs_live_blur(&f.ctx));
    assert!(!xray.needs_precompute_blur(&f.ctx));
}

#[test]
fn precompute_blur_is_queued_on_the_monitor_or_the_scene_resources() {
    // Without scene resources the monitor's blur_fb_should_render carries it.
    let f = Fixture::new(100.0, 100.0, 1.0);
    f.ctx.pass.add(f.element(Probe {
        name: "blurred",
        precompute_blur: true,
        ..Probe::default()
    }));
    f.render(&region(0.0, 0.0, 10.0, 10.0));
    assert!(f.monitor.blur_fb_should_render.get());
    f.ctx.pass.clear();
    f.ctx.pass.add(f.element(Probe {
        name: "plain",
        ..Probe::default()
    }));
    f.render(&region(0.0, 0.0, 10.0, 10.0));
    assert!(!f.monitor.blur_fb_should_render.get());

    // Isolated scene resources carry it themselves.
    let g = Fixture::new(100.0, 100.0, 1.0);
    let resources = make_shared(SceneResources::new_isolated(Sp::null(), None));
    assert!(g.ctx.begin(resources.clone()));
    g.ctx.data.borrow_mut().monitor = g.monitor.downgrade();
    g.ctx.pass.add(g.element(Probe {
        name: "blurred",
        precompute_blur: true,
        ..Probe::default()
    }));
    g.render(&region(0.0, 0.0, 10.0, 10.0));
    assert!(resources.blur_queued());
    assert!(!g.monitor.blur_fb_should_render.get());
}

#[test]
fn pre_blur_in_an_isolated_scene_only_counts_with_precomputed_blur() {
    let small = region(0.0, 0.0, 10.0, 10.0);
    let monitor = region(0.0, 0.0, 100.0, 100.0);

    // Without an element that needs precomputed blur, the pre-blur neither
    // forces full damage nor disables simplification; it is not drawn because
    // the scene's blur is not queued.
    let f = Fixture::new(100.0, 100.0, 1.0);
    let resources = make_shared(SceneResources::new_isolated(Sp::null(), None));
    assert!(f.ctx.begin(resources));
    f.ctx.data.borrow_mut().monitor = f.monitor.downgrade();
    assert!(f.ctx.read_only_effects());
    f.ctx.pass.add(upcast!(
        make_unique(PreBlurElement::new()),
        dyn IPassElement
    ));
    f.ctx.pass.add(f.element(Probe {
        name: "plain",
        ..Probe::default()
    }));
    let drawn = f.render(&small);
    assert_eq!(drawn, small);
    assert_eq!(f.events(), vec![draw("plain", small.copy())]);

    // With one, both happen and the pre-blur draws over the whole monitor.
    let g = Fixture::new(100.0, 100.0, 1.0);
    let resources = make_shared(SceneResources::new_isolated(Sp::null(), None));
    assert!(g.ctx.begin(resources));
    g.ctx.data.borrow_mut().monitor = g.monitor.downgrade();
    g.ctx.pass.add(upcast!(
        make_unique(PreBlurElement::new()),
        dyn IPassElement
    ));
    g.ctx.pass.add(g.element(Probe {
        name: "blurred",
        precompute_blur: true,
        ..Probe::default()
    }));
    g.ctx.pass.add(g.element(Probe {
        name: "cover",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
        opaque: monitor.copy(),
        ..Probe::default()
    }));
    let drawn = g.render(&small);
    assert_eq!(drawn, monitor);
    assert_eq!(
        g.events(),
        vec![
            draw("PreBlurElement", monitor.copy()),
            draw("blurred", monitor.copy()),
            draw("cover", monitor.copy()),
        ]
    );

    // Outside an isolated scene the pre-blur always forces both.
    let h = Fixture::new(100.0, 100.0, 1.0);
    h.ctx.pass.add(upcast!(
        make_unique(PreBlurElement::new()),
        dyn IPassElement
    ));
    assert_eq!(h.render(&small), monitor);
}

// ---------------------------------------------------------------------------
// Backdrop scopes
// ---------------------------------------------------------------------------

#[test]
fn backdrop_scopes_are_planned_from_live_blur_and_entered_while_drawing() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    let used = make_shared(BackdropScope::default());
    let unused = make_shared(BackdropScope::default());
    let marker = |action, scope: &Sp<BackdropScope>| {
        upcast!(
            make_unique(BackdropScopePassElement::new(action, scope.clone())),
            dyn IPassElement
        )
    };

    f.ctx.pass.add(marker(BackdropScopeAction::Begin, &used));
    let glass = f.probe(Probe {
        name: "glass",
        bounding_box: Some(CBox::new(10.0, 10.0, 20.0, 20.0)),
        live_blur: true,
        ..Probe::default()
    });
    let seen = Rc::new(Cell::new(false));
    let s = seen.clone();
    let scope = used.clone();
    *glass.on_draw.borrow_mut() = Some(Box::new(move |ctx: &RenderContext| {
        // inside the scope its capture is on the context's stack
        s.set(
            ctx.backdrop_captures
                .with(|c| c.last().is_some_and(|last| last.scope == scope)),
        );
    }));
    f.ctx.pass.add(upcast!(glass, dyn IPassElement));
    f.ctx.pass.add(marker(BackdropScopeAction::End, &used));
    f.ctx.pass.add(marker(BackdropScopeAction::Begin, &unused));
    f.ctx.pass.add(f.element(Probe {
        name: "plain",
        ..Probe::default()
    }));
    f.ctx.pass.add(marker(BackdropScopeAction::End, &unused));

    f.render(&region(0.0, 0.0, 100.0, 100.0));

    // `glass`'s element damage is the whole monitor (nothing occludes it); the
    // scope's damage is that, intersected with the monitor's bounds.
    assert!(used.required.get());
    assert_eq!(*used.damage.borrow(), region(0.0, 0.0, 100.0, 100.0));
    assert!(!unused.required.get());
    assert!(unused.damage.borrow().empty());
    assert!(
        seen.get(),
        "the required scope was entered around the element"
    );
    assert!(f.ctx.backdrop_captures.is_empty(), "and left after it");
}

// ---------------------------------------------------------------------------
// Elements added while drawing
// ---------------------------------------------------------------------------

#[test]
fn elements_added_while_the_pass_draws_are_kept_after_it() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    let adder = f.probe(Probe {
        name: "adder",
        ..Probe::default()
    });
    let log = f.log.clone();
    *adder.on_draw.borrow_mut() = Some(Box::new(move |ctx: &RenderContext| {
        Renderer::add_pass_element(
            ctx,
            upcast!(
                make_unique(ProbeElement {
                    base: PassElementBase::default(),
                    probe: Probe {
                        name: "late",
                        ..Probe::default()
                    },
                    log: log.clone(),
                    on_draw: RefCell::new(None),
                }),
                dyn IPassElement
            ),
        );
    }));
    f.ctx.pass.add(upcast!(adder, dyn IPassElement));
    let damage = region(0.0, 0.0, 10.0, 10.0);
    f.render(&damage);
    assert_eq!(f.events(), vec![draw("adder", damage.copy())]);
    assert!(!f.ctx.pass.single(), "the late element is in the pass");
    f.log.borrow_mut().clear();
    f.ctx.pass.remove_all_of_type("adder");
    f.render(&damage);
    assert_eq!(f.events(), vec![draw("late", damage)]);
}

// ---------------------------------------------------------------------------
// Element queries
// ---------------------------------------------------------------------------

#[test]
fn rectangle_bounding_box_and_opaque_region() {
    let f = Fixture::new(100.0, 100.0, 2.0);
    // The box is in pixels; the bounding box is logical: (11, 21, 41, 61) / 2 =
    // (5.5, 10.5, 20.5, 30.5), rounded: x = 6, w = round(5.5 + 20.5 - 6) = 20,
    // y = 11, h = round(10.5 + 30.5 - 11) = 30.
    let rect = RectPassElement::new(RectData {
        box_: CBox::new(11.0, 21.0, 41.0, 61.0),
        color: ColorRgba::new(0.0, 0.0, 0.0, 1.0),
        round: 2,
        ..RectData::default()
    });
    assert_eq!(
        rect.bounding_box(&f.ctx),
        Some(CBox::new(6.0, 11.0, 20.0, 30.0))
    );
    // Opaque: the bounding box shrunk by the rounding.
    assert_eq!(rect.opaque_region(&f.ctx), region(8.0, 13.0, 16.0, 26.0));

    rect.data.borrow_mut().clip_box = CBox::new(0.0, 0.0, 10.0, 20.0);
    assert_eq!(rect.opaque_region(&f.ctx), region(8.0, 13.0, 2.0, 7.0));

    rect.data.borrow_mut().color = ColorRgba::new(0.0, 0.0, 0.0, 0.5);
    assert!(
        rect.opaque_region(&f.ctx).empty(),
        "translucent rectangles occlude nothing"
    );
}

#[test]
fn texture_bounding_box_covers_the_motion_blur_extents() {
    let f = Fixture::new(100.0, 100.0, 2.0);
    let tex = TexPassElement::new(TexRenderData {
        box_: CBox::new(20.0, 40.0, 60.0, 80.0),
        ..TexRenderData::default()
    });
    assert_eq!(
        tex.bounding_box(&f.ctx),
        Some(CBox::new(10.0, 20.0, 30.0, 40.0))
    );
    assert!(tex.opaque_region(&f.ctx).empty());

    // MotionBlur::extents: the union of the previous and current boxes.
    let motion = MotionBlurData {
        enabled: true,
        previous: CBox::new(0.0, 0.0, 20.0, 20.0),
        current: CBox::new(40.0, 10.0, 20.0, 30.0),
        ..MotionBlurData::default()
    };
    assert_eq!(motion.extents(), CBox::new(0.0, 0.0, 60.0, 40.0));
    let disabled = MotionBlurData {
        enabled: false,
        ..motion
    };
    assert_eq!(disabled.extents(), CBox::new(40.0, 10.0, 20.0, 30.0));

    tex.data.borrow_mut().motion_blur = motion;
    assert_eq!(
        tex.bounding_box(&f.ctx),
        Some(CBox::new(0.0, 0.0, 30.0, 20.0))
    );
}

#[test]
fn transformed_window_bounding_box() {
    let f = Fixture::new(100.0, 100.0, 1.0);
    let element = TransformedWindowPassElement::new(TransformedWindowData {
        current_box: CBox::new(1.0, 2.0, 3.0, 4.0),
        ..TransformedWindowData::default()
    });
    assert_eq!(
        element.bounding_box(&f.ctx),
        Some(CBox::new(1.0, 2.0, 3.0, 4.0))
    );
    element.data.borrow_mut().transformed_box = CBox::new(5.0, 6.0, 7.0, 8.0);
    assert_eq!(
        element.bounding_box(&f.ctx),
        Some(CBox::new(5.0, 6.0, 7.0, 8.0))
    );
    element.data.borrow_mut().motion_blur = MotionBlurData {
        enabled: true,
        previous: CBox::new(0.0, 0.0, 1.0, 1.0),
        current: CBox::new(9.0, 9.0, 1.0, 1.0),
        ..MotionBlurData::default()
    };
    assert_eq!(
        element.bounding_box(&f.ctx),
        Some(CBox::new(0.0, 0.0, 10.0, 10.0))
    );
    assert!(element.opaque_region(&f.ctx).empty());
}

#[test]
fn surface_tex_box_opaque_region_and_discard() {
    let env = surface_support::Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, resource) = surface_support::create_surface(&env, &client, &compositor);
    {
        let mut current = resource.current.borrow_mut();
        current.size = Vector2D::new(40.0, 30.0);
        current.buffer_size = Vector2D::new(40.0, 30.0);
        current.opaque = region(0.0, 0.0, 40.0, 10.0);
    }

    let f = Fixture::new(200.0, 200.0, 1.0);
    f.monitor.position.set(Vector2D::new(100.0, 0.0));
    let element = SurfacePassElement::new(SurfaceRenderData {
        monitor: f.monitor.downgrade(),
        surface: resource.clone(),
        main_surface: false,
        pos: Vector2D::new(120.0, 10.0),
        local_pos: Vector2D::new(5.0, 5.0),
        w: 40.0,
        h: 30.0,
        squish_oversized: false,
        rounding: 2,
        ..SurfaceRenderData::default()
    });

    // get_tex_box, not the main surface: (int(-100) + 120 + 5, 0 + 10 + 5) and the
    // surface's size (at least 2x2).
    assert_eq!(element.get_tex_box(), CBox::new(25.0, 15.0, 40.0, 30.0));
    assert_eq!(
        element.bounding_box(&f.ctx),
        Some(CBox::new(25.0, 15.0, 40.0, 30.0))
    );

    // The surface's size equals the element's (w, h): its opaque region, clipped
    // to (0, 0, 40, 30), scaled by tex_box / (w, h) = 1, moved by
    // pos + local_pos - monitor position = (25, 15) and shrunk by the rounding.
    assert_eq!(element.opaque_region(&f.ctx), region(27.0, 17.0, 36.0, 6.0));

    // Translucent: nothing is opaque.
    element.data.borrow_mut().alpha = 0.5;
    assert!(element.opaque_region(&f.ctx).empty());

    // A surface without a desktop wrapper has no visible region.
    let (visible, cancel) = element.visible_region(&f.ctx);
    assert!(visible.empty());
    assert!(!cancel);

    // Without a blur flag nothing asks for blur.
    assert!(!element.needs_live_blur(&f.ctx));
    assert!(!element.needs_precompute_blur(&f.ctx));
    // A popup without a window or layer: the blur flag decides.
    element.data.borrow_mut().blur = true;
    assert!(element.needs_live_blur(&f.ctx));
    assert!(element.needs_precompute_blur(&f.ctx));

    // Squished to the element's size: (w - local_pos.x, h - local_pos.y).
    let squished = SurfacePassElement::new(SurfaceRenderData {
        monitor: f.monitor.downgrade(),
        surface: resource.clone(),
        main_surface: false,
        local_pos: Vector2D::new(5.0, 5.0),
        w: 40.0,
        h: 30.0,
        squish_oversized: true,
        ..SurfaceRenderData::default()
    });
    assert_eq!(squished.get_tex_box(), CBox::new(-95.0, 5.0, 35.0, 25.0));

    // discard sends presentation feedback unless the context blocks it.
    f.ctx.block_surface_feedback.set(true);
    element.discard(&f.ctx);
    f.ctx.block_surface_feedback.set(false);
    element.discard(&f.ctx);
}

#[test]
fn monitor_less_scene_is_a_no_op() {
    use hyperwm_compositor::helpers::time::time::SteadyTp;
    use hyperwm_compositor::render::scene::monitor_scene::MonitorScene;
    use hyperwm_compositor::render::scene::scene::IScene;

    let f = Fixture::new(10.0, 10.0, 1.0);
    let gone: MonitorWp = {
        let m: MonitorSp = make_shared(Monitor::new(Sp::null()));
        m.downgrade()
    };
    MonitorScene::new(gone).draw(&f.ctx, &SteadyTp::default());
    assert!(f.events().is_empty());
}

#[test]
fn debug_pass_redraws_everything_and_shows_the_occlusion() {
    // debug:pass: damage is (0, 0, INT32_MAX, INT32_MAX), occluded regions are
    // collected and drawn afterwards as translucent red rectangles (with the
    // region as damage), then the live-blur total as a green one. An isolated
    // scene (read-only effects) schedules no follow-up damage.
    let f = Fixture::with_options(100.0, 100.0, 1.0, &[("debug:pass", ConfigData::Int(1))]);
    let resources = make_shared(SceneResources::new_isolated(Sp::null(), None));
    assert!(f.ctx.begin(resources));
    f.ctx.data.borrow_mut().monitor = f.monitor.downgrade();
    f.ctx.pass.add(f.element(Probe {
        name: "below",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 100.0)),
        ..Probe::default()
    }));
    f.ctx.pass.add(f.element(Probe {
        name: "cover",
        bounding_box: Some(CBox::new(0.0, 0.0, 100.0, 50.0)),
        opaque: region(0.0, 0.0, 100.0, 50.0),
        ..Probe::default()
    }));
    let drawn = f.render(&region(0.0, 0.0, 1.0, 1.0));
    let everything = region(0.0, 0.0, i32::MAX as f64, i32::MAX as f64);
    assert_eq!(drawn, everything);
    let events = f.events();
    assert_eq!(events[0], draw("below", region(0.0, 50.0, 100.0, 50.0)));
    assert_eq!(events[1], draw("cover", region(0.0, 0.0, 100.0, 100.0)));
    assert_eq!(
        events[2],
        draw("RectPassElement", region(0.0, 0.0, 100.0, 50.0))
    );
    assert_eq!(events[3], draw("RectPassElement", Region::default()));
}
