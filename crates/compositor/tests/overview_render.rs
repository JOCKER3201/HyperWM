// HyperWM test (fleet Picture and tools, unit overview-render): the overview's pass element
// (crates/compositor/src/render/pass/overview_pass_element.rs) on Mesa's lavapipe, read back and compared with
// colours derived here (docs/OVERVIEW.md sections 5, 12, 13 and 14, docs/PICTURE.md section 4.9).
//
// - The scene becomes the expected sub-elements (rectangles, textures, the private draw elements of layers, borders
//   and shadows).
// - Pixels: the dimming over what lies beneath, rounded corners, a turned cover drawn with perspective (the boundary
//   between its halves where the projective map puts it, not where an affine one would), a rounded clip through a
//   layer, the shadow falloff, a border, a symbol without its font, an icon file, text with the system's fonts
//   when there are any.
// - The cache: textures a frame no longer draws are dropped; a new scale makes new rasters.
// - The running overview (the in-process compositor of the input tests, windows with solid textures): the selected
//   cover and the side cover show their windows where the scene's transforms put them; the dimming over the rest of
//   the work area; a locked session draws no overview; the desktop shows through a fading overview.
// - The two checks docs/OVERVIEW.md section 14.9 left to the renderer, measured on read-back frames: the fifth cover's
//   sliver at the view's edge leaves at once at the end of the opening, and at progress 0 overlapping floating windows
//   stack by the covers' depth order instead of the desktop's.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance exists (docs/FOUNDATION.md, "Vulkan tests");
// without lavapipe the cases print `skipped:` and pass. Every case runs on a thread of its own, since the compositor's
// globals are thread-local. Frames are off-screen (FULL_FAKE) frames into framebuffers; files go under
// CARGO_TARGET_TMPDIR only. Expected values are derived in the comments, never taken from running the code under test.

mod input_support;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::config::shared::actions::config_actions;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::managers::anr_manager::{AnrManager, G_ANR_MANAGER};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::overview::apps::AppIdentities;
use hyperwm_compositor::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use hyperwm_compositor::overview::model::address_of;
use hyperwm_compositor::overview::render;
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_compositor::overview::theme::{ShellSettings, ThemeSource};
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
use hyperwm_compositor::render::pass::overview_pass_element::{
    OverviewContent, OverviewPassElement, forget_all, forget_output, inspect_cache,
    set_font_override,
};
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::pass::rect_pass_element::RectPassElement;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_overview::geometry::{Point, Rect};
use hyperwm_overview::overview::{Overview, Phase};
use hyperwm_overview::scene::text::{FontWeight, TextStyle};
use hyperwm_overview::scene::theme::Color;
use hyperwm_overview::scene::{Group, Primitive, RoundedRect, Scene, TextRun, Transform};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, dynamic_pointer_cast, make_shared, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use hyperwm_wayland_server::Display;

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// A lavapipe context of the case's thread.
fn context() -> Option<Context> {
    if !lavapipe_or_skip() {
        return None;
    }
    Some(
        Context::new(&ContextOptions {
            application_name: "hyperwm-compositor overview_render".into(),
            allow_software: true,
            ..Default::default()
        })
        .expect("a lavapipe context"),
    )
}

/// A private directory of this target under CARGO_TARGET_TMPDIR.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("overview-render-{}", std::process::id()))
        .join(name);
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

thread_local! {
    static OVERRIDES: RefCell<HashMap<String, ConfigData>> = RefCell::new(HashMap::new());
}

/// Every option at its default from the option table, except render:cm_enabled and decoration:blur:enabled, off here
/// (draws without colour management; the dimming without the blur), and the case's overrides.
fn option(name: &str) -> Option<ConfigData> {
    if let Some(data) = OVERRIDES.with(|o| o.borrow().get(name).cloned()) {
        return Some(data);
    }
    if name == "render:cm_enabled" || name == "decoration:blur:enabled" {
        return Some(ConfigData::Int(0));
    }
    let values = config_values();
    let v = values.iter().find(|v| v.name() == name)?;
    Some(
        if let Some(b) = dynamic_pointer_cast::<BoolValue, _>(v).try_deref() {
            ConfigData::Bool(b.default_val())
        } else if let Some(i) = dynamic_pointer_cast::<IntValue, _>(v).try_deref() {
            ConfigData::Int(i.default_val())
        } else if let Some(c) = dynamic_pointer_cast::<ColorValue, _>(v).try_deref() {
            ConfigData::Int(c.default_val())
        } else if let Some(f) = dynamic_pointer_cast::<FloatValue, _>(v).try_deref() {
            ConfigData::Float(f.default_val())
        } else {
            ConfigData::String(
                dynamic_pointer_cast::<StringValue, _>(v)
                    .try_deref()?
                    .default_val(),
            )
        },
    )
}

fn set_option(name: &str, data: ConfigData) {
    OVERRIDES.with(|o| o.borrow_mut().insert(name.to_owned(), data));
    flush_caches();
}

/// The renderer on lavapipe as the compositor creates it at startup (`G_VULKAN`, then `G_RENDERER`).
struct RendererGuard {
    _ctx: Context,
}

impl RendererGuard {
    fn new(ctx: Context) -> RendererGuard {
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // init_assets belongs to unit overlays; these frames draw no asset.
        G_RENDERER.pin().assets_initialised.set(true);
        RendererGuard { _ctx: ctx }
    }
}

impl Drop for RendererGuard {
    fn drop(&mut self) {
        set_font_override(None);
        forget_all();
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
    }
}

/// The options, a configuration-only compositor with a private event loop, and the renderer: the element cases.
struct Env {
    _renderer: RendererGuard,
    display: Display,
}

impl Env {
    fn new() -> Option<Env> {
        let ctx = context()?;
        set_populate_hook(Some(Rc::new(|name: &str| {
            option(name).map(|data| ConfigSlot::shared(data, false))
        })));
        flush_caches();
        let display = Display::create().expect("wl_display_create");
        G_COMPOSITOR.set(make_unique(Compositor::new(true)));
        {
            let compositor = G_COMPOSITOR.pin();
            compositor.wl_display.set(Some(display.clone()));
            compositor.wl_event_loop.set(Some(display.get_event_loop()));
            compositor.drm.borrow_mut().fd = -1;
            compositor.drm_render_node.borrow_mut().fd = -1;
        }
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
            &display,
            &display.get_event_loop(),
        ));
        Some(Env {
            _renderer: RendererGuard::new(ctx),
            display,
        })
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // The renderer goes first (its field is dropped after this body; reset it here so that the loop outlives it).
        set_font_override(None);
        forget_all();
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy_clients();
        OVERRIDES.with(|o| o.borrow_mut().clear());
        set_populate_hook(None);
        flush_caches();
    }
}

/// A monitor without an output of `w` x `h` at `scale` with the default image description; its work buffers are
/// ARGB8888.
fn monitor(name: &str, w: f64, h: f64, scale: f32) -> MonitorSp {
    let m: MonitorSp = make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_owned());
    m.position.set(Vector2D::new(0.0, 0.0));
    m.size
        .set(Vector2D::new(w / f64::from(scale), h / f64::from(scale)));
    m.pixel_size.set(Vector2D::new(w, h));
    m.transformed_size.set(Vector2D::new(w, h));
    m.scale.set(scale);
    m.drm_format.set(DRM_FORMAT_ARGB8888);
    m.image_description.set(get_default_image_description());
    m.damage.set_size(&Vector2D::new(w, h));
    m
}

/// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(
        VkFramebuffer::create("overview-render test"),
        dyn IFramebuffer
    );
    assert!(fb.alloc(w, h, DRM_FORMAT_ARGB8888));
    fb.set_image_description(get_default_image_description());
    fb
}

/// Reads an ARGB8888 framebuffer back as B8G8R8A8 bytes.
fn read_framebuffer(fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
    let size = fb.framebuffer_base().size.get();
    let (w, h) = (size.x as u32, size.y as u32);
    let mut out = vec![0u8; (w * h * 4) as usize];
    assert!(G_VULKAN.pin().read_texture_pixels(
        &fb.get_texture(),
        0,
        0,
        w,
        h,
        DRM_FORMAT_ARGB8888,
        (w * 4) as usize,
        &mut out
    ));
    out
}

/// A read-back image.
struct Image {
    w: u32,
    data: Vec<u8>,
}

impl Image {
    /// Pixel (`x`, `y`) as B, G, R, A.
    fn px(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }
}

/// UNORM: round(c · 255).
fn unorm(c: f64) -> u8 {
    (c * 255.0).round() as u8
}

/// The B8G8R8A8 bytes of a premultiplied colour.
fn bgra(r: f64, g: f64, b: f64, a: f64) -> [u8; 4] {
    [unorm(b), unorm(g), unorm(r), unorm(a)]
}

/// Whether two pixels agree within `tolerance` per channel.
fn near(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
}

#[track_caller]
fn assert_px(image: &Image, x: u32, y: u32, expected: [u8; 4], tolerance: u8) {
    let got = image.px(x, y);
    assert!(
        near(got, expected, tolerance),
        "pixel ({x}, {y}): {got:?}, expected {expected:?}"
    );
}

/// Draws `element` in a FULL_FAKE frame of `m` into a framebuffer of its pixel size cleared to `clear` (straight
/// sRGB), and reads it back.
fn draw(m: &MonitorSp, element: &OverviewPassElement, clear: [f32; 4]) -> Image {
    let size = m.pixel_size.get();
    let fb = framebuffer(size.x as i32, size.y as i32);
    let r = G_RENDERER.pin();
    let full = Region::from_rect(0.0, 0.0, size.x, size.y);
    let mut damage = full.clone();
    assert!(r.begin_full_fake_render(m, &mut damage, fb.clone()));
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(clear[0], clear[1], clear[2], clear[3]),
        },
        &full,
    );
    let er = r.element_renderer();
    for sub in element.draw(&r.context) {
        hyperwm_compositor::render::element_renderer::draw_element(
            &*er.pin(),
            &r.context,
            sub.downgrade(),
            &full,
        );
    }
    let vkimpl = G_VULKAN.pin();
    vkimpl.end(&r.context);
    r.finish_render();
    vkimpl.finish();
    Image {
        w: size.x as u32,
        data: read_framebuffer(&fb),
    }
}

/// The sub-elements of `element` in a FULL_FAKE frame (drawn nowhere afterwards).
fn sub_elements(m: &MonitorSp, element: &OverviewPassElement) -> Vec<Up<dyn IPassElement>> {
    let size = m.pixel_size.get();
    let fb = framebuffer(size.x as i32, size.y as i32);
    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, size.x, size.y);
    assert!(r.begin_full_fake_render(m, &mut damage, fb));
    let subs = element.draw(&r.context);
    r.abort_render();
    subs
}

// ---------------------------------------------------------------------------
// Scenes
// ---------------------------------------------------------------------------

fn push(transform: Transform, opacity: f64, clip: Option<RoundedRect>) -> Primitive {
    Primitive::PushGroup(Group {
        transform,
        opacity,
        clip,
    })
}

fn fill(rect: Rect, radius: f64, color: Color) -> Primitive {
    Primitive::Fill {
        shape: RoundedRect::new(rect, radius),
        color,
    }
}

/// A scene of the whole of a `w` x `h` output with `inner` inside the content group.
fn scene(w: f64, h: f64, inner: Vec<Primitive>) -> Scene {
    let mut primitives = vec![push(Transform::IDENTITY, 1.0, None)];
    primitives.extend(inner);
    primitives.push(Primitive::PopGroup);
    Scene {
        output: "OV-1".into(),
        work_area: Rect::new(0.0, 0.0, w, h),
        primitives,
    }
}

/// A projective transform taking the rect (0, 0, 200, 100) to a trapezoid whose left edge is 80 px high and right
/// edge 40 px high, as a cover turned away to the right: corners (8, 8), (88, 28), (88, 68), (8, 88).
fn turned() -> Transform {
    Transform::rect_to_quad(
        Rect::new(0.0, 0.0, 200.0, 100.0),
        [
            Point::new(8.0, 8.0),
            Point::new(88.0, 28.0),
            Point::new(88.0, 68.0),
            Point::new(8.0, 88.0),
        ],
    )
    .expect("a trapezoid")
}

// ---------------------------------------------------------------------------
// Element cases
// ---------------------------------------------------------------------------

fn the_scene_becomes_the_expected_sub_elements() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 96.0, 96.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            96.0,
            96.0,
            vec![
                // The dimming: the whole work area.
                fill(
                    Rect::new(0.0, 0.0, 96.0, 96.0),
                    10.0,
                    Color::new(0.2, 0.4, 0.6, 0.4),
                ),
                // A shadow, a border, a symbol (no font: its plain shape).
                Primitive::Shadow {
                    shape: RoundedRect::new(Rect::new(10.0, 10.0, 20.0, 20.0), 4.0),
                    offset: Point::new(0.0, 2.0),
                    blur: 8.0,
                    spread: 0.0,
                    color: Color::new(0.0, 0.0, 0.0, 0.3),
                },
                Primitive::Border {
                    shape: RoundedRect::new(Rect::new(40.0, 10.0, 30.0, 20.0), 6.0),
                    width: 2.0,
                    color: Color::new(0.0, 1.0, 0.0, 1.0),
                },
                Primitive::Symbol {
                    name: "add",
                    rect: Rect::new(10.0, 40.0, 20.0, 20.0),
                    size: 20.0,
                    color: Color::new(1.0, 1.0, 1.0, 1.0),
                },
                // A rounded clip whose top fill crosses its corners: a layer.
                push(
                    Transform::IDENTITY,
                    1.0,
                    Some(RoundedRect::new(Rect::new(40.0, 40.0, 40.0, 30.0), 8.0)),
                ),
                fill(
                    Rect::new(40.0, 40.0, 40.0, 10.0),
                    0.0,
                    Color::new(1.0, 0.0, 0.0, 1.0),
                ),
                Primitive::PopGroup,
                // A turned group: a layer shown as a mesh.
                push(turned(), 1.0, None),
                fill(
                    Rect::new(0.0, 0.0, 200.0, 100.0),
                    0.0,
                    Color::new(0.0, 0.0, 1.0, 1.0),
                ),
                Primitive::PopGroup,
            ],
        ),
    );
    let subs = sub_elements(&m, &element);
    let names: Vec<&str> = subs.iter().map(|e| e.pass_name()).collect();
    assert_eq!(
        names,
        vec![
            "RectPassElement",
            "OverviewDrawElement",
            "OverviewDrawElement",
            "TexPassElement",
            "OverviewDrawElement",
            "OverviewDrawElement",
        ]
    );
    // The dimming's rectangle: the work area, radius 10, its colour, no blur (decoration:blur:enabled is off here).
    let rect = dynamic_pointer_cast::<RectPassElement, _>(&subs[0].downgrade());
    let data = rect.pin().data.borrow().clone();
    assert_eq!(data.box_, CBox::new(0.0, 0.0, 96.0, 96.0));
    assert_eq!(data.round, 10);
    assert_eq!(
        (data.color.r, data.color.g, data.color.b, data.color.a),
        (0.2f32 as f64, 0.4f32 as f64, 0.6f32 as f64, 0.4f32 as f64)
    );
    assert!(!data.blur);
    // The element itself: a custom element bounded by the work area, with no opaque region and no live blur.
    assert_eq!(
        element.type_(),
        hyperwm_compositor::render::pass::pass_element::PassElementType::Custom
    );
    let r = G_RENDERER.pin();
    assert_eq!(
        element.bounding_box(&r.context),
        Some(CBox::new(0.0, 0.0, 96.0, 96.0))
    );
    assert!(element.opaque_region(&r.context).empty());
    assert!(!element.needs_live_blur(&r.context));

    // With the renderer's blur on, the dimming blurs what lies beneath it and the element needs the live blur.
    set_option("decoration:blur:enabled", ConfigData::Int(1));
    assert!(element.needs_live_blur(&r.context));
    drop(r);
    let subs = sub_elements(&m, &element);
    let rect = dynamic_pointer_cast::<RectPassElement, _>(&subs[0].downgrade());
    assert!(rect.pin().data.borrow().blur);
}

