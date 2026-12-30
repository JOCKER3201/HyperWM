// HyperWM test (fleet Picture and tools, unit
// embed-render): the embedded shell's drawing on Mesa's lavapipe
// (hyperwm-embed's `render`, `scene` and `event_loop` modules; docs/PICTURE.md
// section 4.8).
//
// A test shell registers, hands over images it made on the renderer's
// device and commits elements on every layer; the frames go through the
// render pass into an off-screen framebuffer (FULL_FAKE), whose pixels are
// read back and compared with colours worked out here from the scene
// documentation's order (layers, then ascending `z`, then commit order) and
// premultiplied "over" blending: out = src + dst * (1 - src.a). The frame
// clock (`Presented`), the release of images after the GPU
// (`ImageReleased`), the session lock, a shell that panics in `render` and
// is restarted while the compositor keeps drawing, the descriptor watches
// and timers of contract 1.5 and the compositor's notifications are checked
// against the contract's documentation.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe the cases
// print `skipped:` and pass. Nothing touches the user's session: the
// compositor is configuration-only with a private wl_display.
//
// The window cases (a window's texture, the unmap effect) run on the desktop
// of tests/embed_desktop_support with the renderer on lavapipe added, wl_shm
// and a test client over a socketpair that attaches shm buffers in memfds.

mod desktop_state_support;
mod embed_desktop_support;
mod surface_support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use hyperwm_backend::allocator::allocator::IAllocator;
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::backend::{BackendType, IBackendImplementation, PollFd};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::output::output::{
    IOutput, OUTPUT_PRESENT_HW_CLOCK, OUTPUT_PRESENT_VSYNC, OutputBase, OutputMode, PresentEvent,
};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::embed::event_loop::shell_event_source_count;
use hyperwm_compositor::embed::registration::{G_EMBED_MANAGER, start_shell, stop_shell};
use hyperwm_compositor::embed::render::{
    add_shell_layer, begin_output_frame, drawn_elements, end_output_frame, output_frames,
    poll_releases, releases_in_flight, shell_draws_wallpaper, shell_image_ids,
};
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_config::values::types::bool_value::BoolValue;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_config::values::types::float_value::FloatValue;
use hyperwm_config::values::types::int_value::IntValue;
use hyperwm_config::values::types::string_value::StringValue;
use hyperwm_drm::fourcc::{DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888};
use hyperwm_embed::effects::{EffectDecision, WindowEffect};
use hyperwm_embed::event_loop::{FdInterest, FdReadiness};
use hyperwm_embed::geometry::{PixelRect, Rect};
use hyperwm_embed::render::{FrameContext, RenderOutcome, ShellImage};
use hyperwm_embed::scene::{Element, ElementRole, SceneCommit, SceneLayer};
use hyperwm_embed::{
    ElementId, Event, Host, HostError, ImageId, OutputId, Registration, RestartPolicy, Shell,
    ShellFactory, Snapshot,
};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared, make_unique, make_unique_cyclic,
};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use hyperwm_wayland_server::Display;

// ---------------------------------------------------------------------------
// The environment (as tests/render_core.rs)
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
                    application_name: "hyperwm-compositor embed_render".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

thread_local! {
    static OVERRIDES: RefCell<HashMap<String, ConfigData>> = RefCell::new(HashMap::new());
}

/// Every option at its default from the option table, except
/// render:cm_enabled (off: the draws take the paths without colour
/// management) and decoration:blur:enabled (off: no element here blurs).
fn option(name: &str) -> Option<ConfigData> {
    if let Some(data) = OVERRIDES.with(|o| o.borrow().get(name).cloned()) {
        return Some(data);
    }
    if name == "render:cm_enabled" {
        return Some(ConfigData::Int(0));
    }
    let values = all_config_values();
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

/// The renderer on lavapipe with a configuration-only compositor, a private
/// Wayland event loop and the event loop manager (timers).
struct Env {
    ctx: Context,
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
        G_EVENT_LOOP_MANAGER.pin().watch_timers();
        // The first monitor warps the cursor onto itself (check_default_cursor_warp).
        pointer_manager::mgr().set(make_unique_cyclic(pointer_manager::PointerManager::new));
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // the asset initialisation (the lock screen's textures) belongs to unit
        // overlays; no frame here draws an asset.
        G_RENDERER.pin().assets_initialised.set(true);
        Some(Env { ctx, display })
    }

    /// One iteration of the event loop (idle callbacks, ready descriptors,
    /// timers), waiting up to `timeout_ms`.
    fn dispatch(&self, timeout_ms: i32) {
        self.display
            .get_event_loop()
            .dispatch(timeout_ms)
            .expect("dispatch");
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        stop_shell();
        monitor_state().finish();
        reset_monitor_state();
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        G_INPUT_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        pointer_manager::mgr().reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy_clients();
        OVERRIDES.with(|o| o.borrow_mut().clear());
        set_populate_hook(None);
        flush_caches();
        let _ = &self.ctx;
    }
}

// ---------------------------------------------------------------------------
// A monitor with an output that is never committed
// ---------------------------------------------------------------------------

struct NoBackend;

impl Object for NoBackend {}
hyperwm_utils::impl_castable!(NoBackend: dyn IBackendImplementation);

impl IBackendImplementation for NoBackend {
    fn type_(&self) -> BackendType {
        BackendType::Headless
    }
    fn start(&self) -> bool {
        true
    }
    fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        Vec::new()
    }
    fn drm_fd(&self) -> i32 {
        -1
    }
    fn dispatch_events(&self) -> bool {
        true
    }
    fn capabilities(&self) -> u32 {
        0
    }
    fn on_ready(&self) {}
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn create_output(&self, _name: &str) -> bool {
        false
    }
    fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
        Sp::null()
    }
    fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
        Vec::new()
    }
    fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        Wp::default()
    }
    fn drm_render_node_fd(&self) -> i32 {
        -1
    }
}

/// The output of a test monitor: present events are emitted by the test.
struct TestOutput {
    base: OutputBase,
}

impl Object for TestOutput {}
hyperwm_utils::impl_castable!(TestOutput: dyn IOutput);

impl IOutput for TestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        false
    }
    fn test(&self) -> bool {
        false
    }
    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        Sp::null()
    }
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn pending_page_flip(&self) -> bool {
        false
    }
    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// A `w` x `h` monitor at 60 Hz and `scale`, known to the monitor state.
fn monitor(name: &str, w: f64, h: f64, scale: f32) -> (MonitorSp, Sp<TestOutput>) {
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
    });
    output.base.swapchain.set(Swapchain::create(
        Sp::null(),
        upcast!(make_shared(NoBackend), dyn IBackendImplementation),
    ));
    output.base.name.set(name.to_owned());
    output.base.state.set_format(DRM_FORMAT_ARGB8888);
    output.base.modes.borrow_mut().push(make_shared(OutputMode {
        pixel_size: Vector2D::new(w, h),
        refresh_rate: 60000,
        preferred: true,
        ..Default::default()
    }));
    let m: MonitorSp = make_shared(Monitor::new(upcast!(output.clone(), dyn IOutput)));
    let setup = |m: &MonitorSp| {
        m.self_.set(m.downgrade());
        m.name.set(name.to_owned());
        m.enabled.set(true);
        m.position.set(Vector2D::new(0.0, 0.0));
        m.size
            .set(Vector2D::new(w / f64::from(scale), h / f64::from(scale)));
        m.pixel_size.set(Vector2D::new(w, h));
        m.transformed_size.set(Vector2D::new(w, h));
        m.scale.set(scale);
        m.refresh_rate.set(60.0);
        m.dpms_status.set(true);
        m.drm_format.set(DRM_FORMAT_ARGB8888);
        m.image_description.set(get_default_image_description());
        m.damage.set_size(&Vector2D::new(w, h));
    };
    setup(&m);
    monitor_state().add(m.clone());
    setup(&m);
    (m, output)
}

/// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(VkFramebuffer::create("embed-render test"), dyn IFramebuffer);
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

fn px(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

/// The B8G8R8A8 bytes of a premultiplied RGBA colour (UNORM: round(c *
/// 255)).
fn bgra(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    let u = |c: f32| (c * 255.0).round() as u8;
    [u(b), u(g), u(r), u(a)]
}

/// Whether two pixels differ by at most one step per channel (the GPU
/// rounds blending results either way).
fn close(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| x.abs_diff(*y) <= 1)
}

/// Draws a frame of `m` into `fb` through the render pass: a transparent
/// clear, then the shell's layers back to front, as the renderer adds them.
fn draw_frame(m: &MonitorSp, fb: &Sp<dyn IFramebuffer>) {
    let size = fb.framebuffer_base().size.get();
    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, size.x, size.y);
    assert!(r.begin_full_fake_render(m, &mut damage, fb.clone()));
    Renderer::add_pass_element(
        &r.context,
        upcast!(
            make_unique(ClearPassElement::new(ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0)
            })),
            dyn IPassElement
        ),
    );
    for layer in [
        SceneLayer::Desktop,
        SceneLayer::Panel,
        SceneLayer::Raised,
        SceneLayer::Overlay,
    ] {
        add_shell_layer(&r.context, m, layer);
    }
    r.end_render(None);
    G_VULKAN.pin().finish();
}

