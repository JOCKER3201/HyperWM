// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit blur): the blur providers on
// Mesa's lavapipe, read back and compared with values computed here from the
// shaders' formulas (shaders/glsl: blurprepare, blur1, blur2, blurFinish, the
// effect finishes, waterstep, fluidjarinit) and from the providers' own
// arithmetic.
//
// - Dual Kawase: a uniform colour stays itself; a black and white split blurs
//   symmetrically and monotonically; contrast and brightness follow the
//   prepare (gain, max(1, b)) and finish (min(1, b)) passes; pixels outside
//   the working damage stay as the cleared work buffer left them.
// - Every variant (decoration:blur:variant) renders, and with neutral
//   parameters keeps a uniform colour; the haze's sheen and the ripple's
//   impulses follow their formulas; the water step and the fluid jar's
//   initial particles have the values the simulation passes compute.
// - The dual Kawase passes keep a linear ramp linear and the rows in place
//   (the premise of the models' backdrops, blur_support/shader_models.rs).
// - The glass family with refraction and roughness (frost, heat shimmer,
//   prism, drops still and moving, aurora with its curtain colours), acrylic
//   with a shape, the water's refraction in the finish and the fluid jar's
//   first step after its initialisation match the shader models pixel by
//   pixel: a uniform colour shows the relief (roughness, highlights, tint),
//   a grey ramp along x shows where each pixel samples (refraction,
//   dispersion, aberration, clarity).
// - The renderer creates the configured provider; the damage expansion
//   follows the material.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe the cases
// print `skipped:` and pass. Frames are off-screen (FULL_FAKE) frames into
// framebuffers, ended without the render pass's walk, as render_core.rs ends
// them. Nothing is written to disk.

#[path = "blur_support/mod.rs"]
mod blur_support;
#[path = "desktop_state_support/mod.rs"]
mod desktop_state_support;
#[path = "blur_support/shader_models.rs"]
mod shader_models;

use std::sync::OnceLock;
use std::time::Duration;