fn the_dimming_blends_over_what_lies_beneath() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 32.0, 32.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            32.0,
            32.0,
            vec![fill(
                Rect::new(0.0, 0.0, 32.0, 32.0),
                0.0,
                Color::new(0.2, 0.4, 0.6, 0.4),
            )],
        ),
    );
    let image = draw(&m, &element, [1.0, 1.0, 1.0, 1.0]);
    // Premultiplied over in encoded values (no colour management): c = src · a + dst · (1 − a), with dst white:
    // r = 0.2 · 0.4 + 0.6 = 0.68, g = 0.4 · 0.4 + 0.6 = 0.76, b = 0.6 · 0.4 + 0.6 = 0.84, a = 0.4 + 1 · 0.6 = 1.
    assert_px(&image, 16, 16, bgra(0.68, 0.76, 0.84, 1.0), 1);
    assert_px(&image, 0, 0, bgra(0.68, 0.76, 0.84, 1.0), 1);
}

fn rounded_fills_lose_their_corners() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 64.0, 64.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            64.0,
            64.0,
            vec![fill(
                Rect::new(8.0, 8.0, 48.0, 48.0),
                12.0,
                Color::new(1.0, 0.0, 0.0, 1.0),
            )],
        ),
    );
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    let red = bgra(1.0, 0.0, 0.0, 1.0);
    // The corner pixel (8, 8): its centre is (12 − 8.5)·√2 ≈ 4.9 px beyond the arc of radius 12 about (20, 20).
    assert_px(&image, 8, 8, [0, 0, 0, 0], 0);
    // Inside and on the straight edges.
    assert_px(&image, 32, 32, red, 0);
    assert_px(&image, 8, 32, red, 0);
    assert_px(&image, 32, 55, red, 0);
    // Outside.
    assert_px(&image, 7, 32, [0, 0, 0, 0], 0);
}

fn a_turned_cover_is_drawn_with_perspective() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 96.0, 96.0, 1.0);
    let cover = turned();
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            96.0,
            96.0,
            vec![
                push(cover, 1.0, None),
                fill(
                    Rect::new(0.0, 0.0, 100.0, 100.0),
                    0.0,
                    Color::new(1.0, 0.0, 0.0, 1.0),
                ),
                fill(
                    Rect::new(100.0, 0.0, 100.0, 100.0),
                    0.0,
                    Color::new(0.0, 0.0, 1.0, 1.0),
                ),
                Primitive::PopGroup,
            ],
        ),
    );
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    let red = bgra(1.0, 0.0, 0.0, 1.0);
    let blue = bgra(0.0, 0.0, 1.0, 1.0);
    // The face's middle line x = 100 lands where the projective map puts it. The trapezoid's heights are inversely
    // proportional to the depths of its edges, so the right edge lies twice as deep as the left (80 / 40); a point
    // a fraction u across the face lies at depth z_l·(1 + u), and its screen position along the centre line y = 48
    // (local y = 50 by symmetry) is x' = 8 + 80·t with t = u·z_r / z(u) = 2u / (1 + u): at u = 0.5, t = 2/3 and
    // x' = 8 + 160/3 ≈ 61.33 (the near half covers more of the screen).
    let boundary = cover.map(Point::new(100.0, 50.0));
    assert!(
        (boundary.x - (8.0 + 160.0 / 3.0)).abs() < 1e-9 && (boundary.y - 48.0).abs() < 1e-9,
        "{boundary:?}"
    );
    // An affine map would put it at the quad's middle, x' = 48: the cases between tell them apart.
    let row = 48;
    assert_px(&image, 48, row, red, 0);
    assert_px(&image, 58, row, red, 0);
    assert_px(&image, 64, row, blue, 0);
    assert_px(&image, 80, row, blue, 0);
    // Inside the trapezoid near its corners, and outside it.
    assert_px(&image, 10, 12, red, 0);
    assert_px(&image, 86, 34, blue, 0);
    assert_px(&image, 86, 20, [0, 0, 0, 0], 0);
    assert_px(&image, 92, 48, [0, 0, 0, 0], 0);
}

fn a_rounded_clip_crossing_content_goes_through_a_layer() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 64.0, 64.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            64.0,
            64.0,
            vec![
                push(
                    Transform::IDENTITY,
                    1.0,
                    Some(RoundedRect::new(Rect::new(8.0, 8.0, 48.0, 40.0), 12.0)),
                ),
                fill(
                    Rect::new(8.0, 8.0, 48.0, 40.0),
                    0.0,
                    Color::new(0.0, 0.0, 1.0, 1.0),
                ),
                fill(
                    Rect::new(8.0, 8.0, 48.0, 10.0),
                    0.0,
                    Color::new(1.0, 0.0, 0.0, 1.0),
                ),
                Primitive::PopGroup,
            ],
        ),
    );
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    // The clip's corner pixel (8, 8) lies outside its arc (about (20, 20), radius 12): transparent, for both fills.
    assert_px(&image, 8, 8, [0, 0, 0, 0], 0);
    assert_px(&image, 55, 47, [0, 0, 0, 0], 0);
    // The red band at the top between the arcs, the blue panel below it.
    assert_px(&image, 32, 10, bgra(1.0, 0.0, 0.0, 1.0), 0);
    assert_px(&image, 32, 30, bgra(0.0, 0.0, 1.0, 1.0), 0);
    assert_px(&image, 8, 30, bgra(0.0, 0.0, 1.0, 1.0), 0);
}

