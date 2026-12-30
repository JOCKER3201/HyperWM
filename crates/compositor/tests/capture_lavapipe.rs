// HyperWM's end-to-end tests of the screen sharing copy paths
// (the screenshare frame's dmabuf and shm copies) on the real Vulkan renderer
// on lavapipe: a monitor's mirror framebuffer filled with a known colour is
// copied into a client's dmabuf (an exportable lavapipe image, the copy
// completing through the renderer's completion callback) and into a client's
// shm buffer (the framebuffer read-back), and the client buffers are read
// back. The expected bytes are the clear colour as UNORM (round(c * 255)),
// in the buffers' byte orders.
//
// tests/capture_cursor adds the cases of the software cursor in captures: a
// real client captures a monitor's frame with and without the cursor, with
// the compositor of tests/kiosk_support.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section 7.
// `main` selects lavapipe before any Vulkan instance exists
// (docs/FOUNDATION.md, "Vulkan tests"); nothing selects a real GPU.

mod capture_cursor;
mod capture_support;
mod kiosk_support;

use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, DmabufAttrs, IBuffer, ShmAttrs,
    buffer_base_destructor,
};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionManager, G_DYNAMIC_PERMISSION_MANAGER,
};
use hyperwm_compositor::managers::screenshare::screenshare_frame::ScreenshareFrame;
use hyperwm_compositor::managers::screenshare::screenshare_manager::{
    G_SCREENSHARE_MANAGER, ScreenshareError, ScreenshareManager, ScreenshareResult, mgr,
};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::protocols::types::buffer::{
    CompositorBufferBase, ICompositorBuffer, compositor_buffer_lock_base,
    compositor_buffer_locked_base, compositor_buffer_send_release_base,
    compositor_buffer_unlock_base,
};
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_drm::{DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XBGR8888};
use hyperwm_protocols::wayland;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions, vk};
use hyperwm_wayland_server::Display;

const W: u32 = 32;
const H: u32 = 16;

/// The mirror's colour.
const COLOR: (f32, f32, f32, f32) = (0.25, 0.5, 0.75, 1.0);