use blur_support::Options;
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::cm::color_management::{
    ImageDescription, ImageDescriptionData, TransferFunction, get_default_image_description,
};
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::render::blur::provider::BlurShape;
use hyperwm_compositor::render::blur::provider::{BlurContext, BlurType, IBlurProvider};
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
use hyperwm_compositor::render::pass::rect_pass_element::RectData;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::shader_loader::FragShader;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::vk::blur::aurora::AuroraBlurMaterial;
use hyperwm_compositor::render::vk::blur::blur_animation_clock::BlurAnimationClock;
use hyperwm_compositor::render::vk::blur::drops::DropsBlurMaterial;
use hyperwm_compositor::render::vk::blur::factory::create_blur_provider;
use hyperwm_compositor::render::vk::blur::fluid_jar::FluidJarBlurMaterial;
use hyperwm_compositor::render::vk::blur::heat_shimmer::HeatShimmerBlurMaterial;
use hyperwm_compositor::render::vk::blur::kawase::DualKawaseBlurProvider;
use hyperwm_compositor::render::vk::blur::material::{
    BlurMaterialContext, FinishParams, FinishUniforms, IVkBlurMaterial,
};
use hyperwm_compositor::render::vk::blur::ripple::RippleBlurMaterial;
use hyperwm_compositor::render::vk::blur::water::WaterBlurMaterial;
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_drm::fourcc::{DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, dynamic_pointer_cast, make_shared, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use hyperwm_wayland_server::Display;
use shader_models::{
    AcrylicModel, AuroraModel, BOTH, Backdrop, Derivatives, FluidParticle, HASH_ERROR, V2, f16_ulp,
    from_linear, guarded, reset_guard, set_hash_offset, to_linear, v2,
};

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// The lavapipe context (one device for the whole target).
fn context() -> Option<Context> {
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    CONTEXT
        .get_or_init(|| {
            Some(
                Context::new(&ContextOptions {
                    application_name: "hyperwm-compositor blur_pixels".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

/// The options of the dual Kawase cases: the shader formulas' neutral values
/// (contrast 1, brightness 1, no noise, no vibrancy), size 8, one pass, and
/// colour management off so the draws take the plain variants.
fn neutral_options() -> Vec<(&'static str, ConfigData)> {
    vec![
        ("render:cm_enabled", ConfigData::Int(0)),
        ("decoration:blur:enabled", ConfigData::Bool(true)),
        ("decoration:blur:size", ConfigData::Int(8)),
        ("decoration:blur:passes", ConfigData::Int(1)),
        ("decoration:blur:contrast", ConfigData::Float(1.0)),
        ("decoration:blur:brightness", ConfigData::Float(1.0)),
        ("decoration:blur:noise", ConfigData::Float(0.0)),
        ("decoration:blur:vibrancy", ConfigData::Float(0.0)),
        ("decoration:blur:vibrancy_darkness", ConfigData::Float(0.0)),
        ("decoration:blur:new_optimizations", ConfigData::Bool(false)),
        ("decoration:blur:glass:refraction", ConfigData::Float(0.0)),
        ("decoration:blur:glass:roughness", ConfigData::Float(0.0)),
        ("decoration:blur:aurora:intensity", ConfigData::Float(0.0)),
        ("decoration:blur:haze:intensity", ConfigData::Float(0.0)),
    ]
}

/// The renderer on lavapipe as the compositor creates it at startup, with a
/// configuration-only compositor and the event loop manager.
struct Env {
    ctx: Context,
    display: Display,
    _options: Options,
}

impl Env {
    fn new(overrides: &[(&'static str, ConfigData)]) -> Option<Env> {
        let ctx = context()?;
        let mut all = neutral_options();
        all.extend(overrides.iter().cloned());
        let options = Options::new(&all);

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

        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        G_RENDERER.pin().assets_initialised.set(true);
        Some(Env {
            ctx,
            display,
            _options: options,
        })
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy_clients();
        let _ = &self.ctx;
    }
}

/// A monitor without an output of `w` x `h` at `pos`, scale 1, with the
/// default image description and ARGB8888 work buffers.
fn monitor(name: &str, pos: Vector2D, w: f64, h: f64) -> MonitorSp {
    let m: MonitorSp = make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_owned());
    m.position.set(pos);
    m.size.set(Vector2D::new(w, h));
    m.pixel_size.set(Vector2D::new(w, h));
    m.transformed_size.set(Vector2D::new(w, h));
    m.scale.set(1.0);
    m.drm_format.set(DRM_FORMAT_ARGB8888);
    m.image_description.set(get_default_image_description());
    m.damage.set_size(&Vector2D::new(w, h));
    m
}

/// A framebuffer of `w` x `h` ARGB8888.
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(VkFramebuffer::create("blur test"), dyn IFramebuffer);
    assert!(fb.alloc(w, h, DRM_FORMAT_ARGB8888));
    fb.set_image_description(get_default_image_description());
    fb
}

/// Reads a texture back in `fourcc` (`bpp` bytes per pixel).
fn read_texture(tex: &Sp<dyn ITexture>, fourcc: u32, bpp: u32) -> (Vec<u8>, u32, u32) {
    let size = tex.texture_base().size.get();
    let (w, h) = (size.x as u32, size.y as u32);
    let mut out = vec![0u8; (w * h * bpp) as usize];
    assert!(G_VULKAN.pin().read_texture_pixels(
        tex,
        0,
        0,
        w,
        h,
        fourcc,
        (w * bpp) as usize,
        &mut out
    ));
    (out, w, h)
}

/// Reads an ARGB8888 framebuffer back as B8G8R8A8 bytes.
fn read_framebuffer(fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
    read_texture(&fb.get_texture(), DRM_FORMAT_ARGB8888, 4).0
}

/// The four bytes (B, G, R, A) of pixel (`x`, `y`).
fn px(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

/// UNORM: c * 255 rounded to the nearest integer, ties to even (Vulkan's
/// float to UNORM conversion rounds to nearest; lavapipe breaks ties to even,
/// in single precision).
fn unorm(c: f32) -> u8 {
    (c.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8
}

/// The value an 8-bit UNORM channel holds for `c`.
fn quantize(c: f32) -> f32 {
    unorm(c) as f32 / 255.0
}

/// The B8G8R8A8 bytes of an RGBA colour.
fn bgra(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    [unorm(b), unorm(g), unorm(r), unorm(a)]
}

/// Whether two pixels differ by at most `tolerance` per channel.
fn close(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
    a.iter()
        .zip(b.iter())
        .all(|(x, y)| x.abs_diff(*y) <= tolerance)
}

/// Asserts every pixel of a `w` x `h` image is `expected` within `tolerance`.
fn assert_uniform(data: &[u8], w: u32, h: u32, expected: [u8; 4], tolerance: u8, what: &str) {
    for y in 0..h {
        for x in 0..w {
            let p = px(data, w, x, y);
            assert!(
                close(p, expected, tolerance),
                "{what}: pixel ({x}, {y}) is {p:?}, expected {expected:?}"
            );
        }
    }
}

/// VkRenderer::end_render without the render pass's walk (see the header).
fn end_frame(r: &Renderer) {
    let vkimpl = G_VULKAN.pin();
    vkimpl.end(&r.context);
    r.finish_render();
    vkimpl.finish();
}

/// Draws `draw` into `fb` in a FULL_FAKE frame of `m`.
fn fill(m: &MonitorSp, fb: &Sp<dyn IFramebuffer>, draw: impl FnOnce(&Renderer, &Region)) {
    let ts = m.transformed_size.get();
    let full = Region::from_rect(0.0, 0.0, ts.x, ts.y);
    let r = G_RENDERER.pin();
    let mut damage = full.clone();
    assert!(r.begin_full_fake_render(m, &mut damage, fb.clone()));
    draw(&r, &full);
    end_frame(&r);
}

/// A framebuffer of the monitor's size filled with `color`.
fn uniform_source(m: &MonitorSp, color: ColorRgba) -> Sp<dyn IFramebuffer> {
    let ts = m.transformed_size.get();
    let fb = framebuffer(ts.x as i32, ts.y as i32);
    fill(m, &fb, |r, full| {
        r.draw_clear(&r.context, &ClearData { color }, full)
    });
    fb
}

/// Blurs `source` with `provider` in a FULL_FAKE frame of `m` and returns the
/// result's pixels.
fn blur_once(
    m: &MonitorSp,
    source: &Sp<dyn IFramebuffer>,
    provider: &dyn IBlurProvider,
    damage: &Region,
    context: &BlurContext,
) -> Vec<u8> {
    let ts = m.transformed_size.get();
    let target = framebuffer(ts.x as i32, ts.y as i32);
    let r = G_RENDERER.pin();
    let mut fake = Region::from_rect(0.0, 0.0, ts.x, ts.y);
    assert!(r.begin_full_fake_render(m, &mut fake, target));
    let out = provider.blur(&r.context, source.clone(), 1.0, damage, context);
    assert!(out.valid(), "the provider returns a framebuffer");
    assert_eq!(
        out.framebuffer_base().size.get(),
        ts,
        "the result has the monitor's size"
    );
    let data = read_framebuffer(&out);
    end_frame(&r);
    data
}

fn full_damage(m: &MonitorSp) -> Region {
    let ts = m.transformed_size.get();
    Region::from_rect(0.0, 0.0, ts.x, ts.y)
}

/// `gain(x, k)` of cm/gain.glsl, per channel.
fn gain(x: f32, k: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let t = if x >= 0.5 { 1.0 } else { 0.0 };
    let y = x + (1.0 - x - x) * t;
    let a = 0.5 * (2.0 * y).powf(k);
    a + (1.0 - a - a) * t
}

/// A half float's value.
fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = ((h >> 10) & 0x1f) as i32;
    let mantissa = (h & 0x3ff) as f32;
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        31 => {
            if mantissa == 0.0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}

// ---------------------------------------------------------------------------
// Dual Kawase
// ---------------------------------------------------------------------------

fn kawase_preserves_a_uniform_colour() {
    let Some(_env) = Env::new(&[]) else { return };
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 32.0);
    let provider = DualKawaseBlurProvider::new();
    let source = uniform_source(&m, ColorRgba::new(0.2, 0.4, 0.6, 1.0));
    // Every pass averages equal texels (clamped at the edges), so each output
    // texel is the source's value.
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );
    assert_uniform(&data, 64, 32, bgra(0.2, 0.4, 0.6, 1.0), 1, "uniform blur");
}

fn kawase_split_is_symmetric_and_monotonic() {
    let Some(_env) = Env::new(&[]) else { return };
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 32.0);
    let provider = DualKawaseBlurProvider::new();
    let source = framebuffer(64, 32);
    fill(&m, &source, |r, full| {
        r.draw_clear(
            &r.context,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 1.0),
            },
            full,
        );
        r.draw_rect(
            &r.context,
            &RectData {
                box_: CBox::new(32.0, 0.0, 32.0, 32.0),
                color: ColorRgba::new(1.0, 1.0, 1.0, 1.0),
                ..Default::default()
            },
            full,
        );
    });
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );

    // Both kernels (blur1's five taps, blur2's eight) are symmetric about the
    // texel, and the image is symmetric about x = 32 with black and white
    // swapped: v(x) + v(63 - x) = 255. It is constant along y, so every row
    // is the same, and a blur of a step rises monotonically.
    let row: Vec<u8> = (0..64).map(|x| px(&data, 64, x, 16)[1]).collect();
    for y in 0..32 {
        for x in 0..64 {
            let p = px(&data, 64, x, y);
            assert!(
                p[1].abs_diff(row[x as usize]) <= 1,
                "row {y} differs at x {x}: {} vs {}",
                p[1],
                row[x as usize]
            );
            assert_eq!(p[3], 255, "opaque at ({x}, {y})");
            assert!(
                p[0].abs_diff(p[1]) <= 1 && p[2].abs_diff(p[1]) <= 1,
                "grey at ({x}, {y}): {p:?}"
            );
        }
    }
    assert!(row[0] <= 2, "black far from the edge: {}", row[0]);
    assert!(row[63] >= 253, "white far from the edge: {}", row[63]);
    for x in 0..63 {
        assert!(
            row[x + 1] as i32 + 1 >= row[x] as i32,
            "monotonic at {x}: {} then {}",
            row[x],
            row[x + 1]
        );
    }
    for x in 0..32 {
        let sum = row[x] as i32 + row[63 - x] as i32;
        assert!(
            (sum - 255).abs() <= 3,
            "symmetric at {x}: {} + {} = {sum}",
            row[x],
            row[63 - x]
        );
    }
    assert!(
        row[31] > 30 && row[31] < 128,
        "the edge is blurred: {}",
        row[31]
    );
    assert!(
        row[32] > 127 && row[32] < 225,
        "the edge is blurred: {}",
        row[32]
    );
}

fn kawase_contrast_and_brightness_follow_the_prepare_and_finish_formulas() {
    // Contrast 2, brightness 0.5: prepare = gain(c, 2) * max(1, 0.5), stored in
    // 8 bits; finish = that * min(1, 0.5).
    {
        let Some(_env) = Env::new(&[
            ("decoration:blur:contrast", ConfigData::Float(2.0)),
            ("decoration:blur:brightness", ConfigData::Float(0.5)),
        ]) else {
            return;
        };
        let m = monitor("BLUR-1", Vector2D::default(), 32.0, 16.0);
        let provider = DualKawaseBlurProvider::new();
        let c = [0.25f32, 0.5, 0.75];
        let source = uniform_source(&m, ColorRgba::new(c[0], c[1], c[2], 1.0));
        let data = blur_once(
            &m,
            &source,
            &provider,
            &full_damage(&m),
            &BlurContext::default(),
        );
        let e = c.map(|v| quantize(gain(quantize(v), 2.0)) * 0.5);
        assert_uniform(
            &data,
            32,
            16,
            bgra(e[0], e[1], e[2], 1.0),
            1,
            "contrast 2, brightness 0.5",
        );
    }
    // Contrast 1 (the gain is skipped), brightness 1.5: prepare = c * 1.5,
    // finish = that * 1.
    {
        let Some(_env) = Env::new(&[("decoration:blur:brightness", ConfigData::Float(1.5))]) else {
            return;
        };
        let m = monitor("BLUR-1", Vector2D::default(), 32.0, 16.0);
        let provider = DualKawaseBlurProvider::new();
        let c = [0.2f32, 0.3, 0.4];
        let source = uniform_source(&m, ColorRgba::new(c[0], c[1], c[2], 1.0));
        let data = blur_once(
            &m,
            &source,
            &provider,
            &full_damage(&m),
            &BlurContext::default(),
        );
        let e = c.map(|v| quantize(quantize(v) * 1.5));
        assert_uniform(
            &data,
            32,
            16,
            bgra(e[0], e[1], e[2], 1.0),
            1,
            "brightness 1.5",
        );
    }
}

fn kawase_leaves_pixels_outside_the_working_damage_clear() {
    let Some(_env) = Env::new(&[]) else { return };
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 32.0);
    let provider = DualKawaseBlurProvider::new();
    let source = uniform_source(&m, ColorRgba::new(0.2, 0.4, 0.6, 1.0));
    // Damage x < 16. With one pass the result is the first work buffer, which
    // starts cleared to transparent: blur1 writes the damage expanded by
    // dualKawaseDamageRadius(8, 1) = 16 and halved (x < 16), the finish
    // writes the damage itself (x < 16); x >= 16 is never written.
    let damage = Region::from_rect(0.0, 0.0, 16.0, 32.0);
    let data = blur_once(&m, &source, &provider, &damage, &BlurContext::default());
    for y in 0..32 {
        for x in 0..64 {
            let p = px(&data, 64, x, y);
            if x < 16 {
                assert!(
                    close(p, bgra(0.2, 0.4, 0.6, 1.0), 1),
                    "damaged pixel ({x}, {y}) is {p:?}"
                );
            } else {
                assert_eq!(p, [0, 0, 0, 0], "undamaged pixel ({x}, {y})");
            }
        }
    }
}

fn kawase_colour_managed_passes_keep_a_uniform_colour_uniform() {
    let Some(_env) = Env::new(&[("render:cm_enabled", ConfigData::Int(1))]) else {
        return;
    };
    // A PQ monitor whose work buffers stay 8-bit: the work buffer's image
    // description is the monitor's, which needs colour management against
    // the default description, so the prepare and the finish take their _cm
    // variants (blurIntermediateCMSettings both ways). Every texel goes
    // through the same conversion, so a uniform colour stays uniform and
    // opaque.
    let m = monitor("BLUR-1", Vector2D::default(), 32.0, 16.0);
    m.image_description
        .set(ImageDescription::from_data(&ImageDescriptionData {
            transfer_function: TransferFunction::St2084Pq,
            ..Default::default()
        }));
    assert!(
        G_VULKAN.pin().cm_supported(),
        "render:cm_enabled turns the backend's colour management on"
    );
    let provider = DualKawaseBlurProvider::new();
    let source = uniform_source(&m, ColorRgba::new(0.4, 0.5, 0.6, 1.0));
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );
    let first = px(&data, 32, 0, 0);
    assert_eq!(first[3], 255, "opaque");
    assert!(first[..3].iter().any(|c| *c > 0), "not black: {first:?}");
    assert_uniform(&data, 32, 16, first, 1, "colour-managed blur");

    // The effect finishes' _cm variants convert with effectSourceTF and
    // effectTargetTF, set to the plain finish's pair (docs/PICTURE.md section
    // 9); with neutral parameters each must give what blurfinish_cm gave.
    for type_ in ALL_TYPES {
        let provider = create_blur_provider(type_);
        let data = blur_once(
            &m,
            &source,
            &*provider,
            &full_damage(&m),
            &BlurContext::default(),
        );
        assert_uniform(
            &data,
            32,
            16,
            first,
            2,
            &format!("colour-managed {type_:?}"),
        );
    }
}

// ---------------------------------------------------------------------------
// The variants
// ---------------------------------------------------------------------------

const ALL_TYPES: [BlurType; 11] = [
    BlurType::DualKawase,
    BlurType::Frost,
    BlurType::Ripple,
    BlurType::Drops,
    BlurType::Water,
    BlurType::FluidJar,
    BlurType::Prism,
    BlurType::HeatShimmer,
    BlurType::Acrylic,
    BlurType::Aurora,
    BlurType::Haze,
];

fn every_variant_renders_and_neutral_finishes_keep_a_uniform_colour() {
    let Some(_env) = Env::new(&[]) else { return };
    let m = monitor("BLUR-1", Vector2D::default(), 48.0, 24.0);
    let source = uniform_source(&m, ColorRgba::new(0.3, 0.5, 0.7, 1.0));
    // Neutral parameters (no refraction, roughness, aurora or haze intensity;
    // no ripple impulse, water wave, fluid state or acrylic shape) make every
    // finish sample its texel and apply blurFinish with noise 0 and
    // brightness 1; drops and prism mix in the prepared input, the same
    // colour; aurora goes through its transfer function and back.
    for type_ in ALL_TYPES {
        let provider = create_blur_provider(type_);
        assert_eq!(provider.type_(), type_);
        let data = blur_once(
            &m,
            &source,
            &*provider,
            &full_damage(&m),
            &BlurContext::default(),
        );
        assert_uniform(
            &data,
            48,
            24,
            bgra(0.3, 0.5, 0.7, 1.0),
            2,
            &format!("{type_:?}"),
        );
    }
}

fn haze_sheen_matches_the_finish_formula() {
    let Some(_env) = Env::new(&[
        ("decoration:blur:haze:intensity", ConfigData::Float(1.0)),
        ("decoration:blur:haze:iridescence", ConfigData::Float(0.0)),
    ]) else {
        return;
    };
    let tf = get_default_image_description()
        .pin()
        .value()
        .transfer_function;
    assert!(
        matches!(tf, TransferFunction::Gamma22 | TransferFunction::Srgb),
        "the default transfer function is {tf:?}"
    );
    // 33 rows: row 16's texture coordinate is v = 0.5 exactly, so the phase
    // dot(uv - 0.5, (1.28, -0.72)) is 1.28 * (u - 0.5) whichever way v runs.
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 33.0);
    let provider = create_blur_provider(BlurType::Haze);
    let c = [0.4f32, 0.5, 0.6];
    let source = uniform_source(&m, ColorRgba::new(c[0], c[1], c[2], 1.0));
    let data = blur_once(
        &m,
        &source,
        &*provider,
        &full_damage(&m),
        &BlurContext::default(),
    );
    // apply_haze with intensity 1 and no iridescence: the film colour is the
    // linear colour times sheen = 1 + (1 - |phase|) * 0.08.
    for x in 0..64 {
        let u = (x as f32 + 0.5) / 64.0;
        let phase = (1.28 * (u - 0.5)).clamp(-1.0, 1.0);
        let sheen = 1.0 + (1.0 - phase.abs()) * 0.08;
        let e = c.map(|v| from_linear(to_linear(quantize(v), tf) * sheen, tf));
        let p = px(&data, 64, x, 16);
        assert!(
            close(p, bgra(e[0], e[1], e[2], 1.0), 2),
            "pixel ({x}, 16) is {p:?}, expected {:?}",
            bgra(e[0], e[1], e[2], 1.0)
        );
    }
}

