// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit render-vulkan): the Vulkan
// backend of the renderer (src/render/vulkan.rs and src/render/vk_renderer.rs)
// on Mesa's lavapipe:
// every shader module builds a pipeline, framebuffers clear and read back,
// draws cover exactly their damage rectangles, blend modes, textures from
// pixels and their damaged updates, render-then-sample barriers within one
// recording, the mirror's second attachment, the stencil attachment,
// external images, 3D LUTs, sync files, the DRM formats, renderbuffers on
// dmabufs and the primitives (rectangles, rounded rectangles, borders,
// shadows, textures, mattes).
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe every case
// prints `skipped:` and passes.
//
// Expected pixels follow from the shaders' arithmetic and the
// Vulkan specification (UNORM: round(c * 255); premultiplied over:
// src + dst * (1 - src.a)), derived in the comments.

use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

use hyperwm_backend::buffer::buffer::{BufferBase, BufferType, DmabufAttrs, IBuffer};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::renderbuffer::IRenderbuffer;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::shader::{PipelineKey, PreparedShaders, Shader, VertexKind};
use hyperwm_compositor::render::shader_loader::{
    FragShader, SH_FEAT_MIRROR, ShaderVariant, TEX_MESH_VERTEX_MODULE, TEX_VERTEX_MODULE,
    all_modules, spirv,
};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::types::RenderProjectionType;
use hyperwm_compositor::render::vk::shader_layouts::{QUAD_ROUNDING, QuadParams, Std140Block};
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk::vk_renderbuffer::VkRenderbuffer;
use hyperwm_compositor::render::vk::vk_texture::{
    ExternalImage, ExternalImageSync, TextureType, VkTexture, texture_barrier_count,
    texture_from_external_image, texture_image,
};
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{
    BlendMode, BorderRenderData, EffectDraw, G_VULKAN, RectRenderData, SamplerState,
    TextureRenderData, VulkanImpl,
};
use hyperwm_config::values::config_values::config_values;
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_drm::fourcc::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888,
};
use hyperwm_utils::math::{CBox, Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, dynamic_pointer_cast, make_shared, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::pipeline::StencilState;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions, vk};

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
                    application_name: "hyperwm-compositor render_vulkan".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

fn cache_root() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("render-vulkan-cache")
}

/// Every option at its default from the option table (src/config/values),
/// except render:cm_enabled, off here so that draws take the paths without
/// colour management.
fn option(name: &str) -> Option<ConfigData> {
    if name == "render:cm_enabled" {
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

/// The renderer on lavapipe: `G_VULKAN` with its shaders and
/// `G_RENDERER` with the Vulkan backend; dropped at the end of a case.
struct Env {
    ctx: Context,
    monitor: MonitorSp,
}

impl Env {
    fn new() -> Option<Env> {
        let ctx = context()?;
        set_populate_hook(Some(Rc::new(|name: &str| {
            option(name).map(|data| ConfigSlot::shared(data, false))
        })));
        flush_caches();
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: hyperwm_utils::memory::Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        let monitor: MonitorSp = make_shared(Monitor::new(Sp::null()));
        let env = Env { ctx, monitor };
        env.monitor(16.0, 16.0);
        Some(env)
    }

    /// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
    fn fb(&self, w: i32, h: i32) -> Sp<dyn IFramebuffer> {
        let fb = upcast!(VkFramebuffer::create("test"), dyn IFramebuffer);
        assert!(fb.alloc(w, h, DRM_FORMAT_ARGB8888));
        assert!(fb.is_allocated());
        fb
    }

    /// Binds `fb` as the context's current framebuffer with an export
    /// projection of its size, `damage` the whole framebuffer.
    fn bind(&self, fb: &Sp<dyn IFramebuffer>) {
        let renderer = G_RENDERER.pin();
        let size = fb.framebuffer_base().size.get();
        {
            let mut d = renderer.context.data.borrow_mut();
            d.current_fb = fb.clone();
            d.projection_type = RenderProjectionType::Export;
            d.fb_size = size;
            d.target_projection = Mat3x3::identity();
            d.transform_damage = false;
            d.damage = Region::from_rect(0.0, 0.0, size.x, size.y);
        }
        G_VULKAN
            .pin()
            .bind_framebuffer(&renderer.context, fb.clone());
    }

    /// Reads a framebuffer back as B8G8R8A8 bytes.
    fn read(&self, fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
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

    /// A monitor of `w` x `h` with scale 1, the default transform and
    /// image description, set as the context's monitor.
    fn monitor(&self, w: f64, h: f64) -> MonitorSp {
        let m = self.monitor.clone();
        m.size.set(Vector2D::new(w, h));
        m.pixel_size.set(Vector2D::new(w, h));
        m.transformed_size.set(Vector2D::new(w, h));
        m.scale.set(1.0);
        m.image_description.set(get_default_image_description());
        G_RENDERER.pin().context.data.borrow_mut().monitor = m.downgrade();
        m
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        set_populate_hook(None);
        flush_caches();
        let _ = &self.ctx;
    }
}

/// The B8G8R8A8 bytes of an RGBA colour (UNORM rounding).
fn bgra(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    let u = |c: f32| (c * 255.0).round() as u8;
    [u(b), u(g), u(r), u(a)]
}

fn px(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

fn near(a: [u8; 4], b: [u8; 4], tolerance: i32) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (*x as i32 - y as i32).abs() <= tolerance)
}

fn clear(fb: &Sp<dyn IFramebuffer>, rgba: [f32; 4]) {
    let vkimpl = G_VULKAN.pin();
    let _ = fb;
    vkimpl.disable_scissor();
    vkimpl.clear_all_color(&rgba);
}

/// A quad effect of `color` over `box_` (quad.frag, no rounding).
fn quad(
    color: [f32; 4],
    box_: CBox,
    blend: BlendMode,
    damage: &Region,
    variant: ShaderVariant,
    params: QuadParams,
) {
    let renderer = G_RENDERER.pin();
    G_VULKAN.pin().draw_effect(
        &renderer.context,
        &EffectDraw {
            shader: FragShader::Quad,
            variant,
            params: params.as_bytes(),
            textures: [Sp::null(), Sp::null(), Sp::null(), Sp::null()],
            sampler: SamplerState::default(),
            cm: None,
            box_,
            uv_rect: None,
            color,
            blend,
        },
        damage,
    );
}

fn passthru(tex: &Sp<dyn ITexture>, box_: CBox, damage: &Region) {
    let renderer = G_RENDERER.pin();
    G_VULKAN.pin().draw_effect(
        &renderer.context,
        &EffectDraw {
            shader: FragShader::PassthruRgba,
            variant: ShaderVariant::default(),
            params: &[],
            textures: [tex.clone(), Sp::null(), Sp::null(), Sp::null()],
            sampler: SamplerState {
                nearest: true,
                ..Default::default()
            },
            cm: None,
            box_,
            uv_rect: None,
            color: [0.0; 4],
            blend: BlendMode::None,
        },
        damage,
    );
}

fn every_module_has_spirv_and_builds_a_pipeline() {
    let Some(ctx) = context() else { return };
    let shaders = PreparedShaders::new(&ctx).expect("the vertex modules");
    let layout_env = Env::new().expect("the renderer");
    let _ = &layout_env;
    // The pipeline layout of the renderer comes from a live backend.
    let names = all_modules();
    assert!(names.contains(&TEX_VERTEX_MODULE.to_owned()));
    assert!(names.contains(&TEX_MESH_VERTEX_MODULE.to_owned()));
    let mut missing = Vec::new();
    for name in &names {
        let Some(bytes) = spirv(name) else {
            missing.push(name.clone());
            continue;
        };
        if name.ends_with(".vert") {
            continue;
        }
        let shader =
            Shader::new(&ctx, name, &hyperwm_vulkan::shaders::words(bytes)).expect("a module");
        let mirror = name.contains("_mirror");
        let key = PipelineKey {
            vertex: VertexKind::Quad,
            colors: [vk::Format::B8G8R8A8_UNORM, vk::Format::B8G8R8A8_UNORM],
            color_count: if mirror { 2 } else { 1 },
            write_second: mirror,
            ds: vk::Format::UNDEFINED,
            blend: true,
            color_write: true,
        };
        let layout = G_VULKAN.pin().pipeline_layout();
        assert!(
            shader.pipeline(&key, shaders.tex_vert, layout).is_some(),
            "{name} builds a pipeline"
        );
        let mesh = PipelineKey {
            vertex: VertexKind::Mesh,
            ..key
        };
        assert!(
            shader
                .pipeline(&mesh, shaders.tex_mesh_vert, layout)
                .is_some()
        );
        assert_eq!(shader.pipeline_count(), 2);
    }
    assert!(missing.is_empty(), "modules without SPIR-V: {missing:?}");
}

fn framebuffer_clears_and_reads_back() {
    let Some(env) = Env::new() else { return };
    let fb = env.fb(8, 4);
    env.bind(&fb);
    clear(&fb, [1.0, 0.0, 0.0, 1.0]);
    let data = env.read(&fb);
    assert_eq!(px(&data, 8, 0, 0), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 7, 3), bgra(1.0, 0.0, 0.0, 1.0));
    // A scissored clear touches only its box.
    let vkimpl = G_VULKAN.pin();
    let renderer = G_RENDERER.pin();
    let _monitor = env.monitor(8.0, 4.0);
    vkimpl.scissor(&renderer.context, &CBox::new(2.0, 1.0, 3.0, 2.0), false);
    vkimpl.clear_all_color(&[0.0, 0.0, 1.0, 1.0]);
    vkimpl.disable_scissor();
    let data = env.read(&fb);
    assert_eq!(px(&data, 8, 2, 1), bgra(0.0, 0.0, 1.0, 1.0));
    assert_eq!(px(&data, 8, 4, 2), bgra(0.0, 0.0, 1.0, 1.0));
    assert_eq!(px(&data, 8, 5, 2), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 1, 1), bgra(1.0, 0.0, 0.0, 1.0));
}