fn context() -> Option<Context> {
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    CONTEXT
        .get_or_init(|| {
            Some(
                Context::new(&ContextOptions {
                    application_name: "hyperwm-compositor capture_lavapipe".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

/// UNORM: round(c * 255).
fn unorm(c: f32) -> u8 {
    (c * 255.0).round() as u8
}

/// The R8G8B8A8 bytes (ABGR8888) of the colour.
fn rgba() -> [u8; 4] {
    [
        unorm(COLOR.0),
        unorm(COLOR.1),
        unorm(COLOR.2),
        unorm(COLOR.3),
    ]
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| x.abs_diff(*y) <= 1)
}

/// The renderer on lavapipe as the compositor creates it at startup, the
/// screen sharing manager after it, the managers a monitor's addition to the
/// monitor state reaches, and a `W`x`H` monitor of XBGR8888 (its captures
/// offer ABGR8888 and XBGR8888) in the monitor state.
struct Env {
    ctx: Context,
    _slots:
        std::collections::HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef>,
    display: Display,
    client: capture_support::RawClient,
    monitor: hyperwm_compositor::desktop::desktop_types::MonitorSp,
}

impl Env {
    fn new() -> Option<Env> {
        let ctx = context()?;
        let slots = capture_support::options(&[]);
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
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(DynamicPermissionManager::new()));
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));

        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // the assets (the lock screen's textures) belong to unit overlays; no frame here draws one
        G_RENDERER.pin().assets_initialised.set(true);
        G_SCREENSHARE_MANAGER.set(make_unique(ScreenshareManager::new()));

        let monitor =
            capture_support::make_monitor("capture-lavapipe", Vector2D::new(W as f64, H as f64));
        monitor.position.set(Vector2D::new(0.0, 0.0));
        monitor.scale.set(1.0);
        monitor.image_description.set(
            hyperwm_compositor::helpers::cm::color_management::get_default_image_description(),
        );
        monitor.damage.set_size(&Vector2D::new(W as f64, H as f64));
        monitor
            .output
            .get()
            .output_base()
            .state
            .set_format(DRM_FORMAT_XBGR8888);
        monitor_state().add(monitor.clone());

        let client = capture_support::RawClient::new(&display);
        Some(Env {
            ctx,
            _slots: slots,
            display,
            client,
            monitor,
        })
    }

    /// Fills the monitor's mirror framebuffer (what the normal render does
    /// when a capture needs it) with `COLOR`.
    fn fill_mirror(&self) {
        let resources = self.monitor.resources();
        let mirror = resources.pin().mirror_fb();
        assert!(mirror.is_allocated());
        let renderer = G_RENDERER.pin();
        let mut damage = Region::from_rect(0.0, 0.0, W as f64, H as f64);
        assert!(renderer.begin_full_fake_render(&self.monitor, &mut damage, mirror));
        renderer.start_render_pass(renderer.context());
        renderer.draw_clear(
            renderer.context(),
            &ClearData {
                color: ColorRgba::new(COLOR.0, COLOR.1, COLOR.2, COLOR.3),
            },
            &Region::from_rect(0.0, 0.0, W as f64, H as f64),
        );
        renderer.end_render(None);
        G_VULKAN.pin().finish();
        assert!(resources.pin().has_mirror_fb());
    }

    /// Ties `buffer` to a wl_buffer of the client (the buffer resource the
    /// capture checks).
    fn attach_resource(&self, base: &CompositorBufferBase, buffer: Sp<dyn ICompositorBuffer>) {
        let wire = wayland::WlBuffer::new(&self.client.client, 1, self.client.next_id());
        base.resource
            .set(WlBufferResource::create(wire.downgrade()));
        base.resource.pin().buffer.set(buffer.downgrade());
        assert!(base.resource.pin().good());
    }

    /// Shares one frame of a monitor session into `buffer`, commits, and
    /// runs the event loop until the copy completed (at most two seconds).
    fn copy_into(&self, buffer: Sp<dyn ICompositorBuffer>) -> Vec<ScreenshareResult> {
        let session = mgr()
            .pin()
            .new_session_monitor(Some(self.client.client.clone()), self.monitor.clone());
        assert!(session.valid());
        assert!(session.is_active());
        assert_eq!(
            session.allowed_formats(),
            vec![DRM_FORMAT_ABGR8888, DRM_FORMAT_XBGR8888]
        );
        // the mirror is kept while a monitor session is active (the normal
        // render fills it for the capture)
        self.fill_mirror();
        let results = Rc::new(RefCell::new(Vec::new()));
        let r = results.clone();
        let frame = session.next_frame(false);
        assert_eq!(
            frame.share(
                buffer,
                &Region::new(),
                ScreenshareFrame::make_callback(move |result| r.borrow_mut().push(result)),
            ),
            ScreenshareError::None
        );
        mgr().pin().on_output_commit(&self.monitor, true);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !results.borrow().contains(&ScreenshareResult::Copied)
            && !results.borrow().contains(&ScreenshareResult::NotCopied)
            && Instant::now() < deadline
        {
            self.display
                .get_event_loop()
                .dispatch(10)
                .expect("dispatch");
        }
        assert!(frame.done());
        drop(frame);
        drop(session);
        results.borrow().clone()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.display.destroy_clients();
        G_SCREENSHARE_MANAGER.reset();
        monitor_state().finish();
        reset_monitor_state();
        self.monitor.reset();
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        pointer_manager::mgr().reset();
        G_DYNAMIC_PERMISSION_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        let _ = &self.ctx;
    }
}

/// A client's dmabuf: an exportable linear ABGR8888 lavapipe image.
struct DmabufBuffer {
    base: BufferBase,
    compositor_base: CompositorBufferBase,
    attrs: DmabufAttrs,
    dmabuf: hyperwm_vulkan::Dmabuf,
    _image: hyperwm_vulkan::image::Image,
}

impl Object for DmabufBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(DmabufBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl IBuffer for DmabufBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }
    fn update(&self, _: &Region) {}
    fn is_synchronous(&self) -> bool {
        false
    }
    fn good(&self) -> bool {
        true
    }
    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }
    fn lock(&self) {
        compositor_buffer_lock_base(self);
    }
    fn unlock(&self) {
        compositor_buffer_unlock_base(self);
    }
    fn send_release(&self) {
        compositor_buffer_send_release_base(self);
    }
    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for DmabufBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

impl DmabufBuffer {
    fn new(ctx: &Context) -> Option<Sp<DmabufBuffer>> {
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::SAMPLED;
        let image = hyperwm_vulkan::image::Image::new_exportable(
            ctx,
            W,
            H,
            DRM_FORMAT_ABGR8888,
            &[DRM_FORMAT_MOD_LINEAR],
            usage,
        )
        .ok()?;
        let dmabuf = image.export_dmabuf().ok()?;
        let mut attrs = DmabufAttrs {
            success: true,
            size: Vector2D::new(W as f64, H as f64),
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
        let buffer = make_shared(DmabufBuffer {
            base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            attrs,
            dmabuf,
            _image: image,
        });
        buffer.base.size.set(Vector2D::new(W as f64, H as f64));
        // a client dmabuf is imported as its texture when it is created (LinuxDMABuffer)
        let texture = G_RENDERER.pin().create_texture_dmabuf(&buffer.attrs, false);
        assert!(texture.valid());
        buffer.compositor_base.texture.set(texture);
        Some(buffer)
    }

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

/// A client's shm buffer: ABGR8888 pixels in memory the framebuffer's
/// read-back writes into.
struct ShmBuffer {
    base: BufferBase,
    compositor_base: CompositorBufferBase,
    pixels: RefCell<Vec<u8>>,
    reads: Cell<u32>,
}

impl Object for ShmBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(ShmBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl IBuffer for ShmBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        BufferType::Shm
    }
    fn update(&self, _: &Region) {}
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
    fn shm(&self) -> ShmAttrs {
        ShmAttrs {
            success: true,
            fd: -1,
            format: DRM_FORMAT_ABGR8888,
            size: Vector2D::new(W as f64, H as f64),
            stride: (W * 4) as i32,
            offset: 0,
        }
    }
    fn begin_data_ptr(&self, _: u32) -> (*mut u8, u32, usize) {
        self.reads.set(self.reads.get() + 1);
        let mut pixels = self.pixels.borrow_mut();
        let len = pixels.len();
        (pixels.as_mut_ptr(), DRM_FORMAT_ABGR8888, len)
    }
    fn lock(&self) {
        compositor_buffer_lock_base(self);
    }
    fn unlock(&self) {
        compositor_buffer_unlock_base(self);
    }
    fn send_release(&self) {
        compositor_buffer_send_release_base(self);
    }
    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for ShmBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

fn monitor_capture_into_a_dmabuf_completes_through_the_renderers_completion_and_holds_the_mirror() {
    let Some(env) = Env::new() else { return };
    let Some(buffer) = DmabufBuffer::new(&env.ctx) else {
        hyperwm_vulkan::testing::skip("lavapipe exports no linear ABGR8888 image");
        return;
    };
    env.attach_resource(
        &buffer.compositor_base,
        upcast!(buffer.clone(), dyn ICompositorBuffer),
    );
    let results = env.copy_into(upcast!(buffer.clone(), dyn ICompositorBuffer));
    assert_eq!(
        results,
        vec![ScreenshareResult::Timestamp, ScreenshareResult::Copied]
    );
    G_VULKAN.pin().finish();
    let pixels = buffer.read(&env.ctx);
    for (x, y) in [(0, 0), (W - 1, 0), (W / 2, H / 2), (W - 1, H - 1)] {
        let i = ((y * W + x) * 4) as usize;
        let px = [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]];
        assert!(
            near(px, rgba()),
            "pixel ({x}, {y}) {px:?}, expected {:?}",
            rgba()
        );
    }
}

fn monitor_capture_into_shm_reads_the_frame_back_into_the_client_buffer() {
    let Some(env) = Env::new() else { return };
    let buffer = make_shared(ShmBuffer {
        base: BufferBase::default(),
        compositor_base: CompositorBufferBase::default(),
        pixels: RefCell::new(vec![0u8; (W * H * 4) as usize]),
        reads: Cell::new(0),
    });
    buffer.base.size.set(Vector2D::new(W as f64, H as f64));
    env.attach_resource(
        &buffer.compositor_base,
        upcast!(buffer.clone(), dyn ICompositorBuffer),
    );
    let results = env.copy_into(upcast!(buffer.clone(), dyn ICompositorBuffer));
    assert_eq!(
        results,
        vec![ScreenshareResult::Timestamp, ScreenshareResult::Copied]
    );
    assert_eq!(buffer.reads.get(), 1);
    let pixels = buffer.pixels.borrow();
    for (x, y) in [(0, 0), (W - 1, 0), (W / 2, H / 2), (W - 1, H - 1)] {
        let i = ((y * W + x) * 4) as usize;
        let px = [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]];
        assert!(
            near(px, rgba()),
            "pixel ({x}, {y}) {px:?}, expected {:?}",
            rgba()
        );
    }
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    let cursor_cases = capture_cursor::cases();
    let mut cases: Vec<(&str, &dyn Fn())> = vec![
        (
            "monitor_capture_into_a_dmabuf_completes_through_the_renderers_completion_and_holds_the_mirror",
            &monitor_capture_into_a_dmabuf_completes_through_the_renderers_completion_and_holds_the_mirror,
        ),
        (
            "monitor_capture_into_shm_reads_the_frame_back_into_the_client_buffer",
            &monitor_capture_into_shm_reads_the_frame_back_into_the_client_buffer,
        ),
    ];
    cases.extend(cursor_cases.iter().map(|(name, case)| (*name, &**case)));
    run_cases(&cases);
}
