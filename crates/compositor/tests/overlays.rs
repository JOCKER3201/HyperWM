// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit overlays): the overlays
// (src/error_overlay, src/notification, src/debug/overlay), the background, the
// assets, the text and the lock-dead screen of src/render/renderer.rs, drawn on
// Mesa's lavapipe and read back.
//
// The fonts are the fixture of overlays_support (a font of squares whose metrics are written in that file's header), so
// that every size and every pixel below is derived by hand from the layout rules of the overlays and of the text engine:
// at 20 px a glyph advances 12 px, the line is 20 px high and a glyph's ink is the 8 x 14 px block 2 px after the pen,
// 2 px below the line's top. Expected values come from those rules and arithmetic written in the
// comments, never from running the code under test.

mod embed_support;
mod overlays_support;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::debug::overlay::{
    Overlay as DebugOverlay, fps_bar_color, overlay as debug_overlay,
};
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::embed::registration::{shell_lock_owner_gone, start_shell, stop_shell};
use hyperwm_compositor::error_overlay::overlay::{
    Overlay as ErrorOverlay, overlay as error_overlay,
};
use hyperwm_compositor::event::event_bus::{bus, reset_bus};
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::notification::notification_overlay::{
    NotificationOverlay, notification_percentages, overlay as notification_overlay,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::render::async_resource_gatherer::{
    AsyncResourceGatherer, G_ASYNC_RESOURCE_GATHERER, IAsyncResource, TextResourceData,
};
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::border_pass_element::BorderPassElement;
use hyperwm_compositor::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::pass::rect_pass_element::RectPassElement;
use hyperwm_compositor::render::pass::tex_pass_element::TexPassElement;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::text_engine::FontSource;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_embed::Event;
use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, Wp, dynamic_pointer_cast, make_shared, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use hyperwm_wayland_server::Display;

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// The lavapipe context (one device for the whole target, as one per GPU).
fn context() -> Option<Context> {
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    CONTEXT
        .get_or_init(|| {
            Some(
                Context::new(&ContextOptions {
                    application_name: "hyperwm-compositor overlays".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

/// A private directory of this target under CARGO_TARGET_TMPDIR.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("overlays-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

thread_local! {
    /// Options a case sets on top of the defaults.
    static OVERRIDES: RefCell<HashMap<String, ConfigData>> = RefCell::new(HashMap::new());
}

/// Sets an option for the rest of the case (`Options` clears the overrides).
fn set_option(name: &str, data: ConfigData) {
    OVERRIDES.with(|o| o.borrow_mut().insert(name.to_owned(), data));
    flush_caches();
}

/// The default of an option from the option table (src/config/values).
fn default_of(name: &str) -> Option<ConfigData> {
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

/// Every option at its default, except render:cm_enabled (off, so that draws take the paths without colour management)
/// and the overrides of the case.
fn option(name: &str) -> Option<ConfigData> {
    if let Some(data) = OVERRIDES.with(|o| o.borrow().get(name).cloned()) {
        return Some(data);
    }
    if name == "render:cm_enabled" {
        return Some(ConfigData::Int(0));
    }
    default_of(name)
}

/// The option hook for the length of a case.
struct Options;

impl Options {
    fn new() -> Options {
        set_populate_hook(Some(Rc::new(|name: &str| {
            option(name).map(|data| ConfigSlot::shared(data, false))
        })));
        flush_caches();
        Options
    }
}

impl Drop for Options {
    fn drop(&mut self) {
        OVERRIDES.with(|o| o.borrow_mut().clear());
        set_populate_hook(None);
        flush_caches();
    }
}

/// A configuration-only compositor (no session, no socket) with a private Wayland event loop and the event loop manager.
struct Loop {
    display: Display,
}

impl Loop {
    fn new() -> Loop {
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
        Loop { display }
    }
}

impl Drop for Loop {
    fn drop(&mut self) {
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy_clients();
    }
}

/// The renderer on lavapipe as the compositor creates it at startup, with the resource gatherer over the fixture's
/// fonts.
struct Env {
    ctx: Context,
    dir: PathBuf,
    _options: Options,
    _loop: Loop,
}

impl Env {
    fn new(name: &str) -> Option<Env> {
        let ctx = context()?;
        let dir = scratch_dir(name);
        let options = Options::new();
        let event_loop = Loop::new();
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        G_ASYNC_RESOURCE_GATHERER.set(make_unique(AsyncResourceGatherer::with_fonts(
            FontSource::Dirs(vec![overlays_support::font_dir(&dir)]),
        )));
        // The assets are made by the cases that test them.
        G_RENDERER.pin().assets_initialised.set(true);
        // Fresh overlays: the slots are made once per thread and then belong to the case.
        error_overlay().set(make_unique(ErrorOverlay::new()));
        notification_overlay().set(make_unique(NotificationOverlay::new()));
        debug_overlay().set(make_unique(DebugOverlay::new()));
        Some(Env {
            ctx,
            dir,
            _options: options,
            _loop: event_loop,
        })
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        focus_state().raw_monitor_focus(Sp::null());
        error_overlay().reset();
        notification_overlay().reset();
        debug_overlay().reset();
        G_RENDERER.reset();
        G_ASYNC_RESOURCE_GATHERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        let _ = &self.ctx;
    }
}

/// A monitor without an output of `w` x `h` at `scale` with the default image description.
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

/// Registers monitors in `monitor_state()` (as monitor.added does) for the rest of the case.
struct Tracked(Vec<MonitorSp>);

impl Tracked {
    fn new(monitors: &[&MonitorSp]) -> Tracked {
        let list: Vec<MonitorSp> = monitors.iter().map(|m| (*m).clone()).collect();
        // The tracker listens to monitor.added from its creation on.
        let _ = monitor_state();
        for m in &list {
            bus().events.monitor.added.emit(m.clone());
        }
        Tracked(list)
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        for m in &self.0 {
            bus().events.monitor.removed.emit(m.clone());
        }
    }
}

/// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(VkFramebuffer::create("overlays test"), dyn IFramebuffer);
    assert!(fb.alloc(w, h, DRM_FORMAT_ARGB8888));
    fb.set_image_description(get_default_image_description());
    fb
}

/// A texture's pixels as B8G8R8A8 bytes.
fn read_texture(tex: &Sp<dyn ITexture>) -> Vec<u8> {
    let size = tex.texture_base().size.get();
    let (w, h) = (size.x as u32, size.y as u32);
    let mut out = vec![0u8; (w * h * 4) as usize];
    assert!(G_VULKAN.pin().read_texture_pixels(
        tex,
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

fn read_framebuffer(fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
    read_texture(&fb.get_texture())
}

/// The four bytes (B, G, R, A) of pixel (`x`, `y`) of a `w` pixels wide image.
fn px(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

/// round(c * 255), UNORM.
fn unorm(c: f32) -> u8 {
    (c * 255.0).round() as u8
}

/// The B, G, R, A bytes of an RGBA colour.
fn bgra(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    [unorm(b), unorm(g), unorm(r), unorm(a)]
}

/// Whether two pixels differ by at most `tolerance` in every channel.
fn close(a: [u8; 4], b: [u8; 4], tolerance: i32) -> bool {
    a.iter()
        .zip(&b)
        .all(|(x, y)| (i32::from(*x) - i32::from(*y)).abs() <= tolerance)
}

fn assert_close(a: [u8; 4], b: [u8; 4], tolerance: i32, what: &str) {
    assert!(
        close(a, b, tolerance),
        "{what}: {a:?} is not within {tolerance} of {b:?}"
    );
}

const WHITE: [u8; 4] = [255, 255, 255, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// A full-extent damage region.
fn full(w: i32, h: i32) -> Region {
    Region::from_rect(0.0, 0.0, f64::from(w), f64::from(h))
}

/// Starts an off-screen frame of the monitor into `fb`, cleared to transparent.
fn begin(r: &Renderer, m: &MonitorSp, fb: &Sp<dyn IFramebuffer>) {
    let size = fb.framebuffer_base().size.get();
    let mut damage = full(size.x as i32, size.y as i32);
    assert!(r.begin_full_fake_render(m, &mut damage, fb.clone()));
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
        },
        &damage,
    );
    // A frame starts with blending on: `end()` of the frame before leaves it so (ending a frame ends with blend(true)),
    // and texture elements draw in whatever state the elements before them left.
    r.blend(true);
}

/// VkRenderer::end_render's tail without the render pass's walk: the final blit, the end of the session, the wait.
fn end_frame(r: &Renderer) {
    let vkimpl = G_VULKAN.pin();
    vkimpl.end(&r.context);
    r.finish_render();
    vkimpl.finish();
}

/// Draws pass elements with the renderer's draw API, in order, over the whole framebuffer; `skip` leaves one out.
fn draw_elements(
    r: &Renderer,
    elements: &[Up<dyn IPassElement>],
    w: i32,
    h: i32,
    skip: impl Fn(&dyn IPassElement) -> bool,
) {
    let damage = full(w, h);
    for e in elements {
        if skip(&**e) {
            continue;
        }
        let wp: Wp<dyn IPassElement> = e.downgrade();
        r.draw_element(&r.context, wp, &damage);
    }
}

fn no_skip(_: &dyn IPassElement) -> bool {
    false
}

/// The element as a rectangle's data.
fn rect_of(
    e: &Up<dyn IPassElement>,
) -> hyperwm_compositor::render::pass::rect_pass_element::RectData {
    let rect = dynamic_pointer_cast::<RectPassElement, _>(&e.downgrade());
    assert!(rect.valid(), "a rectangle element");
    rect.pin().data.get()
}

fn tex_of(
    e: &Up<dyn IPassElement>,
) -> hyperwm_compositor::render::pass::tex_pass_element::TexRenderData {
    let tex = dynamic_pointer_cast::<TexPassElement, _>(&e.downgrade());
    assert!(tex.valid(), "a texture element");
    tex.pin().data.get()
}

fn border_of(
    e: &Up<dyn IPassElement>,
) -> hyperwm_compositor::render::pass::border_pass_element::BorderData {
    let border = dynamic_pointer_cast::<BorderPassElement, _>(&e.downgrade());
    assert!(border.valid(), "a border element");
    border.pin().data.clone()
}

fn is_rect(e: &Up<dyn IPassElement>) -> bool {
    dynamic_pointer_cast::<RectPassElement, _>(&e.downgrade()).valid()
}

fn is_tex(e: &Up<dyn IPassElement>) -> bool {
    dynamic_pointer_cast::<TexPassElement, _>(&e.downgrade()).valid()
}

fn is_clear(e: &Up<dyn IPassElement>) -> bool {
    dynamic_pointer_cast::<ClearPassElement, _>(&e.downgrade()).valid()
}

/// Whether the box is `x, y, w, h`.
fn assert_box(b: &CBox, x: f64, y: f64, w: f64, h: f64, what: &str) {
    assert!(
        (b.x - x).abs() < 1e-6
            && (b.y - y).abs() < 1e-6
            && (b.w - w).abs() < 1e-6
            && (b.h - h).abs() < 1e-6,
        "{what}: ({}, {}, {}, {}) is not ({x}, {y}, {w}, {h})",
        b.x,
        b.y,
        b.w,
        b.h
    );
}

// ---------------------------------------------------------------------------
// Assets and text
// ---------------------------------------------------------------------------

/// `init_assets`: the missing-asset texture (512 x 512, black with two magenta quadrants: `init_missing_asset_texture`) and
/// the text of the denied screen copy.
fn init_assets_makes_the_missing_asset_texture_and_the_denied_text() {
    let Some(_env) = Env::new("init-assets") else {
        return;
    };
    let r = G_RENDERER.pin();
    r.init_assets();

    let missing = r.assets.missing_asset_texture.get();
    assert!(missing.valid());
    assert_eq!(
        missing.texture_base().size.get(),
        Vector2D::new(512.0, 512.0)
    );
    let data = read_texture(&missing);
    // cairo_rectangle(256, 0, 256, 256) and (0, 256, 256, 256) in magenta on black.
    let (black, magenta) = ([0, 0, 0, 255], [255, 0, 255, 255]);
    for (x, y, expected) in [
        (0, 0, black),
        (255, 255, black),
        (256, 0, magenta),
        (511, 255, magenta),
        (0, 256, magenta),
        (255, 511, magenta),
        (256, 256, black),
        (511, 511, black),
    ] {
        assert_eq!(px(&data, 512, x, y), expected, "pixel ({x}, {y})");
    }

    // "Permission denied to share screen": 33 glyphs of 12 px, white, 20 px high; the first glyph's ink is (2..10, 2..16).
    let denied = r.assets.screencopy_denied_texture.get();
    assert!(denied.valid());
    assert_eq!(denied.texture_base().size.get(), Vector2D::new(396.0, 20.0));
    let data = read_texture(&denied);
    assert_eq!(px(&data, 396, 5, 5), WHITE);
    assert_eq!(px(&data, 396, 1, 5), CLEAR);
    assert_eq!(px(&data, 396, 10, 5), CLEAR);
    assert_eq!(px(&data, 396, 5, 1), CLEAR);
    assert_eq!(px(&data, 396, 5, 16), CLEAR);
    assert!(r.screencopy_denied_texture().valid());
}

/// The renderer's `render_text` and its text-resource variant.
fn render_text_makes_textures_of_the_texts() {
    let Some(_env) = Env::new("render-text") else {
        return;
    };
    let r = G_RENDERER.pin();
    let white = ColorRgba::new(1.0, 1.0, 1.0, 1.0);

    // "AB" at 20 px in the default family (Sans: the only font installed): 24 x 20, ink (2..10, 14..22) x (2..16).
    let tex = r.render_text("AB", white, 20, false, "", 0, 400);
    assert!(tex.valid());
    assert_eq!(tex.texture_base().size.get(), Vector2D::new(24.0, 20.0));
    let data = read_texture(&tex);
    for (x, y, expected) in [
        (2, 2, WHITE),
        (9, 15, WHITE),
        (14, 2, WHITE),
        (21, 15, WHITE),
        (10, 8, CLEAR),
        (13, 8, CLEAR),
        (5, 1, CLEAR),
        (5, 16, CLEAR),
    ] {
        assert_eq!(px(&data, 24, x, y), expected, "pixel ({x}, {y})");
    }

    // The colour's alpha counts here (cairo_set_source_rgba): half red, premultiplied.
    let tex = r.render_text(
        "A",
        ColorRgba::new(1.0, 0.0, 0.0, 0.5),
        20,
        false,
        "",
        0,
        400,
    );
    assert_eq!(px(&read_texture(&tex), 12, 5, 5), [0, 0, 128, 128]);

    // A width limit ellipsizes: "ABCD" is 48 px; 30 px fit one glyph and the ellipsis (.notdef, 12 px).
    let tex = r.render_text("ABCD", white, 20, false, "", 30, 400);
    assert_eq!(tex.texture_base().size.get(), Vector2D::new(24.0, 20.0));
    let data = read_texture(&tex);
    assert_eq!(px(&data, 24, 5, 5), WHITE);
    assert_eq!(px(&data, 24, 17, 5), CLEAR);

    // The family is a parameter: the fixture's own.
    let tex = r.render_text("A", white, 20, true, overlays_support::FAMILY, 0, 700);
    assert_eq!(tex.texture_base().size.get(), Vector2D::new(12.0, 20.0));

    // Through the gatherer: 15 pt are 20 px; markup is markup.
    let tex = r.render_text_resource(TextResourceData {
        text: "<b>A</b>B".to_owned(),
        font_size: 15,
        ..TextResourceData::default()
    });
    assert!(tex.valid());
    assert_eq!(tex.texture_base().size.get(), Vector2D::new(24.0, 20.0));
    let data = read_texture(&tex);
    assert_eq!(px(&data, 24, 5, 5), WHITE);
    assert_eq!(px(&data, 24, 17, 5), WHITE);

    // Nothing to draw is a null texture.
    assert!(!r.render_text("", white, 20, false, "", 0, 400).valid());
    assert!(
        !r.render_text_resource(TextResourceData {
            text: String::new(),
            ..TextResourceData::default()
        })
        .valid()
    );

    // Without the gatherer there is no text engine.
    G_ASYNC_RESOURCE_GATHERER.reset();
    assert!(!r.render_text("A", white, 20, false, "", 0, 400).valid());
    assert!(!r.render_text_resource(TextResourceData::default()).valid());
}

/// `resolve_asset_path` and `load_asset`.
fn assets_are_found_in_the_data_directories_and_missing_ones_are_counted() {
    let Some(env) = Env::new("load-asset") else {
        return;
    };
    let r = G_RENDERER.pin();
    let data_dir = env.dir.join("share");
    let assets = data_dir.join("hyperwm");
    std::fs::create_dir_all(&assets).expect("the asset directory");
    // 2 x 2: opaque red, half transparent red, opaque blue, clear.
    let image = overlays_support::png(
        2,
        2,
        &[255, 0, 0, 255, 255, 0, 0, 128, 0, 0, 255, 255, 0, 0, 0, 0],
    );
    std::fs::write(assets.join("icon.png"), image).expect("the image");
    std::fs::write(assets.join("broken.png"), b"not an image").expect("the broken image");
    r.assets
        .asset_dirs
        .set(Some(vec![env.dir.join("elsewhere"), data_dir.clone()]));
    r.init_missing_asset_texture();

    // The first directory that holds the file; a miss is no failed asset for `find_asset`.
    assert_eq!(
        r.find_asset("icon.png"),
        Some(format!("{}/hyperwm/icon.png", data_dir.display()))
    );
    assert_eq!(r.find_asset("nothing.png"), None);
    assert_eq!(r.failed_assets_no.get(), 0);

    let tex = r.load_asset("icon.png");
    assert_eq!(tex.texture_base().size.get(), Vector2D::new(2.0, 2.0));
    let data = read_texture(&tex);
    assert_eq!(px(&data, 2, 0, 0), [0, 0, 255, 255]);
    assert_eq!(px(&data, 2, 1, 0), [0, 0, 128, 128]);
    assert_eq!(px(&data, 2, 0, 1), [255, 0, 0, 255]);
    assert_eq!(px(&data, 2, 1, 1), [0, 0, 0, 0]);
    assert_eq!(r.failed_assets_no.get(), 0);

    // A file that is not there: the missing-asset texture, counted.
    assert_eq!(r.resolve_asset_path("nothing.png"), "");
    assert_eq!(r.failed_assets_no.get(), 1);
    assert!(r.load_asset("nothing.png") == r.assets.missing_asset_texture.get());
    assert_eq!(r.failed_assets_no.get(), 2);

    // A file that does not decode: the same.
    assert!(r.load_asset("broken.png") == r.assets.missing_asset_texture.get());
    assert_eq!(r.failed_assets_no.get(), 3);
}

// ---------------------------------------------------------------------------
// The error overlay
// ---------------------------------------------------------------------------

/// A monitor of `w` x `h` pixels at `scale`, registered and focused.
fn focused_monitor(name: &str, w: f64, h: f64, scale: f32) -> (MonitorSp, Tracked) {
    let m = monitor(name, w, h, scale);
    let tracked = Tracked::new(&[&m]);
    focus_state().raw_monitor_focus(m.clone());
    (m, tracked)
}

/// The overlay's `create_queued`, `draw` and `destroy`: the bar's size from the text, the reserved area, the three elements.
fn error_bar_is_made_from_the_queue_drawn_and_destroyed() {
    let Some(env) = Env::new("error-bar") else {
        return;
    };
    // 1440 x 200 px at scale 2: the font size is clamp(int(10 * (1440 * 2 / 1920)), 8, 40) = 15 pt = 20 px; the
    // padding is 10 * 2 = 20; the text is limited to (1440 - 40) - 2 * (1 + 20) = 1358 px.
    let (m, _tracked) = focused_monitor("ERR-1", 1440.0, 200.0, 2.0);
    let fb = framebuffer(1440, 200);
    let r = G_RENDERER.pin();
    let overlay = error_overlay().pin();

    assert!(!overlay.active());
    overlay.queue_create(
        "Hello".to_owned(),
        &ColorRgba::new(1.0, 50.0 / 255.0, 50.0 / 255.0, 1.0),
    );
    assert_eq!(overlay.queued(), "Hello");

    begin(&r, &m, &fb);

    // The first draw makes the queued bar and draws nothing.
    assert!(overlay.draw_elements(&r.context).is_empty());
    assert!(overlay.active());
    assert_eq!(overlay.queued(), "");
    // "Hello": 5 glyphs of 12 px, 20 px high -> the bar is 20 + 3 = 23 px high; the radius is
    // min(padding 20, max(0, 23 / 2 - 1)) = 10.5; (23 + 20) / scale 2 = 21.5 are reserved at the top.
    assert_eq!(
        overlay.text_texture().texture_base().size.get(),
        Vector2D::new(60.0, 20.0)
    );
    assert_eq!(overlay.height(), 23.0);
    assert_eq!(m.reserved_area.borrow().top(), 21.5);
    assert_eq!(m.reserved_area.borrow().bottom(), 0.0);
    // The damage box: the whole width, 23 + 2 * 20 = 63 px.
    assert_box(
        &overlay.damage_box(),
        0.0,
        0.0,
        1440.0,
        63.0,
        "the damage box",
    );
    // The fade starts at 0.
    assert_eq!(overlay.fade_value(), 0.0);

    overlay.finish_fade();
    assert_eq!(overlay.fade_value(), 1.0);

    let elements = overlay.draw_elements(&r.context);
    assert_eq!(elements.len(), 3);
    let bar = CBox::new(20.0, 20.0, 1400.0, 23.0);
    let rect = rect_of(&elements[0]);
    assert_box(&rect.box_, bar.x, bar.y, bar.w, bar.h, "the background");
    assert_eq!(rect.color, ColorRgba::new(0.06, 0.06, 0.06, 1.0));
    assert_eq!(rect.round, 11, "round(10.5)");
    let border = border_of(&elements[1]);
    assert_box(&border.box_, bar.x, bar.y, bar.w, bar.h, "the border");
    assert_eq!(
        (
            border.border_size,
            border.round,
            border.outer_round,
            border.a
        ),
        (2, 11, 11, 1.0)
    );
    assert_eq!(border.grad1.colors.len(), 1);
    assert_eq!(
        border.grad1.colors[0],
        ColorRgba::new(1.0, 50.0 / 255.0, 50.0 / 255.0, 1.0)
    );
    let text = tex_of(&elements[2]);
    // The text sits at the bar plus (1 + radius, 1) = (11.5, 1), rounded: (31.5, 21) -> (32, 21).
    assert_box(&text.box_, 32.0, 21.0, 60.0, 20.0, "the text");
    assert_eq!(text.a, 1.0);
    // Clipped to the bar shrunk by one pixel.
    assert_eq!(
        text.clip_region,
        Region::from_rect(21.0, 21.0, 1398.0, 21.0)
    );

    // Pixels. The bar's inside is (15, 15, 15): 0.06 * 255 = 15.3; the border's two rows are the colour; the 'H' of
    // the text, a block (2..10, 2..16) at the text's origin (32, 21), is (0.9, 0.9, 0.9); outside the bar nothing is drawn.
    draw_elements(&r, &elements, 1440, 200, no_skip);
    end_frame(&r);
    let data = read_framebuffer(&fb);
    assert_close(
        px(&data, 1440, 700, 30),
        bgra(0.06, 0.06, 0.06, 1.0),
        1,
        "the bar",
    );
    // The border is drawn outside the box it is given (the renderer's border drawing: "adjust box"), round(2 * scale 2) = 4 px
    // wide: rows 16 to 19 above the bar and 43 to 46 under it. Its colour is the gradient's, converted from sRGB to the
    // frame buffer's image description (the default one: gamma 2.2): the red stays, 50 / 255 becomes about 53.
    let border = [53u8, 53, 255, 255];
    assert_close(px(&data, 1440, 700, 15), CLEAR, 0, "above the border");
    assert_close(
        px(&data, 1440, 700, 16),
        border,
        4,
        "the border's first row",
    );
    assert_close(
        px(&data, 1440, 700, 19),
        border,
        4,
        "the border's last row above the bar",
    );
    assert_close(
        px(&data, 1440, 700, 20),
        bgra(0.06, 0.06, 0.06, 1.0),
        1,
        "the bar's first row",
    );
    assert_close(
        px(&data, 1440, 700, 42),
        bgra(0.06, 0.06, 0.06, 1.0),
        1,
        "the bar's last row",
    );
    assert_close(
        px(&data, 1440, 700, 43),
        border,
        4,
        "the border under the bar",
    );
    assert_close(px(&data, 1440, 700, 46), border, 4, "the border's last row");
    assert_eq!(px(&data, 1440, 700, 47), CLEAR, "under the border");
    assert_eq!(px(&data, 1440, 10, 30), CLEAR, "left of the bar");
    assert_close(
        px(&data, 1440, 38, 30),
        bgra(0.9, 0.9, 0.9, 1.0),
        1,
        "the text's ink",
    );
    assert_close(
        px(&data, 1440, 31, 30),
        bgra(0.06, 0.06, 0.06, 1.0),
        1,
        "left of the text's ink",
    );

    // destroy(): the bar fades out first (the config's fade_out), then goes and gives the area back.
    overlay.destroy();
    assert!(overlay.queued_destroy());
    begin(&r, &m, &fb);
    let elements = overlay.draw_elements(&r.context);
    assert_eq!(elements.len(), 3, "still drawn while it fades");
    assert!(overlay.active());
    overlay.finish_fade();
    assert_eq!(overlay.fade_value(), 0.0);
    let elements = overlay.draw_elements(&r.context);
    assert!(elements.is_empty());
    assert!(!overlay.active());
    assert!(!overlay.queued_destroy());
    assert_eq!(m.reserved_area.borrow().top(), 0.0);
    end_frame(&r);
    let _ = &env.dir;
}

/// `debug:error_position`, `debug:error_limit`, and the queue before a bar exists.
fn error_bar_follows_the_position_and_limit_options() {
    let Some(_env) = Env::new("error-bar-options") else {
        return;
    };
    set_option("debug:error_position", ConfigData::Int(1));
    set_option("debug:error_limit", ConfigData::Int(2));
    // 3840 x 200 at scale 1: int(10 * 3840 / 1920) = 20 pt = 26.7 px is not exact; use 2880: 15 pt = 20 px.
    let (m, _tracked) = focused_monitor("ERR-2", 2880.0, 200.0, 1.0);
    let fb = framebuffer(2880, 200);
    let r = G_RENDERER.pin();
    let overlay = error_overlay().pin();

    // Three lines with a limit of two: "a", "b" and "(1 more...)" -> three lines of 20 px.
    overlay.queue_create("a\nb\nc".to_owned(), &ColorRgba::new(1.0, 0.0, 0.0, 1.0));
    begin(&r, &m, &fb);
    assert!(overlay.draw_elements(&r.context).is_empty());
    // "(1 more...)" is 11 glyphs = 132 px wide; the bar is 3 * 20 + 3 = 63 px high; padding 10.
    assert_eq!(
        overlay.text_texture().texture_base().size.get(),
        Vector2D::new(132.0, 60.0)
    );
    assert_eq!(overlay.height(), 63.0);
    // At the bottom: reserved at the bottom, (63 + 10) / 1.
    assert_eq!(m.reserved_area.borrow().top(), 0.0);
    assert_eq!(m.reserved_area.borrow().bottom(), 73.0);
    // The damage box sits at the bottom: height 63 + 20 = 83, y = 200 - 83.
    assert_box(
        &overlay.damage_box(),
        0.0,
        117.0,
        2880.0,
        83.0,
        "the damage box",
    );

    overlay.finish_fade();
    let elements = overlay.draw_elements(&r.context);
    // bar_y = 200 - 63 - 10 = 127.
    assert_box(
        &rect_of(&elements[0]).box_,
        10.0,
        127.0,
        2860.0,
        63.0,
        "the background",
    );
    // The border of a one-colour gradient made from a single colour keeps it.
    assert_eq!(
        border_of(&elements[1]).grad1.colors[0],
        ColorRgba::new(1.0, 0.0, 0.0, 1.0)
    );
    end_frame(&r);
}

/// A new message replaces the bar's text, and `queue_error` adds its second line; a destroy before a bar exists clears
/// the queue.
fn error_bar_queue_is_replaced_and_cleared() {
    let Some(_env) = Env::new("error-bar-queue") else {
        return;
    };
    let o = error_overlay().pin();
    o.queue_error("boom".to_owned());
    assert_eq!(o.queued(), "boom\nHyperWM may not work correctly.");
    o.queue_create("second".to_owned(), &ColorRgba::new(0.0, 1.0, 0.0, 1.0));
    assert_eq!(o.queued(), "second");
    o.destroy();
    assert_eq!(o.queued(), "", "no bar exists: the queue is cleared");
    assert!(!o.active());
    assert!(!o.queued_destroy());
}

/// The fade of a new bar starts at 0 and runs to 1 (config fade_in): the bar's elements carry the fade's value.
fn error_bar_fades_in_with_the_animation() {
    let Some(_env) = Env::new("error-bar-fade") else {
        return;
    };
    let (m, _tracked) = focused_monitor("ERR-3", 2880.0, 200.0, 1.0);
    let fb = framebuffer(2880, 200);
    let r = G_RENDERER.pin();
    let overlay = error_overlay().pin();
    overlay.queue_create("x".to_owned(), &ColorRgba::new(1.0, 0.0, 0.0, 1.0));
    begin(&r, &m, &fb);
    overlay.draw_elements(&r.context);
    assert_eq!(overlay.fade_value(), 0.0);
    let elements = overlay.draw_elements(&r.context);
    assert_eq!(rect_of(&elements[0]).color.a, 0.0, "invisible at the start");
    assert_eq!(border_of(&elements[1]).a, 0.0);
    assert_eq!(tex_of(&elements[2]).a, 0.0);
    end_frame(&r);
}

// ---------------------------------------------------------------------------
// The notification overlay
// ---------------------------------------------------------------------------

/// The percentages of a notification's animation (`draw_notifications`).
fn notification_animation_percentages() {
    // The curve is any increasing function here; the full values do not use it.
    let curve = |x: f32| x * x;
    // Right after creation: nothing shows.
    assert_eq!(
        notification_percentages(0.0, 0.0, 5000.0, curve),
        (0.0, 0.0, 0.0)
    );
    // 250 ms in: the first rect is at 250 / 500 = 0.5 of its run, the second at 250 / 600.
    let (a, b, c) = notification_percentages(250.0, 250.0, 5000.0, curve);
    assert_eq!(a, 0.25);
    assert!((b - (250.0f32 / 600.0).powi(2)).abs() < 1e-6);
    assert_eq!(c, 0.05);
    // Fully in: both are 1 (from 0.99 on, without the curve); the bar follows the life.
    assert_eq!(
        notification_percentages(700.0, 700.0, 5000.0, curve),
        (1.0, 1.0, 0.14)
    );
    // Going out: with 200 ms left the first is at 200 / 500, the second at 200 / 600.
    let (a, b, c) = notification_percentages(4800.0, 4800.0, 5000.0, curve);
    assert!((a - 0.16).abs() < 1e-6);
    assert!((b - (200.0f32 / 600.0).powi(2)).abs() < 1e-6);
    assert_eq!(c, 0.96);
    // Past the end everything is clamped.
    assert_eq!(
        notification_percentages(6000.0, 6000.0, 5000.0, curve),
        (0.0, 0.0, 1.0)
    );
}

/// `draw_notifications`: the layout of a notification in its final state, its damage and its cleanup.
fn notifications_are_laid_out_drawn_and_cleaned_up() {
    let Some(_env) = Env::new("notifications") else {
        return;
    };
    // 1920 px wide at scale 1: the font size is int(20 * (1920 / 1920)) = 20 px.
    let (m, _tracked) = focused_monitor("NOTE-1", 1920.0, 200.0, 1.0);
    let fb = framebuffer(1920, 200);
    let r = G_RENDERER.pin();
    let overlay = notification_overlay().pin();

    let green = ColorRgba::new(0.0, 1.0, 0.0, 1.0);
    let n = overlay.add_notification(
        "Hi",
        &green,
        1.0e6,
        hyperwm_compositor::shared_defs::Icons::None,
        20.0,
    );
    // The timer stops, so the bar's progress stays 0 whatever the clock does.
    n.lock();

    // The animation needs 600 ms of the real clock to be complete (elapsed_since_creation).
    std::thread::sleep(Duration::from_millis(650));

    begin(&r, &m, &fb);
    let elements = overlay.draw_elements(&r.context, &m);
    // "Hi" is 24 x 20; the notification 24 + 20 (the horizontal padding) = 44 wide, 20 + 10 = 30 high, at y = 10.
    assert_eq!(elements.len(), 4);
    // The left bar (the colour): 5 px wider than the foreground, which is flush with the right edge.
    assert_box(
        &rect_of(&elements[0]).box_,
        1871.0,
        10.0,
        49.0,
        30.0,
        "the background",
    );
    assert_eq!(rect_of(&elements[0]).color, green);
    assert_box(
        &rect_of(&elements[1]).box_,
        1876.0,
        10.0,
        44.0,
        30.0,
        "the foreground",
    );
    assert_eq!(
        rect_of(&elements[1]).color,
        ColorRgba::new(0.0, 0.0, 0.0, 1.0)
    );
    // The progress bar: 3 px in, 4 px above the bottom, 2 px high, THIRDRECTPERC = 0 wide.
    assert_box(
        &rect_of(&elements[2]).box_,
        1879.0,
        36.0,
        0.0,
        2.0,
        "the progress",
    );
    // The text: after the left bar, centred vertically: y = 10 - 2 + round((30 - 20) / 2) = 13.
    assert_box(
        &tex_of(&elements[3]).box_,
        1881.0,
        13.0,
        24.0,
        20.0,
        "the text",
    );
    // The damage: from 1920 - 44 - 20 = 1856, 64 wide, to 10 + 30 + 10 + 10 = 60.
    assert_box(
        &overlay.last_damage(),
        1856.0,
        0.0,
        64.0,
        60.0,
        "the damage",
    );

    draw_elements(&r, &elements, 1920, 200, no_skip);
    end_frame(&r);
    let data = read_framebuffer(&fb);
    assert_eq!(
        px(&data, 1920, 1873, 20),
        bgra(0.0, 1.0, 0.0, 1.0),
        "the left bar"
    );
    assert_eq!(px(&data, 1920, 1870, 20), CLEAR, "left of the left bar");
    assert_eq!(px(&data, 1920, 1878, 12), [0, 0, 0, 255], "the foreground");
    assert_eq!(
        px(&data, 1920, 1919, 39),
        [0, 0, 0, 255],
        "the foreground's corner"
    );
    assert_eq!(px(&data, 1920, 1919, 40), CLEAR, "under the foreground");
    // 'H' is the block (2..10, 2..16) of the text's origin (1881, 13).
    assert_eq!(px(&data, 1920, 1885, 20), WHITE, "the text's ink");
    assert_eq!(
        px(&data, 1920, 1882, 20),
        [0, 0, 0, 255],
        "left of the text's ink"
    );
    assert_eq!(px(&data, 1920, 1000, 20), CLEAR, "elsewhere");

    // A second notification below the first: y = 10 + 30 + 10 = 50.
    let n2 = overlay.add_notification(
        "Hi",
        &green,
        1.0e6,
        hyperwm_compositor::shared_defs::Icons::None,
        20.0,
    );
    n2.lock();
    begin(&r, &m, &fb);
    let elements = overlay.draw_elements(&r.context, &m);
    assert_eq!(elements.len(), 8);
    assert_eq!(rect_of(&elements[4]).box_.y, 50.0);
    end_frame(&r);

    // Dismissed: the next draw draws nothing and damages the last box once more, then forgets it.
    overlay.dismiss_notifications(-1);
    m.damage.rotate();
    begin(&r, &m, &fb);
    assert!(overlay.draw_elements(&r.context, &m).is_empty());
    assert!(m.damage.has_changed(), "the last box is damaged");
    assert_eq!(overlay.last_damage().w, 0.0);
    end_frame(&r);
}

/// A notification whose time is up is removed once drawn; reserved areas move the stack.
fn notifications_that_are_gone_are_removed_and_reserved_areas_move_them() {
    let Some(_env) = Env::new("notifications-gone") else {
        return;
    };
    let (m, _tracked) = focused_monitor("NOTE-2", 1920.0, 200.0, 1.0);
    let fb = framebuffer(1920, 200);
    let r = G_RENDERER.pin();
    let overlay = notification_overlay().pin();
    let c = ColorRgba::new(1.0, 0.0, 0.0, 1.0);
    overlay.add_notification(
        "Hi",
        &c,
        5.0,
        hyperwm_compositor::shared_defs::Icons::None,
        20.0,
    );
    std::thread::sleep(Duration::from_millis(50));
    begin(&r, &m, &fb);
    let elements = overlay.draw_elements(&r.context, &m);
    assert_eq!(elements.len(), 4, "drawn one last time");
    assert!(!overlay.has_any(), "gone: removed");
    end_frame(&r);

    // The error bar's reserved area (21 px at the top and 4 at the right) pushes them: y = 10 + 21, x - 4.
    m.reserved_area.borrow_mut().add_type(
        hyperwm_compositor::desktop::reserved::reserved_area::ReservedDynamicType::ErrorBar,
        &Vector2D::new(0.0, 21.0),
        &Vector2D::new(4.0, 0.0),
    );
    let n = overlay.add_notification(
        "Hi",
        &c,
        1.0e6,
        hyperwm_compositor::shared_defs::Icons::None,
        20.0,
    );
    n.lock();
    std::thread::sleep(Duration::from_millis(650));
    begin(&r, &m, &fb);
    let elements = overlay.draw_elements(&r.context, &m);
    assert_box(
        &rect_of(&elements[1]).box_,
        1872.0,
        31.0,
        44.0,
        30.0,
        "the foreground",
    );
    end_frame(&r);
}

/// The notification's icon: the text glyphs of the first backend the installed fonts cover (none of the icon fonts here).
fn notification_icons_fall_back_to_text() {
    let Some(_env) = Env::new("notification-icons") else {
        return;
    };
    let (m, _tracked) = focused_monitor("NOTE-3", 1920.0, 200.0, 1.0);
    let fb = framebuffer(1920, 200);
    let r = G_RENDERER.pin();
    let overlay = notification_overlay().pin();
    let n = overlay.add_notification(
        "Hi",
        &ColorRgba::new(1.0, 1.0, 0.0, 1.0),
        1.0e6,
        hyperwm_compositor::shared_defs::Icons::Ok,
        20.0,
    );
    n.lock();
    std::thread::sleep(Duration::from_millis(650));
    begin(&r, &m, &fb);
    let elements = overlay.draw_elements(&r.context, &m);
    // The icon is "[ok]" (ICONS_ARRAY's text backend) at round(20 * 0.9) = 18 px: 4 glyphs of 10.8 px.
    assert_eq!(elements.len(), 5);
    let cache = n.cache.borrow();
    assert_eq!(
        cache.icon_backend,
        hyperwm_compositor::notification::shared_defines::IconBackend::None
    );
    assert!(cache.icon_tex.valid());
    assert_eq!(cache.icon_size.y, 18.0);
    assert!(
        cache.icon_size.x >= 43.0 && cache.icon_size.x <= 45.0,
        "{}",
        cache.icon_size.x
    );
    // The notification is wider by the icon and its padding (2 * 3).
    let width = 24.0 + 20.0 + cache.icon_size.x + 6.0;
    assert_box(
        &rect_of(&elements[1]).box_,
        1920.0 - width,
        10.0,
        width,
        30.0,
        "the foreground",
    );
    end_frame(&r);
}

// ---------------------------------------------------------------------------
// The debug overlay
// ---------------------------------------------------------------------------

/// The linear-light value of an sRGB channel.
fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Björn Ottosson's OkLab from sRGB, and back (https://bottosson.github.io/posts/oklab/), written out here.
fn srgb_to_oklab(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(srgb_to_linear);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

fn oklab_to_srgb(lab: [f64; 3]) -> [f64; 3] {
    let l = (lab[0] + 0.3963377774 * lab[1] + 0.2158037573 * lab[2]).powi(3);
    let m = (lab[0] - 0.1055613458 * lab[1] - 0.0638541728 * lab[2]).powi(3);
    let s = (lab[0] - 0.0894841775 * lab[1] - 1.2914855480 * lab[2]).powi(3);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ]
    .map(linear_to_srgb)
}

/// The colour of a bar at `t`: OkLab-interpolated from (1, 0.2, 0.2) to (0.2, 1, 0.2), as `fps_bar_color` is.
fn expected_bar_color(t: f64) -> [f64; 3] {
    let bad = srgb_to_oklab([1.0, 0.2, 0.2]);
    let good = srgb_to_oklab([0.2, 1.0, 0.2]);
    oklab_to_srgb([0, 1, 2].map(|i| bad[i] + t * (good[i] - bad[i])))
}

/// `fps_bar_color`.
fn fps_bar_colours_are_oklab_interpolations() {
    for t in [0.0f32, 0.25, 0.5, 0.84166664, 1.0] {
        let c = fps_bar_color(t);
        let e = expected_bar_color(f64::from(t));
        assert!(
            (c.r - e[0]).abs() < 1e-3 && (c.g - e[1]).abs() < 1e-3 && (c.b - e[2]).abs() < 1e-3,
            "t = {t}: {c:?} vs {e:?}"
        );
        assert_eq!(c.a, 1.0);
    }
}

/// The samples the debug overlay keeps, with `debug:overlay` on and off.
fn debug_overlay_keeps_frame_and_render_samples() {
    let Some(_env) = Env::new("debug-samples") else {
        return;
    };
    let m = monitor("DBG-1", 400.0, 300.0, 1.0);
    m.refresh_rate.set(120.0);
    let _tracked = Tracked::new(&[&m]);
    let overlay = debug_overlay().pin();

    // debug:overlay is off by default: nothing is kept.
    overlay.render_data(&m, 2500.0);
    overlay.frame_data(&m);
    assert!(overlay.monitor_overlay(&m).last_render_times().is_empty());
    assert!(overlay.monitor_overlay(&m).last_frametimes().is_empty());

    set_option("debug:overlay", ConfigData::Int(1));
    overlay.render_data(&m, 2500.0);
    overlay.render_data_no_overlay(&m, 1500.0);
    let mo = overlay.monitor_overlay(&m);
    assert_eq!(mo.last_render_times(), vec![2.5]);
    assert_eq!(mo.last_render_times_no_overlay(), vec![1.5]);
    // get_render_times: average, maximum, minimum.
    overlay.render_data(&m, 3500.0);
    assert_eq!(G_RENDERER.pin().get_render_times(&m), (3.0, 3.5, 2.5));

    // 101 frames 10 ms apart: 100 frame times of 10 ms; the second ends with the 101st frame (1000 ms): 101 frames in
    // that second, 101 fps, below the ideal 120.
    let t0 = Instant::now();
    for k in 0..=100u32 {
        mo.frame_data_at(&m, t0 + Duration::from_millis(u64::from(k) * 10));
    }
    assert_eq!(mo.last_frametimes(), vec![10.0; 100]);
    assert_eq!(mo.last_fps_per_second(), vec![101.0]);
    // One tick sample per frame of the monitor that counts for the animation ticks (the focused one, no monitor has
    // the most Hz): none while no monitor is focused.
    assert!(mo.last_animation_ticks().is_empty());

    // A second monitor at 60 Hz: 101 fps is clamped to the ideal 60.
    let m60 = monitor("DBG-2", 400.0, 300.0, 1.0);
    m60.refresh_rate.set(60.0);
    let mo60 = overlay.monitor_overlay(&m60);
    for k in 0..=100u32 {
        mo60.frame_data_at(&m60, t0 + Duration::from_millis(u64::from(k) * 10));
    }
    assert_eq!(mo60.last_fps_per_second(), vec![60.0]);
    // The frame times of a 5 Hz monitor are limited to ceil(5) = 5 samples (one is dropped per frame).
    let m5 = monitor("DBG-3", 400.0, 300.0, 1.0);
    m5.refresh_rate.set(5.0);
    let mo5 = overlay.monitor_overlay(&m5);
    for k in 0..12u32 {
        mo5.frame_data_at(&m5, t0 + Duration::from_millis(u64::from(k) * 10));
    }
    assert_eq!(mo5.last_frametimes(), vec![10.0; 5]);
}

/// The debug overlay's drawing: the text lines, the fps graph, the boxes and the damage.
fn debug_overlay_draws_its_lines_graph_and_damage() {
    let Some(_env) = Env::new("debug-draw") else {
        return;
    };
    set_option("debug:overlay", ConfigData::Int(1));
    let m = monitor("DBG-1", 400.0, 300.0, 1.0);
    m.refresh_rate.set(120.0);
    let _tracked = Tracked::new(&[&m]);
    let fb = framebuffer(400, 300);
    let r = G_RENDERER.pin();
    let overlay = debug_overlay().pin();

    overlay.render_data(&m, 2500.0);
    overlay.render_data_no_overlay(&m, 1500.0);
    let mo = overlay.monitor_overlay(&m);
    let t0 = Instant::now();
    for k in 0..=100u32 {
        mo.frame_data_at(&m, t0 + Duration::from_millis(u64::from(k) * 10));
    }

    m.damage.rotate();
    begin(&r, &m, &fb);
    // The first draw: no section has a size yet, so there is no backdrop.
    let elements = overlay.draw_elements(&r.context);

    // The six lines: the monitor's name (10 px), the fps (16 px), the frame, render, no-overlay and animation tick
    // texts (10 px); the graph's rectangles come after the second line.
    let lines = mo.cached_lines();
    assert_eq!(lines.len(), 6);
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts[0], "DBG-1");
    // 100 fps is above 0.8 * 120 = 96 and below 0.95 * 120 = 114: yellow.
    assert_eq!(texts[1], "100 FPS");
    assert_eq!(lines[1].color, ColorRgba::new(1.0, 1.0, 0.2, 1.0));
    assert_eq!(texts[2], "Avg Frametime: 10.00ms (var 0.00ms)");
    assert_eq!(texts[3], "Avg Rendertime: 2.50ms (var 0.00ms)");
    assert_eq!(texts[4], "Avg Rendertime (No Overlay): 1.50ms (var 0.00ms)");
    assert_eq!(texts[5], "Avg Anim Tick: 0.00ms (var 0.00ms) (0.00 TPS)");
    // Glyphs advance 6 px at 10 px; the 16 px line's width is its 7 glyphs of 9.6 px = 67.2 px, 68 px.
    assert_eq!(
        lines[0].texture.texture_base().size.get(),
        Vector2D::new(30.0, 10.0)
    );
    assert_eq!(
        lines[4].texture.texture_base().size.get(),
        Vector2D::new(288.0, 10.0)
    );
    assert_eq!(
        lines[1].texture.texture_base().size.get(),
        Vector2D::new(68.0, 16.0)
    );

    // 6 textures, the graph's background and its one bar (30 slots, one sample).
    assert_eq!(elements.len(), 6 + 2);
    // The lines start at (4 + 5, 4 + 5) = (9, 9): the name, then the fps line at y = 9 + 10 + 1 = 20.
    assert_box(&tex_of(&elements[0]).box_, 9.0, 9.0, 30.0, 10.0, "the name");
    assert_box(&tex_of(&elements[1]).box_, 9.0, 20.0, 68.0, 16.0, "the fps");
    // The graph at y = 20 + 16 + 1 + 2 (the gap) = 39: 123 x 26 with 2 px padding and a 0.35 black backdrop.
    let background = rect_of(&elements[2]);
    assert_box(&background.box_, 9.0, 39.0, 123.0, 26.0, "the graph");
    assert_eq!(background.color, ColorRgba::new(0.0, 0.0, 0.0, 0.35));
    assert_eq!(background.round, 2);
    // One bar: 101 / 120 of 22 px = 18.5 -> 19 px; it is the last of 30 slots of 4 px: x = 9 + 2 + 29 * 4 = 127, its top
    // at 39 + 2 + (22 - 19) = 44.
    let bar = rect_of(&elements[3]);
    assert_box(&bar.box_, 127.0, 44.0, 3.0, 19.0, "the bar");
    let expected = expected_bar_color(101.0 / 120.0);
    assert!(
        (bar.color.r - expected[0]).abs() < 1e-3
            && (bar.color.g - expected[1]).abs() < 1e-3
            && (bar.color.b - expected[2]).abs() < 1e-3,
        "{:?} vs {expected:?}",
        bar.color
    );
    // The lines after the graph (bottom at 65, plus 1): y = 66, 77, 88, 99.
    assert_box(
        &tex_of(&elements[4]).box_,
        9.0,
        66.0,
        210.0,
        10.0,
        "the frame time",
    );
    assert_box(
        &tex_of(&elements[7]).box_,
        9.0,
        99.0,
        270.0,
        10.0,
        "the animation tick",
    );

    // The box: x 4 - 1 + 5 = 8, y 0 + 4 + 5 - 1 = 8, the widest line (288) + 2 wide, (110 - 9 = 101) + 2 high.
    assert_box(
        &mo.last_drawn_box(),
        8.0,
        8.0,
        290.0,
        103.0,
        "the monitor's box",
    );
    assert_box(
        &overlay.last_drawn_box(),
        8.0,
        8.0,
        290.0,
        103.0,
        "the overlay's box",
    );
    assert_eq!(
        m.damage.get_buffer_damage(1),
        Region::from_rect(8.0, 8.0, 290.0, 103.0),
        "the box is damaged"
    );

    // Pixels (the elements with blur are not drawn: there is no blur here).
    draw_elements(&r, &elements, 400, 300, no_skip);
    end_frame(&r);
    let data = read_framebuffer(&fb);
    // The name's first glyph is the block (1..5, 2..8) after the pen at (9, 9): x 10..14, rows 11..17 (ascent 8, 7 px up).
    assert_eq!(px(&data, 400, 12, 13), WHITE, "the name");
    // The fps text is yellow (1, 1, 0.2): 16 px, the '1' block starts 1.6 px after the pen (9 + 1.6 = 10.6).
    assert_close(
        px(&data, 400, 13, 28),
        bgra(1.0, 1.0, 0.2, 1.0),
        1,
        "the fps text",
    );
    // The graph's backdrop: black at 0.35 -> alpha 89 (0.35 * 255 = 89.25), colour 0.
    assert_close(
        px(&data, 400, 30, 50),
        [0, 0, 0, 89],
        1,
        "the graph's backdrop",
    );
    // The bar's colour.
    assert_close(
        px(&data, 400, 128, 55),
        [
            unorm(expected[2] as f32),
            unorm(expected[1] as f32),
            unorm(expected[0] as f32),
            255,
        ],
        2,
        "the bar",
    );
    // Above the bar the backdrop shows.
    assert_close(px(&data, 400, 128, 43), [0, 0, 0, 89], 1, "above the bar");

    // The second draw has the sections' sizes: a backdrop of the box plus 5 px margins on every side, with blur, and
    // the warning below it.
    begin(&r, &m, &fb);
    let again = overlay.draw_elements(&r.context);
    assert!(is_rect(&again[0]));
    let backdrop = rect_of(&again[0]);
    assert_box(&backdrop.box_, 4.0, 4.0, 300.0, 113.0, "the backdrop");
    assert_eq!(backdrop.color, ColorRgba::new(0.1, 0.1, 0.1, 0.6));
    assert_eq!((backdrop.round, backdrop.blur), (10, true));
    // The warning text: a backdrop under the sections (y = 110 + 8 = 118... offset_y is 110 - 5 gap), and its texture.
    assert!(again.len() > elements.len(), "the warning is drawn");
    end_frame(&r);
}

// ---------------------------------------------------------------------------
// The background
// ---------------------------------------------------------------------------

/// `render_background`: the clears, the image and its placement, with and without an image in the data directory.
fn background_is_a_plain_colour_without_an_image_and_the_image_when_there_is_one() {
    let Some(env) = Env::new("background") else {
        return;
    };
    let r = G_RENDERER.pin();
    let m = monitor("BG-1", 64.0, 48.0, 1.0);

    // No image anywhere: plain colour (misc:background_color, 0xff111111), no failed asset.
    let data_dir = env.dir.join("share");
    std::fs::create_dir_all(data_dir.join("hyperwm")).expect("the data directory");
    r.assets.asset_dirs.set(Some(vec![data_dir.clone()]));
    let elements = r.background_elements(&r.context, &m);
    assert_eq!(elements.len(), 1);
    assert!(is_clear(&elements[0]));
    let clear = dynamic_pointer_cast::<ClearPassElement, _>(&elements[0].downgrade());
    assert_eq!(clear.pin().data.color, ColorRgba::from_hex(0xff111111));
    assert!(r.assets.background_resource_failed.get());
    assert_eq!(r.failed_assets_no.get(), 0);
    assert!(r.assets.background_resource.get().is_none());
    // And stays so.
    assert_eq!(r.background_elements(&r.context, &m).len(), 1);

    // misc:disable_default_wallpaper: only the clear, and nothing is requested.
    let r2 = Renderer::default();
    set_option("misc:disable_default_wallpaper", ConfigData::Int(1));
    assert_eq!(r2.background_elements(&r.context, &m).len(), 1);
    assert!(r2.assets.background_resource.get().is_none());
    assert!(!r2.assets.background_resource_failed.get());
    set_option("misc:disable_default_wallpaper", ConfigData::Int(0));
}

/// An image in the data directory becomes the background, placed to cover the monitor's ratio, faded in.
fn background_image_is_loaded_by_the_gatherer_and_placed() {
    let Some(env) = Env::new("background-image") else {
        return;
    };
    set_option("misc:force_default_wallpaper", ConfigData::Int(0));
    let r = G_RENDERER.pin();
    let data_dir = env.dir.join("share");
    std::fs::create_dir_all(data_dir.join("hyperwm")).expect("the data directory");
    // wall0.png: 4 x 6, portrait, opaque orange (255, 128, 0).
    let pixels: Vec<u8> = (0..24).flat_map(|_| [255, 128, 0, 255]).collect();
    std::fs::write(
        data_dir.join("hyperwm/wall0.png"),
        overlays_support::png(4, 6, &pixels),
    )
    .expect("wall0.png");
    r.assets.asset_dirs.set(Some(vec![data_dir]));

    let m = monitor("BG-2", 64.0, 48.0, 1.0);
    let fb = framebuffer(64, 48);
    begin(&r, &m, &fb);

    // The first draw requests the image: only the clear. The worker loads it.
    let elements = r.background_elements(&r.context, &m);
    assert_eq!(elements.len(), 1);
    let resource = r
        .assets
        .background_resource
        .get()
        .expect("the image was requested");
    assert!(!r.assets.background_resource_failed.get());
    let started = Instant::now();
    while !resource.ready() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the image does not load"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    // Then: the image over a clear (the ratios differ). The monitor is 64 x 48 (4:3, wider), the image 4 x 6 (2:3): the
    // image fills the width, scaled by 64 / 4 = 16 to 64 x 96 and centred vertically: y = (48 - 96) / 2 = -24.
    let elements = r.background_elements(&r.context, &m);
    assert_eq!(elements.len(), 2);
    assert!(is_clear(&elements[0]) && is_tex(&elements[1]));
    let tex = tex_of(&elements[1]);
    assert_box(&tex.box_, 0.0, -24.0, 64.0, 96.0, "the image");
    // It fades in: the animation starts at 0.
    assert_eq!(tex.a, 0.0);
    assert!(m.background_opacity.pin().is_being_animated());
    assert_eq!(tex.tex.texture_base().size.get(), Vector2D::new(4.0, 6.0));

    // While the fade runs the background is cleared first as well; the texture is the monitor's now.
    assert!(m.background.get().valid());
    assert!(m.background.get() == tex.tex);
    let elements = r.background_elements(&r.context, &m);
    assert_eq!(elements.len(), 3);
    assert!(is_clear(&elements[0]) && is_clear(&elements[1]) && is_tex(&elements[2]));
    m.background_opacity.pin().warp(true, true);
    assert_eq!(m.background_opacity.pin().value(), 1.0);
    let elements = r.background_elements(&r.context, &m);
    assert_eq!(elements.len(), 2, "a clear for the ratio's mismatch");
    assert_eq!(tex_of(&elements[1]).a, 1.0);
    end_frame(&r);
    assert_eq!(px(&read_texture(&tex.tex), 4, 1, 1), [0, 128, 255, 255]);
}

/// A landscape image on a 4:3 monitor: the wider ratio fills the width; equal ratios need no clear; an image larger than the
/// monitor is scaled down into a texture of the monitor's size.
fn background_image_covers_or_scales_down() {
    let Some(env) = Env::new("background-scale") else {
        return;
    };
    set_option("misc:force_default_wallpaper", ConfigData::Int(1));
    let r = G_RENDERER.pin();
    let data_dir = env.dir.join("share");
    std::fs::create_dir_all(data_dir.join("hyperwm")).expect("the data directory");
    // wall1.png: 16 x 12 (4:3), opaque (200, 100, 50): larger than the 8 x 6 monitor.
    let pixels: Vec<u8> = (0..16 * 12).flat_map(|_| [200, 100, 50, 255]).collect();
    std::fs::write(
        data_dir.join("hyperwm/wall1.png"),
        overlays_support::png(16, 12, &pixels),
    )
    .expect("wall1.png");
    r.assets.asset_dirs.set(Some(vec![data_dir]));

    let m = monitor("BG-3", 8.0, 6.0, 1.0);
    let fb = framebuffer(8, 6);
    begin(&r, &m, &fb);
    assert_eq!(r.background_elements(&r.context, &m).len(), 1);
    let resource = r.assets.background_resource.get().expect("requested");
    let started = Instant::now();
    while !resource.ready() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the image does not load"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let elements = r.background_elements(&r.context, &m);
    // Equal ratios: no clear, only the texture; scale = max(8 / 16, 6 / 12) = 0.5 < 1: the image was drawn into a
    // framebuffer of the monitor's size, so the texture is 8 x 6.
    assert_eq!(elements.len(), 1);
    let tex = tex_of(&elements[0]);
    assert_eq!(tex.tex.texture_base().size.get(), Vector2D::new(8.0, 6.0));
    assert_box(&tex.box_, 0.0, 0.0, 8.0, 6.0, "the scaled image");
    end_frame(&r);
    // A uniform image stays uniform when it is scaled.
    let data = read_texture(&tex.tex);
    for (x, y) in [(0, 0), (4, 3), (7, 5)] {
        assert_close(
            px(&data, 8, x, y),
            [50, 100, 200, 255],
            1,
            "the scaled image's pixel",
        );
    }
}

// ---------------------------------------------------------------------------
// The lock-dead screen
// ---------------------------------------------------------------------------

/// `render_session_lock_missing`: an opaque backdrop, the message centred, the tty's text at the corner.
fn lock_dead_screen_is_a_backdrop_a_message_and_the_tty() {
    let Some(_env) = Env::new("lock-dead") else {
        return;
    };
    let r = G_RENDERER.pin();
    let m = monitor("LOCK-1", 1920.0, 400.0, 1.0);
    let fb = framebuffer(1920, 400);

    // The textures are made when the lock is missing and dropped when it is not.
    r.ensure_lock_textures_rendered(true);
    assert!(r.assets.lock_dead_texture.get().valid());
    assert!(r.assets.lock_dead2_texture.get().valid());
    assert!(r.assets.lock_dead3_texture.get().valid());
    assert!(r.assets.lock_dead_shell_texture.get().valid());
    // "Running on tty unknown": 22 glyphs of 12 px (no backend: the tty is unknown).
    let tty = r.assets.lock_tty_text_texture.get();
    assert_eq!(tty.texture_base().size.get(), Vector2D::new(264.0, 20.0));

    begin(&r, &m, &fb);
    let elements = r.lock_missing_elements(&m);
    // No lock surface exists and nothing started locked: the backdrop, the instructions and the tty text.
    assert_eq!(elements.len(), 3);
    let backdrop = rect_of(&elements[0]);
    assert_box(&backdrop.box_, 0.0, 0.0, 1920.0, 400.0, "the backdrop");
    assert_eq!(backdrop.color, ColorRgba::new(0.05, 0.05, 0.07, 1.0));
    let message = tex_of(&elements[1]);
    assert!(message.tex == r.assets.lock_dead_texture.get());
    // Centred on the monitor, and at most 90% of its size.
    let size = message.tex.texture_base().size.get();
    assert!(size.x > 100.0 && size.y > 20.0);
    assert!(message.box_.w <= 1920.0 * 0.9 + 1e-6 && message.box_.h <= 400.0 * 0.9 + 1e-6);
    assert!((message.box_.x + message.box_.w / 2.0 - 960.0).abs() < 1e-6);
    assert!((message.box_.y + message.box_.h / 2.0 - 200.0).abs() < 1e-6);
    let tty_element = tex_of(&elements[2]);
    assert!(tty_element.tex == tty);
    assert_box(&tty_element.box_, 0.0, 0.0, 264.0, 20.0, "the tty text");

    draw_elements(&r, &elements, 1920, 400, no_skip);
    end_frame(&r);
    let data = read_framebuffer(&fb);
    // The backdrop is opaque everywhere: (0.05, 0.05, 0.07) -> (13, 13, 18).
    assert_close(
        px(&data, 1920, 1900, 390),
        bgra(0.05, 0.05, 0.07, 1.0),
        1,
        "the backdrop",
    );
    assert_close(
        px(&data, 1920, 0, 399),
        bgra(0.05, 0.05, 0.07, 1.0),
        1,
        "the backdrop's corner",
    );
    // The tty text: colour (0.9, 0.9, 0.9) at alpha 0.7, italic, 20 px: the first glyph's ink (2..10, 2..16) over the
    // backdrop. Coverage 1: source premultiplied = (230 * 179 / 255 = 161.4, alpha 179); result = source + backdrop * (1 - 179 / 255).
    let backdrop_px = [13.0f32, 13.0, 18.0];
    let inverse = 1.0 - 179.0 / 255.0;
    let expected = |c: usize| (161.4 + backdrop_px[c] * inverse).round() as u8;
    assert_close(
        px(&data, 1920, 5, 5),
        [expected(2), expected(1), expected(0), 255],
        2,
        "the tty text's ink",
    );

    // The textures go when the lock is there again.
    r.ensure_lock_textures_rendered(false);
    assert!(!r.assets.lock_dead_texture.get().valid());
    assert!(!r.assets.lock_tty_text_texture.get().valid());
    // Nothing changes when asked twice.
    r.ensure_lock_textures_rendered(false);
}

/// The lock-dead screen's variants: a session started locked waits for its lock screen, with a command nothing is drawn.
fn lock_dead_screen_follows_the_start_locked_state() {
    let Some(_env) = Env::new("lock-dead-start") else {
        return;
    };
    let r = G_RENDERER.pin();
    let m = monitor("LOCK-2", 1920.0, 400.0, 1.0);
    r.ensure_lock_textures_rendered(true);

    // Started locked without a command: the "starting" message, still with the tty text.
    G_COMPOSITOR.pin().start_locked.set(true);
    let elements = r.lock_missing_elements(&m);
    assert_eq!(elements.len(), 3);
    assert!(tex_of(&elements[1]).tex == r.assets.lock_dead3_texture.get());

    // With a command that starts the lock screen nothing is drawn: the lock screen is about to appear.
    G_COMPOSITOR
        .pin()
        .start_locked_command
        .set("lockscreen".to_owned());
    assert!(r.lock_missing_elements(&m).is_empty());

    G_COMPOSITOR.pin().start_locked.set(false);
    assert!(tex_of(&r.lock_missing_elements(&m)[1]).tex == r.assets.lock_dead_texture.get());
}

/// `render_lockscreen` with the embedded shell holding the session lock: while the shell is there its lock screen is
/// drawn (the compositor adds only the black primer under it); while the shell is gone (restarted after a panic, before
/// it takes the lock again) the compositor draws its own locked screen, as it does when the lock client died.
fn the_compositor_shows_its_locked_screen_while_the_shell_holding_the_lock_is_gone() {
    let Some(_env) = Env::new("lock-shell-gone") else {
        return;
    };
    let (m, _tracked) = focused_monitor("LOCK-3", 400.0, 200.0, 1.0);
    let fb = framebuffer(400, 200);
    let r = G_RENDERER.pin();

    // The lock takes the focus away from every client: with no surface focused the seat only needs to exist.
    G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
    G_SESSION_LOCK_MANAGER.set(SessionLockManager::create());
    let log = embed_support::new_log();
    embed_support::install_default_options();
    set_option("misc:session_lock_xray", ConfigData::Int(0));
    // The first shell locks the session when it registers; it panics on a configuration reload, and its successor leaves
    // the lock alone (the session stays locked, its owner gone).
    let hooks = embed_support::Hooks {
        on_registered: Some(Box::new(|id, host, _| {
            if id == 0 {
                host.lock().expect("locked");
            }
        })),
        on_event: Some(Box::new(|id, _, event| {
            if id == 0 && *event == Event::ConfigReloaded {
                panic!("the test shell panics while the session is locked");
            }
        })),
        ..Default::default()
    };
    start_shell(
        embed_support::factory(&log, hooks),
        embed_support::default_policy(),
    );
    assert!(G_SESSION_LOCK_MANAGER.pin().is_shell_locked());
    assert!(!shell_lock_owner_gone());

    let frame = |what: &str| {
        let mut damage = full(400, 200);
        assert!(
            r.begin_full_fake_render(&m, &mut damage, fb.clone()),
            "{what}"
        );
        r.render_lockscreen(
            &r.context,
            &m,
            &steady_now(),
            &CBox::new(0.0, 0.0, 400.0, 200.0),
        );
        let _ = r.end_render(None);
        G_VULKAN.pin().finish();
        read_framebuffer(&fb)
    };

    // The shell holds the lock: the primer only (black), no message.
    let data = frame("with the shell");
    assert_eq!(px(&data, 400, 200, 100), [0, 0, 0, 255], "the primer");
    assert_eq!(
        px(&data, 400, 395, 195),
        [0, 0, 0, 255],
        "the primer's corner"
    );
    assert!(
        !r.assets.lock_dead_shell_texture.get().valid(),
        "no lock-dead textures are made"
    );

    // The shell panics and is restarted: the lock stays the shell's, the new shell has not taken it yet, and the
    // compositor draws its own locked screen with the message for a shell that is gone.
    bus().events.config.reloaded.emit(());
    assert!(
        G_SESSION_LOCK_MANAGER.pin().is_shell_locked(),
        "the lock outlives the shell"
    );
    assert!(shell_lock_owner_gone());
    let data = frame("without the shell");
    assert!(
        r.assets.lock_dead_shell_texture.get().valid(),
        "the shell's message was made"
    );
    assert_close(
        px(&data, 400, 395, 195),
        bgra(0.05, 0.05, 0.07, 1.0),
        1,
        "the backdrop",
    );
    // The message is light text in the middle: some pixel there is brighter than the backdrop.
    let middle_ink = (0..400u32)
        .flat_map(|x| (60..140u32).map(move |y| (x, y)))
        .any(|(x, y)| px(&data, 400, x, y)[2] > 150);
    assert!(middle_ink, "the message is drawn");

    // The new shell takes the lock again: its lock screen is the one drawn, and the textures go.
    let host = log.borrow().host();
    assert_eq!(host.lock(), Ok(()));
    assert!(!shell_lock_owner_gone());
    let data = frame("the new shell");
    assert_eq!(px(&data, 400, 395, 195), [0, 0, 0, 255], "the primer");
    assert!(!r.assets.lock_dead_shell_texture.get().valid());

    stop_shell();
    G_SESSION_LOCK_MANAGER.reset();
    G_SEAT_MANAGER.reset();
    reset_bus();
}

// ---------------------------------------------------------------------------
// Through the render pass
// ---------------------------------------------------------------------------

/// A frame ended by `end_render`: the overlays' `draw` adds their elements to the frame's render pass.
fn overlays_draw_through_the_render_pass() {
    let Some(_env) = Env::new("pass") else { return };
    let (m, _tracked) = focused_monitor("PASS-1", 1920.0, 200.0, 1.0);
    let fb = framebuffer(1920, 200);
    let r = G_RENDERER.pin();
    let n = notification_overlay().pin().add_notification(
        "Hi",
        &ColorRgba::new(0.0, 1.0, 0.0, 1.0),
        1.0e6,
        hyperwm_compositor::shared_defs::Icons::None,
        20.0,
    );
    n.lock();
    std::thread::sleep(Duration::from_millis(650));

    let mut damage = full(1920, 200);
    assert!(r.begin_full_fake_render(&m, &mut damage, fb.clone()));
    Renderer::add_pass_element(
        &r.context,
        upcast!(
            make_unique(ClearPassElement::new(ClearData {
                color: ColorRgba::new(0.0, 0.0, 1.0, 1.0)
            })),
            dyn IPassElement
        ),
    );
    notification_overlay().pin().draw(&r.context, &m);
    let _ = r.end_render(None);
    G_VULKAN.pin().finish();

    let data = read_framebuffer(&fb);
    assert_eq!(
        px(&data, 1920, 1000, 100),
        bgra(0.0, 0.0, 1.0, 1.0),
        "the clear"
    );
    assert_eq!(
        px(&data, 1920, 1873, 20),
        bgra(0.0, 1.0, 0.0, 1.0),
        "the notification's left bar"
    );
    assert_eq!(px(&data, 1920, 1885, 20), WHITE, "the notification's text");
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    run_cases(&[
        (
            "init_assets_makes_the_missing_asset_texture_and_the_denied_text",
            &init_assets_makes_the_missing_asset_texture_and_the_denied_text,
        ),
        (
            "render_text_makes_textures_of_the_texts",
            &render_text_makes_textures_of_the_texts,
        ),
        (
            "assets_are_found_in_the_data_directories_and_missing_ones_are_counted",
            &assets_are_found_in_the_data_directories_and_missing_ones_are_counted,
        ),
        (
            "error_bar_is_made_from_the_queue_drawn_and_destroyed",
            &error_bar_is_made_from_the_queue_drawn_and_destroyed,
        ),
        (
            "error_bar_follows_the_position_and_limit_options",
            &error_bar_follows_the_position_and_limit_options,
        ),
        (
            "error_bar_queue_is_replaced_and_cleared",
            &error_bar_queue_is_replaced_and_cleared,
        ),
        (
            "error_bar_fades_in_with_the_animation",
            &error_bar_fades_in_with_the_animation,
        ),
        (
            "notification_animation_percentages",
            &notification_animation_percentages,
        ),
        (
            "notifications_are_laid_out_drawn_and_cleaned_up",
            &notifications_are_laid_out_drawn_and_cleaned_up,
        ),
        (
            "notifications_that_are_gone_are_removed_and_reserved_areas_move_them",
            &notifications_that_are_gone_are_removed_and_reserved_areas_move_them,
        ),
        (
            "notification_icons_fall_back_to_text",
            &notification_icons_fall_back_to_text,
        ),
        (
            "fps_bar_colours_are_oklab_interpolations",
            &fps_bar_colours_are_oklab_interpolations,
        ),
        (
            "debug_overlay_keeps_frame_and_render_samples",
            &debug_overlay_keeps_frame_and_render_samples,
        ),
        (
            "debug_overlay_draws_its_lines_graph_and_damage",
            &debug_overlay_draws_its_lines_graph_and_damage,
        ),
        (
            "background_is_a_plain_colour_without_an_image_and_the_image_when_there_is_one",
            &background_is_a_plain_colour_without_an_image_and_the_image_when_there_is_one,
        ),
        (
            "background_image_is_loaded_by_the_gatherer_and_placed",
            &background_image_is_loaded_by_the_gatherer_and_placed,
        ),
        (
            "background_image_covers_or_scales_down",
            &background_image_covers_or_scales_down,
        ),
        (
            "lock_dead_screen_is_a_backdrop_a_message_and_the_tty",
            &lock_dead_screen_is_a_backdrop_a_message_and_the_tty,
        ),
        (
            "lock_dead_screen_follows_the_start_locked_state",
            &lock_dead_screen_follows_the_start_locked_state,
        ),
        (
            "the_compositor_shows_its_locked_screen_while_the_shell_holding_the_lock_is_gone",
            &the_compositor_shows_its_locked_screen_while_the_shell_holding_the_lock_is_gone,
        ),
        (
            "overlays_draw_through_the_render_pass",
            &overlays_draw_through_the_render_pass,
        ),
    ]);
    let _ = std::fs::remove_dir_all(
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("overlays-{}-", std::process::id())),
    );
}