fn shadows_fall_off_with_the_power() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 64.0, 64.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            64.0,
            64.0,
            vec![Primitive::Shadow {
                shape: RoundedRect::new(Rect::new(16.0, 16.0, 32.0, 32.0), 0.0),
                offset: Point::new(0.0, 0.0),
                blur: 16.0,
                spread: 0.0,
                color: Color::new(0.0, 0.0, 0.0, 1.0),
            }],
        ),
    );
    let image = draw(&m, &element, [1.0, 1.0, 1.0, 1.0]);
    // The shadow's box is the shape grown by 16 / 2: (8, 8, 48, 48), its range 16, the power
    // decoration:shadow:render_power = 3. On the row y = 32 (no corner), a pixel centre at x + 0.5 lies
    // `smallest` = x + 0.5 − 8 from the box's left edge, and the shadow's alpha is (smallest / 16)³ (shadow.glsl),
    // black over white: 1 − alpha.
    let expect = |x: u32| {
        let smallest: f64 = f64::from(x) + 0.5 - 8.0;
        let alpha = (smallest / 16.0).clamp(0.0, 1.0).powi(3);
        let v = 1.0 - alpha;
        bgra(v, v, v, 1.0)
    };
    for x in [9, 12, 16, 20, 23, 24, 30] {
        assert_px(&image, x, 32, expect(x), 2);
    }
    // Outside its box nothing is drawn.
    assert_px(&image, 6, 32, bgra(1.0, 1.0, 1.0, 1.0), 0);
}

fn borders_lie_inside_their_shape() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 64.0, 64.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            64.0,
            64.0,
            vec![Primitive::Border {
                shape: RoundedRect::new(Rect::new(8.0, 8.0, 48.0, 48.0), 0.0),
                width: 3.0,
                color: Color::new(0.0, 1.0, 0.0, 1.0),
            }],
        ),
    );
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    let green = bgra(0.0, 1.0, 0.0, 1.0);
    // Three pixels inside each edge: x from 8 to 10 on the left, 53 to 55 on the right.
    for (x, y) in [
        (8, 32),
        (10, 32),
        (53, 32),
        (55, 32),
        (32, 8),
        (32, 10),
        (32, 55),
    ] {
        assert_px(&image, x, y, green, 0);
    }
    for (x, y) in [(7, 32), (11, 32), (32, 32), (56, 32), (32, 11)] {
        assert_px(&image, x, y, [0, 0, 0, 0], 0);
    }
}

fn symbols_without_their_font_are_plain_shapes() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 64.0, 64.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            64.0,
            64.0,
            vec![Primitive::Symbol {
                name: "add",
                rect: Rect::new(16.0, 16.0, 24.0, 24.0),
                size: 24.0,
                color: Color::new(1.0, 1.0, 1.0, 1.0),
            }],
        ),
    );
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    let white = bgra(1.0, 1.0, 1.0, 1.0);
    // "add" on Material's 24-unit grid at 24 px: a vertical bar over x 11..13 and y 5..19, a horizontal one over
    // x 5..19 and y 11..13, from the item's top-left (16, 16).
    assert_px(&image, 16 + 11, 16 + 6, white, 0);
    assert_px(&image, 16 + 6, 16 + 12, white, 0);
    assert_px(&image, 16 + 2, 16 + 2, [0, 0, 0, 0], 0);
    assert_px(&image, 16 + 20, 16 + 20, [0, 0, 0, 0], 0);
}

fn icon_files_are_fitted_and_centred() {
    let Some(_env) = Env::new() else { return };
    let dir = scratch_dir("icons");
    let path = dir.join("square.svg");
    std::fs::write(
        &path,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\"><rect width=\"16\" height=\"16\" \
         fill=\"#00ff00\"/></svg>",
    )
    .expect("the icon");
    let m = monitor("OV-1", 64.0, 64.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        scene(
            64.0,
            64.0,
            vec![Primitive::Image {
                path: path.clone(),
                dest: Rect::new(8.0, 8.0, 32.0, 16.0),
            }],
        ),
    );
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    // A square fitted into 32 x 16 is 16 x 16 (fit_size: min(32/16, 16/16) = 1), centred: x from 8 + 8 = 16 to 32.
    assert_px(&image, 20, 12, bgra(0.0, 1.0, 0.0, 1.0), 0);
    assert_px(&image, 31, 23, bgra(0.0, 1.0, 0.0, 1.0), 0);
    assert_px(&image, 12, 12, [0, 0, 0, 0], 0);
    assert_px(&image, 34, 12, [0, 0, 0, 0], 0);
    // The image is cached under the size it was fitted into.
    let images =
        inspect_cache("OV-1", OverviewContent::Scene, |c| c.image_keys()).expect("a cache");
    assert_eq!(images, vec![(path, 32, 16)]);
}

fn text_is_drawn_with_the_fonts() {
    let Some(_env) = Env::new() else { return };
    // The system's font directory (a standard path; nothing of the user's): skipped without a face there.
    let fonts = FontMeasurer::with_dirs(&[PathBuf::from("/usr/share/fonts")]);
    if fonts.db().faces().is_empty() {
        println!("skipped: no fonts under /usr/share/fonts");
        return;
    }
    set_font_override(Some(fonts));
    let m = monitor("OV-1", 96.0, 48.0, 1.0);
    let run = TextRun {
        text: "HHHH".into(),
        origin: Point::new(8.0, 8.0),
        max_width: None,
        style: TextStyle {
            pixel_size: 20.0,
            weight: FontWeight::Normal,
        },
        color: Color::new(1.0, 1.0, 1.0, 1.0),
    };
    let element =
        OverviewPassElement::from_scene(&m, scene(96.0, 48.0, vec![Primitive::Text(run)]));
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    // Ink inside the text's box (four capitals of a 20 px font from (8, 8)), none far from it.
    let mut inked = 0;
    for y in 0..48 {
        for x in 0..96 {
            if image.px(x, y)[3] > 0 {
                assert!(
                    (4..90).contains(&x) && (4..40).contains(&y),
                    "ink at ({x}, {y})"
                );
                inked += 1;
            }
        }
    }
    assert!(inked > 40, "{inked} inked pixels");
    let keys = inspect_cache("OV-1", OverviewContent::Scene, |c| c.raster_keys()).expect("a cache");
    assert_eq!(keys.len(), 1);
    assert!(keys[0].contains("HHHH"));
}

fn the_cache_drops_what_a_frame_no_longer_draws() {
    let Some(_env) = Env::new() else { return };
    let symbol = |name: &'static str| Primitive::Symbol {
        name,
        rect: Rect::new(4.0, 4.0, 16.0, 16.0),
        size: 16.0,
        color: Color::new(1.0, 1.0, 1.0, 1.0),
    };
    let m = monitor("OV-1", 32.0, 32.0, 1.0);
    let both = OverviewPassElement::from_scene(
        &m,
        scene(32.0, 32.0, vec![symbol("add"), symbol("close")]),
    );
    draw(&m, &both, [0.0, 0.0, 0.0, 0.0]);
    let keys =
        || inspect_cache("OV-1", OverviewContent::Scene, |c| c.raster_keys()).expect("a cache");
    assert_eq!(keys().len(), 2);
    assert!(keys()[0].contains("add") && keys()[1].contains("close"));
    // A frame without "add" drops it.
    let one = OverviewPassElement::from_scene(&m, scene(32.0, 32.0, vec![symbol("close")]));
    draw(&m, &one, [0.0, 0.0, 0.0, 0.0]);
    let after = keys();
    assert_eq!(after.len(), 1);
    assert!(after[0].contains("close"));
    // Another scale rasterises anew (16 logical px at scale 2 are 32 px), and the old raster goes.
    let m2 = monitor("OV-1", 64.0, 64.0, 2.0);
    let scaled = OverviewPassElement::from_scene(&m2, scene(32.0, 32.0, vec![symbol("close")]));
    draw(&m2, &scaled, [0.0, 0.0, 0.0, 0.0]);
    let scaled_keys = keys();
    assert_eq!(scaled_keys.len(), 1);
    assert_ne!(scaled_keys, after);
    // The card has a cache of its own; forgetting the output drops both.
    forget_output("OV-1");
    assert!(inspect_cache("OV-1", OverviewContent::Scene, |c| c.raster_keys()).is_none());
}

