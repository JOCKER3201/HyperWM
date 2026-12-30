// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit render-core): the
// backend-neutral renderer (src/render/renderer.rs) on Mesa's lavapipe, and the
// adapter of the user's screen shader on Vulkan (docs/PICTURE.md "User screen
// shaders").
//
// - Screen shaders: the GLES interface mapped onto Vulkan bindings, the
//   std140 layout of every kind of loose uniform, the errors of the reader,
//   the adapter and naga, and a compiled module building a pipeline on the
//   renderer's layout.
// - Frames: off-screen (FULL_FAKE) frames into a framebuffer and full frames
//   into the swapchain of an output of hyperwm-backend's headless backend
//   (buffers are exportable lavapipe images), read back and compared with
//   colours computed here; the user's screen shader on the final pass.
// - Damage: damage_monitor, damage_box (per-monitor translation and scale,
//   mirrors, skip_frame_schedule) and damage_region on the monitors' rings.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe the cases
// that need a device print `skipped:` and pass. Files go under
// CARGO_TARGET_TMPDIR only.
//
// Frames end through `end_frame`, which is VkRenderer::end_render without
// the render pass's own walk (`ctx.pass.render`, unit pass-scene): the draws
// here go straight through the renderer's draw API. The case
// `frame_through_the_render_pass` ends a frame with `end_render` itself.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::{Swapchain, SwapchainOptions};
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::buffer::buffer::{
    BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::output::output::IOutput;
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::pass::rect_pass_element::RectData;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::screen_shader::{
    SCREEN_SHADER_PARAMS_BINDING, SCREEN_SHADER_SAMPLER_BINDING, SCREEN_SHADER_SET,
    SCREEN_SHADER_TEXTURE_BINDING, ScreenShaderError, ScreenShaderField, ScreenShaderUniform,
    adapt, compile, read,
};
use hyperwm_compositor::render::shader::{PipelineKey, PreparedShaders, Shader, VertexKind};
use hyperwm_compositor::render::types::{RenderMode, RenderOptions};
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
use hyperwm_drm::fourcc::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR,
};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared, make_shared_cyclic, make_unique,
};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions, vk};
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
                    application_name: "hyperwm-compositor render_core".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