fn ripple_impulse_reaches_the_finish_uniforms() {
    let Some(_env) = Env::new(&[
        ("decoration:blur:ripple:strength", ConfigData::Float(6.0)),
        ("decoration:blur:ripple:radius", ConfigData::Float(180.0)),
        ("decoration:blur:ripple:width", ConfigData::Float(24.0)),
        ("decoration:blur:ripple:duration", ConfigData::Float(1.2)),
    ]) else {
        return;
    };
    let m = monitor("BLUR-1", Vector2D::new(100.0, 50.0), 64.0, 32.0);
    m.scale.set(2.0);
    let material = make_unique(RippleBlurMaterial::new());
    let weak = material.downgrade();
    let provider = DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
    let source = uniform_source(&m, ColorRgba::new(0.3, 0.5, 0.7, 1.0));

    m.blur_fb_dirty.set(false);
    weak.pin().add_impulse_at(Vector2D::new(110.0, 70.0), &m);
    assert!(
        m.blur_fb_dirty.get(),
        "the impulse dirties the blur framebuffer"
    );

    let r = G_RENDERER.pin();
    let target = framebuffer(64, 32);
    let mut fake = full_damage(&m);
    assert!(r.begin_full_fake_render(&m, &mut fake, target));
    assert!(
        weak.pin().is_animated(&r.context),
        "a fresh impulse animates"
    );
    let blur_context = BlurContext::default();
    let damage = full_damage(&m);
    let context = BlurMaterialContext {
        blur_context: &blur_context,
        output_damage: &damage,
        strength: 1.0,
    };
    let mut shader = FinishUniforms::new(FragShader::RippleFinish);
    weak.pin().bind_finish(&r.context, &mut shader, &context);
    let FinishParams::Ripple(p) = &shader.params else {
        panic!("the ripple finish's block");
    };
    // (global - monitor position) * scale = ((110 - 100) * 2, (70 - 50) * 2).
    assert_eq!(p.ripple_count, 1);
    assert_eq!(p.ripple_impulses[0][0], 20.0);
    assert_eq!(p.ripple_impulses[0][1], 40.0);
    assert!(
        p.ripple_impulses[0][2] >= 0.0 && p.ripple_impulses[0][2] < 1.2,
        "age {}",
        p.ripple_impulses[0][2]
    );
    assert_eq!(p.ripple_impulses[0][3], 0.0);
    // (duration, max(radius, 1), max(width, 1), clamp(strength, 0, 32) * strength).
    assert_eq!(p.ripple_params, [1.2, 180.0, 24.0, 6.0]);
    abort(&r);
    drop(r);

    // A wave displaces the texture coordinates; a uniform colour stays itself.
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );
    assert_uniform(&data, 64, 32, bgra(0.3, 0.5, 0.7, 1.0), 2, "ripple");
}