fn the_scene_stays_in_its_work_area() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 64.0, 64.0, 1.0);
    let element = OverviewPassElement::from_scene(
        &m,
        Scene {
            output: "OV-1".into(),
            work_area: Rect::new(0.0, 16.0, 64.0, 32.0),
            primitives: vec![
                push(Transform::translate(0.0, 16.0), 1.0, None),
                fill(
                    Rect::new(8.0, -8.0, 48.0, 64.0),
                    0.0,
                    Color::new(1.0, 0.0, 0.0, 1.0),
                ),
                Primitive::PopGroup,
            ],
        },
    );
    let image = draw(&m, &element, [0.0, 0.0, 0.0, 0.0]);
    // The fill spans y 8..72 on the output; only the work area's rows 16..48 are drawn.
    assert_px(&image, 32, 12, [0, 0, 0, 0], 0);
    assert_px(&image, 32, 16, bgra(1.0, 0.0, 0.0, 1.0), 0);
    assert_px(&image, 32, 47, bgra(1.0, 0.0, 0.0, 1.0), 0);
    assert_px(&image, 32, 50, [0, 0, 0, 0], 0);
}

fn the_card_is_drawn_where_its_primitives_say() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("OV-1", 64.0, 64.0, 2.0);
    let card = OverviewPassElement::from_card(
        &m,
        vec![
            push(Transform::translate(4.0, 20.0), 1.0, None),
            fill(
                Rect::new(0.0, 0.0, 16.0, 8.0),
                4.0,
                Color::new(0.0, 1.0, 0.0, 1.0),
            ),
            Primitive::PopGroup,
        ],
    );
    let image = draw(&m, &card, [0.0, 0.0, 0.0, 0.0]);
    // At scale 2 the card's fill covers (8, 40, 32, 16) px with corners of radius 8.
    assert_px(&image, 24, 48, bgra(0.0, 1.0, 0.0, 1.0), 0);
    assert_px(&image, 8, 40, [0, 0, 0, 0], 0);
    assert_px(&image, 24, 38, [0, 0, 0, 0], 0);
    let r = G_RENDERER.pin();
    // Its bounding box is its primitives' (logical, output-local).
    assert_eq!(
        card.bounding_box(&r.context),
        Some(CBox::new(4.0, 20.0, 16.0, 8.0))
    );
}

// ---------------------------------------------------------------------------
// The running overview
// ---------------------------------------------------------------------------

/// The fixture's monitor's name.
const OUTPUT: &str = "TEST-1";
/// Long enough for the atomic opening (500 ms) and the chrome's fade.
const SETTLE_MS: u64 = 900;

/// The in-process compositor of the input tests with the overview's manager and the renderer on lavapipe.
struct Running {
    f: input_support::Fixture,
    _renderer: Option<RendererGuard>,
}

impl Drop for Running {
    fn drop(&mut self) {
        G_OVERVIEW_MANAGER.reset();
        self._renderer.take();
    }
}

impl Running {
    fn new(name: &str) -> Option<Running> {
        let ctx = context()?;
        let f =
            input_support::Fixture::new(name, &[("decoration:blur:enabled", ConfigData::Int(0))]);
        {
            let registry = registry();
            let registered = registry
                .names()
                .iter()
                .any(|name| registry.origin(name) == Some(DispatcherOrigin::Builtin));
            if !registered {
                register_builtins(&registry);
            }
        }
        let renderer = RendererGuard::new(ctx);
        f.monitor.drm_format.set(DRM_FORMAT_ARGB8888);
        f.monitor
            .image_description
            .set(get_default_image_description());
        G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
            ThemeSource::with_settings(ShellSettings::default(), false),
            FontMeasurer::with_dirs(&[scratch_dir(&format!("{name}-fonts"))]),
            AppIdentities::with_dirs(
                &[scratch_dir(&format!("{name}-apps"))],
                &[scratch_dir(&format!("{name}-icons"))],
            ),
        ));
        Some(Running {
            f,
            _renderer: Some(renderer),
        })
    }

    /// A mapped window of `app` over the whole output whose surface shows a solid colour (straight sRGB, opaque).
    fn window(
        &self,
        app: &str,
        color: [u8; 3],
    ) -> (
        hyperwm_compositor::desktop::desktop_types::WindowSp,
        input_support::Surf,
    ) {
        let (window, surf) = self.f.window(app, CBox::new(0.0, 0.0, 1920.0, 1080.0));
        // Later commits keep the texture given here.
        surf.texture.set(None);
        let pixels: Vec<u8> = (0..16)
            .flat_map(|_| [color[2], color[1], color[0], 255])
            .collect();
        let texture = G_RENDERER.pin().create_texture_argb(4, 4, &pixels);
        assert!(texture.valid());
        {
            let mut current = surf.server.current.borrow_mut();
            current.texture = texture;
            current.size = Vector2D::new(1920.0, 1080.0);
            current.buffer_size = Vector2D::new(4.0, 4.0);
        }
        (window, surf)
    }

    fn open(&self) {
        registry().dispatch("overview", "open");
        self.f.run_for(SETTLE_MS);
        assert!(render::shows_on(&self.f.monitor), "the overview shows");
    }
}

/// The output pixel of a scene's point inside the window `address`'s picture: `at` in units of the picture's size
/// (0 to 1), mapped by the transform of its `Window` primitive's groups.
fn window_point(scene: &Scene, address: &str, at: (f64, f64)) -> Option<Point> {
    scene
        .flatten()
        .iter()
        .find_map(|flat| match flat.primitive {
            Primitive::Window { address: a, dest } if a == address => flat.transform.try_map(
                Point::new(dest.x + dest.width * at.0, dest.y + dest.height * at.1),
            ),
            _ => None,
        })
}