/// A private directory of this target under CARGO_TARGET_TMPDIR.
fn scratch_dir() -> PathBuf {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("render-core-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

thread_local! {
    /// Options a case sets on top of the defaults.
    static OVERRIDES: RefCell<HashMap<String, ConfigData>> = RefCell::new(HashMap::new());
}

/// Sets an option for the rest of the case (`Env` clears the overrides).
fn set_option(name: &str, data: ConfigData) {
    OVERRIDES.with(|o| o.borrow_mut().insert(name.to_owned(), data));
    flush_caches();
}

/// Every option at its default from the option table (src/config/values),
/// except render:cm_enabled, off here so that draws take the paths without
/// colour management, and the overrides of the case.
fn option(name: &str) -> Option<ConfigData> {
    if let Some(data) = OVERRIDES.with(|o| o.borrow().get(name).cloned()) {
        return Some(data);
    }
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

/// The options without a device (the damage cases).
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

/// A configuration-only compositor (no session, no socket) with a private
/// Wayland event loop and the event loop manager (the work buffer pool's
/// expiry timer, the renderer's timers).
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

/// The renderer on lavapipe as the compositor creates it at startup:
/// `G_VULKAN` first, then `G_RENDERER` with the Vulkan backend.
struct Env {
    ctx: Context,
    _options: Options,
    _loop: Loop,
}

impl Env {
    fn new() -> Option<Env> {
        let ctx = context()?;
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
        // The asset initialisation (the lock screen's textures) belongs to unit overlays; frames here
        // draw no asset.
        G_RENDERER.pin().assets_initialised.set(true);
        Some(Env {
            ctx,
            _options: options,
            _loop: event_loop,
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
        let _ = &self.ctx;
    }
}

/// A monitor without an output of `w` x `h` at scale 1 with the default
/// image description; its work buffers are `format`.
fn monitor(name: &str, w: f64, h: f64, format: u32) -> MonitorSp {
    let m: MonitorSp = make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_owned());
    m.position.set(Vector2D::new(0.0, 0.0));
    m.size.set(Vector2D::new(w, h));
    m.pixel_size.set(Vector2D::new(w, h));
    m.transformed_size.set(Vector2D::new(w, h));
    m.scale.set(1.0);
    m.drm_format.set(format);
    m.image_description.set(get_default_image_description());
    m.damage.set_size(&Vector2D::new(w, h));
    m
}

/// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(VkFramebuffer::create("render-core test"), dyn IFramebuffer);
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

/// The four bytes of pixel (`x`, `y`) of a `w` pixels wide image.
fn px(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

/// UNORM: round(c * 255).
fn unorm(c: f32) -> u8 {
    (c * 255.0).round() as u8
}

/// The B8G8R8A8 bytes of an RGBA colour.
fn bgra(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    [unorm(b), unorm(g), unorm(r), unorm(a)]
}

/// The R8G8B8A8 bytes (ABGR8888) of an RGBA colour.
fn rgba(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    [unorm(r), unorm(g), unorm(b), unorm(a)]
}

/// VkRenderer::end_render without the render pass's walk (see the header):
/// the final blit (`VulkanImpl::end`), the end of the session and, as on
/// a software device, the wait for the submission.
fn end_frame(r: &Renderer) {
    let vkimpl = G_VULKAN.pin();
    vkimpl.end(&r.context);
    r.finish_render();
    vkimpl.finish();
}

// ---------------------------------------------------------------------------
// The headless output
// ---------------------------------------------------------------------------

/// A swapchain buffer: an exportable lavapipe image as a dmabuf.
struct TestDmabufBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
    dmabuf: hyperwm_vulkan::Dmabuf,
    _image: hyperwm_vulkan::image::Image,
}

impl Object for TestDmabufBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(TestDmabufBuffer: dyn IBuffer);

impl IBuffer for TestDmabufBuffer {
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

impl TestDmabufBuffer {
    /// The image's pixels, read through a second import of the dmabuf.
    fn read(&self, ctx: &Context) -> Vec<u8> {
        let planes = self.dmabuf.plane_refs();
        let import = self.dmabuf.as_import(&planes);
        let texture =
            hyperwm_vulkan::Texture::from_dmabuf(ctx, &import).expect("an import of the frame");
        let mut out = vec![0u8; (self.dmabuf.width * self.dmabuf.height * 4) as usize];
        texture
            .read_pixels(self.dmabuf.width * 4, &mut out)
            .expect("read-back");
        out
    }
}

/// The headless backend's primary allocator: linear ABGR8888 images of the
/// lavapipe device.
struct TestDmabufAllocator {
    backend: Wp<Backend>,
    ctx: Context,
}

impl Object for TestDmabufAllocator {}
hyperwm_utils::impl_castable!(TestDmabufAllocator: dyn IAllocator);

impl IAllocator for TestDmabufAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let format = if params.format == DRM_FORMAT_INVALID {
            DRM_FORMAT_ABGR8888
        } else {
            params.format
        };
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::SAMPLED;
        let (w, h) = (params.size.x as u32, params.size.y as u32);
        let Ok(image) = hyperwm_vulkan::image::Image::new_exportable(
            &self.ctx,
            w,
            h,
            format,
            &[DRM_FORMAT_MOD_LINEAR],
            usage,
        ) else {
            return Sp::null();
        };
        let Ok(dmabuf) = image.export_dmabuf() else {
            return Sp::null();
        };
        let mut attrs = DmabufAttrs {
            success: true,
            size: params.size,
            format: dmabuf.fourcc,
            modifier: dmabuf.modifier,
            planes: dmabuf.planes.len() as i32,
            ..Default::default()
        };
        for (i, p) in dmabuf.planes.iter().enumerate() {
            attrs.fds[i] = p.fd.as_raw_fd();
            attrs.offsets[i] = p.offset;
            attrs.strides[i] = p.stride;
        }
        let buffer = make_shared(TestDmabufBuffer {
            base: BufferBase::default(),
            attrs,
            dmabuf,
            _image: image,
        });
        buffer.base.size.set(params.size);
        upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> i32 {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

/// A headless backend with one output of `w` x `h` whose swapchain holds
/// two ABGR8888 buffers, and its monitor.
struct Headless {
    _backend: Sp<Backend>,
    output: Sp<dyn IOutput>,
    monitor: MonitorSp,
}

impl Headless {
    fn new(ctx: &Context, w: f64, h: f64) -> Option<Headless> {
        if !ctx.extensions().dmabuf {
            skip("VK_EXT_external_memory_dma_buf");
            return None;
        }
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Headless,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            &BackendOptions::default(),
        );
        assert!(backend.valid());
        let c = ctx.clone();
        let allocator = make_shared_cyclic::<TestDmabufAllocator>(|_| TestDmabufAllocator {
            backend: backend.downgrade(),
            ctx: c,
        });
        backend
            .primary_allocator
            .set(upcast!(allocator, dyn IAllocator));

        let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
        let sink = outputs.clone();
        let _new_output = backend
            .events
            .new_output
            .listen(move |o| sink.borrow_mut().push(o.clone()));
        let headless = backend.get_implementations()[0].clone();
        assert!(headless.create_output("HEADLESS-1"));
        let output = outputs.borrow().last().cloned().expect("newOutput");

        output.output_base().state.set_format(DRM_FORMAT_ABGR8888);
        let swapchain = output.output_base().swapchain.get();
        assert!(swapchain.reconfigure(&SwapchainOptions {
            length: 2,
            size: Vector2D::new(w, h),
            format: DRM_FORMAT_ABGR8888,
            scanout: false,
            ..Default::default()
        }));

        let m: MonitorSp = make_shared(Monitor::new(output.clone()));
        m.self_.set(m.downgrade());
        m.name.set("HEADLESS-1".to_owned());
        m.id.set(2);
        m.position.set(Vector2D::new(0.0, 0.0));
        m.pixel_size.set(Vector2D::new(w, h));
        m.scale.set(1.0);
        // The default rule (scale 1, no transform, sRGB): the sizes, the output
        // projection matrices and the damage ring's size.
        assert!(m.apply_monitor_rule_soft(MonitorRule::default()));
        assert_eq!(m.transformed_size.get(), Vector2D::new(w, h));
        m.image_description.set(get_default_image_description());
        Some(Headless {
            _backend: backend,
            output,
            monitor: m,
        })
    }

    /// Renders one frame of the monitor into the next swapchain buffer
    /// (RenderMode::Normal, the buffer age from the swapchain) with `draw`,
    /// and returns that buffer.
    fn frame(&self, draw: impl FnOnce(&Renderer)) -> Sp<TestDmabufBuffer> {
        let r = G_RENDERER.pin();
        let mut damage = Region::default();
        assert!(r.begin_render(
            &self.monitor,
            &mut damage,
            RenderMode::Normal,
            Sp::null(),
            Sp::null(),
            false,
            &RenderOptions::default(),
            None,
        ));
        let buffer = dynamic_pointer_cast::<TestDmabufBuffer, _>(&r.context.current_buffer.get());
        assert!(buffer.valid(), "the frame draws into a swapchain buffer");
        draw(&r);
        end_frame(&r);
        buffer
    }
}

// ---------------------------------------------------------------------------
// Screen shaders: the adapter
// ---------------------------------------------------------------------------

const INVERT_300: &str = "#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
in vec2 v_texcoord;
uniform sampler2D tex;
out vec4 fragColor;
void main() {
    vec4 c = texture(tex, v_texcoord);
    fragColor = vec4(1.0 - c.rgb, c.a);
}
";

fn field(uniform: ScreenShaderUniform, offset: u32, size: u32) -> ScreenShaderField {
    ScreenShaderField {
        uniform,
        offset,
        size,
    }
}

fn adapted(source: &str) -> hyperwm_compositor::render::screen_shader::AdaptedScreenShader {
    adapt(source).unwrap_or_else(|e| panic!("{e}"))
}

fn adapt_error(source: &str) -> String {
    match adapt(source) {
        Err(ScreenShaderError::Adapt(message)) => message,
        other => panic!("expected an adapter error, got {other:?}"),
    }
}

fn screen_shader_maps_the_gles_interface_onto_vulkan_bindings() {
    let a = adapted(INVERT_300);
    let s = &a.source;
    assert!(s.starts_with("#version 450\n"), "{s}");
    assert!(!s.contains("#version 300"), "{s}");
    assert!(
        !s.contains("#extension"),
        "GLES extensions are dropped: {s}"
    );
    assert!(
        s.contains("precision highp float;"),
        "precision statements stay: {s}"
    );
    assert!(
        s.contains("layout(location = 0) in vec2 v_texcoord;"),
        "{s}"
    );
    assert!(
        s.contains("layout(location = 0) out vec4 fragColor;"),
        "{s}"
    );
    assert!(s.contains(&format!(
        "layout(set = {SCREEN_SHADER_SET}, binding = {SCREEN_SHADER_TEXTURE_BINDING}) uniform texture2D hyperwm_ss_texture;"
    )));
    assert!(s.contains(&format!(
        "layout(set = {SCREEN_SHADER_SET}, binding = {SCREEN_SHADER_SAMPLER_BINDING}) uniform sampler hyperwm_ss_sampler;"
    )));
    assert!(
        s.contains("#define tex sampler2D(hyperwm_ss_texture, hyperwm_ss_sampler)"),
        "{s}"
    );
    assert!(!s.contains("uniform sampler2D"), "{s}");
    // No loose uniform: no block.
    assert!(!s.contains("hyperwm_ss_params"), "{s}");
    assert!(a.fields.is_empty());
    assert_eq!(a.block_size, 0);
    // The function bodies are kept as written.
    assert!(s.contains("fragColor = vec4(1.0 - c.rgb, c.a);"), "{s}");
    // Bindings of render::vk::shader_layouts' draw set.
    assert_eq!((SCREEN_SHADER_SET, SCREEN_SHADER_PARAMS_BINDING), (1, 0));
    assert_eq!(
        (SCREEN_SHADER_TEXTURE_BINDING, SCREEN_SHADER_SAMPLER_BINDING),
        (1, 5)
    );
}

fn screen_shader_lays_scalar_vector_and_matrix_uniforms_out_as_std140() {
    // std140: scalars 4/4, vec2 8/8, vec3 12/16, vec4 16/16, mat_n N columns of
    // 16 bytes; every member at the next multiple of its alignment; the block
    // rounded up to 16.
    let a = adapted(
        "#version 300 es
precision highp float;
uniform float time;          // 0
uniform vec2 fullSize;       // 8
uniform vec3 tint;           // 16 (12 bytes)
uniform float pointer_size;  // 28
uniform vec4 extra;          // 32
uniform mat3 proj;           // 48 (48 bytes)
uniform int wl_output;       // 96
uniform mat2 m2;             // 112 (32 bytes)
uniform uint flags;          // 144
uniform ivec2 iv;            // 152
uniform mat4x2 m42;          // 160 (64 bytes)
out vec4 fragColor;
void main() { fragColor = vec4(time); }
",
    );
    assert_eq!(
        a.fields,
        vec![
            field(ScreenShaderUniform::Time, 0, 4),
            field(ScreenShaderUniform::FullSize, 8, 8),
            field(ScreenShaderUniform::PointerSize, 28, 4),
            field(ScreenShaderUniform::Proj, 48, 48),
            field(ScreenShaderUniform::WlOutput, 96, 4),
        ]
    );
    assert_eq!(a.block_size, 224);
    let s = &a.source;
    assert!(s.contains(&format!(
        "layout(set = {SCREEN_SHADER_SET}, binding = {SCREEN_SHADER_PARAMS_BINDING}, std140) uniform hyperwm_ss_params {{\n"
    )));
    // Declaration order is kept inside the block.
    let order = [
        "float time;",
        "vec2 fullSize;",
        "vec3 tint;",
        "float pointer_size;",
        "vec4 extra;",
        "mat3 proj;",
        "int wl_output;",
        "mat2 m2;",
        "uint flags;",
        "ivec2 iv;",
        "mat4x2 m42;",
    ];
    let mut at = 0;
    for decl in order {
        let found = s[at..]
            .find(decl)
            .unwrap_or_else(|| panic!("{decl} in order: {s}"));
        at += found + decl.len();
    }
}

fn screen_shader_lays_arrays_out_with_a_sixteen_byte_stride() {
    let a = adapted(
        "#version 320 es
precision highp float;
uniform float pointer_switch_time;
uniform vec2 pointer_pressed_positions[16];
uniform float pointer_pressed_times[16];
uniform int pointer_pressed_killed;
out vec4 o;
void main() { o = vec4(pointer_pressed_positions[0], pointer_pressed_times[1], 1.0); }
",
    );
    assert_eq!(
        a.fields,
        vec![
            field(ScreenShaderUniform::PointerSwitchTime, 0, 4),
            field(ScreenShaderUniform::PointerPressedPositions, 16, 256),
            field(ScreenShaderUniform::PointerPressedTimes, 272, 256),
            field(ScreenShaderUniform::PointerPressedKilled, 528, 4),
        ]
    );
    assert_eq!(a.block_size, 544);
    assert!(a.source.contains("vec2 pointer_pressed_positions[16];"));
    assert!(a.source.contains("float pointer_pressed_times[16];"));
}

fn screen_shader_stores_bools_as_ints_behind_a_macro() {
    let a = adapted(
        "#version 300 es
precision highp float;
uniform bool pointer_hidden;
uniform bool pointer_pressed_touched[4];
uniform float pointer_killing;
out vec4 o;
void main() { o = vec4(pointer_hidden ? 1.0 : 0.0); }
",
    );
    let s = &a.source;
    assert!(
        s.contains("    int hyperwm_ss_bool_pointer_hidden;\n"),
        "{s}"
    );
    assert!(
        s.contains("#define pointer_hidden (hyperwm_ss_bool_pointer_hidden != 0)\n"),
        "{s}"
    );
    // An array keeps the ints (an element compares against 0 where it is read).
    assert!(
        s.contains("    int hyperwm_ss_bool_pointer_pressed_touched[4];\n"),
        "{s}"
    );
    assert!(
        s.contains("#define pointer_pressed_touched hyperwm_ss_bool_pointer_pressed_touched\n"),
        "{s}"
    );
    assert_eq!(
        a.fields,
        vec![
            field(ScreenShaderUniform::PointerHidden, 0, 4),
            field(ScreenShaderUniform::PointerPressedTouched, 16, 64),
            field(ScreenShaderUniform::PointerKilling, 80, 4),
        ]
    );
    assert_eq!(a.block_size, 96);
}

fn screen_shader_knows_every_interface_name_and_keeps_unknown_uniforms() {
    let names = [
        ("proj", "mat3", ScreenShaderUniform::Proj),
        ("fullSize", "vec2", ScreenShaderUniform::FullSize),
        ("screen_size", "vec2", ScreenShaderUniform::FullSize),
        ("screenSize", "vec2", ScreenShaderUniform::FullSize),
        (
            "fullSizeUntransformed",
            "vec2",
            ScreenShaderUniform::FullSizeUntransformed,
        ),
        ("time", "float", ScreenShaderUniform::Time),
        ("wl_output", "int", ScreenShaderUniform::WlOutput),
        (
            "pointer_position",
            "vec2",
            ScreenShaderUniform::PointerPosition,
        ),
        ("pointer_shape", "int", ScreenShaderUniform::PointerShape),
        (
            "pointer_switch_time",
            "float",
            ScreenShaderUniform::PointerSwitchTime,
        ),
        (
            "pointer_shape_previous",
            "int",
            ScreenShaderUniform::PointerShapePrevious,
        ),
        (
            "pointer_pressed_positions",
            "vec2",
            ScreenShaderUniform::PointerPressedPositions,
        ),
        ("pointer_hidden", "int", ScreenShaderUniform::PointerHidden),
        (
            "pointer_killing",
            "int",
            ScreenShaderUniform::PointerKilling,
        ),
        (
            "pointer_pressed_times",
            "float",
            ScreenShaderUniform::PointerPressedTimes,
        ),
        (
            "pointer_pressed_killed",
            "int",
            ScreenShaderUniform::PointerPressedKilled,
        ),
        (
            "pointer_pressed_touched",
            "int",
            ScreenShaderUniform::PointerPressedTouched,
        ),
        (
            "pointer_inactive_timeout",
            "float",
            ScreenShaderUniform::PointerInactiveTimeout,
        ),
        (
            "pointer_last_active",
            "float",
            ScreenShaderUniform::PointerLastActive,
        ),
        ("pointer_size", "float", ScreenShaderUniform::PointerSize),
    ];
    for (name, ty, uniform) in names {
        let a = adapted(&format!(
            "#version 300 es\nuniform {ty} {name};\nout vec4 o;\nvoid main() {{ o = vec4(1.0); }}\n"
        ));
        assert_eq!(a.fields.len(), 1, "{name}");
        assert_eq!(a.fields[0].uniform, uniform, "{name}");
        assert_eq!(a.fields[0].offset, 0, "{name}");
    }
    // A name outside the interface stays in the block (zero, as an unset GLES uniform) without a field.
    let a = adapted(
        "#version 300 es\nuniform float mine;\nuniform float time;\nout vec4 o;\nvoid main() { o = vec4(mine); }\n",
    );
    assert_eq!(a.fields, vec![field(ScreenShaderUniform::Time, 4, 4)]);
    assert!(a.source.contains("    float mine;\n"));
    assert_eq!(a.block_size, 16);
    // `tex` is used by every screen shader; the others only when declared.
    let compiled = compile("#version 300 es\nprecision highp float;\nin vec2 v_texcoord;\nuniform sampler2D tex;\nuniform float time;\nout vec4 o;\nvoid main() { o = texture(tex, v_texcoord) * time; }\n")
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(compiled.uses(ScreenShaderUniform::Tex));
    assert!(compiled.uses(ScreenShaderUniform::Time));
    assert!(!compiled.uses(ScreenShaderUniform::PointerPosition));
    assert_eq!(
        ScreenShaderUniform::PointerPosition.name(),
        "pointer_position"
    );
    assert!(ScreenShaderUniform::REQUIRE_NO_DAMAGE.contains(&ScreenShaderUniform::Time));
    assert!(!ScreenShaderUniform::REQUIRE_NO_DAMAGE.contains(&ScreenShaderUniform::FullSize));
}

fn screen_shader_declarations_comments_and_locations() {
    let a = adapted(
        "#version 300 es
// uniform float time;
/* uniform vec2 fullSize;
   uniform float pointer_size; */
precision mediump float;
layout(location = 3) out highp vec4 fragColor;
in mediump vec2 v_texcoord;
in vec4 v_color;
in vec2 v_extra, v_more;
uniform float pointer_last_active, pointer_inactive_timeout;
void main() { fragColor = v_color * vec4(v_texcoord, v_extra + v_more); }
",
    );
    let s = &a.source;
    assert_eq!(
        a.fields,
        vec![
            field(ScreenShaderUniform::PointerLastActive, 0, 4),
            field(ScreenShaderUniform::PointerInactiveTimeout, 4, 4),
        ],
        "commented-out uniforms are not declared"
    );
    assert!(
        s.contains("layout(location = 0) out vec4 fragColor;"),
        "a layout of the user's own is replaced: {s}"
    );
    assert!(
        s.contains("layout(location = 0) in vec2 v_texcoord;"),
        "{s}"
    );
    assert!(s.contains("layout(location = 1) in vec4 v_color;"), "{s}");
    assert!(s.contains("layout(location = 2) in vec2 v_extra;"), "{s}");
    assert!(s.contains("layout(location = 3) in vec2 v_more;"), "{s}");
    // `const in` parameters keep `in` (naga takes no `const` there); other `const`s stay.
    let a = adapted(
        "#version 300 es\nconst float k = 2.0;\nfloat f(const in float x, const  in vec2 constant_in) { return x * k; }\nout vec4 o;\nvoid main() { o = vec4(f(1.0, vec2(0.0))); }\n",
    );
    assert!(a.source.contains("const float k = 2.0;"), "{}", a.source);
    assert!(
        a.source
            .contains("float f(in float x, in vec2 constant_in)"),
        "{}",
        a.source
    );
    // Without a version line the adapted source still starts with one.
    let a = adapted("precision highp float;\nout vec4 o;\nvoid main() { o = vec4(1.0); }\n");
    assert!(a.source.starts_with("#version 450\n"));
    assert_eq!(a.source.matches("#version").count(), 1);
}

fn screen_shader_rejects_what_has_no_vulkan_mapping() {
    assert_eq!(
        adapt_error("#version 300 es\nuniform Params { float x; };\nvoid main() {}\n"),
        "uniform blocks are not supported in screen shaders"
    );
    assert_eq!(
        adapt_error("#version 300 es\nuniform float x = 1.0;\nvoid main() {}\n"),
        "uniform initializers are not supported in screen shaders"
    );
    assert_eq!(
        adapt_error("#version 300 es\n#define N 4\nuniform float x[N];\nvoid main() {}\n"),
        "the size of the uniform array 'x' must be an integer literal"
    );
    assert_eq!(
        adapt_error("#version 300 es\nuniform sampler3D lut;\nvoid main() {}\n"),
        "the uniform 'lut' has the unsupported type 'sampler3D'"
    );
    assert_eq!(
        ScreenShaderError::Adapt("x".to_owned()).to_string(),
        "Screen shader: x",
        "the error overlay's message"
    );
}

fn screen_shader_reports_naga_errors() {
    let err = compile("#version 300 es\nout vec4 o;\nvoid main() { o = vec4(1.0) + ; }\n")
        .expect_err("a syntax error");
    let ScreenShaderError::Compile(message) = &err else {
        panic!("expected a compile error, got {err:?}");
    };
    assert!(!message.is_empty());
    assert!(err.to_string().starts_with("Screen shader: "));
    // A type error that parses: validation or the frontend reports it.
    assert!(matches!(
        compile("#version 300 es\nout vec4 o;\nvoid main() { o = vec3(1.0); }\n"),
        Err(ScreenShaderError::Compile(_))
    ));
}

fn screen_shader_compiles_gles_style_shaders_to_spirv() {
    for source in [
        INVERT_300,
        // a 3.20 shader using the pointer and time uniforms
        "#version 320 es
precision highp float;
in vec2 v_texcoord;
uniform sampler2D tex;
uniform float time;
uniform vec2 pointer_position;
uniform vec2 fullSize;
uniform bool pointer_hidden;
uniform vec2 pointer_pressed_positions[16];
uniform float pointer_pressed_times[16];
uniform int pointer_shape;
out vec4 fragColor;
void main() {
    vec4 pixColor = texture(tex, v_texcoord);
    float d = distance(v_texcoord * fullSize, pointer_position);
    float ring = pointer_hidden ? 0.0 : smoothstep(24.0, 20.0, d) * (0.5 + 0.5 * sin(time));
    for (int i = 0; i < 16; i++) {
        ring += step(distance(v_texcoord * fullSize, pointer_pressed_positions[i]), 8.0) * pointer_pressed_times[i];
    }
    fragColor = vec4(mix(pixColor.rgb, vec3(1.0, 0.0, 0.0), clamp(ring, 0.0, 1.0)), pixColor.a) + float(pointer_shape) * 0.0;
}
",
        // the classic blue light filter (a matrix and helper functions)
        "#version 300 es
precision mediump float;
in vec2 v_texcoord;
uniform sampler2D tex;
out vec4 fragColor;
const float temperature = 2600.0;
const float temperatureStrength = 1.0;
#define WithQuickAndDirtyLuminancePreservation
const float LuminancePreservationFactor = 1.0;
vec3 colorTemperatureToRGB(const in float temperature) {
    mat3 m = (temperature <= 6500.0) ? mat3(vec3(0.0, -2902.1955373783176, -8257.7997278925690),
                                            vec3(0.0, 1669.5803561666639, 2575.2827530017594),
                                            vec3(1.0, 1.3302673723350029, 1.8993753891711275))
                                     : mat3(vec3(1745.0425298314172, 1216.6168361476490, -8257.7997278925690),
                                            vec3(-2666.3474220535695, -2173.1012343082230, 2575.2827530017594),
                                            vec3(0.55995389139931482, 0.70381203140554553, 1.8993753891711275));
    return mix(clamp(vec3(m[0] / (vec3(clamp(temperature, 1000.0, 40000.0)) + m[1]) + m[2]), vec3(0.0), vec3(1.0)),
               vec3(1.0), smoothstep(1000.0, 0.0, temperature));
}
void main() {
    vec4 pixColor = texture(tex, v_texcoord);
    vec3 color = vec3(pixColor[0], pixColor[1], pixColor[2]);
#ifdef WithQuickAndDirtyLuminancePreservation
    color *= mix(1.0, dot(color, vec3(0.2126, 0.7152, 0.0722)) / max(dot(color, vec3(0.2126, 0.7152, 0.0722)), 1e-5),
                 LuminancePreservationFactor);
#endif
    color = mix(color, color * colorTemperatureToRGB(temperature), temperatureStrength);
    fragColor = vec4(color, pixColor[3]);
}
",
    ] {
        let compiled = compile(source).unwrap_or_else(|e| panic!("{e}\n{source}"));
        assert_eq!(compiled.spirv.first(), Some(&0x0723_0203), "SPIR-V magic");
    }
}

fn screen_shader_reader_checks_the_path() {
    let dir = scratch_dir().join("reader");
    std::fs::create_dir_all(&dir).expect("directory");
    assert_eq!(
        read(&dir.join("missing.frag")),
        Err(ScreenShaderError::NotRegularFile)
    );
    assert_eq!(read(&dir), Err(ScreenShaderError::NotRegularFile));
    let file = dir.join("shader.frag");
    std::fs::write(&file, INVERT_300).expect("shader file");
    assert_eq!(read(&file).as_deref(), Ok(INVERT_300));
    assert_eq!(
        ScreenShaderError::NotRegularFile.to_string(),
        "Screen shader parser: Screen shader path is not a regular file"
    );
    assert_eq!(
        ScreenShaderError::Open.to_string(),
        "Screen shader parser: Failed to open screen shader"
    );
    assert_eq!(
        ScreenShaderError::CheckPath("denied".to_owned()).to_string(),
        "Screen shader parser: Failed to check screen shader path: denied"
    );
}

fn screen_shader_module_builds_a_pipeline_on_the_renderer_layout() {
    let Some(env) = Env::new() else { return };
    let shaders = PreparedShaders::new(&env.ctx).expect("the vertex modules");
    let compiled = compile(
        "#version 300 es
precision highp float;
in vec2 v_texcoord;
uniform sampler2D tex;
uniform float time;
uniform vec2 fullSize;
uniform bool pointer_hidden;
uniform vec2 pointer_pressed_positions[16];
out vec4 fragColor;
void main() {
    fragColor = texture(tex, v_texcoord) * (pointer_hidden ? time : fullSize.x) + vec4(pointer_pressed_positions[3], 0.0, 0.0);
}
",
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let shader = Shader::new(&env.ctx, "screen shader", &compiled.spirv).expect("a module");
    let key = PipelineKey {
        vertex: VertexKind::Quad,
        colors: [vk::Format::B8G8R8A8_UNORM, vk::Format::B8G8R8A8_UNORM],
        color_count: 1,
        write_second: false,
        ds: vk::Format::UNDEFINED,
        blend: false,
        color_write: true,
    };
    let layout = G_VULKAN.pin().pipeline_layout();
    assert!(
        shader.pipeline(&key, shaders.tex_vert, layout).is_some(),
        "the screen shader builds a pipeline"
    );
}

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

fn fake_frame_draws_a_clear_and_a_rectangle() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("FAKE-1", 16.0, 16.0, DRM_FORMAT_ARGB8888);
    let fb = framebuffer(16, 16);
    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 16.0, 16.0);
    assert!(r.begin_full_fake_render(&m, &mut damage, fb.clone()));
    assert!(r.context.active());
    assert_eq!(r.context.mode.get(), RenderMode::FullFake);
    let full = Region::from_rect(0.0, 0.0, 16.0, 16.0);
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(1.0, 0.0, 0.0, 1.0),
        },
        &full,
    );
    r.draw_rect(
        &r.context,
        &RectData {
            box_: CBox::new(4.0, 4.0, 8.0, 8.0),
            color: ColorRgba::new(0.0, 1.0, 0.0, 1.0),
            ..Default::default()
        },
        &full,
    );
    end_frame(&r);
    assert!(!r.context.active(), "the session ends with the frame");

    let data = read_framebuffer(&fb);
    let red = bgra(1.0, 0.0, 0.0, 1.0);
    let green = bgra(0.0, 1.0, 0.0, 1.0);
    for (x, y, expected) in [
        (0, 0, red),
        (15, 15, red),
        (3, 8, red),
        (4, 4, green),
        (11, 11, green),
        (8, 8, green),
        (12, 12, red),
        (12, 4, red),
    ] {
        assert_eq!(px(&data, 16, x, y), expected, "pixel ({x}, {y})");
    }
}

fn fake_frame_draws_only_its_damage() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("FAKE-1", 16.0, 8.0, DRM_FORMAT_ARGB8888);
    let fb = framebuffer(16, 8);
    let r = G_RENDERER.pin();
    // The left half is damaged: the clear covers it, the work buffer
    // (cleared to transparent once) shows through on the right.
    let mut damage = Region::from_rect(0.0, 0.0, 8.0, 8.0);
    assert!(r.begin_full_fake_render(&m, &mut damage, fb.clone()));
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 1.0, 1.0),
        },
        &Region::from_rect(0.0, 0.0, 16.0, 8.0),
    );
    end_frame(&r);
    let data = read_framebuffer(&fb);
    assert_eq!(px(&data, 16, 0, 0), bgra(0.0, 0.0, 1.0, 1.0));
    assert_eq!(px(&data, 16, 7, 7), bgra(0.0, 0.0, 1.0, 1.0));
    assert_eq!(px(&data, 16, 8, 0), [0, 0, 0, 0]);
    assert_eq!(px(&data, 16, 15, 7), [0, 0, 0, 0]);
}