fn draws_cover_exactly_their_damage() {
    let Some(env) = Env::new() else { return };
    let fb = env.fb(8, 8);
    env.bind(&fb);
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    let mut damage = Region::from_rect(0.0, 0.0, 2.0, 2.0);
    damage.add_rect(4.0, 4.0, 3.0, 1.0);
    quad(
        [0.0, 1.0, 0.0, 1.0],
        CBox::new(0.0, 0.0, 8.0, 8.0),
        BlendMode::None,
        &damage,
        ShaderVariant::default(),
        QuadParams::default(),
    );
    let data = env.read(&fb);
    for y in 0..8 {
        for x in 0..8 {
            let inside = (x < 2 && y < 2) || ((4..7).contains(&x) && y == 4);
            let expected = if inside {
                bgra(0.0, 1.0, 0.0, 1.0)
            } else {
                bgra(0.0, 0.0, 0.0, 1.0)
            };
            assert_eq!(px(&data, 8, x, y), expected, "pixel {x},{y}");
        }
    }
    // The box limits the draw too: a 2x2 box at (5, 0) under full damage.
    quad(
        [1.0, 0.0, 0.0, 1.0],
        CBox::new(5.0, 0.0, 2.0, 2.0),
        BlendMode::None,
        &Region::from_rect(0.0, 0.0, 8.0, 8.0),
        ShaderVariant::default(),
        QuadParams::default(),
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 8, 5, 1), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 4, 1), bgra(0.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 7, 0), bgra(0.0, 0.0, 0.0, 1.0));
}

fn blend_modes_follow_the_draw() {
    let Some(env) = Env::new() else { return };
    let fb = env.fb(4, 4);
    env.bind(&fb);
    clear(&fb, [0.0, 0.0, 1.0, 1.0]);
    let full = Region::from_rect(0.0, 0.0, 4.0, 4.0);
    // Premultiplied red at half opacity over blue: (0.5, 0, 0.5, 1).
    quad(
        [0.5, 0.0, 0.0, 0.5],
        CBox::new(0.0, 0.0, 2.0, 4.0),
        BlendMode::Premultiplied,
        &full,
        ShaderVariant::default(),
        QuadParams::default(),
    );
    // Without blending the source replaces the target: (0.5, 0, 0, 0.5).
    quad(
        [0.5, 0.0, 0.0, 0.5],
        CBox::new(2.0, 0.0, 2.0, 4.0),
        BlendMode::None,
        &full,
        ShaderVariant::default(),
        QuadParams::default(),
    );
    let data = env.read(&fb);
    assert!(
        near(px(&data, 4, 0, 0), bgra(0.5, 0.0, 0.5, 1.0), 1),
        "{:?}",
        px(&data, 4, 0, 0)
    );
    assert!(
        near(px(&data, 4, 3, 3), bgra(0.5, 0.0, 0.0, 0.5), 1),
        "{:?}",
        px(&data, 4, 3, 3)
    );
}