fn the_running_overview_draws_its_covers() {
    let Some(r) = Running::new("ovr-covers") else {
        return;
    };
    let _alpha = r.window("alpha", [255, 0, 0]);
    let _beta = r.window("beta", [0, 0, 255]);
    r.open();
    let scene = render::scene_for(&r.f.monitor).expect("a scene");
    let (selected, addresses) = {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        let overview = overviews
            .outputs
            .get(OUTPUT)
            .expect("the monitor's overview");
        let selected = overview.selected_window().expect("a selected window");
        let addresses: Vec<String> =
            hyperwm_compositor::render::pass::overview_pass_element::windows_drawn(
                &scene.primitives,
            )
            .into_iter()
            .collect();
        (selected, addresses)
    };
    assert_eq!(addresses.len(), 2, "both windows have covers");
    let element =
        OverviewPassElement::scene_element(&r.f.monitor).expect("the element while it shows");
    let image = draw(&r.f.monitor, &element, [0.5, 0.5, 0.5, 1.0]);
    let colour_of = |address: &str| {
        let window = hyperwm_compositor::overview::model::window_by_address(address);
        if window.metadata().app_id() == "alpha" {
            bgra(1.0, 0.0, 0.0, 1.0)
        } else {
            bgra(0.0, 0.0, 1.0, 1.0)
        }
    };
    // The selected cover is the upright one in the middle of the work area (docs/OVERVIEW.md section 13.2 item 10),
    // drawn last, over the turned side cover; it shows its window's colour at its picture's centre.
    let middle = window_point(&scene, &selected, (0.5, 0.5)).expect("the selected cover");
    assert!((middle.x - 960.0).abs() < 1.0, "{middle:?}");
    assert_px(
        &image,
        middle.x as u32,
        middle.y as u32,
        colour_of(&selected),
        0,
    );
    let left = window_point(&scene, &selected, (0.0, 0.5)).expect("the selected cover's left edge");
    let right =
        window_point(&scene, &selected, (1.0, 0.5)).expect("the selected cover's right edge");
    // The side cover is turned and mostly behind the selected one: of its picture's outer strips (2 % from either
    // edge) the one outside the selected cover's horizontal extent shows, where the scene's projective transform
    // puts it, in its window's colour.
    let side = addresses
        .iter()
        .find(|a| **a != selected)
        .expect("the side cover");
    let visible = [0.02, 0.98]
        .iter()
        .filter_map(|u| window_point(&scene, side, (*u, 0.5)))
        .find(|p| p.x < left.x - 2.0 || p.x > right.x + 2.0)
        .expect("a strip of the side cover beside the selected one");
    assert_px(
        &image,
        visible.x as u32,
        visible.y as u32,
        colour_of(side),
        0,
    );
    // Where no cover is, the dimming lies over the grey the frame was cleared to: the scene's dimming colour
    // (its second primitive) over 0.5 grey, c = src · a + 0.5 · (1 − a).
    let Primitive::Fill { color, .. } = &scene.primitives[1] else {
        panic!("the dimming first");
    };
    let blend = |c: f32| f64::from(c) * f64::from(color.a) + 0.5 * (1.0 - f64::from(color.a));
    assert_px(
        &image,
        4,
        1076,
        bgra(blend(color.r), blend(color.g), blend(color.b), 1.0),
        1,
    );
}

fn the_renderer_draws_the_overview_in_place_of_the_windows() {
    let Some(r) = Running::new("ovr-pass") else {
        return;
    };
    let _alpha = r.window("alpha", [255, 0, 0]);
    let _beta = r.window("beta", [0, 0, 255]);
    r.open();
    let scene = render::scene_for(&r.f.monitor).expect("a scene");
    let selected = {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let overviews = mgr.overviews.borrow();
        overviews
            .outputs
            .get(OUTPUT)
            .expect("the monitor's overview")
            .selected_window()
            .expect("a selected window")
    };
    // A frame of the monitor's clients through the render pass (render_all_clients_for_workspace, ended by
    // end_render), as the renderer draws an output.
    let m = r.f.monitor.clone();
    let size = m.pixel_size.get();
    let fb = framebuffer(size.x as i32, size.y as i32);
    let renderer = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, size.x, size.y);
    assert!(renderer.begin_full_fake_render(&m, &mut damage, fb.clone()));
    renderer.render_all_clients_for_workspace(
        &renderer.context,
        &m,
        &m.active_workspace.get(),
        &hyperwm_compositor::helpers::time::time::steady_now(),
        &Vector2D::default(),
        1.0,
    );
    let _ = renderer.end_render(None);
    G_VULKAN.pin().finish();
    let image = Image {
        w: size.x as u32,
        data: read_framebuffer(&fb),
    };
    // The selected cover shows its window (beta's blue or alpha's red) where the scene puts it.
    let middle = window_point(&scene, &selected, (0.5, 0.5)).expect("the selected cover");
    let window = hyperwm_compositor::overview::model::window_by_address(&selected);
    let colour = if window.metadata().app_id() == "alpha" {
        bgra(1.0, 0.0, 0.0, 1.0)
    } else {
        bgra(0.0, 0.0, 1.0, 1.0)
    };
    assert_px(&image, middle.x as u32, middle.y as u32, colour, 0);
    // The windows themselves are not drawn: at the work area's corners, where dwindle tiles them (each over half the
    // output) and no cover lies, neither window's colour shows, only the background under the dimming.
    for (x, y) in [(4, 4), (1915, 1075)] {
        let px = image.px(x, y);
        assert!(
            !near(px, bgra(1.0, 0.0, 0.0, 1.0), 8) && !near(px, bgra(0.0, 0.0, 1.0, 1.0), 8),
            "({x}, {y}): {px:?}"
        );
        assert_eq!(px[3], 255, "the background is opaque at ({x}, {y})");
    }
}

fn a_locked_session_draws_no_overview() {
    let Some(r) = Running::new("ovr-lock") else {
        return;
    };
    let _alpha = r.window("alpha", [255, 0, 0]);
    r.open();
    assert!(OverviewPassElement::scene_element(&r.f.monitor).is_some());
    assert!(render::background_policy(&r.f.monitor).is_some());
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    // The lock screen comes first: no scene, no card, no background policy (docs/OVERVIEW.md section 12).
    assert!(OverviewPassElement::scene_element(&r.f.monitor).is_none());
    assert!(OverviewPassElement::card_element(&r.f.monitor).is_none());
    assert!(render::background_policy(&r.f.monitor).is_none());
    G_SESSION_LOCK_MANAGER.pin().shell_unlock();
}

fn the_desktop_shows_through_a_fading_overview() {
    let Some(r) = Running::new("ovr-fade") else {
        return;
    };
    let _alpha = r.window("alpha", [255, 0, 0]);
    r.open();
    assert!(!render::desktop_shows_through(&r.f.monitor));
    assert!(render::background_policy(&r.f.monitor).is_some());
    // The content at half its opacity (the fade going home): no background policy, the element over the desktop.
    {
        let mgr = G_OVERVIEW_MANAGER.pin();
        let mut overviews = mgr.overviews.borrow_mut();
        overviews
            .outputs
            .get_mut(OUTPUT)
            .expect("the monitor's overview")
            .content_opacity = 0.5;
    }
    assert!(render::desktop_shows_through(&r.f.monitor));
    assert!(render::background_policy(&r.f.monitor).is_none());
    let element =
        OverviewPassElement::scene_element(&r.f.monitor).expect("the element while it shows");
    assert!(element.desktop_shows_through());
    assert_eq!(element.content_opacity(), 0.5);
}

// ---------------------------------------------------------------------------
// The checks docs/OVERVIEW.md section 14.9 left to the renderer
// ---------------------------------------------------------------------------

/// Runs `f` on the fixture's monitor's overview.
fn with_overview<R>(f: impl FnOnce(&mut Overview) -> R) -> R {
    let mgr = G_OVERVIEW_MANAGER.pin();
    let mut overviews = mgr.overviews.borrow_mut();
    f(overviews
        .outputs
        .get_mut(OUTPUT)
        .expect("the monitor's overview"))
}

/// A frame of `m`'s clients through the render pass (render_all_clients_for_workspace, ended by end_render), as the
/// renderer draws an output, read back.
fn render_output(m: &MonitorSp) -> Image {
    let size = m.pixel_size.get();
    let fb = framebuffer(size.x as i32, size.y as i32);
    let renderer = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, size.x, size.y);
    assert!(renderer.begin_full_fake_render(m, &mut damage, fb.clone()));
    renderer.render_all_clients_for_workspace(
        &renderer.context,
        m,
        &m.active_workspace.get(),
        &hyperwm_compositor::helpers::time::time::steady_now(),
        &Vector2D::default(),
        1.0,
    );
    let _ = renderer.end_render(None);
    G_VULKAN.pin().finish();
    Image {
        w: size.x as u32,
        data: read_framebuffer(&fb),
    }
}