fn begin_is_refused_while_a_frame_is_open() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("FAKE-1", 8.0, 8.0, DRM_FORMAT_ARGB8888);
    let fb = framebuffer(8, 8);
    let other = framebuffer(8, 8);
    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 8.0, 8.0);
    assert!(r.begin_full_fake_render(&m, &mut damage, fb.clone()));
    let mut damage2 = Region::from_rect(0.0, 0.0, 8.0, 8.0);
    assert!(
        !r.begin_full_fake_render(&m, &mut damage2, other.clone()),
        "one session at a time"
    );
    assert!(!r.begin_render_to_buffer(&m, &mut damage2, Sp::null(), true));
    assert_eq!(
        r.context.data.borrow().out_fb,
        fb,
        "the open frame keeps its target"
    );
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(1.0, 1.0, 1.0, 1.0),
        },
        &damage,
    );
    end_frame(&r);
    assert_eq!(
        px(&read_framebuffer(&fb), 8, 3, 3),
        bgra(1.0, 1.0, 1.0, 1.0)
    );
    // A new frame begins once the old one ended.
    let mut damage3 = Region::from_rect(0.0, 0.0, 8.0, 8.0);
    assert!(r.begin_full_fake_render(&m, &mut damage3, other.clone()));
    r.abort_render();
    assert!(!r.context.active(), "abortRender ends the session");
}