fn textures_upload_sample_and_update_their_damage() {
    let Some(env) = Env::new() else { return };
    // XRGB8888 2x2 with the padding byte 0: sampled with alpha 1. Bytes per
    // texel B, G, R, X.
    let pixels: Vec<u8> = vec![
        0, 0, 255, 0, /**/ 0, 255, 0, 0, //
        255, 0, 0, 0, /**/ 255, 255, 255, 0,
    ];
    let renderer = G_RENDERER.pin();
    let tex = renderer.backend.create_texture_pixels(
        &renderer,
        DRM_FORMAT_XRGB8888,
        pixels.as_ptr() as *mut u8,
        8,
        &Vector2D::new(2.0, 2.0),
        true,
        true,
    );
    assert!(tex.ok());
    let vk_tex = dynamic_pointer_cast::<VkTexture, _>(&tex);
    assert_eq!(vk_tex.type_.get(), TextureType::Rgbx);
    assert_eq!(vk_tex.data_copy(), pixels);
    let fb = env.fb(2, 2);
    env.bind(&fb);
    passthru(
        &tex,
        CBox::new(0.0, 0.0, 2.0, 2.0),
        &Region::from_rect(0.0, 0.0, 2.0, 2.0),
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 2, 0, 0), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 2, 1, 0), bgra(0.0, 1.0, 0.0, 1.0));
    assert_eq!(px(&data, 2, 0, 1), bgra(0.0, 0.0, 1.0, 1.0));
    assert_eq!(px(&data, 2, 1, 1), bgra(1.0, 1.0, 1.0, 1.0));

    // Update only the texel (1, 0) to black.
    let mut next = vec![0u8; pixels.len()];
    tex.update(
        DRM_FORMAT_XRGB8888,
        next.as_mut_ptr(),
        8,
        &Region::from_rect(1.0, 0.0, 1.0, 1.0),
    );
    passthru(
        &tex,
        CBox::new(0.0, 0.0, 2.0, 2.0),
        &Region::from_rect(0.0, 0.0, 2.0, 2.0),
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 2, 1, 0), bgra(0.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 2, 0, 0), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 2, 1, 1), bgra(1.0, 1.0, 1.0, 1.0));
    // The texture's image is readable by the shell.
    let (_, format, w, h, layout) = texture_image(&tex).expect("an image");
    assert_eq!((format, w, h), (vk::Format::B8G8R8A8_UNORM, 2, 2));
    assert_eq!(layout, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
}

fn render_then_sample_in_one_recording() {
    let Some(env) = Env::new() else { return };
    let a = env.fb(4, 4);
    let b = env.fb(4, 4);
    let full = Region::from_rect(0.0, 0.0, 4.0, 4.0);
    env.bind(&a);
    clear(&a, [1.0, 0.0, 0.0, 1.0]);
    env.bind(&b);
    clear(&b, [0.0, 0.0, 0.0, 1.0]);
    passthru(
        &a.get_texture(),
        CBox::new(0.0, 0.0, 4.0, 4.0),
        &Region::from_rect(0.0, 0.0, 2.0, 4.0),
    );
    // A again, now green, sampled again into the right half of B: a
    // sampled image becomes an attachment and sampled again, unsubmitted.
    env.bind(&a);
    clear(&a, [0.0, 1.0, 0.0, 1.0]);
    env.bind(&b);
    passthru(
        &a.get_texture(),
        CBox::new(0.0, 0.0, 4.0, 4.0),
        &Region::from_rect(2.0, 0.0, 2.0, 4.0),
    );
    let _ = full;
    let data = env.read(&b);
    assert_eq!(px(&data, 4, 0, 0), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 4, 3, 3), bgra(0.0, 1.0, 0.0, 1.0));
}

fn mirror_attachment_is_written_by_mirror_variants() {
    let Some(env) = Env::new() else { return };
    let fb = env.fb(4, 4);
    let renderer = G_RENDERER.pin();
    let mirror = renderer.backend.create_texture_empty(&renderer, false);
    mirror.texture_base().drm_format.set(DRM_FORMAT_ARGB8888);
    fb.enable_mirror(mirror.clone());
    let vfb = dynamic_pointer_cast::<VkFramebuffer, _>(&fb);
    assert_eq!(vfb.attachments(), (2, false));
    env.bind(&fb);
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    let full = Region::from_rect(0.0, 0.0, 4.0, 4.0);
    // quad_mirror.frag: the target gets v_color, the mirror colorSRGB.
    quad(
        [0.0, 0.0, 1.0, 1.0],
        CBox::new(0.0, 0.0, 4.0, 4.0),
        BlendMode::None,
        &full,
        ShaderVariant {
            features: SH_FEAT_MIRROR,
            ..Default::default()
        },
        QuadParams {
            color_srgb: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    );
    // A program without the mirror leaves the second attachment alone.
    quad(
        [0.0, 1.0, 0.0, 1.0],
        CBox::new(0.0, 0.0, 2.0, 4.0),
        BlendMode::None,
        &full,
        ShaderVariant::default(),
        QuadParams::default(),
    );
    let main = env.read(&fb);
    assert_eq!(px(&main, 4, 0, 0), bgra(0.0, 1.0, 0.0, 1.0));
    assert_eq!(px(&main, 4, 3, 0), bgra(0.0, 0.0, 1.0, 1.0));
    let mut m = vec![0u8; 64];
    assert!(G_VULKAN.pin().read_texture_pixels(
        &mirror,
        0,
        0,
        4,
        4,
        DRM_FORMAT_ARGB8888,
        16,
        &mut m
    ));
    assert_eq!(px(&m, 4, 0, 0), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&m, 4, 3, 3), bgra(1.0, 0.0, 0.0, 1.0));
}

fn stencil_attachment_limits_draws() {
    let Some(env) = Env::new() else { return };
    let renderer = G_RENDERER.pin();
    let fb = upcast!(VkFramebuffer::create("stencil"), dyn IFramebuffer);
    fb.add_stencil(renderer.backend.create_stencil_texture(&renderer, 8, 8));
    assert!(fb.alloc(8, 8, DRM_FORMAT_ARGB8888));
    let vfb = dynamic_pointer_cast::<VkFramebuffer, _>(&fb);
    if !vfb.attachments().1 {
        skip("a depth-stencil format");
        return;
    }
    let _monitor = env.monitor(8.0, 8.0);
    env.bind(&fb);
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    let vkimpl = G_VULKAN.pin();
    vkimpl.disable_scissor();
    vkimpl.clear_stencil(0);
    vkimpl.scissor(&renderer.context, &CBox::new(0.0, 0.0, 4.0, 8.0), false);
    vkimpl.clear_stencil(1);
    vkimpl.disable_scissor();
    vkimpl.set_stencil_state(StencilState {
        enabled: true,
        compare: vk::CompareOp::EQUAL,
        reference: 1,
        write_mask: 0,
        ..Default::default()
    });
    quad(
        [1.0, 1.0, 0.0, 1.0],
        CBox::new(0.0, 0.0, 8.0, 8.0),
        BlendMode::None,
        &Region::from_rect(0.0, 0.0, 8.0, 8.0),
        ShaderVariant::default(),
        QuadParams::default(),
    );
    vkimpl.set_stencil_state(StencilState::default());
    let data = env.read(&fb);
    assert_eq!(px(&data, 8, 1, 5), bgra(1.0, 1.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 6, 5), bgra(0.0, 0.0, 0.0, 1.0));
    // Invalidation leaves the colour alone after a store (only the stencil).
    vfb.invalidate(&[hyperwm_compositor::render::vk::vk_framebuffer::ATTACHMENT_DEPTH_STENCIL]);
    let data = env.read(&fb);
    assert_eq!(px(&data, 8, 1, 5), bgra(1.0, 1.0, 0.0, 1.0));
}