/// Ends a FULL_FAKE frame that drew nothing.
fn abort(r: &Renderer) {
    end_frame(r);
}

fn water_step_matches_the_simulation_formula() {
    let Some(_env) = Env::new(&[
        ("decoration:blur:water:strength", ConfigData::Float(32.0)),
        ("decoration:blur:water:radius", ConfigData::Float(20.0)),
    ]) else {
        return;
    };
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 32.0);
    let material = make_unique(WaterBlurMaterial::new());
    let weak = material.downgrade();
    let provider = DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
    let source = uniform_source(&m, ColorRgba::new(0.3, 0.5, 0.7, 1.0));

    weak.pin().add_impulse_at(Vector2D::new(32.0, 16.0), &m);
    // A new frame (the render.pre signal) lets the simulation step.
    bus().events.render.pre.emit(m.clone());
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );
    assert_uniform(&data, 64, 32, bgra(0.3, 0.5, 0.7, 1.0), 2, "water");

    // The simulation is ceil(extent * 0.25) clamped to [32, 512]: 32 x 32.
    assert_eq!(
        weak.pin().monitor_simulation_size(&m),
        Vector2D::new(32.0, 32.0)
    );
    let state = weak.pin().monitor_state_texture(&m);
    assert!(state.valid(), "the monitor has a simulation");
    let (pixels, w, h) = read_texture(&state, DRM_FORMAT_ARGB8888, 4);
    assert_eq!((w, h), (32, 32));
    // After the reset (height and velocity 0, encoded 0.5) one waterstep:
    // the flat field stays flat, and the impulse at (0.5, 0.5) of radius
    // 20 / min(64, 32) and amplitude clamp(32 / 32, 0, 1) * 0.5 adds
    // exp(-|uv - 0.5|^2 / r^2) * 0.5 to the height; the texel stores
    // (height * 0.5 + 0.5, velocity * 0.5 + 0.5, 0, 1). The impulse is
    // symmetric, so the texture's row order does not matter.
    let radius = 20.0f32 / 32.0;
    let amplitude = 0.5f32;
    for (x, y) in [
        (16u32, 16u32),
        (15, 15),
        (0, 0),
        (31, 0),
        (0, 31),
        (8, 20),
        (24, 5),
    ] {
        let u = (x as f32 + 0.5) / 32.0 - 0.5;
        let v = (y as f32 + 0.5) / 32.0 - 0.5;
        let height = (-(u * u + v * v) / (radius * radius)).exp() * amplitude;
        let expected = [0u8, 128, unorm(height * 0.5 + 0.5), 255];
        let p = px(&pixels, 32, x, y);
        assert!(
            close(p, expected, 1),
            "state texel ({x}, {y}) is {p:?}, expected {expected:?}"
        );
    }

    // The wave keeps the material animated until it fades.
    let r = G_RENDERER.pin();
    let target = framebuffer(64, 32);
    let mut fake = full_damage(&m);
    assert!(r.begin_full_fake_render(&m, &mut fake, target));
    assert!(provider.is_animated(&r.context));
    abort(&r);
}

fn fluid_jar_initialises_its_particles() {
    let Some(_env) = Env::new(&[
        ("decoration:blur:fluid_jar:speed", ConfigData::Float(0.0)),
        (
            "decoration:blur:fluid_jar:fill_amount",
            ConfigData::Float(0.4),
        ),
        (
            "decoration:blur:fluid_jar:precision",
            ConfigData::Float(1.0),
        ),
    ]) else {
        return;
    };
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 48.0);
    let material = make_unique(FluidJarBlurMaterial::new());
    let weak = material.downgrade();
    if !weak.pin().supported() {
        skip("R16G16B16A16 render targets");
        return;
    }
    let provider = DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
    let source = uniform_source(&m, ColorRgba::new(0.3, 0.5, 0.7, 1.0));

    let window = desktop_state_support::test_window("fluid", "jar", None);
    window
        .geometric
        .position_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(0.0, 0.0));
    window
        .geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(64.0, 48.0));
    let context = BlurContext {
        pattern_box: Some(CBox::new(0.0, 0.0, 64.0, 48.0)),
        owner: window.downgrade(),
        ..Default::default()
    };
    let data = blur_once(&m, &source, &provider, &full_damage(&m), &context);

    // fluidJarSimulationSize(64 x 48) = floor(64 * 0.25) x floor(48 * 0.25) =
    // 16 x 12; the grid is floor(16 * 0.5 / 4) x floor(12 * 0.5 / 2) = 2 x 3,
    // so 6 particles fit and floor(6 * 0.4) = 2 are made.
    let (particles, simulation_size, count) = weak
        .pin()
        .window_particles(&window.downgrade())
        .expect("the window has a simulation");
    assert_eq!(simulation_size, Vector2D::new(16.0, 12.0));
    assert_eq!(count, 2);
    let (pixels, w, h) = read_texture(&particles, DRM_FORMAT_ABGR16161616F, 8);
    // Four texels per particle in a row of the grid: 8 x 3.
    assert_eq!((w, h), (8, 3));
    let texel = |x: u32, y: u32| -> [f32; 4] {
        let i = ((y * w + x) * 8) as usize;
        [0, 1, 2, 3].map(|c| {
            f16_to_f32(u16::from_le_bytes([
                pixels[i + 2 * c],
                pixels[i + 2 * c + 1],
            ]))
        })
    };
    // fluidjarinit: particle id = cell.x + cell.y * 2 at the cell's centre,
    // (cell + 0.5) * (16 / 2, 12 / 3), at rest; field 1 is (pressure 0,
    // density 5, smooth scale 1, divergence 0); field 3 is 0; a cell past
    // the particle count is -1.
    assert_eq!(
        texel(0, 0),
        [4.0, 2.0, 0.0, 0.0],
        "particle 0's position and velocity"
    );
    assert_eq!(
        texel(1, 0),
        [0.0, 5.0, 1.0, 0.0],
        "particle 0's pressure, density, scale, divergence"
    );
    assert_eq!(texel(3, 0), [0.0, 0.0, 0.0, 0.0], "the unused field");
    assert_eq!(
        texel(4, 0),
        [12.0, 2.0, 0.0, 0.0],
        "particle 1's position and velocity"
    );
    assert_eq!(
        texel(5, 0),
        [0.0, 5.0, 1.0, 0.0],
        "particle 1's second field"
    );
    for x in 0..8 {
        assert_eq!(texel(x, 1), [-1.0; 4], "no particle in row 1, texel {x}");
        assert_eq!(texel(x, 2), [-1.0; 4], "no particle in row 2, texel {x}");
    }
    let data_field = texel(2, 0);
    assert!(
        data_field.iter().all(|v| (0.0..=1.0).contains(v)),
        "particle data in [0, 1]: {data_field:?}"
    );

    // The visual history exists at the simulation's size; the finish drew.
    let visual = weak.pin().window_visual(&window.downgrade());
    assert!(visual.valid());
    assert_eq!(visual.texture_base().size.get(), Vector2D::new(16.0, 12.0));
    let p = px(&data, 64, 0, 0);
    assert_eq!(p[3], 255, "the finish wrote opaque pixels");
    drop(window);
}