fn headless_frame_draws_into_the_swapchain_buffer() {
    let Some(env) = Env::new() else { return };
    let Some(h) = Headless::new(&env.ctx, 8.0, 4.0) else {
        return;
    };
    let first = h.frame(|r| {
        // The new monitor's ring is damaged entirely (set_size), so the whole buffer is drawn.
        assert_eq!(
            r.context.data.borrow().damage,
            Region::from_rect(0.0, 0.0, 8.0, 4.0)
        );
        r.draw_clear(
            &r.context,
            &ClearData {
                color: ColorRgba::new(1.0, 0.0, 0.0, 1.0),
            },
            &Region::default(),
        );
        r.draw_rect(
            &r.context,
            &RectData {
                box_: CBox::new(0.0, 0.0, 2.0, 4.0),
                color: ColorRgba::new(0.0, 0.0, 1.0, 1.0),
                ..Default::default()
            },
            &Region::from_rect(0.0, 0.0, 8.0, 4.0),
        );
    });
    let data = first.read(&env.ctx);
    // ABGR8888 is R, G, B, A in memory.
    assert_eq!(px(&data, 8, 0, 0), rgba(0.0, 0.0, 1.0, 1.0));
    assert_eq!(px(&data, 8, 1, 3), rgba(0.0, 0.0, 1.0, 1.0));
    assert_eq!(px(&data, 8, 2, 0), rgba(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 7, 3), rgba(1.0, 0.0, 0.0, 1.0));

    // The ring committed the frame: the next one rotates to the second buffer.
    assert!(!h.monitor.damage.has_changed());
    let second = h.frame(|r| {
        r.draw_clear(
            &r.context,
            &ClearData {
                color: ColorRgba::new(0.0, 1.0, 0.0, 1.0),
            },
            &Region::default(),
        );
    });
    assert!(second != first, "the swapchain rotates");
    let data = second.read(&env.ctx);
    // The second buffer is new (age 0, HyperWM): it is repainted whole.
    assert_eq!(px(&data, 8, 0, 0), rgba(0.0, 1.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 7, 3), rgba(0.0, 1.0, 0.0, 1.0));
    let _ = &h.output;
}