fn external_images_are_sampled_in_their_layout() {
    let Some(env) = Env::new() else { return };
    let ctx = env.ctx.clone();
    let image = hyperwm_vulkan::Image::new(
        &ctx,
        &hyperwm_vulkan::ImageDesc::new(
            2,
            2,
            vk::Format::B8G8R8A8_UNORM,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
        ),
    )
    .expect("an image");
    hyperwm_vulkan::command::one_shot(&ctx, |cmd| {
        hyperwm_vulkan::barrier::record_transition(
            &ctx,
            cmd,
            image.raw,
            hyperwm_vulkan::image::COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let magenta = vk::ClearColorValue {
            float32: [1.0, 0.0, 1.0, 1.0],
        };
        // SAFETY: the image is in TRANSFER_DST_OPTIMAL.
        unsafe {
            ctx.device().cmd_clear_color_image(
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &magenta,
                &[hyperwm_vulkan::image::COLOR_RANGE],
            )
        };
        hyperwm_vulkan::barrier::record_to_sampled(
            &ctx,
            cmd,
            image.raw,
            1,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
    })
    .expect("submission");
    let external = ExternalImage {
        image: image.raw,
        format: image.format,
        width: 2,
        height: 2,
        layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        premultiplied: true,
        sync: ExternalImageSync::QueueOrder,
    };
    let tex = texture_from_external_image(&external);
    assert!(tex.valid() && tex.ok());
    assert_eq!(
        texture_image(&tex),
        Some((
            image.raw,
            image.format,
            2,
            2,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
        ))
    );
    let fb = env.fb(2, 2);
    env.bind(&fb);
    passthru(
        &tex,
        CBox::new(0.0, 0.0, 2.0, 2.0),
        &Region::from_rect(0.0, 0.0, 2.0, 2.0),
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 2, 1, 1), bgra(1.0, 0.0, 1.0, 1.0));
    drop(tex);
    G_VULKAN.pin().finish();
    drop(image);
}

/// A `w` x `h` B8G8R8A8 image filled with `rgba` and left in
/// SHADER_READ_ONLY_OPTIMAL (the shell's image, written on the shared device).
fn filled_image(ctx: &Context, w: u32, h: u32, rgba: [f32; 4]) -> hyperwm_vulkan::Image {
    let image = hyperwm_vulkan::Image::new(
        ctx,
        &hyperwm_vulkan::ImageDesc::new(
            w,
            h,
            vk::Format::B8G8R8A8_UNORM,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
        ),
    )
    .expect("an image");
    hyperwm_vulkan::command::one_shot(ctx, |cmd| {
        hyperwm_vulkan::barrier::record_transition(
            ctx,
            cmd,
            image.raw,
            hyperwm_vulkan::image::COLOR_RANGE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let value = vk::ClearColorValue { float32: rgba };
        // SAFETY: the image is in TRANSFER_DST_OPTIMAL.
        unsafe {
            ctx.device().cmd_clear_color_image(
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &value,
                &[hyperwm_vulkan::image::COLOR_RANGE],
            )
        };
        hyperwm_vulkan::barrier::record_to_sampled(
            ctx,
            cmd,
            image.raw,
            1,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
    })
    .expect("submission");
    image
}

/// The external image of `image` (2 x 2 or larger, SHADER_READ_ONLY_OPTIMAL,
/// ordered by the queue).
fn external_of(image: &hyperwm_vulkan::Image, premultiplied: bool) -> ExternalImage {
    ExternalImage {
        image: image.raw,
        format: image.format,
        width: image.extent.width,
        height: image.extent.height,
        layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        premultiplied,
        sync: ExternalImageSync::QueueOrder,
    }
}

fn external_images_get_their_barrier_once_per_recording() {
    let Some(env) = Env::new() else { return };
    let ctx = env.ctx.clone();
    let image = filled_image(&ctx, 2, 2, [0.0, 1.0, 1.0, 1.0]);
    let tex = texture_from_external_image(&external_of(&image, true));
    assert_eq!(texture_barrier_count(&tex), Some(0));
    let fb = env.fb(2, 2);
    env.bind(&fb);
    let box_ = CBox::new(0.0, 0.0, 2.0, 2.0);
    let full = Region::from_rect(0.0, 0.0, 2.0, 2.0);
    // hyperwm-embed's ImageSync::QueueOrder: the compositor's submission
    // begins with a barrier whose first scope covers the shell's earlier
    // submissions: one at the first sample of a recording ...
    passthru(&tex, box_, &full);
    assert_eq!(texture_barrier_count(&tex), Some(1));
    // ... none for later samples in the same recording ...
    passthru(&tex, box_, &full);
    assert_eq!(texture_barrier_count(&tex), Some(1));
    // ... and one again in the next recording (the shell may have written
    // the image in between).
    G_VULKAN.pin().finish();
    passthru(&tex, box_, &full);
    assert_eq!(texture_barrier_count(&tex), Some(2));
    let data = env.read(&fb);
    assert_eq!(px(&data, 2, 1, 1), bgra(0.0, 1.0, 1.0, 1.0));
    // The image keeps its layout (never transitioned).
    assert_eq!(
        texture_image(&tex).map(|t| t.4),
        Some(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
    );
    drop(tex);
    G_VULKAN.pin().finish();
    drop(image);
}

fn straight_alpha_external_images_are_premultiplied() {
    let Some(env) = Env::new() else { return };
    let ctx = env.ctx.clone();
    // Red at half alpha: 0.5 becomes the UNORM byte 128, a = 128 / 255.
    let image = filled_image(&ctx, 2, 2, [1.0, 0.0, 0.0, 0.5]);
    let fb = env.fb(4, 2);
    env.bind(&fb);
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    let renderer = G_RENDERER.pin();
    let vkimpl = G_VULKAN.pin();
    vkimpl.blend(true);
    // Straight alpha (hyperwm-embed ShellImage::premultiplied false): the
    // surface shader premultiplies, (1, 0, 0, a) -> (a, 0, 0, a), and the
    // premultiplied over on opaque black gives (a, 0, 0, 1) = byte 128.
    let straight = texture_from_external_image(&external_of(&image, false));
    vkimpl.render_texture(
        &renderer.context,
        straight.clone(),
        &CBox::new(0.0, 0.0, 2.0, 2.0),
        TextureRenderData::default(),
    );
    // The same bytes taken as premultiplied: (1, 0, 0) + black * (1 - a) = red 255.
    let premultiplied = texture_from_external_image(&external_of(&image, true));
    vkimpl.render_texture(
        &renderer.context,
        premultiplied.clone(),
        &CBox::new(2.0, 0.0, 2.0, 2.0),
        TextureRenderData::default(),
    );
    let data = env.read(&fb);
    assert_eq!(
        px(&data, 4, 0, 0),
        [0, 0, 128, 255],
        "straight alpha is premultiplied"
    );
    assert_eq!(
        px(&data, 4, 3, 1),
        [0, 0, 255, 255],
        "premultiplied colour is taken as it is"
    );
    drop((straight, premultiplied));
    vkimpl.finish();
    drop(image);
}

fn lut_textures_are_3d() {
    let Some(env) = Env::new() else { return };
    let renderer = G_RENDERER.pin();
    // A 2x2x2 identity LUT: RGB per texel, red fastest.
    let mut lut = Vec::new();
    for b in 0..2 {
        for g in 0..2 {
            for r in 0..2 {
                lut.extend_from_slice(&[r as f32, g as f32, b as f32]);
            }
        }
    }
    let tex = renderer.backend.create_texture_lut3d(&renderer, &lut, 2);
    assert!(tex.ok());
    assert_eq!(
        dynamic_pointer_cast::<VkTexture, _>(&tex).type_.get(),
        TextureType::Lut3d
    );
    // a 3D LUT texture of N: size = (lut3D.size() / 3, 1).
    assert_eq!(tex.texture_base().size.get(), Vector2D::new(8.0, 1.0));
    // Not a 2D image for the shell.
    assert!(texture_image(&tex).is_none());
    let _ = env;
}

fn sync_files_signal_after_submission() {
    let Some(env) = Env::new() else { return };
    let vkimpl = G_VULKAN.pin();
    if !vkimpl.explicit_sync_supported() {
        skip("sync_file export of semaphores");
        return;
    }
    let fb = env.fb(4, 4);
    env.bind(&fb);
    clear(&fb, [0.2, 0.4, 0.6, 1.0]);
    let fd = vkimpl.create_sync_file().expect("a sync_file");
    assert!(
        hyperwm_vulkan::sync::wait_sync_file(fd.as_fd(), Some(std::time::Duration::from_secs(10)))
            .expect("poll")
    );
    // An empty submission signals too.
    let fd = vkimpl.create_sync_file().expect("a sync_file");
    assert!(
        hyperwm_vulkan::sync::wait_sync_file(fd.as_fd(), Some(std::time::Duration::from_secs(10)))
            .expect("poll")
    );
}

fn drm_formats_list_sampled_modifiers() {
    let Some(env) = Env::new() else { return };
    let vkimpl = G_VULKAN.pin();
    let formats = vkimpl.get_drm_formats();
    if !env.ctx.extensions().dmabuf {
        assert!(formats.is_empty());
        return;
    }
    let argb = formats
        .iter()
        .find(|f| f.drm_format == DRM_FORMAT_ARGB8888)
        .expect("ARGB8888 is sampled");
    assert!(argb.modifiers.contains(&DRM_FORMAT_MOD_LINEAR));
    assert_eq!(
        vkimpl.get_drm_format_modifiers(DRM_FORMAT_ARGB8888),
        argb.modifiers
    );
    assert!(vkimpl.get_drm_format_modifiers(0x2020_2020).is_empty());
    // DRM_FORMAT_MOD_INVALID (EGL's implicit modifier) is never offered.
    assert!(formats.iter().all(|f| {
        !f.modifiers
            .contains(&hyperwm_drm::fourcc::DRM_FORMAT_MOD_INVALID)
    }));
}

/// An output buffer over a dmabuf (the backend's `IBuffer`).
struct DmabufBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
}

impl Object for DmabufBuffer {}
hyperwm_utils::impl_castable!(DmabufBuffer: dyn IBuffer);

impl IBuffer for DmabufBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        0
    }
    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }
    fn update(&self, damage: &Region) {
        let _ = damage;
    }
    fn is_synchronous(&self) -> bool {
        false
    }
    fn good(&self) -> bool {
        true
    }
    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }
}