/// Ten distinct opaque colours (straight sRGB), one per window.
const TEN_COLOURS: [[u8; 3]; 10] = [
    [255, 0, 0],
    [0, 255, 0],
    [0, 0, 255],
    [255, 255, 0],
    [255, 0, 255],
    [0, 255, 255],
    [255, 128, 0],
    [128, 0, 255],
    [0, 128, 64],
    [128, 255, 128],
];

fn the_fifth_cover_s_sliver_leaves_at_once_at_the_end_of_the_opening() {
    // docs/OVERVIEW.md section 14.9, the first check left to the renderer. Side cover n places its outer edge
    // (SELECTED_WIDTH / 2 + n · STRIP) × width from the view's centre (covers::rest_pose): the fourth's at
    // 0.25 + 4 · 0.06 = 0.49, the fifth's at 0.55, past the view's edge at 0.5, so covers::shown is false for it and
    // the scene draws it only while the windows fly (CoverState::visible: shown || flies && progress < 1). Its part
    // between 0.49 and 0.5 of the width from the centre lies outside every inner cover (they end at their outer edges,
    // at most 0.49): while it flies, a strip 0.01 × 1920 = 19.2 px wide shows it at the view's edge; at progress 1 it
    // is not drawn. With ten windows a cover five places from the selected one always exists (for a selected index s
    // of 0 to 9, s + 5 ≤ 9 or s − 5 ≥ 0).
    let Some(r) = Running::new("ovr-sliver") else {
        return;
    };
    let mut windows = Vec::new();
    for (index, colour) in TEN_COLOURS.iter().enumerate() {
        windows.push(r.window(&format!("app{index}"), *colour));
    }
    // The atomic opening's first state: no frame has advanced it yet.
    registry().dispatch("overview", "open");
    let (fifth, side, colour) = with_overview(|o| {
        assert_eq!(o.phase, Phase::Opening);
        let row = &o.rows[o.anchor_index()];
        assert_eq!(row.covers.len(), 10, "every window has a cover");
        let scroll = row.scroll.value;
        let (index, cover) = row
            .covers
            .iter()
            .enumerate()
            .find(|(index, _)| ((*index as f64 - scroll).abs() - 5.0).abs() < 1e-9)
            .expect("a cover five places from the middle");
        let window = hyperwm_compositor::overview::model::window_by_address(&cover.address);
        let app: usize = window.metadata().app_id()["app".len()..]
            .parse()
            .expect("app<n>");
        let [r8, g8, b8] = TEN_COLOURS[app];
        let colour = bgra(
            f64::from(r8) / 255.0,
            f64::from(g8) / 255.0,
            f64::from(b8) / 255.0,
            1.0,
        );
        (
            cover.address.clone(),
            (index as f64 - scroll).signum(),
            colour,
        )
    });
    let frame = |progress: f64| {
        with_overview(|o| {
            o.progress = progress;
            o.update_rows();
        });
        let element =
            OverviewPassElement::scene_element(&r.f.monitor).expect("the element while it shows");
        let scene = render::scene_for(&r.f.monitor).expect("a scene");
        (draw(&r.f.monitor, &element, [0.5, 0.5, 0.5, 1.0]), scene)
    };
    let (flying, scene) = frame(0.999);
    let drawn = |scene: &Scene| {
        hyperwm_compositor::render::pass::overview_pass_element::windows_drawn(&scene.primitives)
            .contains(&fifth)
    };
    assert!(
        drawn(&scene),
        "the fifth cover is drawn while the windows fly"
    );
    let (ended, scene) = frame(1.0);
    assert!(!drawn(&scene), "the fifth cover is not drawn at progress 1");
    // The strip on the fifth cover's side: the pixel columns whose centres lie between 0.49 and 0.5 of the work area's
    // width from its centre, on its middle row.
    let area = scene.work_area;
    let y = (area.y + area.height / 2.0) as u32;
    let inner = area.x + area.width / 2.0 + side * 0.49 * area.width;
    let outer = area.x + area.width / 2.0 + side * 0.5 * area.width;
    let (low, high) = if side > 0.0 {
        (inner, outer)
    } else {
        (outer, inner)
    };
    let strip: Vec<u32> = (area.x as u32..(area.x + area.width) as u32)
        .filter(|x| {
            let centre = f64::from(*x) + 0.5;
            centre > low && centre < high
        })
        .collect();
    assert_eq!(strip.len(), 19, "0.01 × 1920 = 19.2 px: 19 pixel centres");
    // Two pixels in from the view's edge, more than the fourth cover's shadow reach (its box grows by half the 16 dp
    // blur and goes 6 dp down) from the fourth's outer edge: the fifth cover's window at 0.999, none of it at 1.
    let edge_x = if side > 0.0 {
        strip[strip.len() - 3]
    } else {
        strip[2]
    };
    assert_px(&flying, edge_x, y, colour, 1);
    let width = strip
        .iter()
        .filter(|x| !near(flying.px(**x, y), ended.px(**x, y), 8))
        .count();
    let height = (area.y as u32..(area.y + area.height) as u32)
        .filter(|row| near(flying.px(edge_x, *row), colour, 1))
        .count();
    assert!(
        (15..=21).contains(&width),
        "the sliver at 0.999 is {width} px wide"
    );
    for x in &strip {
        assert!(
            !near(ended.px(*x, y), colour, 40),
            "nothing of the fifth cover at ({x}, {y}) at progress 1"
        );
    }
    // Settled (Phase::Open, progress 1): still none of it.
    r.f.run_for(SETTLE_MS);
    assert_eq!(with_overview(|o| o.phase), Phase::Open);
    let element =
        OverviewPassElement::scene_element(&r.f.monitor).expect("the element while it shows");
    let settled = draw(&r.f.monitor, &element, [0.5, 0.5, 0.5, 1.0]);
    for x in &strip {
        assert!(
            !near(settled.px(*x, y), colour, 40),
            "nothing of the fifth cover at ({x}, {y}) once open"
        );
    }
    println!(
        "measured: the fifth cover's sliver, {width} x {height} px at the view's edge, goes between progress 0.999 and 1"
    );
}