/// HyperWM: a swapchain buffer drawn for the first time is repainted whole,
/// even when nothing on the output changed (the damage ring is quiet), so its
/// uninitialised memory never reaches the screen.
fn headless_frame_repaints_a_new_buffer_whole() {
    let Some(env) = Env::new() else { return };
    let Some(h) = Headless::new(&env.ctx, 8.0, 4.0) else {
        return;
    };
    let full = Region::from_rect(0.0, 0.0, 8.0, 4.0);
    let damage_of = |h: &Headless| {
        let seen = Rc::new(RefCell::new(Region::default()));
        let sink = seen.clone();
        let buffer = h.frame(move |r| {
            *sink.borrow_mut() = r.context.data.borrow().damage.clone();
            r.draw_clear(
                &r.context,
                &ClearData {
                    color: ColorRgba::new(0.0, 1.0, 0.0, 1.0),
                },
                &Region::default(),
            );
        });
        let damage = seen.borrow().clone();
        (damage, buffer)
    };

    // Six frames with an unchanged scene leave the ring's history empty
    // (three previous entries, two buffers).
    for _ in 0..6 {
        let _ = damage_of(&h);
    }
    let (quiet, _) = damage_of(&h);
    assert!(
        quiet.empty(),
        "an old buffer with an unchanged scene draws nothing"
    );

    // Growing the swapchain adds one new buffer. After the seven frames above
    // the last handed-out index is 1, so index 2 (the new buffer) comes next.
    let swapchain = h.output.output_base().swapchain.get();
    assert!(swapchain.reconfigure(&SwapchainOptions {
        length: 3,
        size: Vector2D::new(8.0, 4.0),
        format: DRM_FORMAT_ABGR8888,
        scanout: false,
        ..Default::default()
    }));
    let (fresh, buffer) = damage_of(&h);
    assert_eq!(fresh, full, "the new buffer is repainted whole");
    let data = buffer.read(&env.ctx);
    assert_eq!(px(&data, 8, 0, 0), rgba(0.0, 1.0, 0.0, 1.0));
    assert_eq!(px(&data, 8, 7, 3), rgba(0.0, 1.0, 0.0, 1.0));

    // The old buffers keep their contents and draw only what changed.
    let (next, _) = damage_of(&h);
    assert!(next.empty());
}