fn renderbuffers_draw_into_dmabufs() {
    let Some(env) = Env::new() else { return };
    let ctx = env.ctx.clone();
    if !ctx.extensions().dmabuf {
        skip("VK_EXT_external_memory_dma_buf");
        return;
    }
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST;
    let image = match hyperwm_vulkan::Image::new_exportable(
        &ctx,
        4,
        4,
        DRM_FORMAT_ABGR8888,
        &[DRM_FORMAT_MOD_LINEAR],
        usage,
    ) {
        Ok(i) => i,
        Err(e) => {
            skip(&format!("an exportable image: {e}"));
            return;
        }
    };
    let dmabuf = image.export_dmabuf().expect("a dmabuf");
    let mut attrs = DmabufAttrs {
        success: true,
        size: Vector2D::new(4.0, 4.0),
        format: dmabuf.fourcc,
        modifier: dmabuf.modifier,
        planes: dmabuf.planes.len() as i32,
        ..Default::default()
    };
    for (i, p) in dmabuf.planes.iter().enumerate() {
        use std::os::fd::AsRawFd;
        attrs.fds[i] = p.fd.as_raw_fd();
        attrs.offsets[i] = p.offset;
        attrs.strides[i] = p.stride;
    }
    let buffer = make_shared(DmabufBuffer {
        base: BufferBase::default(),
        attrs,
    });
    buffer.base.size.set(Vector2D::new(4.0, 4.0));
    let rb = VkRenderbuffer::create(upcast!(buffer.clone(), dyn IBuffer), DRM_FORMAT_ABGR8888);
    assert!(rb.good());
    let fb = rb.get_fb();
    assert_eq!(fb.framebuffer_base().size.get(), Vector2D::new(4.0, 4.0));
    rb.bind();
    let _monitor = env.monitor(4.0, 4.0);
    {
        let renderer = G_RENDERER.pin();
        let mut d = renderer.context.data.borrow_mut();
        d.current_fb = fb.clone();
        d.projection_type = RenderProjectionType::Export;
        d.fb_size = Vector2D::new(4.0, 4.0);
        d.target_projection = Mat3x3::identity();
        d.transform_damage = false;
    }
    clear(&fb, [0.0, 0.0, 1.0, 1.0]);
    quad(
        [1.0, 0.0, 0.0, 1.0],
        CBox::new(0.0, 0.0, 2.0, 4.0),
        BlendMode::None,
        &Region::from_rect(0.0, 0.0, 4.0, 4.0),
        ShaderVariant::default(),
        QuadParams::default(),
    );
    G_VULKAN.pin().finish();
    // The dmabuf holds the frame: read it through a second import.
    let planes = dmabuf.plane_refs();
    let import = dmabuf.as_import(&planes);
    let texture = hyperwm_vulkan::Texture::from_dmabuf(&ctx, &import).expect("an import");
    let mut out = vec![0u8; 64];
    texture.read_pixels(16, &mut out).expect("read-back");
    // ABGR8888 is R, G, B, A in memory.
    assert_eq!(&out[0..4], &[255, 0, 0, 255]);
    assert_eq!(&out[12..16], &[0, 0, 255, 255]);
    drop(rb);
}