fn at_progress_0_the_anchor_row_stacks_by_depth_not_by_the_desktop_s_order() {
    // docs/OVERVIEW.md section 14.9, the second check left to the renderer. Two floating windows overlap: alpha
    // (800 x 500 at (100, 100)) has the focus, beta (800 x 500 at (600, 400)) is raised over it. They overlap in
    // (600, 400)–(900, 600); alpha's centre (500, 350) lies outside beta. The desktop draws floating windows in the
    // window list's order (render_workspace_windows, "floating on top"), so the desktop shows beta in the overlap. The
    // overview selects the focused window, alpha, as the cover in the middle (offset 0) and beta stands beside it
    // (offset ±1); the anchor row is drawn in depth order (covers::draw_order: the outermost first, the middle one
    // last), also at progress 0, where every cover stands at its window's place facing the viewer: alpha in the
    // overlap. The first frame of the atomic opening swaps the overlap from beta to alpha.
    let Some(r) = Running::new("ovr-stack") else {
        return;
    };
    // Drawing a window asks the ANR manager whether it responds (decorations); the guard resets it before the fixture
    // goes.
    struct Anr;
    impl Drop for Anr {
        fn drop(&mut self) {
            G_ANR_MANAGER.reset();
        }
    }
    G_ANR_MANAGER.set(AnrManager::create());
    let _anr = Anr;
    let (alpha, _sa) = r.window("alpha", [255, 0, 0]);
    let (beta, _sb) = r.window("beta", [0, 0, 255]);
    for (window, at) in [
        (&alpha, Vector2D::new(100.0, 100.0)),
        (&beta, Vector2D::new(600.0, 400.0)),
    ] {
        config_actions::float_window(
            config_actions::TogglableAction::Enable,
            Some(window.clone()),
        )
        .expect("floats");
        config_actions::resize(Vector2D::new(800.0, 500.0), false, Some(window.clone()))
            .expect("resized");
        config_actions::move_(at, false, Some(window.clone())).expect("moved");
    }
    config_actions::focus(alpha.clone()).expect("focus alpha");
    window_state().raise(&beta);
    alpha
        .workspace
        .get()
        .space()
        .recalculate(Default::default());
    for window in [&alpha, &beta] {
        // The frame shows the boxes at once (no move animation in between).
        let position = window.geometric.position_animation().pin();
        position.set_value_and_warp(position.goal());
        let size = window.geometric.size_animation().pin();
        size.set_value_and_warp(size.goal());
        // on_map warps a new window's dim to decoration:dim_strength and the focus change animates it back to 0
        // (fade_dim); no animation runs here, so the settled value is warped.
        window.presentation().warp_dim_percent(0.0);
    }
    // The workspace's fade-in has not run (no animation runs here): its settled alpha, as a frame after it shows.
    alpha
        .workspace
        .get()
        .presentable
        .alpha
        .pin()
        .set_value_and_warp(1.0);
    assert!(alpha.is_floating() && beta.is_floating());
    assert!(focus_state().window() == alpha, "alpha has the focus");
    let order = window_state().windows();
    let position = |w: &WindowSp| order.iter().position(|o| o == w).expect("listed");
    assert!(position(&alpha) < position(&beta), "beta is above alpha");
    let red = bgra(1.0, 0.0, 0.0, 1.0);
    let blue = bgra(0.0, 0.0, 1.0, 1.0);
    let overlap = (750, 500);
    let desktop = render_output(&r.f.monitor);
    assert_px(&desktop, 300, 300, red, 0);
    assert_px(&desktop, 1200, 800, blue, 0);
    assert_px(&desktop, overlap.0, overlap.1, blue, 0);

    // The atomic opening's first state (progress 0): no frame has advanced it yet.
    registry().dispatch("overview", "open");
    let selected = with_overview(|o| {
        assert_eq!(o.phase, Phase::Opening);
        assert_eq!(o.progress, 0.0);
        o.selected_window().expect("a selected window")
    });
    assert_eq!(
        selected,
        address_of(&alpha),
        "the focused window is the selected cover"
    );
    let scene = render::scene_for(&r.f.monitor).expect("a scene");
    // Every cover at its window's place: the picture's centre at the window's centre.
    let centre = window_point(&scene, &address_of(&beta), (0.5, 0.5)).expect("beta's cover");
    assert!(
        (centre.x - 1000.0).abs() < 0.5 && (centre.y - 650.0).abs() < 0.5,
        "{centre:?}"
    );
    let first = render_output(&r.f.monitor);
    assert_px(&first, 300, 300, red, 0);
    assert_px(&first, 1200, 800, blue, 0);
    assert_px(&first, overlap.0, overlap.1, red, 0);
    let swapped = (600..900)
        .flat_map(|x| (400..600).map(move |y| (x, y)))
        .filter(|(x, y)| near(desktop.px(*x, *y), blue, 0) && near(first.px(*x, *y), red, 0))
        .count();
    println!(
        "measured: at progress 0, {swapped} px of the 300 x 200 overlap turn from beta to alpha"
    );
    assert!(swapped > 300 * 200 * 9 / 10, "{swapped} px swapped");
}

/// A case wrapped to run on a thread of its own.
type Case = Box<dyn Fn()>;

/// Runs `case` on a thread of its own (the compositor's globals and the element's caches are thread-local).
fn on_thread(case: fn()) -> impl Fn() {
    move || {
        let result = std::thread::Builder::new()
            .name("case".into())
            .spawn(case)
            .expect("a thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    let cases: Vec<(&str, fn())> = vec![
        (
            "the_scene_becomes_the_expected_sub_elements",
            the_scene_becomes_the_expected_sub_elements,
        ),
        (
            "the_dimming_blends_over_what_lies_beneath",
            the_dimming_blends_over_what_lies_beneath,
        ),
        (
            "rounded_fills_lose_their_corners",
            rounded_fills_lose_their_corners,
        ),
        (
            "a_turned_cover_is_drawn_with_perspective",
            a_turned_cover_is_drawn_with_perspective,
        ),
        (
            "a_rounded_clip_crossing_content_goes_through_a_layer",
            a_rounded_clip_crossing_content_goes_through_a_layer,
        ),
        (
            "shadows_fall_off_with_the_power",
            shadows_fall_off_with_the_power,
        ),
        (
            "borders_lie_inside_their_shape",
            borders_lie_inside_their_shape,
        ),
        (
            "symbols_without_their_font_are_plain_shapes",
            symbols_without_their_font_are_plain_shapes,
        ),
        (
            "icon_files_are_fitted_and_centred",
            icon_files_are_fitted_and_centred,
        ),
        ("text_is_drawn_with_the_fonts", text_is_drawn_with_the_fonts),
        (
            "the_cache_drops_what_a_frame_no_longer_draws",
            the_cache_drops_what_a_frame_no_longer_draws,
        ),
        (
            "the_scene_stays_in_its_work_area",
            the_scene_stays_in_its_work_area,
        ),
        (
            "the_card_is_drawn_where_its_primitives_say",
            the_card_is_drawn_where_its_primitives_say,
        ),
        (
            "the_running_overview_draws_its_covers",
            the_running_overview_draws_its_covers,
        ),
        (
            "the_renderer_draws_the_overview_in_place_of_the_windows",
            the_renderer_draws_the_overview_in_place_of_the_windows,
        ),
        (
            "a_locked_session_draws_no_overview",
            a_locked_session_draws_no_overview,
        ),
        (
            "the_desktop_shows_through_a_fading_overview",
            the_desktop_shows_through_a_fading_overview,
        ),
        (
            "the_fifth_cover_s_sliver_leaves_at_once_at_the_end_of_the_opening",
            the_fifth_cover_s_sliver_leaves_at_once_at_the_end_of_the_opening,
        ),
        (
            "at_progress_0_the_anchor_row_stacks_by_depth_not_by_the_desktop_s_order",
            at_progress_0_the_anchor_row_stacks_by_depth_not_by_the_desktop_s_order,
        ),
    ];
    let wrapped: Vec<(&str, Case)> = cases
        .into_iter()
        .map(|(name, case)| (name, Box::new(on_thread(case)) as Case))
        .collect();
    let refs: Vec<(&str, &dyn Fn())> = wrapped
        .iter()
        .map(|(name, case)| (*name, case.as_ref()))
        .collect();
    run_cases(&refs);
    let _ = std::fs::remove_dir_all(
        Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("overview-render-{}", std::process::id())),
    );
}