fn headless_frame_applies_the_screen_shader() {
    let Some(env) = Env::new() else { return };
    let Some(h) = Headless::new(&env.ctx, 8.0, 4.0) else {
        return;
    };
    let dir = scratch_dir().join("screen-shader");
    std::fs::create_dir_all(&dir).expect("directory");

    // The inversion: red becomes cyan.
    let invert = dir.join("invert.frag");
    std::fs::write(&invert, INVERT_300).expect("shader file");
    set_option(
        "decoration:screen_shader",
        ConfigData::String(invert.display().to_string()),
    );
    let r = G_RENDERER.pin();
    r.reload_screen_shader.set(true);
    let buffer = h.frame(|r| {
        r.draw_clear(
            &r.context,
            &ClearData {
                color: ColorRgba::new(1.0, 0.0, 0.0, 1.0),
            },
            &Region::default(),
        );
    });
    assert!(
        !r.reload_screen_shader.get(),
        "begin applies the shader once"
    );
    let data = buffer.read(&env.ctx);
    assert_eq!(px(&data, 8, 0, 0), rgba(0.0, 1.0, 1.0, 1.0));
    assert_eq!(px(&data, 8, 7, 3), rgba(0.0, 1.0, 1.0, 1.0));

    // The block: `fullSize` at offset 8 after `time` (std140), `wl_output` at 16.
    let uniforms = dir.join("uniforms.frag");
    std::fs::write(
        &uniforms,
        "#version 300 es
precision highp float;
in vec2 v_texcoord;
uniform sampler2D tex;
uniform float time;
uniform vec2 fullSize;
uniform int wl_output;
out vec4 fragColor;
void main() {
    fragColor = vec4(fullSize.x / 255.0, fullSize.y / 255.0, float(wl_output + 3) / 255.0, 1.0) + texture(tex, v_texcoord) * 0.0;
}
",
    )
    .expect("shader file");
    set_option(
        "decoration:screen_shader",
        ConfigData::String(uniforms.display().to_string()),
    );
    r.reload_screen_shader.set(true);
    h.monitor.damage.damage_entire();
    let buffer = h.frame(|r| {
        r.draw_clear(
            &r.context,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 1.0),
            },
            &Region::default(),
        );
    });
    let data = buffer.read(&env.ctx);
    // wl_output is the monitor's id (2): 2 + 3.
    assert_eq!(px(&data, 8, 0, 0), [8, 4, 5, 255]);
    assert_eq!(px(&data, 8, 5, 2), [8, 4, 5, 255]);

    // No shader: the frame is drawn as it is.
    set_option(
        "decoration:screen_shader",
        ConfigData::String(String::new()),
    );
    r.reload_screen_shader.set(true);
    h.monitor.damage.damage_entire();
    let buffer = h.frame(|r| {
        r.draw_clear(
            &r.context,
            &ClearData {
                color: ColorRgba::new(1.0, 0.0, 0.0, 1.0),
            },
            &Region::default(),
        );
    });
    assert_eq!(
        px(&buffer.read(&env.ctx), 8, 4, 1),
        rgba(1.0, 0.0, 0.0, 1.0)
    );
}