fn renderbuffer_passes_after_a_barrier_are_ordered() {
    let Some(env) = Env::new() else { return };
    let ctx = env.ctx.clone();
    if !ctx.extensions().dmabuf {
        skip("VK_EXT_external_memory_dma_buf");
        return;
    }
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::TRANSFER_DST;
    let image = match hyperwm_vulkan::Image::new_exportable(
        &ctx,
        4,
        4,
        DRM_FORMAT_ABGR8888,
        &[DRM_FORMAT_MOD_LINEAR],
        usage,
    ) {
        Ok(i) => i,
        Err(e) => {
            skip(&format!("an exportable image: {e}"));
            return;
        }
    };
    let dmabuf = image.export_dmabuf().expect("a dmabuf");
    let mut attrs = DmabufAttrs {
        success: true,
        size: Vector2D::new(4.0, 4.0),
        format: dmabuf.fourcc,
        modifier: dmabuf.modifier,
        planes: dmabuf.planes.len() as i32,
        ..Default::default()
    };
    for (i, p) in dmabuf.planes.iter().enumerate() {
        use std::os::fd::AsRawFd;
        attrs.fds[i] = p.fd.as_raw_fd();
        attrs.offsets[i] = p.offset;
        attrs.strides[i] = p.stride;
    }
    let buffer = make_shared(DmabufBuffer {
        base: BufferBase::default(),
        attrs,
    });
    buffer.base.size.set(Vector2D::new(4.0, 4.0));
    let rb = VkRenderbuffer::create(upcast!(buffer.clone(), dyn IBuffer), DRM_FORMAT_ABGR8888);
    assert!(rb.good());
    let fb = rb.get_fb();
    let vkfb = dynamic_pointer_cast::<VkFramebuffer, _>(&fb);
    let _monitor = env.monitor(4.0, 4.0);

    // A source drawn red, still an attachment when the output buffer's pass
    // begins.
    let source = env.fb(4, 4);
    env.bind(&source);
    clear(&source, [1.0, 0.0, 0.0, 1.0]);

    rb.bind();
    {
        let renderer = G_RENDERER.pin();
        let mut d = renderer.context.data.borrow_mut();
        d.current_fb = fb.clone();
        d.projection_type = RenderProjectionType::Export;
        d.fb_size = Vector2D::new(4.0, 4.0);
        d.target_projection = Mat3x3::identity();
        d.transform_damage = false;
    }
    clear(&fb, [0.0, 0.0, 1.0, 1.0]);
    // The first pass on the output buffer acquires it: one barrier.
    assert_eq!(vkfb.color_barrier_count(), Some(1));
    // Sampling the source needs its transition, which ends the output
    // buffer's pass; the pass that begins again on the same attachment must
    // be ordered after the first one by a barrier of its own (attachment
    // accesses of two render pass instances are not ordered otherwise).
    passthru(
        &source.get_texture(),
        CBox::new(0.0, 0.0, 4.0, 4.0),
        &Region::from_rect(0.0, 0.0, 2.0, 4.0),
    );
    assert_eq!(vkfb.color_barrier_count(), Some(2));
    G_VULKAN.pin().finish();

    let planes = dmabuf.plane_refs();
    let import = dmabuf.as_import(&planes);
    let texture = hyperwm_vulkan::Texture::from_dmabuf(&ctx, &import).expect("an import");
    let mut out = vec![0u8; 64];
    texture.read_pixels(16, &mut out).expect("read-back");
    // ABGR8888 is R, G, B, A in memory: the left half red (passthru), the
    // right half the clear's blue.
    assert_eq!(&out[0..4], &[255, 0, 0, 255]);
    assert_eq!(&out[12..16], &[0, 0, 255, 255]);
    drop(rb);
}