/// A whole frame of `m` as the renderer makes one for the shell:
/// `begin_output_frame`, the pass, `end_output_frame`.
fn shell_frame(m: &MonitorSp, fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
    {
        let renderer = G_RENDERER.pin();
        begin_output_frame(&renderer.context, m);
    }
    draw_frame(m, fb);
    end_output_frame(&G_RENDERER.pin().context, m);
    read_framebuffer(fb)
}

// ---------------------------------------------------------------------------
// Images of the shell
// ---------------------------------------------------------------------------

/// An image of `w` x `h` premultiplied RGBA pixels (R8G8B8A8_UNORM) in
/// SHADER_READ_ONLY_OPTIMAL, made on the renderer's device as the shell
/// makes its images; `pixel(x, y)` gives each pixel's bytes.
fn image(
    ctx: &Context,
    w: u32,
    h: u32,
    pixel: impl Fn(u32, u32) -> [u8; 4],
) -> Rc<hyperwm_vulkan::Texture> {
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            data.extend_from_slice(&pixel(x, y));
        }
    }
    Rc::new(
        hyperwm_vulkan::Texture::from_pixels(ctx, DRM_FORMAT_ABGR8888, w, h, w * 4, &data)
            .expect("an image"),
    )
}

fn solid(ctx: &Context, rgba: [u8; 4]) -> Rc<hyperwm_vulkan::Texture> {
    image(ctx, 4, 4, |_, _| rgba)
}

/// The `ShellImage` of a texture under `id`.
fn shell_image(id: u64, texture: &hyperwm_vulkan::Texture) -> ShellImage {
    ShellImage::new(
        ImageId(id),
        texture.image.raw,
        texture.image.format,
        texture.image.extent.width,
        texture.image.extent.height,
    )
}

fn element(
    id: u64,
    layer: SceneLayer,
    z: i32,
    rect: (f64, f64, f64, f64),
    image: Option<u64>,
) -> Element {
    let mut e = Element::new(
        ElementId(id),
        layer,
        Rect {
            x: rect.0,
            y: rect.1,
            width: rect.2,
            height: rect.3,
        },
    );
    e.z = z;
    e.image = image.map(ImageId);
    e
}

// ---------------------------------------------------------------------------
// The test shell
// ---------------------------------------------------------------------------

type RenderHook = Box<dyn Fn(usize, &Rc<dyn Host>, &FrameContext) -> RenderOutcome>;
type EventHook = Box<dyn Fn(usize, &Rc<dyn Host>, &Event)>;
type RegisteredHook = Box<dyn Fn(usize, &Rc<dyn Host>)>;
type EffectHook = Box<dyn Fn(usize, &Rc<dyn Host>, &WindowEffect) -> EffectDecision>;

#[derive(Default)]
struct Hooks {
    scene: bool,
    on_render: Option<RenderHook>,
    on_event: Option<EventHook>,
    on_registered: Option<RegisteredHook>,
    /// With a hook the shell answers window effects
    /// (`ShellFeatures::window_effects`).
    on_effect: Option<EffectHook>,
}

#[derive(Default)]
struct Log {
    entries: Vec<String>,
    frames: Vec<(usize, FrameContext)>,
    events: Vec<(usize, Event)>,
    hosts: Vec<Rc<dyn Host>>,
    effects: Vec<(usize, WindowEffect)>,
}

impl Log {
    fn events_of(&self, id: usize) -> Vec<Event> {
        self.events
            .iter()
            .filter(|(i, _)| *i == id)
            .map(|(_, e)| e.clone())
            .collect()
    }

    fn released(&self, id: usize) -> Vec<ImageId> {
        self.events_of(id)
            .into_iter()
            .filter_map(|e| match e {
                Event::ImageReleased(image) => Some(image),
                _ => None,
            })
            .collect()
    }