/// A frame ended by `end_render`: the elements added to the frame's render
/// pass are drawn by the pass (unit pass-scene's render pass `render`).
fn frame_through_the_render_pass() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("FAKE-1", 8.0, 8.0, DRM_FORMAT_ARGB8888);
    let fb = framebuffer(8, 8);
    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 8.0, 8.0);
    assert!(r.begin_full_fake_render(&m, &mut damage, fb.clone()));
    Renderer::add_pass_element(
        &r.context,
        upcast!(
            make_unique(ClearPassElement::new(ClearData {
                color: ColorRgba::new(0.0, 1.0, 0.0, 1.0)
            })),
            dyn IPassElement
        ),
    );
    let result = r.end_render(None);
    assert_eq!(result.final_damage, Region::from_rect(0.0, 0.0, 8.0, 8.0));
    G_VULKAN.pin().finish();
    assert_eq!(
        px(&read_framebuffer(&fb), 8, 4, 4),
        bgra(0.0, 1.0, 0.0, 1.0)
    );
}

/// The temporary framebuffer scope restores what was bound before it,
/// the framebuffer and the exact viewport, as the framebuffer binding guard
/// does: a draw after the scope lands in the old framebuffer, inside the
/// viewport that was set before the scope (a quarter of the target), not in
/// a viewport reset to the whole framebuffer.
fn temp_framebuffer_scope_restores_the_binding_and_viewport() {
    let Some(_env) = Env::new() else { return };
    let m = monitor("FAKE-1", 16.0, 16.0, DRM_FORMAT_ARGB8888);
    let fb = framebuffer(16, 16);
    let other = framebuffer(16, 16);
    let r = G_RENDERER.pin();
    let full = Region::from_rect(0.0, 0.0, 16.0, 16.0);
    let mut damage = full.copy();
    assert!(r.begin_full_fake_render(&m, &mut damage, fb.clone()));
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 1.0),
        },
        &full,
    );
    G_VULKAN.pin().set_viewport(0, 0, 8, 8);
    {
        let _scope = r.bind_temp_fb(&r.context, other.clone());
        assert_eq!(
            r.context.data.borrow().current_fb,
            other,
            "the scope binds its framebuffer"
        );
    }
    assert_eq!(
        r.context.data.borrow().current_fb,
        fb,
        "the old framebuffer is current again"
    );
    // A rectangle over the whole target, drawn through the restored viewport.
    r.draw_rect(
        &r.context,
        &RectData {
            box_: CBox::new(0.0, 0.0, 16.0, 16.0),
            color: ColorRgba::new(1.0, 0.0, 0.0, 1.0),
            ..Default::default()
        },
        &full,
    );
    end_frame(&r);
    let data = read_framebuffer(&fb);
    let red = bgra(1.0, 0.0, 0.0, 1.0);
    let black = bgra(0.0, 0.0, 0.0, 1.0);
    // One quadrant (the 8 x 8 viewport) is red, the other three stay black.
    let quadrants = [(4, 4), (12, 4), (4, 12), (12, 12)];
    let reds = quadrants
        .iter()
        .filter(|(x, y)| px(&data, 16, *x, *y) == red)
        .count();
    let blacks = quadrants
        .iter()
        .filter(|(x, y)| px(&data, 16, *x, *y) == black)
        .count();
    assert_eq!(
        (reds, blacks),
        (1, 3),
        "the draw is confined to the restored 8 x 8 viewport"
    );
}

// ---------------------------------------------------------------------------
// Damage
// ---------------------------------------------------------------------------

/// Registers monitors in `monitor_state()` (as monitor.added does) for
/// the rest of the case.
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

/// A renderer without a backend (the damage functions use none).
struct BareRenderer {
    _options: Options,
}

impl BareRenderer {
    fn new() -> BareRenderer {
        let options = Options::new();
        G_RENDERER.set(make_unique(Renderer::default()));
        BareRenderer { _options: options }
    }
}

impl Drop for BareRenderer {
    fn drop(&mut self) {
        G_RENDERER.reset();
    }
}

/// The monitor's pending damage, its ring's current region.
fn pending(m: &MonitorSp) -> Region {
    m.damage.get_buffer_damage(1)
}

/// A monitor whose ring has no pending damage.
fn clean_monitor(name: &str, w: f64, h: f64) -> MonitorSp {
    let m = monitor(name, w, h, DRM_FORMAT_ARGB8888);
    m.damage.rotate();
    assert!(!m.damage.has_changed());
    m
}