fn expand_damage_follows_the_material() {
    let Some(_env) = Env::new(&[("decoration:blur:glass:refraction", ConfigData::Float(3.0))])
    else {
        return;
    };
    // dualKawaseDamageRadius(8, 1) = 16; glass adds ceil(refraction) = 3.
    let kawase = create_blur_provider(BlurType::DualKawase);
    let mut damage = Region::from_rect(100.0, 100.0, 10.0, 10.0);
    kawase.expand_damage(&mut damage, 1.0);
    assert_eq!(damage.get_extents(), CBox::new(84.0, 84.0, 42.0, 42.0));

    let frost = create_blur_provider(BlurType::Frost);
    let mut damage = Region::from_rect(100.0, 100.0, 10.0, 10.0);
    frost.expand_damage(&mut damage, 1.0);
    assert_eq!(damage.get_extents(), CBox::new(81.0, 81.0, 48.0, 48.0));

    let mut damage = Region::from_rect(100.0, 100.0, 10.0, 10.0);
    frost.expand_damage(&mut damage, 0.5);
    // A half multiplier expands by 9.5; the region rounds that box as it
    // rounds any box added to it.
    assert_eq!(
        damage.get_extents(),
        Region::from_box(&CBox::new(90.5, 90.5, 29.0, 29.0)).get_extents()
    );
}

fn renderer_creates_the_configured_provider() {
    let Some(_env) = Env::new(&[("decoration:blur:variant", ConfigData::Int(4))]) else {
        return;
    };
    let current = || -> BlurType {
        let renderer = G_RENDERER.pin();
        let backend = renderer.backend.downgrade();
        let vk = dynamic_pointer_cast::<VkRenderer, _>(&backend);
        let vk = vk.pin();
        let blur = vk.blur.borrow();
        assert!(blur.valid(), "the renderer holds a provider");
        blur.type_()
    };
    assert_eq!(current(), BlurType::Water);
    blur_support::set_option("decoration:blur:variant", ConfigData::Int(8));
    G_RENDERER.pin().refresh_blur_provider();
    assert_eq!(current(), BlurType::Acrylic);
    assert!(G_RENDERER.pin().blur_provider_requires_live_blur());
    blur_support::set_option("decoration:blur:variant", ConfigData::Int(0));
    G_RENDERER.pin().refresh_blur_provider();
    assert_eq!(current(), BlurType::DualKawase);
    assert!(!G_RENDERER.pin().blur_provider_requires_live_blur());
}

// ---------------------------------------------------------------------------
// The shader models' backdrops and comparison
// ---------------------------------------------------------------------------

/// The colour of the uniform backdrops.
const UNIFORM: [f32; 3] = [0.3, 0.5, 0.7];

/// A framebuffer of the monitor's size (at most 256 columns) whose column i
/// holds grey i / 255.
fn ramp_source(m: &MonitorSp) -> Sp<dyn IFramebuffer> {
    let ts = m.transformed_size.get();
    assert!(ts.x <= 256.0, "a ramp of i / 255 has at most 256 columns");
    let fb = framebuffer(ts.x as i32, ts.y as i32);
    fill(m, &fb, |r, full| {
        for i in 0..ts.x as i32 {
            let v = i as f32 / 255.0;
            r.draw_rect(
                &r.context,
                &RectData {
                    box_: CBox::new(i as f64, 0.0, 1.0, ts.y),
                    color: ColorRgba::new(v, v, v, 1.0),
                    ..Default::default()
                },
                full,
            );
        }
    });
    fb
}

/// What a case blurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// `UNIFORM` on 128 x 48: every pixel is compared.
    Uniform,
    /// The grey ramp on 256 x 32: the columns 40 to 215 are compared, where
    /// the dual Kawase passes (16 px of reach) and a displacement of up to 20
    /// px keep every sample on the linear part.
    Ramp,
}

/// The monitor, the source framebuffer, its backdrop for the models and the
/// columns compared.
fn setup(
    source: Source,
) -> (
    MonitorSp,
    Sp<dyn IFramebuffer>,
    Backdrop,
    std::ops::Range<u32>,
) {
    match source {
        Source::Uniform => {
            let m = monitor("BLUR-1", Vector2D::default(), 128.0, 48.0);
            let fb = uniform_source(&m, ColorRgba::new(UNIFORM[0], UNIFORM[1], UNIFORM[2], 1.0));
            (m, fb, Backdrop::Uniform(UNIFORM.map(quantize)), 0..128)
        }
        Source::Ramp => {
            let m = monitor("BLUR-1", Vector2D::default(), 256.0, 32.0);
            let fb = ramp_source(&m);
            (m, fb, Backdrop::RampX, 40..216)
        }
    }
}

/// How many pixels a comparison checked and how many of those the effect
/// moved more than 3 steps away from the backdrop under them.
struct Comparison {
    total: usize,
    compared: usize,
    changed: usize,
}

/// Compares the pixels of `columns` (every row) of a `w` x `h` image with
/// the model, evaluated with fine and with coarse derivatives per axis; a
/// pixel passes when it lies within `tolerance` of any evaluation, and is
/// skipped when one came near a discontinuity or the hashes' rounding moves
/// it (shader_models.rs, header).
#[allow(clippy::too_many_arguments)]
fn compare_with_model(
    data: &[u8],
    w: u32,
    h: u32,
    columns: std::ops::Range<u32>,
    tolerance: u8,
    what: &str,
    backdrop: &Backdrop,
    model: impl Fn(u32, u32, Derivatives) -> [f32; 3],
) -> Comparison {
    let mut result = Comparison {
        total: 0,
        compared: 0,
        changed: 0,
    };
    for y in 0..h {
        for x in columns.clone() {
            result.total += 1;
            let mut candidates = Vec::new();
            let mut clear = true;
            for mode in BOTH {
                reset_guard();
                let c = model(x, y, mode);
                if !guarded() {
                    clear = false;
                    break;
                }
                candidates.push(bgra(c[0], c[1], c[2], 1.0));
            }
            if clear {
                for offset in [-HASH_ERROR, HASH_ERROR] {
                    set_hash_offset(offset);
                    let c = model(x, y, BOTH[0]);
                    if !close(bgra(c[0], c[1], c[2], 1.0), candidates[0], 1) {
                        clear = false;
                    }
                }
                set_hash_offset(0.0);
            }
            if !clear {
                continue;
            }
            let p = px(data, w, x, y);
            assert!(
                candidates.iter().any(|e| close(p, *e, tolerance)),
                "{what}: pixel ({x}, {y}) is {p:?}, the shader model gives {candidates:?} (derivatives fine, coarse, \
                 fine x and coarse y, coarse x and fine y)"
            );
            result.compared += 1;
            let b = backdrop.sample(x as f32 + 0.5);
            if !close(candidates[0], bgra(b[0], b[1], b[2], 1.0), 3) {
                result.changed += 1;
            }
        }
    }
    result
}

/// At least 60 % of the pixels were compared, and the effect moved at least
/// `changed_percent` % of them visibly: the comparison has teeth.
fn assert_coverage(c: &Comparison, what: &str, changed_percent: usize) {
    eprintln!(
        "{what}: {} of {} pixels compared, {} moved by the effect",
        c.compared, c.total, c.changed
    );
    assert!(
        c.compared * 10 >= c.total * 6,
        "{what}: only {} of {} pixels compared",
        c.compared,
        c.total
    );
    assert!(
        c.changed * 100 >= c.compared * changed_percent,
        "{what}: the effect moved only {} of {} pixels",
        c.changed,
        c.compared
    );
}

/// Sets an animation clock to `seconds` of animation time with no speed in
/// effect since, so the next update (the finish's bind) reads exactly that
/// time: `update(now, 1)` then `update(now + seconds, 0)` integrate
/// `seconds * 1`, and a later update adds its elapsed time times 0.
fn set_clock(clock: &mut BlurAnimationClock, seconds: f64) {
    let now = steady_now();
    *clock = BlurAnimationClock::new(now);
    clock.update(now, 1.0);
    clock.update(now + Duration::from_secs_f64(seconds), 0.0);
}

/// The glass cases' pattern box: its origin is `glassPosition` and
/// `dropsPosition`.
fn pattern_context() -> BlurContext {
    BlurContext {
        pattern_box: Some(CBox::new(5.0, 11.0, 100.0, 40.0)),
        ..Default::default()
    }
}

const PATTERN_ORIGIN: V2 = v2(5.0, 11.0);

/// The glass options of a case (blur size 8, one pass, as everywhere here).
fn glass_options(refraction: f32, roughness: f32, size: f32) -> Vec<(&'static str, ConfigData)> {
    vec![
        (
            "decoration:blur:glass:refraction",
            ConfigData::Float(refraction),
        ),
        (
            "decoration:blur:glass:roughness",
            ConfigData::Float(roughness),
        ),
        ("decoration:blur:glass:size", ConfigData::Float(size)),
    ]
}