    fn presented(&self, id: usize) -> Vec<hyperwm_embed::render::Presentation> {
        self.events_of(id)
            .into_iter()
            .filter_map(|e| match e {
                Event::Presented(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    fn host(&self) -> Rc<dyn Host> {
        self.hosts.last().cloned().expect("a shell registered")
    }
}

type SharedLog = Rc<RefCell<Log>>;

struct DrawShell {
    id: usize,
    log: SharedLog,
    hooks: Rc<Hooks>,
    host: Option<Rc<dyn Host>>,
}

impl Shell for DrawShell {
    fn registration(&self) -> Registration {
        let mut r = Registration::new("draw-shell");
        r.features.scene = self.hooks.scene;
        r.features.lock_screen = true;
        r.features.notifications = true;
        r.features.window_effects = self.hooks.on_effect.is_some();
        r
    }

    fn window_effect(&mut self, effect: &WindowEffect) -> EffectDecision {
        self.log
            .borrow_mut()
            .effects
            .push((self.id, effect.clone()));
        match &self.hooks.on_effect {
            Some(hook) => hook(self.id, self.host.as_ref().expect("registered"), effect),
            None => EffectDecision::Default,
        }
    }

    fn registered(&mut self, host: Rc<dyn Host>, _snapshot: Snapshot) {
        self.log
            .borrow_mut()
            .entries
            .push(format!("registered {}", self.id));
        self.log.borrow_mut().hosts.push(host.clone());
        self.host = Some(host.clone());
        if let Some(hook) = &self.hooks.on_registered {
            hook(self.id, &host);
        }
    }

    fn event(&mut self, event: &Event) {
        self.log.borrow_mut().events.push((self.id, event.clone()));
        if let Some(hook) = &self.hooks.on_event {
            hook(self.id, self.host.as_ref().expect("registered"), event);
        }
    }

    fn render(&mut self, frame: &FrameContext) -> RenderOutcome {
        self.log.borrow_mut().frames.push((self.id, frame.clone()));
        match &self.hooks.on_render {
            Some(hook) => hook(self.id, self.host.as_ref().expect("registered"), frame),
            None => RenderOutcome::default(),
        }
    }
}

impl Drop for DrawShell {
    fn drop(&mut self) {
        self.log
            .borrow_mut()
            .entries
            .push(format!("dropped {}", self.id));
    }
}

fn start(hooks: Hooks) -> SharedLog {
    let log: SharedLog = Rc::default();
    let l = log.clone();
    let hooks = Rc::new(hooks);
    let next = Rc::new(Cell::new(0usize));
    let factory: ShellFactory = Rc::new(move || {
        let id = next.get();
        next.set(id + 1);
        Box::new(DrawShell {
            id,
            log: l.clone(),
            hooks: hooks.clone(),
            host: None,
        })
    });
    start_shell(factory, RestartPolicy::default());
    log
}

fn outcome(images: Vec<ShellImage>, commit: Option<SceneCommit>) -> RenderOutcome {
    let mut o = RenderOutcome::default();
    o.images = images;
    o.commit = commit;
    o
}

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

fn frames_call_the_shell_with_the_output_clock() {
    let Some(_env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 64.0, 48.0, 2.0);
    let log = start(Hooks {
        scene: true,
        ..Default::default()
    });
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    let before = steady_now();
    assert!(
        !begin_output_frame(ctx, &m),
        "nothing changed: no full damage"
    );
    end_output_frame(ctx, &m);
    assert!(!begin_output_frame(ctx, &m));
    end_output_frame(ctx, &m);

    let log = log.borrow();
    assert_eq!(log.frames.len(), 2);
    let (_, first) = &log.frames[0];
    let (_, second) = &log.frames[1];
    assert_eq!(first.output, OutputId(m.id.get()));
    // Frame counters start at 1 per output (as HyperTK's fake host counts).
    assert_eq!((first.sequence, second.sequence), (1, 2));
    assert_eq!(first.size_px, (64, 48));
    assert_eq!(first.scale, 2.0);
    // 60 Hz: one refresh is 1/60 s.
    assert_eq!(first.refresh_interval, Duration::from_secs_f64(1.0 / 60.0));
    // Without a presentation yet: one refresh after the call.
    assert!(first.predicted_presentation >= before + first.refresh_interval);
    // Nothing was committed: both frames are discarded.
    let presented = log.presented(0);
    assert_eq!(presented.len(), 2);
    assert_eq!((presented[0].sequence, presented[0].discarded), (1, true));
    assert_eq!((presented[1].sequence, presented[1].discarded), (2, true));
}

fn a_shell_without_a_scene_is_not_called() {
    let Some(_env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let log = start(Hooks::default());
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    begin_output_frame(ctx, &m);
    end_output_frame(ctx, &m);
    assert!(log.borrow().frames.is_empty());
    assert!(log.borrow().presented(0).is_empty());
}

fn elements_draw_by_layer_z_and_commit_order() {
    let Some(env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 32.0, 32.0, 1.0);
    let ctx = env.ctx.clone();
    let red = solid(&ctx, [255, 0, 0, 255]);
    let blue = solid(&ctx, [0, 0, 255, 255]);
    let green = solid(&ctx, [0, 255, 0, 255]);
    let white = solid(&ctx, [255, 255, 255, 255]);
    // Left half yellow, right half magenta.
    let split = image(&ctx, 4, 4, |x, _| {
        if x < 2 {
            [255, 255, 0, 255]
        } else {
            [255, 0, 255, 255]
        }
    });
    let output = OutputId(m.id.get());
    let images = vec![
        shell_image(1, &red),
        shell_image(2, &blue),
        shell_image(3, &green),
        shell_image(4, &white),
        shell_image(5, &split),
    ];
    let mut elements = vec![
        // The desktop: red everywhere.
        element(1, SceneLayer::Desktop, 0, (0.0, 0.0, 32.0, 32.0), Some(1)),
        // Panel: blue at z 1 over green at z 0 (committed after it).
        element(2, SceneLayer::Panel, 1, (8.0, 8.0, 8.0, 8.0), Some(2)),
        element(3, SceneLayer::Panel, 0, (8.0, 8.0, 8.0, 8.0), Some(3)),
        // Equal z: the later one in the commit is on top (green over blue).
        element(4, SceneLayer::Panel, 5, (0.0, 16.0, 4.0, 4.0), Some(2)),
        element(5, SceneLayer::Panel, 5, (0.0, 16.0, 4.0, 4.0), Some(3)),
        // Raised: white at half opacity.
        element(6, SceneLayer::Raised, 0, (20.0, 20.0, 4.0, 4.0), Some(4)),
        // Overlay: the right half of the split image, stretched over 4x4.
        element(7, SceneLayer::Overlay, 0, (24.0, 0.0, 4.0, 4.0), Some(5)),
        // Overlay: white, clipped to its left half.
        element(8, SceneLayer::Overlay, 0, (0.0, 24.0, 8.0, 8.0), Some(4)),
        // Never drawn: hidden, a picture-less input catcher, the unused
        // overview background role, an image never handed over.
        element(9, SceneLayer::Overlay, 9, (0.0, 0.0, 32.0, 32.0), Some(2)),
        element(10, SceneLayer::Overlay, 9, (0.0, 0.0, 32.0, 32.0), None),
        element(11, SceneLayer::Overlay, 9, (0.0, 0.0, 32.0, 32.0), Some(3)),
        element(12, SceneLayer::Overlay, 9, (0.0, 0.0, 32.0, 32.0), Some(99)),
    ];
    elements[5].opacity = 0.5;
    elements[6].source = Some(PixelRect {
        x: 2,
        y: 0,
        width: 2,
        height: 4,
    });
    elements[7].clip = Some(Rect {
        x: 0.0,
        y: 24.0,
        width: 4.0,
        height: 8.0,
    });
    elements[8].visible = false;
    elements[10].role = ElementRole::OverviewBackground;
    let commit = SceneCommit::new(output, elements);
    let pending = RefCell::new(Some(outcome(images, Some(commit))));
    let _log = start(Hooks {
        scene: true,
        on_render: Some(Box::new(move |_, _, _| {
            pending.borrow_mut().take().unwrap_or_default()
        })),
        ..Default::default()
    });

    let fb = framebuffer(32, 32);
    let data = shell_frame(&m, &fb);
    let w = 32;
    let r = bgra(1.0, 0.0, 0.0, 1.0);
    assert_eq!(px(&data, w, 2, 2), r, "the desktop");
    assert_eq!(
        px(&data, w, 12, 12),
        bgra(0.0, 0.0, 1.0, 1.0),
        "z 1 over z 0"
    );
    assert_eq!(
        px(&data, w, 2, 18),
        bgra(0.0, 1.0, 0.0, 1.0),
        "equal z: commit order"
    );
    // white * 0.5 over red: (0.5 + 1 * 0.5, 0.5, 0.5, 0.5 + 1 * 0.5).
    assert!(
        close(px(&data, w, 21, 21), bgra(1.0, 0.5, 0.5, 1.0)),
        "{:?}",
        px(&data, w, 21, 21)
    );
    // Texture coordinates 0.5..1: every sample in the right half.
    assert_eq!(
        px(&data, w, 26, 1),
        bgra(1.0, 0.0, 1.0, 1.0),
        "the source rectangle"
    );
    assert_eq!(
        px(&data, w, 27, 3),
        bgra(1.0, 0.0, 1.0, 1.0),
        "the source rectangle"
    );
    assert_eq!(
        px(&data, w, 2, 28),
        bgra(1.0, 1.0, 1.0, 1.0),
        "inside the clip"
    );
    assert_eq!(px(&data, w, 6, 28), r, "outside the clip");
    assert_eq!(
        px(&data, w, 30, 30),
        r,
        "nothing hidden or roleless drawn over it"
    );

    // The drawn elements of a layer, back to front.
    let panel: Vec<u64> = drawn_elements(&m, SceneLayer::Panel)
        .iter()
        .map(|e| e.id.0)
        .collect();
    assert_eq!(panel, vec![3, 2, 4, 5]);
    let overlay: Vec<u64> = drawn_elements(&m, SceneLayer::Overlay)
        .iter()
        .map(|e| e.id.0)
        .collect();
    assert_eq!(
        overlay,
        vec![7, 8, 12],
        "the element with an unknown image is skipped when drawn"
    );
    drop((red, blue, green, white, split));
}

fn the_wallpaper_role_replaces_the_background() {
    let Some(env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let wall = solid(&env.ctx, [10, 20, 30, 255]);
    let output = OutputId(m.id.get());
    let mut e = element(1, SceneLayer::Desktop, 0, (0.0, 0.0, 16.0, 16.0), Some(1));
    e.role = ElementRole::Wallpaper;
    let pending = RefCell::new(Some(outcome(
        vec![shell_image(1, &wall)],
        Some(SceneCommit::new(output, vec![e])),
    )));
    let log = start(Hooks {
        scene: true,
        on_render: Some(Box::new(move |_, _, _| {
            pending.borrow_mut().take().unwrap_or_default()
        })),
        ..Default::default()
    });
    assert!(!shell_draws_wallpaper(&m), "no image yet");
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    begin_output_frame(ctx, &m);
    end_output_frame(ctx, &m);
    assert!(shell_draws_wallpaper(&m));
    // Hidden, it is not the wallpaper any more.
    let mut hidden = element(1, SceneLayer::Desktop, 0, (0.0, 0.0, 16.0, 16.0), Some(1));
    hidden.role = ElementRole::Wallpaper;
    hidden.visible = false;
    let host = log.borrow().host();
    host.commit_scene(SceneCommit::new(output, vec![hidden]))
        .expect("committed");
    assert!(!shell_draws_wallpaper(&m));
    drop(wall);
}

fn images_are_released_after_the_gpu() {
    let Some(env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let ctx = env.ctx.clone();
    let first = solid(&ctx, [255, 0, 0, 255]);
    let second = solid(&ctx, [0, 255, 0, 255]);
    let output = OutputId(m.id.get());
    let step = Rc::new(Cell::new(0u32));
    let s = step.clone();
    let (a, b) = (shell_image(1, &first), shell_image(1, &second));
    let log = start(Hooks {
        scene: true,
        on_render: Some(Box::new(move |_, _, _| match s.get() {
            // The image and the element showing it.
            0 => outcome(
                vec![a.clone()],
                Some(SceneCommit::new(
                    output,
                    vec![element(
                        1,
                        SceneLayer::Desktop,
                        0,
                        (0.0, 0.0, 16.0, 16.0),
                        Some(1),
                    )],
                )),
            ),
            // A new image under the same id: the earlier one goes.
            1 => outcome(vec![b.clone()], None),
            // No element shows it any more.
            2 => outcome(Vec::new(), Some(SceneCommit::new(output, Vec::new()))),
            _ => RenderOutcome::default(),
        })),
        ..Default::default()
    });
    let fb = framebuffer(16, 16);
    let data = shell_frame(&m, &fb);
    assert_eq!(px(&data, 16, 8, 8), bgra(1.0, 0.0, 0.0, 1.0));
    assert!(log.borrow().released(0).is_empty(), "shown: not released");

    step.set(1);
    let data = shell_frame(&m, &fb);
    assert_eq!(
        px(&data, 16, 8, 8),
        bgra(0.0, 1.0, 0.0, 1.0),
        "the new image under the same id"
    );
    // Released once every submission before the end of the frame completed.
    G_VULKAN.pin().finish();
    poll_releases();
    assert_eq!(
        log.borrow().released(0),
        vec![ImageId(1)],
        "the earlier image"
    );
    assert_eq!(shell_image_ids(), vec![ImageId(1)]);

    step.set(2);
    let data = shell_frame(&m, &fb);
    assert_eq!(px(&data, 16, 8, 8), [0, 0, 0, 0], "no element");
    G_VULKAN.pin().finish();
    poll_releases();
    assert_eq!(log.borrow().released(0), vec![ImageId(1), ImageId(1)]);
    assert!(shell_image_ids().is_empty());
    assert_eq!(releases_in_flight(), 0);
    drop((first, second));
}

fn presented_follows_the_output() {
    let Some(_env) = Env::new() else { return };
    let (m, output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let log = start(Hooks {
        scene: true,
        ..Default::default()
    });
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    // Frame 1: committed, then presented.
    begin_output_frame(ctx, &m);
    m.events.commit.emit(());
    end_output_frame(ctx, &m);
    assert_eq!(
        output_frames(OutputId(m.id.get())),
        Some((1, None, vec![1]))
    );
    assert!(log.borrow().presented(0).is_empty(), "not presented yet");
    let now = steady_now();
    let when = now.saturating_sub(Duration::from_millis(5));
    output.base.events.present.emit(PresentEvent {
        presented: true,
        when: Some(rustix::time::Timespec {
            tv_sec: when.as_secs() as _,
            tv_nsec: when.subsec_nanos() as _,
        }),
        seq: 1,
        refresh: 16_666_667,
        flags: OUTPUT_PRESENT_VSYNC | OUTPUT_PRESENT_HW_CLOCK,
        commit_id: 0,
    });
    // Frame 2: committed, then discarded by the output.
    begin_output_frame(ctx, &m);
    m.events.commit.emit(());
    end_output_frame(ctx, &m);
    output.base.events.present.emit(PresentEvent {
        presented: false,
        ..Default::default()
    });

    let log = log.borrow();
    let presented = log.presented(0);
    assert_eq!(presented.len(), 2);
    let p = presented[0];
    assert_eq!(p.output, OutputId(m.id.get()));
    assert_eq!(p.sequence, 1);
    assert!(!p.discarded);
    assert_eq!(p.time, Duration::new(when.as_secs(), when.subsec_nanos()));
    assert_eq!(p.refresh, Duration::from_nanos(16_666_667));
    assert!(p.vsync && p.hw_clock && !p.zero_copy);
    assert_eq!((presented[1].sequence, presented[1].discarded), (2, true));
    // Frame 2's prediction: the first vblank after the call on the grid of
    // the last presentation (1/60 s apart).
    let (_, second) = &log.frames[1];
    let refresh = Duration::from_secs_f64(1.0 / 60.0);
    assert!(second.predicted_presentation > when);
    let since = second.predicted_presentation - when;
    let periods = since.as_nanos() / refresh.as_nanos();
    assert_eq!(since.as_nanos() % refresh.as_nanos(), 0, "on the grid");
    assert!(periods >= 1);
}

fn while_locked_only_the_lock_screen_is_drawn() {
    let Some(env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let red = solid(&env.ctx, [255, 0, 0, 255]);
    let blue = solid(&env.ctx, [0, 0, 255, 255]);
    let output = OutputId(m.id.get());
    let mut lock = element(2, SceneLayer::Overlay, 0, (0.0, 0.0, 8.0, 16.0), Some(2));
    lock.lock_screen = true;
    let elements = vec![
        element(1, SceneLayer::Desktop, 0, (0.0, 0.0, 16.0, 16.0), Some(1)),
        lock,
    ];
    let pending = RefCell::new(Some(outcome(
        vec![shell_image(1, &red), shell_image(2, &blue)],
        Some(SceneCommit::new(output, elements)),
    )));
    let log = start(Hooks {
        scene: true,
        on_render: Some(Box::new(move |_, _, _| {
            pending.borrow_mut().take().unwrap_or_default()
        })),
        ..Default::default()
    });
    let fb = framebuffer(16, 16);
    let data = shell_frame(&m, &fb);
    assert_eq!(px(&data, 16, 12, 8), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(px(&data, 16, 4, 8), bgra(0.0, 0.0, 1.0, 1.0));

    let host = log.borrow().host();
    host.lock().expect("locked");
    assert!(drawn_elements(&m, SceneLayer::Desktop).is_empty());
    assert_eq!(drawn_elements(&m, SceneLayer::Overlay).len(), 1);
    let data = shell_frame(&m, &fb);
    assert_eq!(
        px(&data, 16, 12, 8),
        [0, 0, 0, 0],
        "the desktop is not drawn"
    );
    assert_eq!(
        px(&data, 16, 4, 8),
        bgra(0.0, 0.0, 1.0, 1.0),
        "the lock screen is"
    );

    host.unlock().expect("unlocked");
    let data = shell_frame(&m, &fb);
    assert_eq!(px(&data, 16, 12, 8), bgra(1.0, 0.0, 0.0, 1.0));
    drop((red, blue));
}

fn a_shell_that_panics_in_render_is_restarted_while_frames_go_on() {
    let Some(env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let red = solid(&env.ctx, [255, 0, 0, 255]);
    let blue = solid(&env.ctx, [0, 0, 255, 255]);
    let output = OutputId(m.id.get());
    let (r, b) = (shell_image(1, &red), shell_image(1, &blue));
    let calls = Rc::new(Cell::new(0u32));
    let c = calls.clone();
    let log = start(Hooks {
        scene: true,
        on_render: Some(Box::new(move |id, _, frame| {
            c.set(c.get() + 1);
            let full = Some(SceneCommit::new(
                frame.output,
                vec![element(
                    1,
                    SceneLayer::Desktop,
                    0,
                    (0.0, 0.0, 16.0, 16.0),
                    Some(1),
                )],
            ));
            match (id, c.get()) {
                (0, 1) => outcome(vec![r.clone()], full),
                (0, _) => panic!("the test shell panics in render"),
                (_, 3) => outcome(vec![b.clone()], full),
                _ => RenderOutcome::default(),
            }
        })),
        ..Default::default()
    });
    let fb = framebuffer(16, 16);
    let data = shell_frame(&m, &fb);
    assert_eq!(px(&data, 16, 8, 8), bgra(1.0, 0.0, 0.0, 1.0));
    assert_eq!(shell_image_ids(), vec![ImageId(1)]);

    // The panic: the shell is restarted, its elements and images are gone
    // without `ImageReleased`, and the frame is drawn without them.
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    assert!(
        begin_output_frame(ctx, &m),
        "the shell's elements went: full damage"
    );
    assert_eq!(G_EMBED_MANAGER.pin().restarts(), 1);
    assert!(shell_image_ids().is_empty());
    assert_eq!(releases_in_flight(), 0);
    draw_frame(&m, &fb);
    end_output_frame(ctx, &m);
    assert_eq!(px(&read_framebuffer(&fb), 16, 8, 8), [0, 0, 0, 0]);
    {
        let log = log.borrow();
        assert!(log.released(0).is_empty() && log.released(1).is_empty());
        let order: Vec<&str> = log.entries.iter().map(String::as_str).collect();
        assert_eq!(order, vec!["registered 0", "dropped 0", "registered 1"]);
        // The frame of the shell that panicked is not reported to the new one.
        assert!(log.presented(1).is_empty());
    }

    // The new shell draws from its next frame on.
    let data = shell_frame(&m, &fb);
    assert_eq!(px(&data, 16, 8, 8), bgra(0.0, 0.0, 1.0, 1.0));
    let _ = output;
    drop((red, blue));
}

fn scene_changes_damage_what_changed() {
    let Some(env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 64.0, 64.0, 2.0);
    let img = solid(&env.ctx, [255, 255, 255, 255]);
    let output = OutputId(m.id.get());
    let log = start(Hooks {
        scene: true,
        ..Default::default()
    });
    let host = log.borrow().host();
    // The image arrives with a frame (it is drawn once it is known).
    let pending = shell_image(1, &img);
    let _ = pending;
    m.damage.rotate();
    assert!(!m.damage.has_changed());
    host.commit_scene(SceneCommit::new(
        output,
        vec![element(
            1,
            SceneLayer::Panel,
            0,
            (4.0, 4.0, 8.0, 8.0),
            Some(1),
        )],
    ))
    .expect("committed");
    // Logical (4, 4, 8, 8) at scale 2 is pixels (8, 8, 16, 16), one pixel
    // wider on each side.
    assert!(m.damage.has_changed());
    assert_eq!(
        m.damage.get_buffer_damage(1),
        Region::from_rect(7.0, 7.0, 18.0, 18.0)
    );
    m.damage.rotate();
    // The same commit again changes nothing.
    host.commit_scene(SceneCommit::new(
        output,
        vec![element(
            1,
            SceneLayer::Panel,
            0,
            (4.0, 4.0, 8.0, 8.0),
            Some(1),
        )],
    ))
    .expect("committed");
    assert!(!m.damage.has_changed());
    // Moved: where it was and where it is.
    host.commit_scene(SceneCommit::new(
        output,
        vec![element(
            1,
            SceneLayer::Panel,
            0,
            (20.0, 4.0, 8.0, 8.0),
            Some(1),
        )],
    ))
    .expect("committed");
    let mut expected = Region::from_rect(7.0, 7.0, 18.0, 18.0);
    expected.add(&Region::from_rect(39.0, 7.0, 18.0, 18.0));
    assert_eq!(m.damage.get_buffer_damage(1), expected);
    assert_eq!(
        host.commit_scene(SceneCommit::new(OutputId(4242), Vec::new())),
        Err(HostError::NoSuchOutput(OutputId(4242)))
    );
    drop(img);
}

fn the_host_hands_out_the_shared_device_and_schedules_frames() {
    let Some(env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let log = start(Hooks::default());
    let host = log.borrow().host();
    let device = host.vulkan_device().expect("the renderer runs");
    assert_eq!(device.device, env.ctx.device().handle());
    assert_eq!(device.queue_family_index, env.ctx.graphics_queue().family());
    assert_eq!(device.queue, env.ctx.graphics_queue().raw());
    assert!(device.timeline_semaphores);
    assert_eq!(host.schedule_frame(OutputId(m.id.get())), Ok(()));
    assert_eq!(
        host.schedule_frame(OutputId(4242)),
        Err(HostError::NoSuchOutput(OutputId(4242)))
    );
}

fn notifications_reach_the_shell_once() {
    let Some(_env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 16.0, 16.0, 1.0);
    let log = start(Hooks {
        scene: true,
        ..Default::default()
    });
    let overlay = hyperwm_compositor::notification::notification_overlay::overlay();
    overlay.pin().add_notification(
        "a notification",
        &hyperwm_config::helpers::color::ColorRgba::new(1.0, 0.0, 0.0, 1.0),
        5000.0,
        hyperwm_compositor::shared_defs::Icons::Info,
        13.0,
    );
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    begin_output_frame(ctx, &m);
    end_output_frame(ctx, &m);
    begin_output_frame(ctx, &m);
    end_output_frame(ctx, &m);
    let notifications: Vec<hyperwm_embed::notification::CompositorNotification> = log
        .borrow()
        .events_of(0)
        .into_iter()
        .filter_map(|e| match e {
            Event::Notification(n) => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(notifications.len(), 1, "once");
    let n = &notifications[0];
    assert_eq!(n.text, "a notification");
    assert_eq!(n.icon, hyperwm_embed::notification::NotificationIcon::Info);
    assert_eq!(n.duration, Duration::from_secs(5));
    assert_eq!(n.color, 0xffff_0000);
    assert_eq!(n.font_size, 13.0);
    overlay.pin().dismiss_notifications(-1);
}

/// `ShellFeatures::notifications`: a notification reaches the shell when it is added (not with the next frame) and the
/// compositor's own overlay draws nothing while that shell is registered, but still removes the expired ones; without
/// the shell it draws them (`NotificationOverlay::draw`, `add_notification`).
fn a_shell_that_shows_notifications_silences_the_overlay() {
    use hyperwm_compositor::notification::notification_overlay::overlay;
    use hyperwm_compositor::shared_defs::Icons;
    let Some(_env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 64.0, 64.0, 1.0);
    let red = hyperwm_config::helpers::color::ColorRgba::new(1.0, 0.0, 0.0, 1.0);
    let count = |log: &SharedLog| {
        log.borrow()
            .events_of(0)
            .into_iter()
            .filter(|e| matches!(e, Event::Notification(_)))
            .count()
    };

    let log = start(Hooks {
        scene: true,
        ..Default::default()
    });
    assert!(hyperwm_compositor::embed::render::shell_shows_notifications());
    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;

    // The event comes with `add_notification`, before any frame.
    overlay()
        .pin()
        .add_notification("first", &red, 1.0e6, Icons::Info, 13.0);
    assert_eq!(count(&log), 1, "forwarded when added");

    // Nothing is drawn while the shell shows them; the notification stays in the list for the shell's source.
    assert!(overlay().pin().draw_elements(ctx, &m).is_empty());
    assert!(overlay().pin().has_any());
    assert_eq!(overlay().pin().last_damage().w, 0.0);

    // An expired notification is still removed.
    overlay().pin().dismiss_notifications(-1);
    overlay()
        .pin()
        .add_notification("short", &red, 1.0, Icons::None, 13.0);
    std::thread::sleep(Duration::from_millis(20));
    assert!(overlay().pin().draw_elements(ctx, &m).is_empty());
    assert!(
        !overlay().pin().has_any(),
        "the expired notification is removed"
    );
    assert_eq!(count(&log), 2, "each once");

    // Without the shell the overlay draws again.
    stop_shell();
    assert!(!hyperwm_compositor::embed::render::shell_shows_notifications());
    overlay()
        .pin()
        .add_notification("third", &red, 1.0e6, Icons::None, 13.0);
    assert_eq!(count(&log), 2, "no shell, no event");
    assert!(
        !overlay().pin().draw_elements(ctx, &m).is_empty(),
        "the overlay draws without the shell"
    );
    overlay().pin().dismiss_notifications(-1);
}

fn watches_and_timers_run_on_the_loop_and_go_with_the_shell() {
    let Some(env) = Env::new() else { return };
    let readiness: Rc<RefCell<Vec<FdReadiness>>> = Rc::default();
    let fired: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let log = start(Hooks::default());
    let host = log.borrow().host();
    let (read_end, write_end) = rustix::pipe::pipe().expect("a pipe");

    let r = readiness.clone();
    let watch = host
        .watch_fd(
            std::os::fd::AsFd::as_fd(&read_end),
            FdInterest::READABLE,
            Rc::new(move |ready| r.borrow_mut().push(ready)),
        )
        .expect("watched");
    rustix::io::write(&write_end, b"x").expect("written");
    env.dispatch(0);
    assert_eq!(*readiness.borrow(), vec![FdReadiness::READABLE]);
    // Level-triggered: still readable, reported again.
    env.dispatch(0);
    assert_eq!(readiness.borrow().len(), 2);
    // An empty interest keeps it silent.
    host.update_fd_watch(watch, FdInterest::NONE)
        .expect("updated");
    env.dispatch(0);
    assert_eq!(readiness.borrow().len(), 2);
    host.unwatch_fd(watch).expect("unwatched");
    assert!(matches!(
        host.unwatch_fd(watch),
        Err(HostError::InvalidArgument(_))
    ));
    assert!(matches!(
        host.update_fd_watch(watch, FdInterest::READABLE),
        Err(HostError::InvalidArgument(_))
    ));

    // A timer in the past fires on the next iterations, once.
    let f = fired.clone();
    host.add_timer(Duration::ZERO, Rc::new(move || f.borrow_mut().push("now")))
        .expect("added");
    let f = fired.clone();
    let removed = host
        .add_timer(
            steady_now() + Duration::from_millis(1),
            Rc::new(move || f.borrow_mut().push("removed")),
        )
        .expect("added");
    host.remove_timer(removed).expect("removed");
    assert!(matches!(
        host.remove_timer(removed),
        Err(HostError::InvalidArgument(_))
    ));
    let f = fired.clone();
    host.add_timer(
        steady_now() + Duration::from_millis(5),
        Rc::new(move || f.borrow_mut().push("later")),
    )
    .expect("added");
    let start = std::time::Instant::now();
    while fired.borrow().len() < 2 && start.elapsed() < Duration::from_secs(5) {
        env.dispatch(10);
    }
    assert_eq!(*fired.borrow(), vec!["now", "later"]);
    for _ in 0..5 {
        env.dispatch(2);
    }
    assert_eq!(fired.borrow().len(), 2, "each fired once");
    assert_eq!(shell_event_source_count(), (0, 0));

    // A watch and a timer of a shell that panics in a callback go with it.
    let r = readiness.clone();
    host.watch_fd(
        std::os::fd::AsFd::as_fd(&read_end),
        FdInterest::READABLE,
        Rc::new(move |ready| r.borrow_mut().push(ready)),
    )
    .expect("watched");
    host.add_timer(steady_now() + Duration::from_secs(3600), Rc::new(|| {}))
        .expect("added");
    host.add_timer(
        Duration::ZERO,
        Rc::new(|| panic!("the test shell panics in a timer")),
    )
    .expect("added");
    assert_eq!(shell_event_source_count(), (1, 2));
    let start = std::time::Instant::now();
    while G_EMBED_MANAGER.pin().restarts() == 0 && start.elapsed() < Duration::from_secs(5) {
        env.dispatch(10);
    }
    assert_eq!(G_EMBED_MANAGER.pin().restarts(), 1);
    assert_eq!(shell_event_source_count(), (0, 0));
    let before = readiness.borrow().len();
    env.dispatch(0);
    assert_eq!(
        readiness.borrow().len(),
        before,
        "the old shell's watch is gone"
    );
    drop((read_end, write_end));
}

fn the_window_transformer_draws_the_window_moved_and_translucent() {
    use hyperwm_compositor::embed::transforms::ShellWindowTransformer;
    use hyperwm_compositor::render::transformer::transformer::{
        IWindowTransformer, WindowTransformBuffer, WindowTransformContext,
    };
    use hyperwm_embed::effects::WindowTransform;
    use hyperwm_embed::geometry::Point;
    use hyperwm_utils::math::CBox;

    let Some(_env) = Env::new() else { return };
    let (m, _output) = monitor("EMBED-1", 32.0, 32.0, 1.0);
    let target = framebuffer(32, 32);
    // The window's content: an 8x8 red buffer.
    let input = framebuffer(8, 8);
    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 32.0, 32.0);
    assert!(r.begin_full_fake_render(&m, &mut damage, target.clone()));
    r.bind_fb(&r.context, input.clone());
    {
        let mut d = r.context.data.borrow_mut();
        d.damage = Region::from_rect(0.0, 0.0, 8.0, 8.0);
        d.fb_size = Vector2D::new(8.0, 8.0);
    }
    r.set_projection_type(
        &r.context,
        hyperwm_compositor::render::types::RenderProjectionType::Export,
    );
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(1.0, 0.0, 0.0, 1.0),
        },
        &Region::from_rect(0.0, 0.0, 8.0, 8.0),
    );

    // Moved 4 to the right, at half opacity.
    let mut t = WindowTransform::identity();
    t.translate = Point { x: 4.0, y: 0.0 };
    t.opacity = 0.5;
    let transformer = ShellWindowTransformer::new(Default::default(), t);
    let current = CBox::new(0.0, 0.0, 8.0, 8.0);
    let output_box = transformer.transformed_extents(&current);
    assert_eq!(output_box, CBox::new(4.0, 0.0, 8.0, 8.0));
    let out = transformer.transform(
        &r.context,
        &WindowTransformBuffer {
            framebuffer: input.clone(),
            box_: current,
            success: true,
        },
        &WindowTransformContext {
            current_box: current,
            input_box: current,
            output_box,
            monitor: m.downgrade(),
            ..Default::default()
        },
    );
    // The output canvas: the output box widened by one pixel (1 / scale).
    assert!(out.success);
    assert_eq!(out.box_, CBox::new(3.0, -1.0, 10.0, 10.0));
    let canvas = out.framebuffer.clone();
    r.end_render(None);
    G_VULKAN.pin().finish();

    let size = canvas.framebuffer_base().size.get();
    let w = size.x as u32;
    let data = read_framebuffer(&canvas);
    // The window lands at (4, 0) on the monitor: canvas pixel (1, 1) on.
    assert!(
        close(px(&data, w, 1, 1), bgra(0.5, 0.0, 0.0, 0.5)),
        "{:?}",
        px(&data, w, 1, 1)
    );
    assert!(
        close(px(&data, w, 8, 8), bgra(0.5, 0.0, 0.0, 0.5)),
        "{:?}",
        px(&data, w, 8, 8)
    );
    assert_eq!(
        px(&data, w, 0, 0),
        [0, 0, 0, 0],
        "the padding stays transparent"
    );
    assert_eq!(
        px(&data, w, 9, 9),
        [0, 0, 0, 0],
        "the padding stays transparent"
    );

    // Half the size around the centre (4, 4), clipped to x < 4 (global; the
    // window's box is global here): (2, 2, 4, 4) clipped to (2, 2, 2, 4),
    // the canvas (1, 1, 4, 6), the window at canvas (1, 1, 4, 4), the clip
    // canvas x < 3.
    let mut damage = Region::from_rect(0.0, 0.0, 32.0, 32.0);
    assert!(r.begin_full_fake_render(&m, &mut damage, target.clone()));
    let mut t = WindowTransform::identity();
    t.scale = (0.5, 0.5);
    t.clip = Some(Rect {
        x: 0.0,
        y: 0.0,
        width: 4.0,
        height: 32.0,
    });
    let transformer = ShellWindowTransformer::new(Default::default(), t);
    let output_box = transformer.transformed_extents(&current);
    assert_eq!(output_box, CBox::new(2.0, 2.0, 2.0, 4.0));
    let out = transformer.transform(
        &r.context,
        &WindowTransformBuffer {
            framebuffer: input.clone(),
            box_: current,
            success: true,
        },
        &WindowTransformContext {
            current_box: current,
            input_box: current,
            output_box,
            monitor: m.downgrade(),
            ..Default::default()
        },
    );
    assert_eq!(out.box_, CBox::new(1.0, 1.0, 4.0, 6.0));
    let canvas = out.framebuffer.clone();
    r.end_render(None);
    G_VULKAN.pin().finish();
    let w = canvas.framebuffer_base().size.get().x as u32;
    let data = read_framebuffer(&canvas);
    assert_eq!(
        px(&data, w, 1, 2),
        bgra(1.0, 0.0, 0.0, 1.0),
        "inside the window and the clip"
    );
    assert_eq!(
        px(&data, w, 2, 4),
        bgra(1.0, 0.0, 0.0, 1.0),
        "inside the window and the clip"
    );
    assert_eq!(px(&data, w, 3, 2), [0, 0, 0, 0], "clipped");
    assert_eq!(
        px(&data, w, 0, 2),
        [0, 0, 0, 0],
        "outside the scaled window"
    );
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    run_cases(&[
        (
            "frames_call_the_shell_with_the_output_clock",
            &frames_call_the_shell_with_the_output_clock,
        ),
        (
            "a_shell_without_a_scene_is_not_called",
            &a_shell_without_a_scene_is_not_called,
        ),
        (
            "elements_draw_by_layer_z_and_commit_order",
            &elements_draw_by_layer_z_and_commit_order,
        ),
        (
            "the_wallpaper_role_replaces_the_background",
            &the_wallpaper_role_replaces_the_background,
        ),
        (
            "images_are_released_after_the_gpu",
            &images_are_released_after_the_gpu,
        ),
        (
            "presented_follows_the_output",
            &presented_follows_the_output,
        ),
        (
            "while_locked_only_the_lock_screen_is_drawn",
            &while_locked_only_the_lock_screen_is_drawn,
        ),
        (
            "a_shell_that_panics_in_render_is_restarted_while_frames_go_on",
            &a_shell_that_panics_in_render_is_restarted_while_frames_go_on,
        ),
        (
            "scene_changes_damage_what_changed",
            &scene_changes_damage_what_changed,
        ),
        (
            "the_host_hands_out_the_shared_device_and_schedules_frames",
            &the_host_hands_out_the_shared_device_and_schedules_frames,
        ),
        (
            "notifications_reach_the_shell_once",
            &notifications_reach_the_shell_once,
        ),
        (
            "a_shell_that_shows_notifications_silences_the_overlay",
            &a_shell_that_shows_notifications_silences_the_overlay,
        ),
        (
            "watches_and_timers_run_on_the_loop_and_go_with_the_shell",
            &watches_and_timers_run_on_the_loop_and_go_with_the_shell,
        ),
        (
            "the_window_transformer_draws_the_window_moved_and_translucent",
            &the_window_transformer_draws_the_window_moved_and_translucent,
        ),
        (
            "window_texture_hands_out_the_windows_shm_buffer_and_its_generations",
            &|| {
                windows::on_a_fresh_thread(
                    windows::window_texture_hands_out_the_windows_shm_buffer_and_its_generations,
                )
            },
        ),
        (
            "the_unmap_effect_holds_the_fadeout_and_draws_it_through_the_shells_transform",
            &|| {
                windows::on_a_fresh_thread(windows::the_unmap_effect_holds_the_fadeout_and_draws_it_through_the_shells_transform)
            },
        ),
    ]);
}

// ---------------------------------------------------------------------------
// Windows: their textures and the unmap effect
// ---------------------------------------------------------------------------

mod windows {
    use std::io::Write as _;
    use std::os::fd::{AsFd, OwnedFd};

    use hyperwm_compositor::compositor::G_COMPOSITOR;
    use hyperwm_compositor::config::config_value::ConfigData;
    use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
    use hyperwm_compositor::desktop::state::fadeout::{FadeoutPlane, IFadeout};
    use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
    use hyperwm_compositor::desktop::state::window_fadeout::find_window_fadeout;
    use hyperwm_compositor::desktop::state::window_state::window_state;
    use hyperwm_compositor::embed::model::window_id;
    use hyperwm_compositor::embed::registration::stop_shell;
    use hyperwm_compositor::embed::transforms::{held_fadeout, running_effects, window_transform};
    use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
    use hyperwm_compositor::helpers::color::ColorRgba;
    use hyperwm_compositor::managers::anr_manager::{AnrManager, G_ANR_MANAGER};
    use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
    use hyperwm_compositor::protocols::core::shm::{PROTO_SHM, WlShmProtocol};
    use hyperwm_compositor::render::framebuffer::IFramebuffer;
    use hyperwm_compositor::render::pass::clear_pass_element::{ClearData, ClearPassElement};
    use hyperwm_compositor::render::pass::pass_element::IPassElement;
    use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
    use hyperwm_compositor::render::vk::vk_texture::texture_image;
    use hyperwm_compositor::render::vk_renderer::VkRenderer;
    use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
    use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
    use hyperwm_embed::color::ColorDescription;
    use hyperwm_embed::effects::{EffectDecision, WindowEffectKind, WindowTransform};
    use hyperwm_embed::geometry::{Point, Rect};
    use hyperwm_embed::render::ImageSync;
    use hyperwm_embed::{Event, WindowId};
    use hyperwm_test_client::client::wayland::{
        self as cw, CcWlBuffer, CcWlCompositor, CcWlShm, CcWlShmPool, CcWlSurface,
    };
    use hyperwm_utils::math::{CBox, Region, Vector2D};
    use hyperwm_utils::memory::{Sp, make_unique, make_unique_cyclic};
    use hyperwm_utils::upcast;
    use hyperwm_vulkan::vk;

    use super::{Hooks, SharedLog, close, context, framebuffer, px, read_framebuffer, start};
    use crate::desktop_state_support::{backend_of, map, test_window_on};
    use crate::embed_desktop_support::Desk;
    use crate::surface_support::{Client, create_surface};

    /// The desktop of tests/embed_desktop_support (every option at its
    /// default but render:cm_enabled, off as in the cases above) with the
    /// renderer on lavapipe, wl_shm (version 2, as the protocol manager creates it) and a
    /// test client bound to it. Dropping it removes the shell, the fadeouts,
    /// the windows and the clients while the renderer still exists, then the
    /// renderer, then the desktop.
    pub(super) struct WindowDesk {
        client: Option<Client>,
        compositor: Option<Sp<CcWlCompositor>>,
        shm: Option<Sp<CcWlShm>>,
        surfaces: Vec<Sp<CcWlSurface>>,
        buffers: Vec<(Sp<CcWlShmPool>, Sp<CcWlBuffer>, OwnedFd)>,
        pub(super) desk: Desk,
    }

    impl WindowDesk {
        pub(super) fn new() -> Option<WindowDesk> {
            let ctx = context()?;
            let desk = Desk::with_options(&[("render:cm_enabled", ConfigData::Int(0))]);
            {
                let compositor = G_COMPOSITOR.pin();
                compositor.drm.borrow_mut().fd = -1;
                compositor.drm_render_node.borrow_mut().fd = -1;
            }
            // An unmapped window's renderer snapshot asks it whether the
            // window responds.
            G_ANR_MANAGER.set(AnrManager::create());
            PROTO_SHM.set(make_unique_cyclic(|this| {
                WlShmProtocol::new(
                    this,
                    &hyperwm_protocols::wayland::WL_SHM_INTERFACE,
                    2,
                    "WLSHM",
                )
            }));
            let vkimpl = VulkanImpl::with_context(ctx).expect("the Vulkan backend");
            G_VULKAN.set(make_unique(vkimpl));
            assert!(
                G_VULKAN.pin().init_shaders(""),
                "the vertex shaders are embedded"
            );
            let backend: hyperwm_utils::memory::Up<dyn IRendererImpl> =
                upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
            G_RENDERER.set(make_unique(Renderer::new(backend)));
            G_RENDERER.pin().assets_initialised.set(true);
            // A client connected after wl_shm exists sees it.
            let client = desk.env.connect();
            let compositor = client.compositor();
            let shm = CcWlShm::new(client.bind(&cw::WL_SHM_INTERFACE, 2));
            desk.env.roundtrip(&client);
            Some(WindowDesk {
                client: Some(client),
                compositor: Some(compositor),
                shm: Some(shm),
                surfaces: Vec::new(),
                buffers: Vec::new(),
                desk,
            })
        }

        fn client(&self) -> &Client {
            self.client.as_ref().expect("connected")
        }

        fn roundtrip(&self) {
            self.desk.env.roundtrip(self.client());
        }

        /// A `w` x `h` monitor at (0, 0) and scale 1 in ARGB8888, known to
        /// the monitor state.
        pub(super) fn monitor(&self, name: &str, w: f64, h: f64) -> MonitorSp {
            let (m, output) = self.desk.monitor_with_output(name, Vector2D::new(0.0, 0.0));
            output.base.state.set_format(DRM_FORMAT_ARGB8888);
            let size = Vector2D::new(w, h);
            m.size.set(size);
            m.pixel_size.set(size);
            m.transformed_size.set(size);
            m.drm_format.set(DRM_FORMAT_ARGB8888);
            m.image_description.set(get_default_image_description());
            m.damage.set_size(&size);
            m
        }

        /// A surface of the client: the client's object and the server's.
        pub(super) fn surface(&mut self) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
            let (surface, server) = create_surface(
                &self.desk.env,
                self.client(),
                self.compositor.as_ref().expect("bound"),
            );
            self.surfaces.push(surface.clone());
            (surface, server)
        }

        /// A `w` x `h` wl_shm ARGB8888 buffer in a memfd whose pixel (x, y)
        /// has the bytes `pixel(x, y)` (B, G, R, A in memory).
        pub(super) fn buffer(
            &mut self,
            w: i32,
            h: i32,
            pixel: impl Fn(i32, i32) -> [u8; 4],
        ) -> Sp<CcWlBuffer> {
            let bytes = pixels(w, h, pixel);
            let fd = rustix::fs::memfd_create(
                "hyperwm-embed-render-test",
                rustix::fs::MemfdFlags::CLOEXEC,
            )
            .expect("memfd");
            let mut file = std::fs::File::from(fd);
            file.write_all(&bytes).expect("fill memfd");
            let fd = OwnedFd::from(file);
            let shm = self.shm.as_ref().expect("bound");
            let pool = CcWlShmPool::new(
                shm.send_create_pool(fd.as_fd(), bytes.len() as i32)
                    .expect("create_pool"),
            );
            let buffer = CcWlBuffer::new(
                pool.send_create_buffer(0, w, h, w * 4, cw::WlShmFormat::ARGB8888)
                    .expect("create_buffer"),
            );
            self.roundtrip();
            self.buffers.push((pool, buffer.clone(), fd));
            buffer
        }

        /// Attaches `buffer` (`w` x `h`) to `surface`, damages all of it and
        /// commits; the server handles it.
        pub(super) fn commit(&self, surface: &CcWlSurface, buffer: &CcWlBuffer, w: i32, h: i32) {
            surface.send_attach(Some(buffer), 0, 0);
            surface.send_damage_buffer(0, 0, w, h);
            surface.send_commit();
            self.roundtrip();
        }
    }

    impl Drop for WindowDesk {
        fn drop(&mut self) {
            stop_shell();
            fading_out_state().clear();
            window_state().clear();
            self.buffers.clear();
            self.surfaces.clear();
            self.shm = None;
            self.compositor = None;
            self.client = None;
            // The server's surfaces (and their textures) go while the
            // renderer exists.
            self.desk.env.display.destroy_clients();
            G_RENDERER.reset();
            if let Some(vkimpl) = G_VULKAN.try_pin() {
                vkimpl.finish();
            }
            G_VULKAN.reset();
            PROTO_SHM.reset();
            G_ANR_MANAGER.reset();
        }
    }

    /// Runs a window case on a thread of its own: the desktop's state
    /// (`window_state()`, the event bus, the globals) is thread-local and
    /// created once per thread, and the cases above already created it on
    /// this one with listeners on a bus the desktop resets. A panic fails the
    /// case.
    pub(super) fn on_a_fresh_thread(case: fn()) {
        if let Err(panic) = std::thread::spawn(case).join() {
            std::panic::resume_unwind(panic);
        }
    }

    /// The bytes of a `w` x `h` image whose pixel (x, y) is `pixel(x, y)`.
    fn pixels(w: i32, h: i32, pixel: impl Fn(i32, i32) -> [u8; 4]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                bytes.extend_from_slice(&pixel(x, y));
            }
        }
        bytes
    }

    /// A mapped test window of `surface` at `b` (logical, global).
    fn window(server: Sp<WlSurfaceResource>, b: CBox) -> WindowSp {
        let w = test_window_on("app.embed", "Embed", None, server);
        map(&w);
        w.geometric
            .position_animation()
            .pin()
            .set_value_and_warp(b.pos());
        w.geometric
            .size_animation()
            .pin()
            .set_value_and_warp(b.size());
        w
    }

    /// The `WindowTextureUpdated` events the shell got, in order.
    fn texture_updates(log: &SharedLog) -> Vec<(WindowId, u64)> {
        log.borrow()
            .events_of(0)
            .into_iter()
            .filter_map(|e| match e {
                Event::WindowTextureUpdated { window, generation } => Some((window, generation)),
                _ => None,
            })
            .collect()
    }

    /// Reads a texture of `w` x `h` back as ARGB8888 (B, G, R, A bytes).
    fn read_texture(
        texture: &Sp<dyn hyperwm_compositor::render::texture::ITexture>,
        w: u32,
        h: u32,
    ) -> Vec<u8> {
        let mut out = vec![0u8; (w * h * 4) as usize];
        assert!(G_VULKAN.pin().read_texture_pixels(
            texture,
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

    /// `Host::window_texture` on a mapped window with a wl_shm buffer: the
    /// image is the texture the renderer uploaded the buffer into (its
    /// handle, B8G8R8A8_UNORM for ARGB8888 (hyperwm-vulkan's format table),
    /// the buffer's size, the layout it rests in), with the buffer's pixels;
    /// sRGB (no color-management surface), ordered by the shared queue. The
    /// generation counts the buffers committed since the shell first asked
    /// (0 for the buffer before), and a watched window's next buffer is
    /// announced at the loop's idle point with generation 1.
    pub(super) fn window_texture_hands_out_the_windows_shm_buffer_and_its_generations() {
        let Some(mut d) = WindowDesk::new() else {
            return;
        };
        let m = d.monitor("EMBED-1", 64.0, 64.0);
        let ws = d.desk.workspace(1, &m);
        d.desk.show(&m, &ws);
        let log = start(Hooks::default());
        let host = log.borrow().host();

        // A 4x4 buffer: the left half blue, the right half red.
        let first = |x: i32, _: i32| {
            if x < 2 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        };
        let (surface, server) = d.surface();
        let buffer = d.buffer(4, 4, first);
        d.commit(&surface, &buffer, 4, 4);
        let w = window(server.clone(), CBox::new(8.0, 8.0, 4.0, 4.0));
        let id = window_id(&w);

        let texture = server.current.borrow().texture.clone();
        assert!(texture.valid(), "the renderer uploaded the buffer");
        let (image, format, width, height, layout) =
            texture_image(&texture).expect("a Vulkan image");
        let tex = host
            .window_texture(id)
            .expect("a mapped window with a buffer has a texture");
        assert_eq!(tex.window, id);
        assert_eq!(tex.image, image, "the uploaded texture's image");
        assert_ne!(tex.image, vk::Image::null());
        assert_eq!(
            (tex.format, format),
            (vk::Format::B8G8R8A8_UNORM, vk::Format::B8G8R8A8_UNORM)
        );
        assert_eq!((tex.width, tex.height), (4, 4));
        assert_eq!((width, height), (4, 4));
        assert_eq!(tex.layout, layout);
        assert_eq!(tex.color, ColorDescription::srgb());
        assert_eq!(tex.sync, ImageSync::QueueOrder);
        assert_eq!(tex.generation, 0, "committed before the shell asked");
        assert_eq!(
            read_texture(&texture, 4, 4),
            pixels(4, 4, first),
            "the buffer's pixels"
        );

        // Watched: the next buffer (the top half green, the bottom half
        // white) is generation 1, announced at the idle point.
        host.watch_window_texture(id, true).expect("watched");
        let second = |_: i32, y: i32| {
            if y < 2 {
                [0, 255, 0, 255]
            } else {
                [255, 255, 255, 255]
            }
        };
        let buffer = d.buffer(4, 4, second);
        d.commit(&surface, &buffer, 4, 4);
        assert!(
            texture_updates(&log).is_empty(),
            "not before the idle point"
        );
        d.desk.event_loop.dispatch();
        assert_eq!(texture_updates(&log), vec![(id, 1)]);
        let tex = host.window_texture(id).expect("a texture");
        assert_eq!(tex.generation, 1);
        let texture = server.current.borrow().texture.clone();
        assert_eq!(
            tex.image,
            texture_image(&texture).expect("a Vulkan image").0
        );
        assert_eq!(
            read_texture(&texture, 4, 4),
            pixels(4, 4, second),
            "the new buffer's pixels"
        );
        drop((w, surface));
    }

    /// Draws `m`'s window fadeouts on `ws` into `fb` (a transparent clear,
    /// then every window plane) and reads it back.
    fn draw_fadeouts(m: &MonitorSp, ws: &WorkspaceSp, fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
        let size = fb.framebuffer_base().size.get();
        let r = G_RENDERER.pin();
        let mut damage = Region::from_rect(0.0, 0.0, size.x, size.y);
        assert!(r.begin_full_fake_render(m, &mut damage, fb.clone()));
        Renderer::add_pass_element(
            &r.context,
            upcast!(
                make_unique(ClearPassElement::new(ClearData {
                    color: ColorRgba::new(0.0, 0.0, 0.0, 0.0)
                })),
                dyn IPassElement
            ),
        );
        for plane in [
            FadeoutPlane::WindowTiled,
            FadeoutPlane::WindowFloating,
            FadeoutPlane::WindowOverFullscreen,
        ] {
            r.render_fadeouts(&r.context, m, plane, ws.clone());
        }
        r.end_render(None);
        G_VULKAN.pin().finish();
        read_framebuffer(fb)
    }

    fn moved(x: f64, opacity: f32, clip: Option<Rect>) -> WindowTransform {
        let mut t = WindowTransform::identity();
        t.translate = Point { x, y: 0.0 };
        t.opacity = opacity;
        t.clip = clip;
        t
    }

    /// The unmap effect (contract 1.x, `WindowEffectKind::Unmap`): offered
    /// when the window unmaps, with its box; taken, the fadeout of its
    /// snapshot is held (not done, its opacity fixed) and drawn through the
    /// transforms the shell sets for the window's id, from inside the call
    /// on; `finish_effect` releases it (done at once, removed with the next
    /// cleanup), and so does the shell going.
    ///
    /// Expected pixels, from the fadeout's snapshot (the monitor-sized
    /// picture of the window the renderer made when it unmapped): the window
    /// (16, 16, 16, 16) moved by (16, 0) is (32, 16, 16, 16), so snapshot
    /// pixel (x, y) is drawn at (x + 16, y); at opacity 0.5 over the
    /// transparent clear every premultiplied channel halves; the clip x < 40
    /// keeps (32, 16, 8, 16) of it.
    pub(super) fn the_unmap_effect_holds_the_fadeout_and_draws_it_through_the_shells_transform() {
        let Some(mut d) = WindowDesk::new() else {
            return;
        };
        let m = d.monitor("EMBED-1", 64.0, 64.0);
        let ws = d.desk.workspace(1, &m);
        d.desk.show(&m, &ws);
        // Shown: the workspace's fade-in has ended (its windows are drawn at
        // the workspace's opacity, and `show` starts no animation).
        ws.alpha.pin().set_value_and_warp(1.0);
        let half = moved(16.0, 0.5, None);
        // The shell takes Map and finishes it at once (the fade-in
        // ends: the window is opaque when it unmaps); it takes Unmap and sets
        // the window's transform inside the call.
        let log = start(Hooks {
            on_effect: Some(Box::new(move |_, host, effect| match effect.kind {
                WindowEffectKind::Map => {
                    host.finish_effect(effect.id).expect("finished");
                    EffectDecision::Take
                }
                WindowEffectKind::Unmap => {
                    host.set_window_transform(effect.windows[0], Some(half))
                        .expect("set");
                    EffectDecision::Take
                }
                _ => EffectDecision::Default,
            })),
            ..Default::default()
        });
        let host = log.borrow().host();
        let red = |_: i32, _: i32| [0, 0, 255, 255];
        let (surface, server) = d.surface();
        let buffer = d.buffer(16, 16, red);
        d.commit(&surface, &buffer, 16, 16);
        let w = window(server, CBox::new(16.0, 16.0, 16.0, 16.0));
        let id = window_id(&w);
        assert!(running_effects().is_empty(), "Map finished inside the call");

        backend_of(&w).base.events.unmap.emit(());
        let unmap = log
            .borrow()
            .effects
            .iter()
            .map(|(_, e)| e.clone())
            .find(|e| e.kind == WindowEffectKind::Unmap)
            .expect("the unmap effect is offered");
        assert_eq!(unmap.windows, vec![id]);
        let b = Rect {
            x: 16.0,
            y: 16.0,
            width: 16.0,
            height: 16.0,
        };
        assert_eq!((unmap.from, unmap.to), (b, b));
        assert_eq!(running_effects(), vec![unmap.id]);
        let fadeout = held_fadeout(id);
        assert!(fadeout.valid(), "the snapshot's fadeout is held");
        assert!(fadeout == find_window_fadeout(id.0));
        assert!(fadeout.held() && !fadeout.done());
        assert_eq!(fadeout.shell_transform(), Some(half), "set inside the call");
        assert_eq!(window_transform(id), Some(half));
        // The window was opaque: 1 * 0.5.
        assert_eq!(fadeout.alpha(), 0.5);

        let fb = framebuffer(64, 64);
        // The snapshot as the renderer made it: the window's pixels (how the
        // renderer draws a window is not this case's subject).
        let snapshot = read_framebuffer(&fadeout.framebuffer());
        let source = px(&snapshot, 64, 24, 24);
        assert_ne!(source[3], 0, "the window is in its snapshot");
        assert_eq!(
            px(&snapshot, 64, 40, 24),
            [0, 0, 0, 0],
            "nothing right of the window"
        );
        let scaled = |p: [u8; 4], a: f32| p.map(|c| (f32::from(c) * a).round() as u8);
        let data = draw_fadeouts(&m, &ws, &fb);
        // Window pixel (24, 24) lands at (40, 24), at half opacity
        // (premultiplied: every channel halves).
        assert!(
            close(px(&data, 64, 40, 24), scaled(source, 0.5)),
            "{:?} for {source:?}",
            px(&data, 64, 40, 24)
        );
        assert_eq!(
            px(&data, 64, 20, 24),
            [0, 0, 0, 0],
            "not where the window was"
        );

        // Clipped (global): only x < 40 shows, opaque.
        let clipped = moved(
            16.0,
            1.0,
            Some(Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 64.0,
            }),
        );
        host.set_window_transform(id, Some(clipped)).expect("set");
        assert_eq!(fadeout.shell_transform(), Some(clipped));
        let data = draw_fadeouts(&m, &ws, &fb);
        // Window pixel (20, 24) lands at (36, 24).
        assert!(
            close(px(&data, 64, 36, 24), px(&snapshot, 64, 20, 24)),
            "inside the clip"
        );
        assert_eq!(px(&data, 64, 44, 24), [0, 0, 0, 0], "clipped");
        // The clip in the monitor's pixels (monitor at (0, 0), scale 1).
        assert_eq!(fadeout.clip_box(), CBox::new(0.0, 0.0, 40.0, 64.0));

        // Scaled: half the size around the centre (24, 24) is (20, 20, 8, 8),
        // moved by (16, 0) (36, 20, 8, 8); the monitor-sized snapshot scales
        // by 8 / 16 with the window's old corner (16, 16) on the new one:
        // (36 - 16 * 0.5, 20 - 16 * 0.5, 64 * 0.5, 64 * 0.5).
        let mut scaled_t = moved(16.0, 1.0, None);
        scaled_t.scale = (0.5, 0.5);
        host.set_window_transform(id, Some(scaled_t)).expect("set");
        assert_eq!(fadeout.drawn_box(), CBox::new(36.0, 20.0, 8.0, 8.0));
        assert_eq!(fadeout.render_box(), CBox::new(28.0, 12.0, 32.0, 32.0));
        assert_eq!(fadeout.clip_box(), CBox::default(), "no clip");
        // An empty clip shows nothing.
        let mut nothing = moved(0.0, 1.0, Some(Rect::default()));
        nothing.scale = (1.0, 1.0);
        host.set_window_transform(id, Some(nothing)).expect("set");
        assert_eq!(fadeout.alpha(), 0.0);
        host.set_window_transform(id, Some(clipped)).expect("set");
        // Still held while the shell animates; the compositor's fade-out does not run.
        assert!(fadeout.held() && !fadeout.done());
        assert_eq!(fadeout.alpha(), 1.0);

        // Finished: done at once, gone with the next cleanup.
        host.finish_effect(unmap.id).expect("finished");
        assert!(running_effects().is_empty());
        assert!(!fadeout.held() && fadeout.done());
        assert!(!held_fadeout(id).valid());
        fading_out_state().cleanup_for_monitor(&m);
        assert!(
            !find_window_fadeout(id.0).valid(),
            "removed with the cleanup"
        );
        let data = draw_fadeouts(&m, &ws, &fb);
        assert_eq!(
            px(&data, 64, 36, 24),
            [0, 0, 0, 0],
            "nothing drawn any more"
        );

        // The shell going releases the fadeout its unmap effect holds.
        let (surface, server) = d.surface();
        let buffer = d.buffer(16, 16, red);
        d.commit(&surface, &buffer, 16, 16);
        let other = window(server, CBox::new(8.0, 8.0, 16.0, 16.0));
        let other_id = window_id(&other);
        backend_of(&other).base.events.unmap.emit(());
        let held = held_fadeout(other_id);
        assert!(held.valid() && held.held());
        stop_shell();
        assert!(!held.held() && held.done(), "released with the shell");
        drop((w, other));
    }
}