fn primitives_render_known_pixels() {
    let Some(env) = Env::new() else { return };
    let fb = env.fb(16, 16);
    let _monitor = env.monitor(16.0, 16.0);
    env.bind(&fb);
    // Draws as the monitor's frame: projection from the monitor's size.
    {
        let renderer = G_RENDERER.pin();
        renderer.context.data.borrow_mut().projection_type = RenderProjectionType::Monitor;
    }
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    let vkimpl = G_VULKAN.pin();
    vkimpl.blend(true);

    // A rectangle: opaque green in (1, 1, 4, 4).
    vkimpl.render_rect(
        ctx,
        &CBox::new(1.0, 1.0, 4.0, 4.0),
        &ColorRgba::new(0.0, 1.0, 0.0, 1.0),
        RectRenderData::default(),
    );
    // A rounded rectangle of radius 4 over (8, 0, 8, 8): its corner texel
    // (8, 0) lies outside the rounding, its centre inside.
    vkimpl.render_rect(
        ctx,
        &CBox::new(8.0, 0.0, 8.0, 8.0),
        &ColorRgba::new(1.0, 1.0, 1.0, 1.0),
        RectRenderData {
            round: 4,
            ..Default::default()
        },
    );
    // A border of 1 around (2, 9, 5, 5): the ring (1, 8)..(7, 14) red,
    // the inside untouched.
    let lab = ColorRgba::new(1.0, 0.0, 0.0, 1.0).as_ok_lab();
    let grad = GradientValueData {
        colors: vec![ColorRgba::new(1.0, 0.0, 0.0, 1.0)],
        colors_ok_lab_a: vec![lab.l as f32, lab.a as f32, lab.b as f32, 1.0],
        ..Default::default()
    };
    vkimpl.render_border(
        ctx,
        &CBox::new(2.0, 9.0, 5.0, 5.0),
        &grad,
        BorderRenderData {
            border_size: 1,
            ..Default::default()
        },
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 16, 2, 2), bgra(0.0, 1.0, 0.0, 1.0));
    assert_eq!(px(&data, 16, 0, 0), bgra(0.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 16, 5, 5), bgra(0.0, 0.0, 0.0, 1.0));
    assert_eq!(
        px(&data, 16, 8, 0),
        bgra(0.0, 0.0, 0.0, 1.0),
        "outside the rounding"
    );
    assert_eq!(px(&data, 16, 12, 4), bgra(1.0, 1.0, 1.0, 1.0));
    let ring = px(&data, 16, 1, 11);
    assert!(
        ring[2] > 200 && ring[1] < 60 && ring[0] < 60,
        "border texel {ring:?}"
    );
    assert_eq!(
        px(&data, 16, 4, 11),
        bgra(0.0, 0.0, 0.0, 1.0),
        "inside the border"
    );

    // A texture through surface.frag (RGBA, alpha 1, no CM) and a matte.
    let pixels: Vec<u8> = [0u8, 0, 255, 255].repeat(4);
    let tex = renderer.backend.create_texture_pixels(
        &renderer,
        DRM_FORMAT_ARGB8888,
        pixels.as_ptr() as *mut u8,
        8,
        &Vector2D::new(2.0, 2.0),
        false,
        false,
    );
    vkimpl.render_texture(
        ctx,
        tex.clone(),
        &CBox::new(12.0, 12.0, 2.0, 2.0),
        TextureRenderData::default(),
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 16, 12, 12), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 16, 14, 14), bgra(0.0, 0.0, 0.0, 1.0));
    let _ = QUAD_ROUNDING;
}

fn shadows_mattes_and_meshes_render_known_pixels() {
    let Some(env) = Env::new() else { return };
    let fb = env.fb(16, 16);
    fb.set_image_description(get_default_image_description());
    let _monitor = env.monitor(16.0, 16.0);
    env.bind(&fb);
    {
        let renderer = G_RENDERER.pin();
        renderer.context.data.borrow_mut().projection_type = RenderProjectionType::Monitor;
    }
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    let vkimpl = G_VULKAN.pin();
    vkimpl.blend(true);

    // A shadow over (0, 0, 8, 8) with range 2, no rounding, opaque red
    // without a gradient: shadow.frag's alpha is 1 where the distance to
    // every edge is at least the range, so the centre is red; outside the
    // box nothing is drawn.
    let red = GradientValueData {
        colors: vec![ColorRgba::new(1.0, 0.0, 0.0, 1.0)],
        ..Default::default()
    };
    vkimpl.render_rounded_shadow(
        ctx,
        &CBox::new(0.0, 0.0, 8.0, 8.0),
        0,
        2.0,
        2,
        &red,
        1.0,
        &Default::default(),
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 16, 4, 4), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 16, 10, 4), bgra(0.0, 0.0, 0.0, 1.0));
    // At the edge (pixel centre 0.5 from it) the alpha is (0.5 / 2)^3.
    let edge = px(&data, 16, 0, 4);
    assert!(edge[2] <= 5, "edge texel {edge:?}");

    // A matte: red times the matte's red channel (white left, black right),
    // blending off.
    let red_px: Vec<u8> = [0u8, 0, 255, 255].repeat(16);
    let tex = renderer.backend.create_texture_pixels(
        &renderer,
        DRM_FORMAT_ARGB8888,
        red_px.as_ptr() as *mut u8,
        16,
        &Vector2D::new(4.0, 4.0),
        false,
        false,
    );
    let matte = env.fb(4, 4);
    env.bind(&matte);
    clear(&matte, [0.0, 0.0, 0.0, 1.0]);
    vkimpl.scissor(ctx, &CBox::new(0.0, 0.0, 2.0, 4.0), false);
    vkimpl.clear_all_color(&[1.0, 1.0, 1.0, 1.0]);
    vkimpl.disable_scissor();
    env.bind(&fb);
    {
        renderer.context.data.borrow_mut().projection_type = RenderProjectionType::Monitor;
    }
    vkimpl.blend(false);
    vkimpl.render_texture_matte(
        ctx,
        tex.clone(),
        &CBox::new(8.0, 8.0, 4.0, 4.0),
        matte.clone(),
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 16, 9, 9), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 16, 11, 9), bgra(0.0, 0.0, 0.0, 0.0));

    // A mesh of two triangles over the left half of (12, 0, 4, 4): only that
    // half is drawn.
    use hyperwm_compositor::helpers::deformable_mesh::MeshRenderVertex;
    let v = |x: f32, y: f32| MeshRenderVertex { x, y, u: x, v: y };
    let mesh = [
        v(0.0, 0.0),
        v(0.5, 0.0),
        v(0.0, 1.0),
        v(0.5, 0.0),
        v(0.5, 1.0),
        v(0.0, 1.0),
    ];
    vkimpl.blend(true);
    vkimpl.render_texture_mesh(
        ctx,
        tex,
        &CBox::new(12.0, 0.0, 4.0, 4.0),
        &mesh,
        TextureRenderData {
            damage: Some(Region::from_rect(0.0, 0.0, 16.0, 16.0)),
            ..Default::default()
        },
    );
    let data = env.read(&fb);
    assert_eq!(px(&data, 16, 12, 1), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 16, 15, 1), bgra(0.0, 0.0, 0.0, 1.0));
}