// ---------------------------------------------------------------------------
// The dual Kawase premises of the models
// ---------------------------------------------------------------------------

fn kawase_keeps_a_linear_ramp_and_the_rows_in_place() {
    let Some(_env) = Env::new(&[]) else { return };
    // A linear function sampled linearly is itself, and both kernels are
    // symmetric about the texel: away from the edges each column keeps its
    // value i / 255. The half-resolution texels lie between two columns, so
    // their 8-bit store rounds a half: one step of slack, and one for the
    // filtering.
    let m = monitor("BLUR-1", Vector2D::default(), 256.0, 32.0);
    let provider = DualKawaseBlurProvider::new();
    let source = ramp_source(&m);
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );
    for y in 0..32 {
        for x in 24..232u32 {
            let p = px(&data, 256, x, y);
            let v = x as u8;
            assert!(
                close(p, [v, v, v, 255], 2),
                "ramp pixel ({x}, {y}) is {p:?}, expected {v}"
            );
        }
    }

    // A source dark above y = 32 and light below stays so: memory row 0 is
    // the top of the source and of the result (the reach is 16 px).
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 64.0);
    let source = framebuffer(64, 64);
    fill(&m, &source, |r, full| {
        r.draw_clear(
            &r.context,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 1.0),
            },
            full,
        );
        r.draw_rect(
            &r.context,
            &RectData {
                box_: CBox::new(0.0, 32.0, 64.0, 32.0),
                color: ColorRgba::new(1.0, 1.0, 1.0, 1.0),
                ..Default::default()
            },
            full,
        );
    });
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );
    for x in 0..64 {
        for y in 0..8 {
            let p = px(&data, 64, x, y);
            assert!(p[1] <= 2, "top pixel ({x}, {y}) is {p:?}");
        }
        for y in 56..64 {
            let p = px(&data, 64, x, y);
            assert!(p[1] >= 253, "bottom pixel ({x}, {y}) is {p:?}");
        }
    }
}

// ---------------------------------------------------------------------------
// The glass family with refraction and roughness
// ---------------------------------------------------------------------------

fn frost_relief_and_refraction_follow_the_frost_pattern() {
    // frostfinish.frag: glassFinish(frostGradient((gl_FragCoord - glassPosition) / glass_size)).
    for (source, refraction, roughness) in [(Source::Uniform, 8.0, 1.0), (Source::Ramp, 20.0, 0.5)]
    {
        let Some(_env) = Env::new(&glass_options(refraction, roughness, 32.0)) else {
            return;
        };
        let (m, fb, backdrop, columns) = setup(source);
        let provider = create_blur_provider(BlurType::Frost);
        let data = blur_once(&m, &fb, &*provider, &full_damage(&m), &pattern_context());
        let ts = m.transformed_size.get();
        let what = format!("frost {source:?}");
        let c = compare_with_model(
            &data,
            ts.x as u32,
            ts.y as u32,
            columns,
            2,
            &what,
            &backdrop,
            |x, y, mode| {
                let normal = shader_models::frost_normal(mode, x, y, PATTERN_ORIGIN, 32.0);
                shader_models::glass_finish(normal, x, &backdrop, refraction, roughness)
            },
        );
        // Frost's relief is shallow: |normal| is mostly below 0.3.
        assert_coverage(&c, &what, 10);
    }
}

fn heat_shimmer_relief_and_refraction_follow_the_shimmer() {
    // Animation time 2.5 s: the phase is fmod(2.5 * 0.8, 2π) = 2.
    for (source, refraction, roughness) in [(Source::Uniform, 8.0, 1.0), (Source::Ramp, 16.0, 0.5)]
    {
        let mut options = glass_options(refraction, roughness, 24.0);
        options.push(("decoration:blur:heat_shimmer:speed", ConfigData::Float(1.0)));
        let Some(_env) = Env::new(&options) else {
            return;
        };
        let (m, fb, backdrop, columns) = setup(source);
        let material = make_unique(HeatShimmerBlurMaterial::new());
        let weak = material.downgrade();
        let provider =
            DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
        set_clock(&mut weak.pin().animation_clock(), 2.5);
        let data = blur_once(&m, &fb, &provider, &full_damage(&m), &pattern_context());
        let ts = m.transformed_size.get();
        let what = format!("heat shimmer {source:?}");
        let c = compare_with_model(
            &data,
            ts.x as u32,
            ts.y as u32,
            columns,
            2,
            &what,
            &backdrop,
            |x, y, _| {
                let position = shader_models::glass_position(
                    shader_models::frag_coord(x, y),
                    PATTERN_ORIGIN,
                    24.0,
                );
                let normal = shader_models::heat_shimmer_normal(position, 2.0);
                shader_models::glass_finish(normal, x, &backdrop, refraction, roughness)
            },
        );
        assert_coverage(&c, &what, 20);
    }
}

fn prism_relief_dispersion_and_highlights_follow_the_facets() {
    // prismfinish.frag: the facets' normal, the dispersed sharp input mixed in
    // by the clarity, the emboss and the spectral highlight along the folds.
    for (source, refraction, roughness) in [(Source::Uniform, 8.0, 1.0), (Source::Ramp, 12.0, 0.5)]
    {
        let Some(_env) = Env::new(&glass_options(refraction, roughness, 32.0)) else {
            return;
        };
        let (m, fb, backdrop, columns) = setup(source);
        let provider = create_blur_provider(BlurType::Prism);
        let data = blur_once(&m, &fb, &*provider, &full_damage(&m), &pattern_context());
        let ts = m.transformed_size.get();
        let what = format!("prism {source:?}");
        let c = compare_with_model(
            &data,
            ts.x as u32,
            ts.y as u32,
            columns,
            2,
            &what,
            &backdrop,
            |x, y, mode| {
                let (normal, edge, spectrum) =
                    shader_models::prism_surface(mode, x, y, PATTERN_ORIGIN, 32.0);
                shader_models::prism_finish(
                    normal, edge, spectrum, x, &backdrop, refraction, roughness,
                )
            },
        );
        assert_coverage(&c, &what, 20);
    }
}

fn drops_relief_and_refraction_follow_the_drops() {
    // dropsfinish.frag. Still (decoration:blur:drops:speed 0: time 0, the
    // height's screen-space derivatives are the gradient) and moving (speed
    // 3, animation time 20 s: the time is fmod(20 * 0.055, 256) = 1.1, and
    // the gradient is the height one pattern pixel right and up minus here).
    for (speed, time) in [(0.0f32, 0.0f32), (3.0, 1.1)] {
        for (source, refraction, roughness) in
            [(Source::Uniform, 8.0, 1.0), (Source::Ramp, 12.0, 0.5)]
        {
            let mut options = glass_options(refraction, roughness, 12.0);
            options.push(("decoration:blur:drops:speed", ConfigData::Float(speed)));
            let Some(_env) = Env::new(&options) else {
                return;
            };
            let (m, fb, backdrop, columns) = setup(source);
            let material = make_unique(DropsBlurMaterial::new());
            let weak = material.downgrade();
            let provider =
                DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
            set_clock(&mut weak.pin().animation_clock(), 20.0);
            let data = blur_once(&m, &fb, &provider, &full_damage(&m), &pattern_context());
            let ts = m.transformed_size.get();
            let what = format!("drops (speed {speed}) {source:?}");
            let c = compare_with_model(
                &data,
                ts.x as u32,
                ts.y as u32,
                columns,
                2,
                &what,
                &backdrop,
                |x, y, mode| {
                    // tex and sharpTex read the same backdrop, so the clarity's mix keeps it.
                    let normal =
                        shader_models::drops_normal(mode, x, y, PATTERN_ORIGIN, 12.0, time);
                    shader_models::glass_finish(normal, x, &backdrop, refraction, roughness)
                },
            );
            // Drops cover a small part of the glass.
            assert_coverage(&c, &what, 3);
        }
    }
}

/// The bound value of an aurora colour option (`0xAARRGGBB`): the linear
/// colour times the luminance scale (1: the work buffer's description is the
/// default one) and the alpha, then the alpha.
fn aurora_bound_color(hex: u32) -> [f32; 4] {
    let channel = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
    let alpha = channel(24);
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [
        linear(channel(16)) * alpha,
        linear(channel(8)) * alpha,
        linear(channel(0)) * alpha,
        alpha,
    ]
}