fn damage_monitor_damages_the_whole_monitor() {
    let _r = BareRenderer::new();
    let m = clean_monitor("DMG-1", 64.0, 32.0);
    G_RENDERER.pin().damage_monitor(&m);
    assert!(m.damage.has_changed());
    assert_eq!(pending(&m), Region::from_rect(0.0, 0.0, 64.0, 32.0));
    // A mirror is never damaged directly.
    let mirror = clean_monitor("DMG-2", 64.0, 32.0);
    mirror.mirror_of.set(m.downgrade());
    G_RENDERER.pin().damage_monitor(&mirror);
    assert!(!mirror.damage.has_changed());
}

fn damage_box_translates_and_scales_per_monitor() {
    let _r = BareRenderer::new();
    let a = clean_monitor("DMG-A", 100.0, 100.0);
    let b = clean_monitor("DMG-B", 200.0, 200.0);
    b.position.set(Vector2D::new(100.0, 0.0));
    b.scale.set(2.0);
    let _tracked = Tracked::new(&[&a, &b]);

    G_RENDERER
        .pin()
        .damage_box(&CBox::new(90.0, 10.0, 20.0, 10.0));
    // A: the box in layout coordinates, clipped to the monitor.
    assert_eq!(pending(&a), Region::from_rect(90.0, 10.0, 10.0, 10.0));
    // B: translated by -(100, 0), scaled by 2: (-20, 20, 40, 20), clipped.
    assert_eq!(pending(&b), Region::from_rect(0.0, 20.0, 20.0, 20.0));

    // Fractional boxes round to whole pixels after scaling.
    b.damage.rotate();
    G_RENDERER.pin().damage_box_xywh(150, 50, 3, 3);
    assert_eq!(pending(&b), Region::from_rect(100.0, 100.0, 6.0, 6.0));
}

fn damage_box_skips_mirrors_and_skipped_frame_schedules() {
    let _r = BareRenderer::new();
    let a = clean_monitor("DMG-A", 100.0, 100.0);
    let mirror = clean_monitor("DMG-M", 100.0, 100.0);
    mirror.mirror_of.set(a.downgrade());
    let _tracked = Tracked::new(&[&a, &mirror]);

    G_RENDERER
        .pin()
        .damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    assert!(a.damage.has_changed());
    assert!(
        !mirror.damage.has_changed(),
        "mirrors are not damaged traditionally"
    );

    a.damage.rotate();
    G_RENDERER
        .pin()
        .damage_box_skip(&CBox::new(10.0, 10.0, 10.0, 10.0), true);
    assert!(!a.damage.has_changed(), "skipFrameSchedule adds no damage");
}

fn damage_region_damages_each_rectangle() {
    let _r = BareRenderer::new();
    let a = clean_monitor("DMG-A", 100.0, 100.0);
    let _tracked = Tracked::new(&[&a]);
    let mut region = Region::from_rect(0.0, 0.0, 10.0, 10.0);
    region.add(&Region::from_rect(50.0, 50.0, 5.0, 5.0));
    G_RENDERER.pin().damage_region(&region);
    assert_eq!(pending(&a), region);
    // Damage outside every monitor changes nothing.
    a.damage.rotate();
    G_RENDERER
        .pin()
        .damage_region(&Region::from_rect(500.0, 500.0, 10.0, 10.0));
    assert!(!a.damage.has_changed());
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    run_cases(&[
        (
            "screen_shader_maps_the_gles_interface_onto_vulkan_bindings",
            &screen_shader_maps_the_gles_interface_onto_vulkan_bindings,
        ),
        (
            "screen_shader_lays_scalar_vector_and_matrix_uniforms_out_as_std140",
            &screen_shader_lays_scalar_vector_and_matrix_uniforms_out_as_std140,
        ),
        (
            "screen_shader_lays_arrays_out_with_a_sixteen_byte_stride",
            &screen_shader_lays_arrays_out_with_a_sixteen_byte_stride,
        ),
        (
            "screen_shader_stores_bools_as_ints_behind_a_macro",
            &screen_shader_stores_bools_as_ints_behind_a_macro,
        ),
        (
            "screen_shader_knows_every_interface_name_and_keeps_unknown_uniforms",
            &screen_shader_knows_every_interface_name_and_keeps_unknown_uniforms,
        ),
        (
            "screen_shader_declarations_comments_and_locations",
            &screen_shader_declarations_comments_and_locations,
        ),
        (
            "screen_shader_rejects_what_has_no_vulkan_mapping",
            &screen_shader_rejects_what_has_no_vulkan_mapping,
        ),
        (
            "screen_shader_reports_naga_errors",
            &screen_shader_reports_naga_errors,
        ),
        (
            "screen_shader_compiles_gles_style_shaders_to_spirv",
            &screen_shader_compiles_gles_style_shaders_to_spirv,
        ),
        (
            "screen_shader_reader_checks_the_path",
            &screen_shader_reader_checks_the_path,
        ),
        (
            "screen_shader_module_builds_a_pipeline_on_the_renderer_layout",
            &screen_shader_module_builds_a_pipeline_on_the_renderer_layout,
        ),
        (
            "fake_frame_draws_a_clear_and_a_rectangle",
            &fake_frame_draws_a_clear_and_a_rectangle,
        ),
        (
            "fake_frame_draws_only_its_damage",
            &fake_frame_draws_only_its_damage,
        ),
        (
            "begin_is_refused_while_a_frame_is_open",
            &begin_is_refused_while_a_frame_is_open,
        ),
        (
            "headless_frame_draws_into_the_swapchain_buffer",
            &headless_frame_draws_into_the_swapchain_buffer,
        ),
        (
            "headless_frame_repaints_a_new_buffer_whole",
            &headless_frame_repaints_a_new_buffer_whole,
        ),
        (
            "headless_frame_applies_the_screen_shader",
            &headless_frame_applies_the_screen_shader,
        ),
        (
            "frame_through_the_render_pass",
            &frame_through_the_render_pass,
        ),
        (
            "temp_framebuffer_scope_restores_the_binding_and_viewport",
            &temp_framebuffer_scope_restores_the_binding_and_viewport,
        ),
        (
            "damage_monitor_damages_the_whole_monitor",
            &damage_monitor_damages_the_whole_monitor,
        ),
        (
            "damage_box_translates_and_scales_per_monitor",
            &damage_box_translates_and_scales_per_monitor,
        ),
        (
            "damage_box_skips_mirrors_and_skipped_frame_schedules",
            &damage_box_skips_mirrors_and_skipped_frame_schedules,
        ),
        (
            "damage_region_damages_each_rectangle",
            &damage_region_damages_each_rectangle,
        ),
    ]);
    let _ = std::fs::remove_dir_all(scratch_dir());
}