fn blur_behind_ignores_transparent_pixels_through_the_stencil() {
    let Some(env) = Env::new() else { return };
    let renderer = G_RENDERER.pin();
    let fb = upcast!(VkFramebuffer::create("blur"), dyn IFramebuffer);
    fb.add_stencil(renderer.backend.create_stencil_texture(&renderer, 8, 8));
    assert!(fb.alloc(8, 8, DRM_FORMAT_ARGB8888));
    if !dynamic_pointer_cast::<VkFramebuffer, _>(&fb)
        .attachments()
        .1
    {
        skip("a depth-stencil format");
        return;
    }
    let _monitor = env.monitor(8.0, 8.0);
    env.bind(&fb);
    {
        renderer.context.data.borrow_mut().projection_type = RenderProjectionType::Monitor;
    }
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    // The "blurred" background: opaque blue.
    let blue: Vec<u8> = [255u8, 0, 0, 255].repeat(64);
    let blurred = renderer.backend.create_texture_pixels(
        &renderer,
        DRM_FORMAT_ARGB8888,
        blue.as_ptr() as *mut u8,
        32,
        &Vector2D::new(8.0, 8.0),
        false,
        false,
    );
    // The window: transparent left half, premultiplied red at alpha 0.5
    // on the right (B, G, R, A = 0, 0, 128, 128).
    let mut window: Vec<u8> = Vec::new();
    for _y in 0..8 {
        for x in 0..8 {
            window.extend_from_slice(if x < 4 {
                &[0, 0, 0, 0]
            } else {
                &[0, 0, 128, 128]
            });
        }
    }
    let tex = renderer.backend.create_texture_pixels(
        &renderer,
        DRM_FORMAT_ARGB8888,
        window.as_ptr() as *mut u8,
        32,
        &Vector2D::new(8.0, 8.0),
        false,
        false,
    );
    let vkimpl = G_VULKAN.pin();
    vkimpl.blend(true);
    // render:use_shader_blur_blend is 0: the stencil marks where the window
    // is not transparent (alpha > 0), the background is drawn only there,
    // then the window over it.
    vkimpl.render_texture(
        &renderer.context,
        tex,
        &CBox::new(0.0, 0.0, 8.0, 8.0),
        TextureRenderData {
            blur: true,
            blurred_bg: blurred,
            discard_mode: hyperwm_compositor::render::pass::tex_pass_element::DISCARD_ALPHA,
            discard_opacity: 0.0,
            ..Default::default()
        },
    );
    let data = env.read(&fb);
    // Left: no blur behind a transparent texel: black.
    assert_eq!(px(&data, 8, 1, 3), bgra(0.0, 0.0, 0.0, 1.0));
    // Right: red * 0.5 + blue * (1 - 0.5) = (0.5, 0, 0.5, 1).
    assert!(
        near(px(&data, 8, 6, 3), bgra(0.5, 0.0, 0.5, 1.0), 1),
        "{:?}",
        px(&data, 8, 6, 3)
    );
}

fn screen_shaders_run_in_the_final_pass() {
    let Some(env) = Env::new() else { return };
    // A user screen shader on the GLES interface: exchanges red and
    // blue and writes wl_output / 255 into red.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("render-vulkan-screen-shader");
    std::fs::create_dir_all(&dir).expect("a directory");
    let path = dir.join("swap.frag");
    std::fs::write(
        &path,
        "#version 300 es\n\
         precision highp float;\n\
         in vec2 v_texcoord;\n\
         uniform sampler2D tex;\n\
         uniform int wl_output;\n\
         out vec4 fragColor;\n\
         void main() {\n\
             vec4 c = texture(tex, v_texcoord);\n\
             fragColor = vec4(c.b + float(wl_output) / 255.0, c.g, c.r, c.a);\n\
         }\n",
    )
    .expect("the shader file");
    let vkimpl = G_VULKAN.pin();
    vkimpl.apply_screen_shader(path.to_str().expect("a UTF-8 path"));

    let monitor = env.monitor(4.0, 4.0);
    monitor.id.set(5);
    let renderer = G_RENDERER.pin();
    let red: Vec<u8> = [0u8, 0, 255, 255].repeat(16);
    let tex = renderer.backend.create_texture_pixels(
        &renderer,
        DRM_FORMAT_ARGB8888,
        red.as_ptr() as *mut u8,
        16,
        &Vector2D::new(4.0, 4.0),
        false,
        false,
    );
    let fb = env.fb(4, 4);
    env.bind(&fb);
    renderer.context.data.borrow_mut().projection_type = RenderProjectionType::Monitor;
    clear(&fb, [0.0, 0.0, 0.0, 1.0]);
    vkimpl.blend(false);
    renderer.context.vk.borrow_mut().apply_final_shader = true;
    vkimpl.render_texture(
        &renderer.context,
        tex,
        &CBox::new(0.0, 0.0, 4.0, 4.0),
        TextureRenderData::default(),
    );
    renderer.context.vk.borrow_mut().apply_final_shader = false;
    let data = env.read(&fb);
    // Red (1, 0, 0) becomes (0 + 5 / 255, 0, 1).
    assert_eq!(px(&data, 4, 1, 1), [255, 0, 5, 255]);
}

fn main() {
    // SAFETY: the first statement of main; no other thread exists yet.
    unsafe { use_lavapipe() };
    // SAFETY: still single-threaded.
    unsafe { hyperwm_vulkan::testing::isolate_caches(&cache_root()) };
    run_cases(&[
        (
            "every_module_has_spirv_and_builds_a_pipeline",
            &every_module_has_spirv_and_builds_a_pipeline,
        ),
        (
            "framebuffer_clears_and_reads_back",
            &framebuffer_clears_and_reads_back,
        ),
        (
            "draws_cover_exactly_their_damage",
            &draws_cover_exactly_their_damage,
        ),
        ("blend_modes_follow_the_draw", &blend_modes_follow_the_draw),
        (
            "textures_upload_sample_and_update_their_damage",
            &textures_upload_sample_and_update_their_damage,
        ),
        (
            "render_then_sample_in_one_recording",
            &render_then_sample_in_one_recording,
        ),
        (
            "mirror_attachment_is_written_by_mirror_variants",
            &mirror_attachment_is_written_by_mirror_variants,
        ),
        (
            "stencil_attachment_limits_draws",
            &stencil_attachment_limits_draws,
        ),
        (
            "external_images_are_sampled_in_their_layout",
            &external_images_are_sampled_in_their_layout,
        ),
        (
            "external_images_get_their_barrier_once_per_recording",
            &external_images_get_their_barrier_once_per_recording,
        ),
        (
            "straight_alpha_external_images_are_premultiplied",
            &straight_alpha_external_images_are_premultiplied,
        ),
        ("lut_textures_are_3d", &lut_textures_are_3d),
        (
            "sync_files_signal_after_submission",
            &sync_files_signal_after_submission,
        ),
        (
            "drm_formats_list_sampled_modifiers",
            &drm_formats_list_sampled_modifiers,
        ),
        (
            "renderbuffers_draw_into_dmabufs",
            &renderbuffers_draw_into_dmabufs,
        ),
        (
            "renderbuffer_passes_after_a_barrier_are_ordered",
            &renderbuffer_passes_after_a_barrier_are_ordered,
        ),
        (
            "primitives_render_known_pixels",
            &primitives_render_known_pixels,
        ),
        (
            "shadows_mattes_and_meshes_render_known_pixels",
            &shadows_mattes_and_meshes_render_known_pixels,
        ),
        (
            "blur_behind_ignores_transparent_pixels_through_the_stencil",
            &blur_behind_ignores_transparent_pixels_through_the_stencil,
        ),
        (
            "screen_shaders_run_in_the_final_pass",
            &screen_shaders_run_in_the_final_pass,
        ),
    ]);
}
