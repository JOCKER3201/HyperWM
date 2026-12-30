// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit
// decorations): the decorations of src/render/decorations drawn on Mesa's
// lavapipe. A window is mapped on a recording backend, the positioner lays
// its decorations out, and the elements the decorations hand the pass (the
// border's data, the shadow and glow elements, the group bar's rectangles)
// are drawn into a framebuffer through the Vulkan element renderer, read
// back and compared with pixels derived from the shaders'
// arithmetic and the Vulkan specification (UNORM: round(c * 255);
// premultiplied over: src + dst * (1 - src.a)); the derivations are in the
// comments of each case.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe every case
// prints `skipped:` and passes.

mod overlays_support;
mod window_support;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::group::Group;
use hyperwm_compositor::helpers::cm::color_management::{
    PImageDescription, PcLuminances, TransferFunction, default_hdr_image_description,
    default_srgb_image_description, get_default_image_description,
};
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::render::async_resource_gatherer::{
    AsyncResourceGatherer, G_ASYNC_RESOURCE_GATHERER,
};
use hyperwm_compositor::render::decorations::border_decoration::BorderDecoration;
use hyperwm_compositor::render::decorations::decoration_positioner::{
    DecorationPositioner, G_DECORATION_POSITIONER,
};
use hyperwm_compositor::render::decorations::drop_shadow_decoration::DropShadowDecoration;
use hyperwm_compositor::render::decorations::group_bar_decoration::{
    GroupBarDecoration, GroupBarElement,
};
use hyperwm_compositor::render::decorations::i_window_decoration::{
    DecorationType, IWindowDecoration,
};
use hyperwm_compositor::render::decorations::inner_glow_decoration::InnerGlowDecoration;
use hyperwm_compositor::render::element_renderer::draw_element;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::border_pass_element::BorderPassElement;
use hyperwm_compositor::render::pass::inner_glow_pass_element::{
    InnerGlowData, InnerGlowPassElement,
};
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::pass::rect_pass_element::RectPassElement;
use hyperwm_compositor::render::pass::shadow_pass_element::{ShadowData, ShadowPassElement};
use hyperwm_compositor::render::pass::tex_pass_element::TexPassElement;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::text_engine::FontSource;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::types::RenderProjectionType;
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_drm::fourcc::{DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888};
use hyperwm_utils::math::{Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, dynamic_pointer_cast, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use window_support::*;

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
                    application_name: "hyperwm-compositor decorations_pixels".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

fn cache_root() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("decorations-pixels-cache")
}

/// Options every case starts from: colour management off, so that draws
/// take the paths without it (the renderer's own tests do the same).
fn options(extra: &[(&'static str, ConfigData)]) -> Vec<(&'static str, ConfigData)> {
    let mut o = vec![
        ("render:cm_enabled", ConfigData::Int(0)),
        // every animation warps at its next tick (`settle_animations`)
        ("animations:enabled", ConfigData::Bool(false)),
    ];
    o.extend(extra.iter().cloned());
    o
}

/// The renderer on lavapipe: `G_VULKAN` with its shaders and
/// `G_RENDERER` with the Vulkan backend; dropped at the end of a case.
struct Env {
    _ctx: Context,
}

impl Env {
    fn new(d: &Desktop, width: f64, height: f64) -> Option<Env> {
        let ctx = context()?;
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        let m = d.monitor.clone();
        m.size.set(Vector2D::new(width, height));
        m.pixel_size.set(Vector2D::new(width, height));
        m.transformed_size.set(Vector2D::new(width, height));
        m.scale.set(1.0);
        m.image_description.set(get_default_image_description());
        G_RENDERER.pin().context.data.borrow_mut().monitor = m.downgrade();
        Some(Env { _ctx: ctx })
    }

    /// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory), cleared to
    /// opaque black and bound as the context's framebuffer with the
    /// monitor's projection.
    fn target(&self, w: i32, h: i32) -> Sp<dyn IFramebuffer> {
        self.target_with(w, h, DRM_FORMAT_ARGB8888, get_default_image_description())
    }

    /// A framebuffer of `w` x `h` in `format` with the image description
    /// `description`, cleared to opaque black and bound as `target` binds.
    fn target_with(
        &self,
        w: i32,
        h: i32,
        format: u32,
        description: PImageDescription,
    ) -> Sp<dyn IFramebuffer> {
        self.target_with_mirror(w, h, format, description, Sp::null())
    }

    /// [`Env::target_with`] with `mirror` (when valid) as its second colour
    /// attachment: the unmodified sRGB copy that screen sharing reads, as a
    /// frame of an output that needs one binds it.
    fn target_with_mirror(
        &self,
        w: i32,
        h: i32,
        format: u32,
        description: PImageDescription,
        mirror: Sp<dyn ITexture>,
    ) -> Sp<dyn IFramebuffer> {
        let fb = upcast!(VkFramebuffer::create("test"), dyn IFramebuffer);
        assert!(fb.alloc(w, h, format));
        fb.set_image_description(description);
        fb.enable_mirror(mirror);
        let renderer = G_RENDERER.pin();
        let size = fb.framebuffer_base().size.get();
        {
            let mut d = renderer.context.data.borrow_mut();
            d.current_fb = fb.clone();
            d.projection_type = RenderProjectionType::Monitor;
            d.fb_size = size;
            d.target_projection = Mat3x3::identity();
            d.transform_damage = false;
            d.damage = Region::from_rect(0.0, 0.0, size.x, size.y);
        }
        let vkimpl = G_VULKAN.pin();
        vkimpl.bind_framebuffer(&renderer.context, fb.clone());
        vkimpl.disable_scissor();
        vkimpl.clear_all_color(&[0.0, 0.0, 0.0, 1.0]);
        vkimpl.blend(true);
        fb
    }

    /// Draws `element` through the element renderer (`draw_element`) over the
    /// whole target.
    fn draw(&self, fb: &Sp<dyn IFramebuffer>, element: Up<dyn IPassElement>) {
        let renderer = G_RENDERER.pin();
        let size = fb.framebuffer_base().size.get();
        let er = renderer.element_renderer().pin();
        draw_element(
            &*er,
            &renderer.context,
            element.downgrade(),
            &Region::from_rect(0.0, 0.0, size.x, size.y),
        );
    }

    /// Reads a framebuffer back as B8G8R8A8 bytes.
    fn read(&self, fb: &Sp<dyn IFramebuffer>) -> Pixels {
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
        Pixels { data: out, w }
    }

    /// An sRGB ARGB8888 texture of `w` x `h` for [`Env::target_with_mirror`],
    /// as the monitor's resources make the unmodified copy.
    fn mirror_texture(&self, w: f64, h: f64) -> Sp<dyn ITexture> {
        let tex = G_RENDERER.pin().create_texture();
        tex.allocate(&Vector2D::new(w, h), DRM_FORMAT_ARGB8888);
        tex.texture_base()
            .image_description
            .set(default_srgb_image_description());
        tex
    }

    /// Reads an ARGB8888 texture back as B8G8R8A8 bytes.
    fn read_texture(&self, tex: &Sp<dyn ITexture>) -> Pixels {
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
        Pixels { data: out, w }
    }

    /// Reads an ABGR16161616F framebuffer back as RGBA floats.
    fn read_f16(&self, fb: &Sp<dyn IFramebuffer>) -> FloatPixels {
        let size = fb.framebuffer_base().size.get();
        let (w, h) = (size.x as u32, size.y as u32);
        let mut out = vec![0u8; (w * h * 8) as usize];
        assert!(G_VULKAN.pin().read_texture_pixels(
            &fb.get_texture(),
            0,
            0,
            w,
            h,
            DRM_FORMAT_ABGR16161616F,
            (w * 8) as usize,
            &mut out
        ));
        let data = out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|half| f16_to_f32(u16::from_le_bytes(*half)))
            .collect();
        FloatPixels { data, w }
    }
}

/// A half float's value.
fn f16_to_f32(half: u16) -> f32 {
    let sign = if half & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((half >> 10) & 0x1f);
    let mantissa = f32::from(half & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        31 => sign * f32::INFINITY,
        _ => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// A float framebuffer read back (RGBA).
struct FloatPixels {
    data: Vec<f32>,
    w: u32,
}

impl FloatPixels {
    fn at(&self, x: u32, y: u32) -> [f32; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ]
    }

    /// The pixel is `rgba` within half-float precision (a relative 2e-3).
    #[track_caller]
    fn expect(&self, x: u32, y: u32, rgba: [f32; 4]) {
        let got = self.at(x, y);
        assert!(
            got.iter()
                .zip(rgba)
                .all(|(g, w)| (g - w).abs() <= 1e-4 + 2e-3 * w.abs()),
            "pixel ({x}, {y}) is {got:?}, expected {rgba:?}"
        );
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
    }
}

struct Pixels {
    data: Vec<u8>,
    w: u32,
}

impl Pixels {
    /// The RGBA of a pixel.
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.w + x) * 4) as usize;
        [
            self.data[i + 2],
            self.data[i + 1],
            self.data[i],
            self.data[i + 3],
        ]
    }

    #[track_caller]
    fn expect(&self, x: u32, y: u32, rgba: [u8; 4], tolerance: i32) {
        let got = self.at(x, y);
        assert!(
            got.iter()
                .zip(rgba)
                .all(|(g, w)| (*g as i32 - w as i32).abs() <= tolerance),
            "pixel ({x}, {y}) is {got:?}, expected {rgba:?} +- {tolerance}"
        );
    }
}