fn aurora_relief_refraction_and_curtains_follow_the_aurora() {
    // aurorafinish.frag with animation time 5 s: fmod(5 * 0.22, 2π) = 1.1.
    const COLOR1: u32 = 0xFF33CC99;
    const COLOR2: u32 = 0x80E066FF;
    for (source, refraction, roughness) in [(Source::Uniform, 8.0, 1.0), (Source::Ramp, 12.0, 0.5)]
    {
        let mut options = glass_options(refraction, roughness, 24.0);
        options.extend([
            ("decoration:blur:aurora:speed", ConfigData::Float(1.0)),
            ("decoration:blur:aurora:intensity", ConfigData::Float(0.8)),
            (
                "decoration:blur:aurora:color1",
                ConfigData::Int(COLOR1 as i64),
            ),
            (
                "decoration:blur:aurora:color2",
                ConfigData::Int(COLOR2 as i64),
            ),
        ]);
        let Some(_env) = Env::new(&options) else {
            return;
        };
        let tf = get_default_image_description()
            .pin()
            .value()
            .transfer_function;
        assert!(
            matches!(tf, TransferFunction::Gamma22 | TransferFunction::Srgb),
            "the default transfer function is {tf:?}"
        );
        let (m, fb, backdrop, columns) = setup(source);
        let material = make_unique(AuroraBlurMaterial::new());
        let weak = material.downgrade();
        let provider =
            DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
        set_clock(&mut weak.pin().animation_clock(), 5.0);
        let data = blur_once(&m, &fb, &provider, &full_damage(&m), &pattern_context());
        let model = AuroraModel {
            glass_position: PATTERN_ORIGIN,
            glass_size: 24.0,
            time: 1.1,
            refraction,
            roughness,
            intensity: 0.8,
            color1: aurora_bound_color(COLOR1),
            color2: aurora_bound_color(COLOR2),
            tf,
        };
        let ts = m.transformed_size.get();
        let what = format!("aurora {source:?}");
        let c = compare_with_model(
            &data,
            ts.x as u32,
            ts.y as u32,
            columns,
            2,
            &what,
            &backdrop,
            |x, y, mode| shader_models::aurora(mode, x, y, &backdrop, &model),
        );
        assert_coverage(&c, &what, 20);
    }
}

// ---------------------------------------------------------------------------
// Acrylic with a shape
// ---------------------------------------------------------------------------

fn acrylic_shape_bends_tints_and_lights_the_backdrop() {
    // acrylicfinish.frag's applyAcrylic over a 159.4 x 47.2 box at (48.3,
    // 24.6) with radius 13.7 and a 15.3 px bulb on 256 x 96: at least 24 px
    // from every texture edge, more than the refraction (12) + 1, so the edge
    // validity is 1 everywhere. The fractions keep the pixel centres off the
    // depth search's exact midpoints, where its comparison of a distance with
    // 0 (through pow) could go either way.
    const TINT: u32 = 0xC0E03070;
    let Some(_env) = Env::new(&[
        (
            "decoration:blur:acrylic:refraction",
            ConfigData::Float(12.0),
        ),
        ("decoration:blur:acrylic:bulb", ConfigData::Float(15.3)),
        ("decoration:blur:acrylic:clarity", ConfigData::Float(0.82)),
        (
            "decoration:blur:acrylic:aberration",
            ConfigData::Float(0.25),
        ),
        ("decoration:blur:acrylic:tint", ConfigData::Int(TINT as i64)),
    ]) else {
        return;
    };
    let tf = get_default_image_description()
        .pin()
        .value()
        .transfer_function;
    assert!(
        matches!(tf, TransferFunction::Gamma22 | TransferFunction::Srgb),
        "the default transfer function is {tf:?}"
    );
    let shape = BlurShape {
        box_: CBox::new(48.3, 24.6, 159.4, 47.2),
        radius: 13.7,
        rounding_power: 2.0,
    };
    let context = BlurContext {
        shape: Some(shape),
        ..Default::default()
    };
    // The bound tint (the acrylic blur material's bind_finish): the linear colour
    // times the luminance scale (1), and -ln(1 - alpha) as its depth.
    let channel = |shift: u32| ((TINT >> shift) & 0xff) as f32 / 255.0;
    let srgb = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let model = AcrylicModel {
        extent: [48.3, 24.6, 159.4, 47.2],
        tint: [
            srgb(channel(16)),
            srgb(channel(8)),
            srgb(channel(0)),
            -(1.0 - channel(24)).max(0.0001).ln(),
        ],
        radius: 13.7,
        rounding_power: 2.0,
        refraction: 12.0,
        bulb: 15.3,
        clarity: 0.82,
        aberration: 0.25,
        strength: 1.0,
        luminance_scale: 1.0,
        tf,
        texture_size: v2(256.0, 96.0),
    };
    for source in [Source::Uniform, Source::Ramp] {
        let m = monitor("BLUR-1", Vector2D::default(), 256.0, 96.0);
        let (fb, backdrop, columns) = match source {
            Source::Uniform => (
                uniform_source(&m, ColorRgba::new(UNIFORM[0], UNIFORM[1], UNIFORM[2], 1.0)),
                Backdrop::Uniform(UNIFORM.map(quantize)),
                0..256,
            ),
            Source::Ramp => (ramp_source(&m), Backdrop::RampX, 24..232),
        };
        let provider = create_blur_provider(BlurType::Acrylic);
        let data = blur_once(&m, &fb, &*provider, &full_damage(&m), &context);
        let what = format!("acrylic {source:?}");
        let c = compare_with_model(
            &data,
            256,
            96,
            columns.clone(),
            2,
            &what,
            &backdrop,
            |x, y, mode| shader_models::acrylic(mode, x, y, &backdrop, &model),
        );
        assert_coverage(&c, &what, 20);
        // Outside the box (2 px of antialiasing aside) the backdrop shows unchanged.
        for y in [0u32, 10, 20, 76, 86, 95] {
            for x in columns.clone() {
                let b = backdrop.sample(x as f32 + 0.5);
                let p = px(&data, 256, x, y);
                assert!(
                    close(p, bgra(b[0], b[1], b[2], 1.0), 2),
                    "{what}: outside pixel ({x}, {y}) is {p:?}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The water's refraction and the fluid jar's step
// ---------------------------------------------------------------------------

fn water_refraction_displaces_the_finish_along_the_wave() {
    let Some(_env) = Env::new(&[
        ("decoration:blur:water:strength", ConfigData::Float(32.0)),
        ("decoration:blur:water:radius", ConfigData::Float(6.0)),
        ("decoration:blur:water:duration", ConfigData::Float(60.0)),
    ]) else {
        return;
    };
    let m = monitor("BLUR-1", Vector2D::default(), 256.0, 64.0);
    let material = make_unique(WaterBlurMaterial::new());
    let weak = material.downgrade();
    let provider = DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
    let source = ramp_source(&m);

    // Two impulses at the same spot: the step adds both.
    weak.pin().add_impulse_at(Vector2D::new(128.0, 32.0), &m);
    weak.pin().add_impulse_at(Vector2D::new(128.0, 32.0), &m);
    bus().events.render.pre.emit(m.clone());
    let data = blur_once(
        &m,
        &source,
        &provider,
        &full_damage(&m),
        &BlurContext::default(),
    );

    // The simulation is ceil(256 / 4) x clamp(ceil(64 / 4), 32, 512) = 64 x 32.
    assert_eq!(
        weak.pin().monitor_simulation_size(&m),
        Vector2D::new(64.0, 32.0)
    );
    // One waterstep after the reset: two impulses at (0.5, 0.5) with radius
    // 6 / min(256, 64) and amplitude clamp(32 / 32, 0, 1) * 0.5 each on a
    // flat field (whose small uniform offset cancels in the differences); the
    // texel stores clamp(height * 0.5 + 0.5, 0, 1) in 8 bits.
    let radius = 6.0f32 / 64.0;
    let height = |i: i32, j: i32| -> f32 {
        let u = (i as f32 + 0.5) / 64.0 - 0.5;
        let v = (j as f32 + 0.5) / 32.0 - 0.5;
        let h = 2.0 * (-(u * u + v * v) / (radius * radius)).exp() * 0.5;
        quantize(h * 0.5 + 0.5) * 2.0 - 1.0
    };
    // waterfinish.frag: the refraction is clamp(strength, 0, 32) * strength 1 *
    // fade 1 (60 s of activity left); a pixel samples the ramp displaced by
    // (left - right, up - down) * refraction pixels.
    let backdrop = Backdrop::RampX;
    let c = compare_with_model(
        &data,
        256,
        64,
        40..216,
        2,
        "water refraction",
        &backdrop,
        |x, y, _| {
            let d = shader_models::water_displacement(x, y, 256.0, 64.0, (64, 32), 32.0, &height);
            backdrop.sample(x as f32 + 0.5 + d.x)
        },
    );
    // The wave's slopes lie in a ring about the impulse.
    assert_coverage(&c, "water refraction", 5);
}

fn fluid_jar_steps_its_particles_once_after_initialising_them() {
    let Some(_env) = Env::new(&[
        ("decoration:blur:fluid_jar:speed", ConfigData::Float(1.0)),
        (
            "decoration:blur:fluid_jar:fill_amount",
            ConfigData::Float(0.5),
        ),
        (
            "decoration:blur:fluid_jar:precision",
            ConfigData::Float(1.0),
        ),
        ("decoration:blur:fluid_jar:mass", ConfigData::Float(1.0)),
    ]) else {
        return;
    };
    let m = monitor("BLUR-1", Vector2D::default(), 64.0, 64.0);
    let material = make_unique(FluidJarBlurMaterial::new());
    let weak = material.downgrade();
    if !weak.pin().supported() {
        skip("R16G16B16A16 render targets");
        return;
    }
    let provider = DualKawaseBlurProvider::with_material(upcast!(material, dyn IVkBlurMaterial));
    let source = uniform_source(&m, ColorRgba::new(0.3, 0.5, 0.7, 1.0));

    let window = desktop_state_support::test_window("fluid", "jar", None);
    window
        .geometric
        .position_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(0.0, 0.0));
    window
        .geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(64.0, 60.0));
    let context = BlurContext {
        pattern_box: Some(CBox::new(0.0, 0.0, 64.0, 60.0)),
        owner: window.downgrade(),
        ..Default::default()
    };
    blur_once(&m, &source, &provider, &full_damage(&m), &context);

    // fluidJarSimulationSize(64 x 60) = 16 x 15; the grid is floor(16 / 8) x
    // floor(15 / 4) = 2 x 3, so floor(6 * 0.5) = 3 particles: (4, 2.5) and
    // (12, 2.5), and the partial row's one centred at (8, 7.5).
    let (particles, simulation_size, count) = weak
        .pin()
        .window_particles(&window.downgrade())
        .expect("the window has a simulation");
    assert_eq!(simulation_size, Vector2D::new(16.0, 15.0));
    assert_eq!(count, 3);
    let (pixels, w, h) = read_texture(&particles, DRM_FORMAT_ABGR16161616F, 8);
    assert_eq!((w, h), (8, 3));
    let texel = |x: u32, y: u32| -> [f32; 4] {
        let i = ((y * w + x) * 8) as usize;
        [0, 1, 2, 3].map(|c| {
            f16_to_f32(u16::from_le_bytes([
                pixels[i + 2 * c],
                pixels[i + 2 * c + 1],
            ]))
        })
    };

    // The first frame steps once: its elapsed time is the fixed 1/60 s, times
    // speed 1, which the accumulator's fixed step consumes exactly. The step
    // (dt SOLVER_TIMESTEP = 3, mass 1, still walls) reads the initial
    // particles as the half-float buffer holds them, and the graph the eight
    // initial graph passes built: with three particles every candidate the
    // passes try is one of them, so each lists the other two, in the
    // direction of the larger component of their offset (0 and 1 along x,
    // both above or below 2), and every pair is reciprocal.
    let resolution = v2(16.0, 15.0);
    let initial: Vec<FluidParticle> = (0..3)
        .map(|id| shader_models::fluid_jar_init(id, 3, (2, 3), resolution).stored())
        .collect();
    for id in 0..3usize {
        let neighbours: Vec<FluidParticle> = (0..3)
            .filter(|other| *other != id)
            .map(|other| initial[other])
            .collect();
        let expected =
            shader_models::fluid_jar_step(&initial[id], &neighbours, resolution, 3.0, 1.0);
        let (column, row) = ((id % 2) as u32 * 4, (id / 2) as u32);
        for field in 0..4usize {
            let got = texel(column + field as u32, row);
            let want = expected.field(field);
            for c in 0..4 {
                let tolerance = 2.0 * f16_ulp(want[c]) + 1e-6;
                assert!(
                    (got[c] - want[c]).abs() <= tolerance,
                    "particle {id} field {field} component {c}: {} vs {} (tolerance {tolerance})",
                    got[c],
                    want[c]
                );
            }
        }
        // It fell: 0.001 of gravity for 3 time units, then 3 time units of
        // that velocity, 0.009 down, clear of the floor at 2.
        let start = initial[id].position.y;
        assert!(
            expected.position.y < start && expected.position.y > 2.0,
            "particle {id} at {:?}",
            expected.position
        );
    }
    // The cells past the particle count step to zero.
    for x in 4..8 {
        assert_eq!(texel(x, 1), [0.0; 4], "no particle 3, texel {x}");
    }
    for x in 0..8 {
        assert_eq!(texel(x, 2), [0.0; 4], "no particle 4 or 5, texel {x}");
    }
    drop(window);
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    run_cases(&[
        (
            "kawase_preserves_a_uniform_colour",
            &kawase_preserves_a_uniform_colour,
        ),
        (
            "kawase_split_is_symmetric_and_monotonic",
            &kawase_split_is_symmetric_and_monotonic,
        ),
        (
            "kawase_contrast_and_brightness_follow_the_prepare_and_finish_formulas",
            &kawase_contrast_and_brightness_follow_the_prepare_and_finish_formulas,
        ),
        (
            "kawase_leaves_pixels_outside_the_working_damage_clear",
            &kawase_leaves_pixels_outside_the_working_damage_clear,
        ),
        (
            "kawase_colour_managed_passes_keep_a_uniform_colour_uniform",
            &kawase_colour_managed_passes_keep_a_uniform_colour_uniform,
        ),
        (
            "every_variant_renders_and_neutral_finishes_keep_a_uniform_colour",
            &every_variant_renders_and_neutral_finishes_keep_a_uniform_colour,
        ),
        (
            "haze_sheen_matches_the_finish_formula",
            &haze_sheen_matches_the_finish_formula,
        ),
        (
            "ripple_impulse_reaches_the_finish_uniforms",
            &ripple_impulse_reaches_the_finish_uniforms,
        ),
        (
            "water_step_matches_the_simulation_formula",
            &water_step_matches_the_simulation_formula,
        ),
        (
            "fluid_jar_initialises_its_particles",
            &fluid_jar_initialises_its_particles,
        ),
        (
            "expand_damage_follows_the_material",
            &expand_damage_follows_the_material,
        ),
        (
            "renderer_creates_the_configured_provider",
            &renderer_creates_the_configured_provider,
        ),
        (
            "kawase_keeps_a_linear_ramp_and_the_rows_in_place",
            &kawase_keeps_a_linear_ramp_and_the_rows_in_place,
        ),
        (
            "frost_relief_and_refraction_follow_the_frost_pattern",
            &frost_relief_and_refraction_follow_the_frost_pattern,
        ),
        (
            "heat_shimmer_relief_and_refraction_follow_the_shimmer",
            &heat_shimmer_relief_and_refraction_follow_the_shimmer,
        ),
        (
            "prism_relief_dispersion_and_highlights_follow_the_facets",
            &prism_relief_dispersion_and_highlights_follow_the_facets,
        ),
        (
            "drops_relief_and_refraction_follow_the_drops",
            &drops_relief_and_refraction_follow_the_drops,
        ),
        (
            "aurora_relief_refraction_and_curtains_follow_the_aurora",
            &aurora_relief_refraction_and_curtains_follow_the_aurora,
        ),
        (
            "acrylic_shape_bends_tints_and_lights_the_backdrop",
            &acrylic_shape_bends_tints_and_lights_the_backdrop,
        ),
        (
            "water_refraction_displaces_the_finish_along_the_wave",
            &water_refraction_displaces_the_finish_along_the_wave,
        ),
        (
            "fluid_jar_steps_its_particles_once_after_initialising_them",
            &fluid_jar_steps_its_particles_once_after_initialising_them,
        ),
    ]);
}