/// The positioner of the compositor's startup, reset when the case ends.
struct Positioner;

impl Positioner {
    fn new() -> Positioner {
        G_DECORATION_POSITIONER.set(DecorationPositioner::create());
        Positioner
    }
}

impl Drop for Positioner {
    fn drop(&mut self) {
        G_DECORATION_POSITIONER.reset();
    }
}

fn place(w: &WindowSp, x: f64, y: f64, width: f64, height: f64) {
    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(x, y));
    w.geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(width, height));
}

/// A mapped window at (100, 100) of 200 x 150 with its decorations laid out.
fn laid_out_window(d: &Desktop) -> WindowSp {
    let w = d.window("org.example.App", "Title");
    map(&w);
    place(&w, 100.0, 100.0, 200.0, 150.0);
    G_DECORATION_POSITIONER.pin().force_recalc_for(&w);
    w.presentation().update_decorations();
    w
}

/// Ticks the animation manager: with `animations:enabled` off every
/// animated variable warps to its goal at its next tick (the decorations'
/// colour fades end on their goals). The renderer does not exist yet, so
/// nothing is damaged. (The windows of earlier cases stay in the window state
/// of this thread, so the manager is not asked to be idle.)
fn settle_animations() {
    use hyperwm_compositor::animation::animation_manager::mgr;
    for _ in 0..3 {
        mgr().pin().tick();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn gradient(argb: u64) -> GradientValueData {
    GradientValueData::from_color(ColorRgba::from_hex(argb))
}

fn element<T>(el: T) -> Up<dyn IPassElement>
where
    T: IPassElement + hyperwm_utils::memory::Object + hyperwm_utils::memory::Castable + 'static,
{
    upcast!(make_unique(el), dyn IPassElement)
}

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

fn border_ring_is_drawn_around_the_window() {
    // A window at (100, 100, 200, 150) with border 4 (red), no rounding:
    // the ring is the box (96, 96, 208, 158) minus the window's own box
    // (100..300 x 100..250). Opaque red over opaque black is (255, 0, 0).
    // At alpha 0.5 the premultiplied red is 0.5 and the destination keeps
    // (1 - 0.5): R = round(0.5 * 255) = 128 (127.5 rounds up), G = B = 0.
    let d = Desktop::new(&options(&[
        ("general:border_size", ConfigData::Int(4)),
        ("decoration:rounding", ConfigData::Int(0)),
        (
            "general:col.active_border",
            ConfigData::Gradient(gradient(0xffff0000)),
        ),
        (
            "general:col.inactive_border",
            ConfigData::Gradient(gradient(0xffff0000)),
        ),
        ("decoration:shadow:enabled", ConfigData::Bool(false)),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let border = dynamic_pointer_cast::<BorderDecoration, _>(
        &w.presentation().decoration(DecorationType::Border),
    );
    border.update_state();
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let fb = env.target(400, 300);
    let presentation = WindowRenderPresentation::default();
    let data = border
        .border_data(&d.monitor, 1.0, &presentation)
        .expect("a border to draw");
    // the fade from the transparent start has ended on red
    assert!(!data.has_grad2);
    env.draw(&fb, element(BorderPassElement::new(data.clone())));
    let px = env.read(&fb);
    // in the ring: left, right, top, bottom, and the corners (square)
    px.expect(97, 175, [255, 0, 0, 255], 2);
    px.expect(302, 175, [255, 0, 0, 255], 2);
    px.expect(200, 97, [255, 0, 0, 255], 2);
    px.expect(200, 252, [255, 0, 0, 255], 2);
    px.expect(96, 96, [255, 0, 0, 255], 2);
    px.expect(303, 253, [255, 0, 0, 255], 2);
    // inside the window's box and outside the ring: untouched
    px.expect(200, 175, [0, 0, 0, 255], 0);
    px.expect(100, 100, [0, 0, 0, 255], 0);
    px.expect(299, 249, [0, 0, 0, 255], 0);
    px.expect(94, 175, [0, 0, 0, 255], 0);
    px.expect(306, 175, [0, 0, 0, 255], 0);
    px.expect(200, 255, [0, 0, 0, 255], 0);

    // half alpha
    let fb = env.target(400, 300);
    let mut data = data;
    data.a = 0.5;
    env.draw(&fb, element(BorderPassElement::new(data)));
    let px = env.read(&fb);
    px.expect(97, 175, [128, 0, 0, 255], 2);
    px.expect(200, 175, [0, 0, 0, 255], 0);
}

fn border_fade_draws_the_previous_colour_at_progress_zero() {
    // After a colour change the border fades from the previous colour: at
    // progress 0 the ring has the previous colour (red here, set before the
    // change to blue).
    let d = Desktop::new(&options(&[
        ("general:border_size", ConfigData::Int(4)),
        ("decoration:rounding", ConfigData::Int(0)),
        (
            "general:col.active_border",
            ConfigData::Gradient(gradient(0xff0000ff)),
        ),
        (
            "general:col.inactive_border",
            ConfigData::Gradient(gradient(0xff0000ff)),
        ),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let border = dynamic_pointer_cast::<BorderDecoration, _>(
        &w.presentation().decoration(DecorationType::Border),
    );
    // the first target settles (the fade from transparent ends), then the
    // colour changes and the fade starts again
    border.update_state();
    settle_animations();
    d.set(
        "general:col.active_border",
        ConfigData::Gradient(gradient(0xff00ff00)),
    );
    d.set(
        "general:col.inactive_border",
        ConfigData::Gradient(gradient(0xff00ff00)),
    );
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    border.update_state();
    let fb = env.target(400, 300);
    let data = border
        .border_data(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("a border to draw");
    assert!(data.has_grad2);
    assert_eq!(data.lerp, 0.0);
    assert_eq!(data.grad1.colors[0], ColorRgba::from_hex(0xff0000ff));
    assert_eq!(data.grad2.colors[0], ColorRgba::from_hex(0xff00ff00));
    env.draw(&fb, element(BorderPassElement::new(data)));
    let px = env.read(&fb);
    // lerp 0 is the first gradient: blue
    px.expect(97, 175, [0, 0, 255, 255], 3);
}

fn rounded_border_leaves_the_corners_open() {
    // Rounding 10 (power 2) with border 4: the outer corner of the ring is
    // rounded, so the very corner pixel (96, 96) is outside the ring; the
    // middle of the left edge is still in it.
    let d = Desktop::new(&options(&[
        ("general:border_size", ConfigData::Int(4)),
        ("decoration:rounding", ConfigData::Int(10)),
        ("decoration:rounding_power", ConfigData::Float(2.0)),
        (
            "general:col.active_border",
            ConfigData::Gradient(gradient(0xffff0000)),
        ),
        (
            "general:col.inactive_border",
            ConfigData::Gradient(gradient(0xffff0000)),
        ),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let border = dynamic_pointer_cast::<BorderDecoration, _>(
        &w.presentation().decoration(DecorationType::Border),
    );
    border.update_state();
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let fb = env.target(400, 300);
    let data = border
        .border_data(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("a border to draw");
    assert_eq!(data.round, 10);
    assert_eq!(data.outer_round, 14);
    assert!(!data.has_grad2);
    env.draw(&fb, element(BorderPassElement::new(data)));
    let px = env.read(&fb);
    px.expect(96, 96, [0, 0, 0, 255], 0);
    px.expect(97, 175, [255, 0, 0, 255], 2);
    px.expect(200, 97, [255, 0, 0, 255], 2);
    // the inside stays untouched
    px.expect(200, 175, [0, 0, 0, 255], 0);
}

fn shadow_ramps_outside_the_window_and_is_empty_under_it() {
    // The shadow of a window at (100, 100, 200, 150) without border and
    // rounding, range 8, power 3 (decoration:shadow:render_power), opaque
    // red: the shadow box is (92, 92, 216, 166). shadow.glsl: the alpha at
    // distance d (the pixel centre's) from the nearest outer edge is
    // (d / range)^3 for d < range, 1 beyond it; the window's own box is cut
    // out (alpha 0). Premultiplied red over opaque black: R = round(255 *
    // alpha).
    //  pixel x = 96: d = 96.5 - 92 = 4.5, alpha (4.5 / 8)^3 = 0.17798 -> 45
    //  pixel x = 99: d = 7.5, alpha 0.82397 -> 210
    //  pixel x = 100 is in the window's box -> untouched; x = 91 is outside
    //  the shadow's box -> untouched.
    let d = Desktop::new(&options(&[
        ("general:border_size", ConfigData::Int(0)),
        ("decoration:rounding", ConfigData::Int(0)),
        ("decoration:shadow:range", ConfigData::Int(8)),
        ("decoration:shadow:render_power", ConfigData::Int(3)),
        (
            "decoration:shadow:color",
            ConfigData::Gradient(gradient(0xffff0000)),
        ),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let shadow = dynamic_pointer_cast::<DropShadowDecoration, _>(
        &w.presentation().decoration(DecorationType::Shadow),
    );
    shadow.update_state();
    shadow.update_window(w.clone());
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let fb = env.target(400, 300);
    let data = ShadowData {
        deco: shadow.downgrade(),
        a: 1.0,
        presentation: WindowRenderPresentation::default(),
    };
    env.draw(&fb, element(ShadowPassElement::new(data)));
    let px = env.read(&fb);
    let expect_red = |x: u32, alpha: f64| {
        let want = (255.0 * alpha).round() as u8;
        px.expect(x, 175, [want, 0, 0, 255], 3);
    };
    expect_red(96, (4.5f64 / 8.0).powi(3));
    expect_red(99, (7.5f64 / 8.0).powi(3));
    px.expect(100, 175, [0, 0, 0, 255], 0);
    px.expect(200, 175, [0, 0, 0, 255], 0);
    px.expect(91, 175, [0, 0, 0, 255], 0);
}

fn glow_ramps_inside_the_window() {
    // The inner glow of a window at (100, 100, 200, 150), range 10, power
    // 3, opaque red, no rounding: inner_glow.glsl's alpha at the distance d
    // (the pixel centre's) from the nearest edge, in the middle of an edge
    // where the smooth minimum is the plain minimum, is (1 - d / range)^3
    // for d < range, and 0 from there on; the premultiplied red over
    // black is round(255 * alpha):
    //  pixel x = 100: d = 0.5, alpha 0.95^3 = 0.857375 -> 219
    //  pixel x = 102: d = 2.5, alpha 0.75^3 = 0.421875 -> 108
    //  pixel x = 110 and the centre: untouched.
    let d = Desktop::new(&options(&[
        ("general:border_size", ConfigData::Int(0)),
        ("decoration:rounding", ConfigData::Int(0)),
        ("decoration:glow:enabled", ConfigData::Bool(true)),
        ("decoration:glow:range", ConfigData::Int(10)),
        ("decoration:glow:render_power", ConfigData::Int(3)),
        (
            "decoration:glow:color",
            ConfigData::Gradient(gradient(0xffff0000)),
        ),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let glow = dynamic_pointer_cast::<InnerGlowDecoration, _>(
        &w.presentation().decoration(DecorationType::InnerGlow),
    );
    glow.update_state();
    glow.update_window(w.clone());
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let fb = env.target(400, 300);
    let data = InnerGlowData {
        deco: glow.downgrade(),
        a: 1.0,
        presentation: WindowRenderPresentation::default(),
    };
    env.draw(&fb, element(InnerGlowPassElement::new(data)));
    let px = env.read(&fb);
    let red = |alpha: f64| [(255.0 * alpha).round() as u8, 0, 0, 255];
    px.expect(100, 175, red(0.95f64.powi(3)), 3);
    px.expect(102, 175, red(0.75f64.powi(3)), 3);
    px.expect(110, 175, [0, 0, 0, 255], 0);
    px.expect(200, 175, [0, 0, 0, 255], 0);
    // outside the window
    px.expect(99, 175, [0, 0, 0, 255], 0);
    px.expect(300, 175, [0, 0, 0, 255], 0);

    // a disabled glow draws nothing
    d.set("decoration:glow:enabled", ConfigData::Bool(false));
    let fb = env.target(400, 300);
    let data = InnerGlowData {
        deco: glow.downgrade(),
        a: 1.0,
        presentation: WindowRenderPresentation::default(),
    };
    env.draw(&fb, element(InnerGlowPassElement::new(data)));
    let px = env.read(&fb);
    px.expect(100, 175, [0, 0, 0, 255], 0);
}

fn group_bar_indicators_are_drawn_over_the_window_top() {
    // Two windows in a group at (100, 100, 300, 200), border 0, no titles,
    // no gradients, no rounding, opaque green (active) and blue (inactive)
    // indicators: the bars are 149 wide with a gap of 2, at y 95..98 (see
    // decorations_group_bar.rs): x 100..249 and 251..400.
    let d = Desktop::new(&options(&[
        ("general:border_size", ConfigData::Int(0)),
        ("group:groupbar:render_titles", ConfigData::Bool(false)),
        ("group:groupbar:gradients", ConfigData::Bool(false)),
        ("group:groupbar:rounding", ConfigData::Int(0)),
        (
            "group:groupbar:col.active",
            ConfigData::Gradient(gradient(0xff00ff00)),
        ),
        (
            "group:groupbar:col.inactive",
            ConfigData::Gradient(gradient(0xff0000ff)),
        ),
    ]));
    let _p = Positioner::new();
    let a = d.window("a", "A");
    map(&a);
    let b = d.window("b", "B");
    map(&b);
    let _group = Group::create(vec![a.downgrade()]);
    _group.add(&b, None);
    for w in [&a, &b] {
        place(w, 100.0, 100.0, 300.0, 200.0);
        G_DECORATION_POSITIONER.pin().force_recalc_for(w);
        w.presentation().update_decorations();
    }
    let Some(env) = Env::new(&d, 640.0, 480.0) else {
        return;
    };
    let bar = dynamic_pointer_cast::<GroupBarDecoration, _>(
        &a.presentation().decoration(DecorationType::Groupbar),
    );
    let elements = bar
        .bar_elements(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("a visible bar");
    assert_eq!(elements.len(), 2);
    let fb = env.target(640, 480);
    for e in elements {
        let GroupBarElement::Rect(data) = e else {
            panic!("a rectangle");
        };
        env.draw(&fb, element(RectPassElement::new(*data)));
    }
    let px = env.read(&fb);
    let focused = focus_state().window();
    let (first, second) = if focused == a {
        ([0, 255, 0, 255], [0, 0, 255, 255])
    } else {
        ([0, 0, 255, 255], [0, 255, 0, 255])
    };
    // the first indicator
    px.expect(100, 95, first, 1);
    px.expect(248, 97, first, 1);
    // the gap between them and the rows around
    px.expect(249, 96, [0, 0, 0, 255], 0);
    px.expect(250, 96, [0, 0, 0, 255], 0);
    px.expect(150, 94, [0, 0, 0, 255], 0);
    px.expect(150, 98, [0, 0, 0, 255], 0);
    // the second indicator
    px.expect(251, 95, second, 1);
    px.expect(399, 97, second, 1);
    px.expect(400, 96, [0, 0, 0, 255], 0);
    px.expect(99, 96, [0, 0, 0, 255], 0);
}

/// Resets the resource gatherer when the case ends.
struct GathererGuard;

impl Drop for GathererGuard {
    fn drop(&mut self) {
        G_ASYNC_RESOURCE_GATHERER.reset();
    }
}

fn scopeguard_reset() -> GathererGuard {
    GathererGuard
}

fn group_bar_titles_are_drawn_as_text_in_their_boxes() {
    // With titles on, every bar gets a texture of its member's title
    // (Renderer::render_text, white at `group:groupbar:text_color`),
    // centred in the bar's `height` (14) row above the indicator: the
    // element's box lies inside (100, 81) .. (249, 95) for the first bar.
    // Pixels of the text are lit inside the box; nothing outside the boxes
    // of the elements is touched (no gradients, no rounding).
    let d = Desktop::new(&options(&[
        ("general:border_size", ConfigData::Int(0)),
        ("group:groupbar:render_titles", ConfigData::Bool(true)),
        ("group:groupbar:gradients", ConfigData::Bool(false)),
        ("group:groupbar:rounding", ConfigData::Int(0)),
        (
            "group:groupbar:col.active",
            ConfigData::Gradient(gradient(0xff000000)),
        ),
        (
            "group:groupbar:col.inactive",
            ConfigData::Gradient(gradient(0xff000000)),
        ),
    ]));
    let _p = Positioner::new();
    let a = d.window("a", "Window A");
    map(&a);
    let b = d.window("b", "Window B");
    map(&b);
    let group = Group::create(vec![a.downgrade()]);
    group.add(&b, None);
    for w in [&a, &b] {
        place(w, 100.0, 100.0, 300.0, 200.0);
        G_DECORATION_POSITIONER.pin().force_recalc_for(w);
        w.presentation().update_decorations();
    }
    let Some(env) = Env::new(&d, 640.0, 480.0) else {
        return;
    };
    // the titles go through the renderer's text (the overlays' test font: every
    // glyph a solid rectangle)
    let font_dir = overlays_support::font_dir(
        &Path::new(env!("CARGO_TARGET_TMPDIR")).join("decorations-pixels-fonts"),
    );
    G_ASYNC_RESOURCE_GATHERER.set(make_unique(AsyncResourceGatherer::with_fonts(
        FontSource::Dirs(vec![font_dir]),
    )));
    let _gatherer = scopeguard_reset();
    let bar = dynamic_pointer_cast::<GroupBarDecoration, _>(
        &a.presentation().decoration(DecorationType::Groupbar),
    );
    let elements = bar
        .bar_elements(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("a visible bar");
    let fb = env.target(640, 480);
    let mut title_boxes = Vec::new();
    for e in elements {
        match e {
            GroupBarElement::Rect(data) => env.draw(&fb, element(RectPassElement::new(*data))),
            GroupBarElement::Tex(data) => {
                title_boxes.push(data.box_);
                env.draw(&fb, element(TexPassElement::new(*data)));
            }
        }
    }
    // one title per member
    assert_eq!(title_boxes.len(), 2);
    let px = env.read(&fb);
    for (i, b) in title_boxes.iter().enumerate() {
        assert!(
            b.y >= 81.0 && b.y + b.h <= 95.0,
            "title {i} sits in the bar's row: {b:?}"
        );
        let lit = (b.y as u32..(b.y + b.h) as u32)
            .flat_map(|y| (b.x as u32..(b.x + b.w) as u32).map(move |x| (x, y)))
            .filter(|&(x, y)| px.at(x, y)[0] > 64)
            .count();
        assert!(lit > 0, "title {i} has lit pixels in {b:?}");
    }
    // nothing lit outside the title boxes
    for y in 0..480u32 {
        for x in 0..640u32 {
            let inside = title_boxes.iter().any(|b| {
                f64::from(x) >= b.x
                    && f64::from(x) < b.x + b.w
                    && f64::from(y) >= b.y
                    && f64::from(y) < b.y + b.h
            });
            if !inside {
                assert_eq!(
                    px.at(x, y),
                    [0, 0, 0, 255],
                    "pixel ({x}, {y}) outside the titles"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Decoration colours on HDR and SDR outputs (HyperWM, docs/PICTURE.md,
// "Decoration colours")
// ---------------------------------------------------------------------------

/// SDR white of the colour cases' HDR monitor, in nits (its SDR black is 0).
const SDR_WHITE_NITS: f64 = 200.0;

/// The nits of 1.0 in the HDR work buffer: extended linear in scRGB's
/// encoding (`linear_image_description`: range 0..80 nits).
const WORK_BUFFER_UNIT_NITS: f64 = 80.0;

/// sRGB's decoding (IEC 61966-2-1): how hyperwm-graphics decodes configured
/// colours and cm_helpers.glsl's `tfInvSRGB`.
fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// sRGB's encoding, the inverse of [`srgb_to_linear`] (`tfSRGB`).
fn srgb_from_linear(l: f64) -> f64 {
    if l <= 0.0031308 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// The channels of a configured colour 0xAARRGGBB as code values (0..1).
fn channels(argb: u64) -> [f64; 3] {
    [16, 8, 0].map(|shift| ((argb >> shift) & 0xff) as f64 / 255.0)
}

/// Makes the case's monitor an HDR output (PQ, BT.2020, 0.005..1000 nits,
/// reference 203; SDR black at 0 and SDR white at [`SDR_WHITE_NITS`]) and
/// returns its work buffer's description: linear, as the frame of an HDR
/// output draws into its FP16 work buffer.
fn make_hdr(d: &Desktop) -> PImageDescription {
    let m = &d.monitor;
    m.image_description
        .set(default_hdr_image_description().pin().with(&PcLuminances {
            min: 0.005,
            max: 1000,
            reference: 203,
        }));
    m.sdr_min_luminance.set(0.0);
    m.sdr_max_luminance.set(SDR_WHITE_NITS as i32);
    let wb = m.work_buffer_image_description();
    assert_eq!(
        wb.pin().value().transfer_function,
        TransferFunction::ExtLinear,
        "an HDR monitor draws into a linear work buffer (render:use_fp16 auto, FP16 on lavapipe)"
    );
    wb
}

/// An SDR code value in the HDR work buffer: decoded from sRGB, placed in
/// the monitor's SDR range (0..200 nits), in the work buffer's 80-nit unit:
/// what an SDR window's pixel of that value becomes.
fn hdr_value(code: f64) -> f64 {
    srgb_to_linear(code) * SDR_WHITE_NITS / WORK_BUFFER_UNIT_NITS
}

fn shadow_has_the_same_light_on_hdr_and_sdr_outputs() {
    // The shadow of shadow_ramps_outside_the_window_and_is_empty_under_it
    // (range 8, power 3) in 0xff4080c0, with colour management, at pixel
    // x = 99 (alpha (7.5 / 8)^3) and x = 96 (alpha (4.5 / 8)^3), over opaque
    // black.
    //  - HDR (linear FP16 work buffer): each channel is the SDR colour in
    //    linear light in the SDR range, hdr_value(c), premultiplied: alpha *
    //    hdr_value(c). Upstream wrote the gamma-2.2 code value (about 0.5 for
    //    0x80), several times the light of SDR content: a grey haze.
    //  - SDR (sRGB, 8 bit): the conversion into the framebuffer is the
    //    identity and shadow.glsl premultiplies in linear light:
    //    round(255 * srgb_from_linear(alpha * srgb_to_linear(c))).
    // Relative to SDR white both are alpha * srgb_to_linear(c): the same light.
    const COLOR: u64 = 0xff4080c0;
    let d = Desktop::new(&options(&[
        ("render:cm_enabled", ConfigData::Int(1)),
        ("general:border_size", ConfigData::Int(0)),
        ("decoration:rounding", ConfigData::Int(0)),
        ("decoration:shadow:range", ConfigData::Int(8)),
        ("decoration:shadow:render_power", ConfigData::Int(3)),
        (
            "decoration:shadow:color",
            ConfigData::Gradient(gradient(COLOR)),
        ),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let shadow = dynamic_pointer_cast::<DropShadowDecoration, _>(
        &w.presentation().decoration(DecorationType::Shadow),
    );
    shadow.update_state();
    shadow.update_window(w.clone());
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let draw = |fb: &Sp<dyn IFramebuffer>| {
        let data = ShadowData {
            deco: shadow.downgrade(),
            a: 1.0,
            presentation: WindowRenderPresentation::default(),
        };
        env.draw(fb, element(ShadowPassElement::new(data)));
    };
    let alphas = [
        (99u32, (7.5f64 / 8.0).powi(3)),
        (96, (4.5f64 / 8.0).powi(3)),
    ];
    let c = channels(COLOR);

    // SDR
    let fb = env.target(400, 300);
    draw(&fb);
    let sdr = env.read(&fb);
    for (x, alpha) in alphas {
        let byte = |c: f64| (255.0 * srgb_from_linear(alpha * srgb_to_linear(c))).round() as u8;
        sdr.expect(x, 175, [byte(c[0]), byte(c[1]), byte(c[2]), 255], 1);
    }

    // HDR
    let wb = make_hdr(&d);
    let fb = env.target_with(400, 300, DRM_FORMAT_ABGR16161616F, wb);
    draw(&fb);
    let hdr = env.read_f16(&fb);
    for (x, alpha) in alphas {
        let v = |c: f64| (alpha * hdr_value(c)) as f32;
        hdr.expect(x, 175, [v(c[0]), v(c[1]), v(c[2]), 1.0]);
        // the same light relative to SDR white
        for i in 0..3 {
            let hdr_relative =
                f64::from(hdr.at(x, 175)[i]) * WORK_BUFFER_UNIT_NITS / SDR_WHITE_NITS;
            let sdr_relative = srgb_to_linear(f64::from(sdr.at(x, 175)[i]) / 255.0);
            assert!(
                (hdr_relative - sdr_relative).abs() <= 0.01 * sdr_relative + 0.002,
                "pixel ({x}, 175) channel {i}: HDR {hdr_relative} and SDR {sdr_relative} relative to SDR white"
            );
        }
    }
    px_untouched_f16(&hdr, &[(100, 175), (200, 175), (91, 175)]);

    // The unmodified copy of the HDR output (screen sharing): the configured
    // sRGB colour with the shadow's alpha, premultiplied (shadow.glsl's
    // mirror colour), over the copy's opaque black: SDR content exactly as
    // an SDR output's copy holds it.
    let mirror = env.mirror_texture(400.0, 300.0);
    let fb = env.target_with_mirror(
        400,
        300,
        DRM_FORMAT_ABGR16161616F,
        make_hdr(&d),
        mirror.clone(),
    );
    draw(&fb);
    let copy = env.read_texture(&mirror);
    for (x, alpha) in alphas {
        let byte = |c: f64| (255.0 * alpha * c).round() as u8;
        copy.expect(x, 175, [byte(c[0]), byte(c[1]), byte(c[2]), 255], 1);
    }
    // the main attachment is the same as without the copy
    let hdr_with_copy = env.read_f16(&fb);
    for (x, _) in alphas {
        hdr_with_copy.expect(x, 175, hdr.at(x, 175));
    }
}

/// The pixels are the cleared opaque black.
#[track_caller]
fn px_untouched_f16(px: &FloatPixels, at: &[(u32, u32)]) {
    for (x, y) in at {
        px.expect(*x, *y, [0.0, 0.0, 0.0, 1.0]);
    }
}

fn glow_is_in_linear_light_on_hdr_outputs() {
    // The glow of glow_ramps_inside_the_window (range 10, power 3) in
    // 0xff4080c0 on the HDR monitor, at pixel x = 100 (alpha 0.95^3) and
    // x = 102 (alpha 0.75^3): alpha * hdr_value(c) (inner_glow.glsl
    // premultiplies the converted colour). Upstream wrote the gamma-2.2 code
    // value. With colour management on an SDR output the conversion is the
    // identity and the glow keeps round(255 * alpha * c).
    const COLOR: u64 = 0xff4080c0;
    let d = Desktop::new(&options(&[
        ("render:cm_enabled", ConfigData::Int(1)),
        ("general:border_size", ConfigData::Int(0)),
        ("decoration:rounding", ConfigData::Int(0)),
        ("decoration:glow:enabled", ConfigData::Bool(true)),
        ("decoration:glow:range", ConfigData::Int(10)),
        ("decoration:glow:render_power", ConfigData::Int(3)),
        (
            "decoration:glow:color",
            ConfigData::Gradient(gradient(COLOR)),
        ),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let glow = dynamic_pointer_cast::<InnerGlowDecoration, _>(
        &w.presentation().decoration(DecorationType::InnerGlow),
    );
    glow.update_state();
    glow.update_window(w.clone());
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let draw = |fb: &Sp<dyn IFramebuffer>| {
        let data = InnerGlowData {
            deco: glow.downgrade(),
            a: 1.0,
            presentation: WindowRenderPresentation::default(),
        };
        env.draw(fb, element(InnerGlowPassElement::new(data)));
    };
    let alphas = [(100u32, 0.95f64.powi(3)), (102, 0.75f64.powi(3))];
    let c = channels(COLOR);

    let fb = env.target(400, 300);
    draw(&fb);
    let sdr = env.read(&fb);
    for (x, alpha) in alphas {
        let byte = |c: f64| (255.0 * alpha * c).round() as u8;
        sdr.expect(x, 175, [byte(c[0]), byte(c[1]), byte(c[2]), 255], 1);
    }

    let wb = make_hdr(&d);
    let fb = env.target_with(400, 300, DRM_FORMAT_ABGR16161616F, wb);
    draw(&fb);
    let hdr = env.read_f16(&fb);
    for (x, alpha) in alphas {
        let v = |c: f64| (alpha * hdr_value(c)) as f32;
        hdr.expect(x, 175, [v(c[0]), v(c[1]), v(c[2]), 1.0]);
    }
    px_untouched_f16(&hdr, &[(110, 175), (200, 175), (99, 175)]);
}

fn border_takes_the_sdr_brightness_on_hdr_outputs() {
    // A border of 4 in grey 0xff808080 on the HDR monitor with
    // sdrbrightness 1.5: an SDR window's pixel of that value becomes
    // 1.5 * hdr_value(c) (the SDR_MOD variant of the default description ->
    // work buffer conversion), and so does the border now. Upstream chose
    // the variant from the reverse conversion, without SDR_MOD: 1.0 *
    // hdr_value, and its gamma-2.2 gradient decoded as sRGB was 1.7 % dimmer
    // still.
    let d = Desktop::new(&options(&[
        ("render:cm_enabled", ConfigData::Int(1)),
        ("general:border_size", ConfigData::Int(4)),
        ("decoration:rounding", ConfigData::Int(0)),
        (
            "general:col.active_border",
            ConfigData::Gradient(gradient(0xff808080)),
        ),
        (
            "general:col.inactive_border",
            ConfigData::Gradient(gradient(0xff808080)),
        ),
        ("decoration:shadow:enabled", ConfigData::Bool(false)),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let border = dynamic_pointer_cast::<BorderDecoration, _>(
        &w.presentation().decoration(DecorationType::Border),
    );
    border.update_state();
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let wb = make_hdr(&d);
    let data = border
        .border_data(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("a border to draw");
    for brightness in [1.0f32, 1.5] {
        d.monitor.sdr_brightness.set(brightness);
        // a new frame: the settings cache of the last one is gone
        let renderer = G_RENDERER.pin();
        renderer.clear_cm_settings_cache(&renderer.context);
        let fb = env.target_with(400, 300, DRM_FORMAT_ABGR16161616F, wb.clone());
        env.draw(&fb, element(BorderPassElement::new(data.clone())));
        let px = env.read_f16(&fb);
        let v = (f64::from(brightness) * hdr_value(128.0 / 255.0)) as f32;
        px.expect(97, 175, [v, v, v, 1.0]);
        px.expect(302, 175, [v, v, v, 1.0]);
        px_untouched_f16(&px, &[(200, 175), (94, 175)]);
    }

    // The unmodified copy holds the configured colour, whatever the SDR
    // brightness of the output (the copy is SDR content exactly).
    let mirror = env.mirror_texture(400.0, 300.0);
    let fb = env.target_with_mirror(400, 300, DRM_FORMAT_ABGR16161616F, wb, mirror.clone());
    env.draw(&fb, element(BorderPassElement::new(data)));
    let copy = env.read_texture(&mirror);
    copy.expect(97, 175, [128, 128, 128, 255], 1);
    copy.expect(200, 175, [0, 0, 0, 255], 0);
}

fn shadow_takes_the_sdr_modifications_on_hdr_outputs_only() {
    // The shadow of shadow_has_the_same_light_on_hdr_and_sdr_outputs on a
    // monitor with SDR brightness 1.5 and SDR saturation 0.5, at pixel
    // x = 99 (alpha (7.5 / 8)^3).
    //  - SDR output: the SDR modifications apply only when SDR is shown on
    //    HDR, so the shadow is the same as without them.
    //  - HDR output (saturation reset to 1 to keep the expectation simple):
    //    the brightness scales the shadow's light as it scales SDR windows
    //    and borders: 1.5 * alpha * hdr_value(c). Upstream had no colour
    //    management for shadows in linear work buffers.
    const COLOR: u64 = 0xff4080c0;
    let d = Desktop::new(&options(&[
        ("render:cm_enabled", ConfigData::Int(1)),
        ("general:border_size", ConfigData::Int(0)),
        ("decoration:rounding", ConfigData::Int(0)),
        ("decoration:shadow:range", ConfigData::Int(8)),
        ("decoration:shadow:render_power", ConfigData::Int(3)),
        (
            "decoration:shadow:color",
            ConfigData::Gradient(gradient(COLOR)),
        ),
    ]));
    let _p = Positioner::new();
    let w = laid_out_window(&d);
    let shadow = dynamic_pointer_cast::<DropShadowDecoration, _>(
        &w.presentation().decoration(DecorationType::Shadow),
    );
    shadow.update_state();
    shadow.update_window(w.clone());
    settle_animations();
    let Some(env) = Env::new(&d, 400.0, 300.0) else {
        return;
    };
    let draw = |fb: &Sp<dyn IFramebuffer>| {
        // a new frame: the settings cache of the last one is gone
        let renderer = G_RENDERER.pin();
        renderer.clear_cm_settings_cache(&renderer.context);
        let data = ShadowData {
            deco: shadow.downgrade(),
            a: 1.0,
            presentation: WindowRenderPresentation::default(),
        };
        env.draw(fb, element(ShadowPassElement::new(data)));
    };
    let (x, alpha) = (99u32, (7.5f64 / 8.0).powi(3));
    let c = channels(COLOR);

    // SDR
    d.monitor.sdr_brightness.set(1.5);
    d.monitor.sdr_saturation.set(0.5);
    let fb = env.target(400, 300);
    draw(&fb);
    let sdr = env.read(&fb);
    let byte = |c: f64| (255.0 * srgb_from_linear(alpha * srgb_to_linear(c))).round() as u8;
    sdr.expect(x, 175, [byte(c[0]), byte(c[1]), byte(c[2]), 255], 1);

    // HDR
    d.monitor.sdr_saturation.set(1.0);
    let wb = make_hdr(&d);
    let fb = env.target_with(400, 300, DRM_FORMAT_ABGR16161616F, wb);
    draw(&fb);
    let hdr = env.read_f16(&fb);
    let v = |c: f64| (1.5 * alpha * hdr_value(c)) as f32;
    hdr.expect(x, 175, [v(c[0]), v(c[1]), v(c[2]), 1.0]);
}

fn border_shows_its_configured_colour_on_sdr_outputs() {
    // A border of 4 in 0xff1a1a1a (code 26) on an SDR output, without and
    // with colour management: the ring is 26. The gradient's OkLab stop was
    // made with sRGB's decoding and gradient.glsl encodes with sRGB again;
    // upstream encoded with gamma 2.2: 0.0103^(1 / 2.2) = 0.125, code 32.
    for cm in [0, 1] {
        let d = Desktop::new(&options(&[
            ("render:cm_enabled", ConfigData::Int(cm)),
            ("general:border_size", ConfigData::Int(4)),
            ("decoration:rounding", ConfigData::Int(0)),
            (
                "general:col.active_border",
                ConfigData::Gradient(gradient(0xff1a1a1a)),
            ),
            (
                "general:col.inactive_border",
                ConfigData::Gradient(gradient(0xff1a1a1a)),
            ),
            ("decoration:shadow:enabled", ConfigData::Bool(false)),
        ]));
        let _p = Positioner::new();
        let w = laid_out_window(&d);
        let border = dynamic_pointer_cast::<BorderDecoration, _>(
            &w.presentation().decoration(DecorationType::Border),
        );
        border.update_state();
        settle_animations();
        let Some(env) = Env::new(&d, 400.0, 300.0) else {
            return;
        };
        let fb = env.target(400, 300);
        let data = border
            .border_data(&d.monitor, 1.0, &WindowRenderPresentation::default())
            .expect("a border to draw");
        env.draw(&fb, element(BorderPassElement::new(data)));
        let px = env.read(&fb);
        px.expect(97, 175, [26, 26, 26, 255], 1);
        px.expect(200, 97, [26, 26, 26, 255], 1);
    }
}

fn main() {
    // SAFETY: the first statement of main; no other thread exists yet.
    unsafe { use_lavapipe() };
    // SAFETY: still single-threaded.
    unsafe { hyperwm_vulkan::testing::isolate_caches(&cache_root()) };
    run_cases(&[
        (
            "border_ring_is_drawn_around_the_window",
            &border_ring_is_drawn_around_the_window,
        ),
        (
            "border_fade_draws_the_previous_colour_at_progress_zero",
            &border_fade_draws_the_previous_colour_at_progress_zero,
        ),
        (
            "rounded_border_leaves_the_corners_open",
            &rounded_border_leaves_the_corners_open,
        ),
        (
            "shadow_ramps_outside_the_window_and_is_empty_under_it",
            &shadow_ramps_outside_the_window_and_is_empty_under_it,
        ),
        (
            "glow_ramps_inside_the_window",
            &glow_ramps_inside_the_window,
        ),
        (
            "group_bar_indicators_are_drawn_over_the_window_top",
            &group_bar_indicators_are_drawn_over_the_window_top,
        ),
        (
            "group_bar_titles_are_drawn_as_text_in_their_boxes",
            &group_bar_titles_are_drawn_as_text_in_their_boxes,
        ),
        (
            "shadow_has_the_same_light_on_hdr_and_sdr_outputs",
            &shadow_has_the_same_light_on_hdr_and_sdr_outputs,
        ),
        (
            "glow_is_in_linear_light_on_hdr_outputs",
            &glow_is_in_linear_light_on_hdr_outputs,
        ),
        (
            "border_takes_the_sdr_brightness_on_hdr_outputs",
            &border_takes_the_sdr_brightness_on_hdr_outputs,
        ),
        (
            "shadow_takes_the_sdr_modifications_on_hdr_outputs_only",
            &shadow_takes_the_sdr_modifications_on_hdr_outputs_only,
        ),
        (
            "border_shows_its_configured_colour_on_sdr_outputs",
            &border_shows_its_configured_colour_on_sdr_outputs,
        ),
    ]);
}
