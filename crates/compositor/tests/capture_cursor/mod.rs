// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test support and cases of the capture unit: the software cursor in
// captures of a monitor, on the real Vulkan renderer on lavapipe.
//
// The in-process compositor is tests/kiosk_support's (the headless backend,
// whose outputs' swapchains hold exportable lavapipe images, and every global
// of the compositor); a real client binds wlr-screencopy or
// ext-image-copy-capture, asks for a capture with or without the cursor, and
// reads the shm buffer it gave. The headless backend has no cursor plane, so
// the cursor is a software cursor: the monitor's frame draws it at the
// pointer's position.
//
// The rule (wlr-screencopy `overlay_cursor`, ext-image-copy-capture option
// `paint_cursors`): a capture asked without the cursor must not contain the
// software cursor; a capture asked with it contains the cursor exactly once;
// the monitor's own frame shows the cursor in both cases.
//
// Colour management is off, so straight sRGB colours reach the buffers
// unchanged and UNORM stores round(c * 255); pixels are compared within one
// step. Every case runs on a thread of its own (the compositor's globals are
// thread-local). Without lavapipe (or without dmabuf export) a case prints
// `skipped:` and passes.

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::fs::FileExt as _;
use std::rc::Rc;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::Backend;
use hyperwm_backend::buffer::buffer::{
    BufferBase, BufferType, DmabufAttrs, IBuffer, ShmAttrs, buffer_base_destructor,
};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionManager, G_DYNAMIC_PERMISSION_MANAGER,
};
use hyperwm_compositor::managers::screenshare::screenshare_manager::{
    G_SCREENSHARE_MANAGER, ScreenshareManager,
};
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_drm::fourcc::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_FORMAT_XBGR8888, DRM_FORMAT_XRGB8888,
};
use hyperwm_protocols::wayland::WlOutputTransform;
use hyperwm_test_client::client::ext_image_capture_source_v1::{
    CcExtImageCaptureSourceV1, CcExtOutputImageCaptureSourceManagerV1,
    EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::ext_image_copy_capture_v1::{
    CcExtImageCopyCaptureFrameV1, CcExtImageCopyCaptureManagerV1, CcExtImageCopyCaptureSessionV1,
    EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE, ExtImageCopyCaptureManagerV1Options,
};
use hyperwm_test_client::client::wayland::{
    CcWlBuffer, CcWlOutput, CcWlShm, CcWlShmPool, WL_OUTPUT_INTERFACE, WL_SHM_INTERFACE,
    WlShmFormat,
};
use hyperwm_test_client::client::wlr_screencopy_unstable_v1::{
    CcZwlrScreencopyFrameV1, CcZwlrScreencopyManagerV1, ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared, make_shared_cyclic, make_unique,
};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, skip};
use hyperwm_vulkan::{Context, ContextOptions, vk};

use crate::kiosk_support::World;

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

// ---------------------------------------------------------------------------
// Buffers
// ---------------------------------------------------------------------------

/// A swapchain buffer: an exportable lavapipe image as a dmabuf.
struct SwapchainBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
    dmabuf: hyperwm_vulkan::Dmabuf,
    _image: hyperwm_vulkan::image::Image,
}

impl Object for SwapchainBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(SwapchainBuffer: dyn IBuffer);

impl IBuffer for SwapchainBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        0
    }
    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }
    fn update(&self, _damage: &Region) {}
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

impl SwapchainBuffer {
    /// The image's pixels, read through a second import of the dmabuf.
    fn image(&self, ctx: &Context) -> Image {
        let planes = self.dmabuf.plane_refs();
        let import = self.dmabuf.as_import(&planes);
        let texture =
            hyperwm_vulkan::Texture::from_dmabuf(ctx, &import).expect("an import of the buffer");
        let mut data = vec![0u8; (self.dmabuf.width * self.dmabuf.height * 4) as usize];
        texture
            .read_pixels(self.dmabuf.width * 4, &mut data)
            .expect("read-back");
        Image {
            width: self.dmabuf.width,
            height: self.dmabuf.height,
            fourcc: self.dmabuf.fourcc,
            data,
        }
    }
}

/// An allocator of linear, exportable lavapipe images.
struct SwapchainAllocator {
    backend: Wp<Backend>,
    ctx: Context,
}

impl Object for SwapchainAllocator {}
hyperwm_utils::impl_castable!(SwapchainAllocator: dyn IAllocator);

impl IAllocator for SwapchainAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let format = if params.format == DRM_FORMAT_INVALID {
            DRM_FORMAT_ARGB8888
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
        let buffer = make_shared(SwapchainBuffer {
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

/// A cursor image in CPU memory as the cursor manager's buffers hold one:
/// ARGB8888 pixels, `begin_data_ptr` giving the stride.
struct CursorBuffer {
    base: BufferBase,
    pixels: RefCell<Vec<u8>>,
}

impl Object for CursorBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(CursorBuffer: dyn IBuffer);

impl IBuffer for CursorBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        0
    }
    fn type_(&self) -> BufferType {
        BufferType::Shm
    }
    fn update(&self, _damage: &Region) {}
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
    fn shm(&self) -> ShmAttrs {
        let size = self.base.size.get();
        ShmAttrs {
            success: true,
            fd: -1,
            format: DRM_FORMAT_ARGB8888,
            size,
            stride: size.x as i32 * 4,
            offset: 0,
        }
    }
    fn begin_data_ptr(&self, _flags: u32) -> (*mut u8, u32, usize) {
        let stride = self.base.size.get().x as usize * 4;
        (
            self.pixels.borrow_mut().as_mut_ptr(),
            DRM_FORMAT_ARGB8888,
            stride,
        )
    }
    fn end_data_ptr(&self) {}
}

/// An opaque `w` x `h` cursor image of one colour.
fn cursor_buffer(w: u32, h: u32, rgb: [u8; 3]) -> Sp<dyn IBuffer> {
    let pixels: Vec<u8> = (0..w * h)
        .flat_map(|_| [rgb[2], rgb[1], rgb[0], 255])
        .collect();
    let buffer = make_shared(CursorBuffer {
        base: BufferBase::default(),
        pixels: RefCell::new(pixels),
    });
    buffer.base.size.set(v(w as f64, h as f64));
    upcast!(buffer, dyn IBuffer)
}

// ---------------------------------------------------------------------------
// Pixels
// ---------------------------------------------------------------------------

/// Pixels read back, in the memory order of their DRM format.
struct Image {
    width: u32,
    height: u32,
    fourcc: u32,
    data: Vec<u8>,
}

impl Image {
    /// The red, green, blue and alpha bytes of pixel (`x`, `y`).
    fn rgba(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(
            x < self.width && y < self.height,
            "pixel ({x}, {y}) inside {}x{}",
            self.width,
            self.height
        );
        let i = ((y * self.width + x) * 4) as usize;
        let p = [
            self.data[i],
            self.data[i + 1],
            self.data[i + 2],
            self.data[i + 3],
        ];
        match self.fourcc {
            // B, G, R, A (X) in memory
            DRM_FORMAT_ARGB8888 | DRM_FORMAT_XRGB8888 => [p[2], p[1], p[0], p[3]],
            // R, G, B, A (X) in memory
            DRM_FORMAT_ABGR8888 | DRM_FORMAT_XBGR8888 => p,
            other => panic!("an 8-bit RGB format, got {other:#x}"),
        }
    }

    /// Asserts the colour of pixel (`x`, `y`) within one step (UNORM rounding).
    fn assert_rgb(&self, x: u32, y: u32, expected: [u8; 3], what: &str) {
        let got = self.rgba(x, y);
        let close = got[..3]
            .iter()
            .zip(expected.iter())
            .all(|(g, e)| g.abs_diff(*e) <= 1);
        assert!(
            close,
            "{what}: pixel ({x}, {y}) is {:?}, expected {expected:?}",
            &got[..3],
        );
    }
}

/// `misc:background_color`'s default, 0xff111111.
const BACKGROUND: [u8; 3] = [0x11, 0x11, 0x11];
const CURSOR: [u8; 3] = [250, 20, 240];
const MONITOR_SIZE: (u32, u32) = (320, 200);
/// The cursor is 16 x 16 with its hotspot at the top-left corner.
const CURSOR_SIZE: u32 = 16;
const POINTER: (u32, u32) = (100, 100);

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// The lavapipe context of the case's thread.
fn context() -> Option<Context> {
    if !lavapipe_or_skip() {
        return None;
    }
    let ctx = Context::new(&ContextOptions {
        application_name: "hyperwm-compositor capture_lavapipe cursor".into(),
        allow_software: true,
        ..Default::default()
    })
    .expect("a lavapipe context");
    if !ctx.extensions().dmabuf {
        skip("VK_EXT_external_memory_dma_buf");
        return None;
    }
    Some(ctx)
}

/// The renderer on lavapipe as the compositor creates it at startup
/// (`G_VULKAN`, then `G_RENDERER`).
struct RendererGuard;

impl RendererGuard {
    fn new(ctx: &Context) -> RendererGuard {
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // the assets (the lock screen's textures) belong to another unit; no frame here draws one
        G_RENDERER.pin().assets_initialised.set(true);
        RendererGuard
    }
}

impl Drop for RendererGuard {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
    }
}

/// The in-process compositor with the renderer on lavapipe, real buffers in
/// the outputs' swapchains, the screen sharing manager and a 320 x 200
/// monitor HEADLESS-1 at scale 1 whose software cursor is at `POINTER`.
struct Env {
    renderer: Option<RendererGuard>,
    world: World,
    ctx: Context,
    monitor: MonitorSp,
}

impl Env {
    fn new(tag: &str, extra: &[(&'static str, ConfigData)]) -> Option<Env> {
        Env::with_transform(tag, extra, WlOutputTransform::NORMAL)
    }

    /// `new` with the monitor rotated by `transform`.
    fn with_transform(
        tag: &str,
        extra: &[(&'static str, ConfigData)],
        transform: WlOutputTransform,
    ) -> Option<Env> {
        let ctx = context()?;
        let mut options: Vec<(&'static str, ConfigData)> = vec![
            ("render:cm_enabled", ConfigData::Bool(false)),
            ("decoration:blur:enabled", ConfigData::Bool(false)),
            ("decoration:shadow:enabled", ConfigData::Bool(false)),
            ("general:border_size", ConfigData::Int(0)),
            ("animations:enabled", ConfigData::Bool(false)),
            ("misc:disable_default_wallpaper", ConfigData::Bool(true)),
        ];
        options.extend(extra.iter().cloned());
        let world = World::with_options(&format!("capture-cursor-{tag}"), &options);
        // the headless outputs' swapchains (created with each output) hold lavapipe images
        let primary = make_shared_cyclic::<SwapchainAllocator>(|_| SwapchainAllocator {
            backend: world.backend.downgrade(),
            ctx: ctx.clone(),
        });
        world
            .backend
            .primary_allocator
            .set(upcast!(primary, dyn IAllocator));
        let renderer = RendererGuard::new(&ctx);
        G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(DynamicPermissionManager::new()));
        G_SCREENSHARE_MANAGER.set(make_unique(ScreenshareManager::new()));

        world.add_rule(MonitorRule {
            name: "HEADLESS-1".into(),
            resolution: v(MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64),
            scale: 1.0,
            transform,
            ..MonitorRule::default()
        });
        let monitor = world.monitor("HEADLESS-1");
        assert_eq!(
            monitor.pixel_size.get(),
            v(MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64)
        );
        // a new monitor zooms in from 2x over its first frames; these cases look at 1x
        monitor.zoom_anim_frame_counter.set(5);
        monitor.zoom_anim_progress.pin().set_value_and_warp(1.0);
        Some(Env {
            renderer: Some(renderer),
            world,
            ctx,
            monitor,
        })
    }

    /// The software cursor at `POINTER`: a `CURSOR_SIZE` square with its
    /// hotspot at the top-left corner.
    fn place_cursor(&self) {
        let pointer = pointer_manager::mgr().pin();
        G_RENDERER.pin().set_cursor_from_name("default");
        pointer.warp_to(v(POINTER.0 as f64, POINTER.1 as f64));
        pointer.set_cursor_buffer(
            cursor_buffer(CURSOR_SIZE, CURSOR_SIZE, CURSOR),
            &v(0.0, 0.0),
            1.0,
        );
    }

    /// The top-left pixel of the cursor at `POINTER`.
    fn cursor_origin(&self) -> (u32, u32) {
        POINTER
    }

    /// One frame of the monitor as the compositor draws an output
    /// (`render_monitor_full` with the commit), with its whole ring damaged;
    /// the committed buffer, read back.
    fn frame(&self) -> Image {
        self.frame_of(&self.monitor)
    }

    /// `frame` of `monitor`.
    fn frame_of(&self, monitor: &MonitorSp) -> Image {
        let output = monitor.output.get();
        let committed: Rc<RefCell<Sp<dyn IBuffer>>> = Rc::new(RefCell::new(Sp::null()));
        let c = committed.clone();
        let o = output.downgrade();
        let _commit = output.output_base().events.commit.listen(move |_| {
            if let Some(o) = o.try_pin() {
                *c.borrow_mut() = o.output_base().state.state().buffer.clone();
            }
        });
        monitor.damage.damage_entire();
        G_RENDERER.pin().render_monitor_full(monitor, true);
        G_VULKAN.pin().finish();
        let buffer = committed.borrow().clone();
        assert!(buffer.valid(), "the frame was committed with a buffer");
        let buffer = dynamic_pointer_cast::<SwapchainBuffer, _>(&buffer);
        assert!(buffer.valid(), "the committed buffer is a swapchain buffer");
        buffer.image(&self.ctx)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        hyperwm_compositor::desktop::state::fading_out_state::fading_out_state().clear();
        self.renderer.take();
        let _ = &self.world;
    }
}

// ---------------------------------------------------------------------------
// The client
// ---------------------------------------------------------------------------

/// A client of the compositor with `wl_shm` and the monitor's `wl_output`.
struct Client {
    tc: TestClient,
    registry: Sp<hyperwm_test_client::client::wayland::CcWlRegistry>,
    globals: Vec<(u32, String, u32)>,
    shm: Sp<CcWlShm>,
    output: Sp<CcWlOutput>,
}

/// A shm buffer the client reads back: the memfd behind it.
struct ShmCapture {
    fd: OwnedFd,
    _pool: Sp<CcWlShmPool>,
    buffer: Sp<CcWlBuffer>,
    width: u32,
    height: u32,
    stride: u32,
    fourcc: u32,
}

impl ShmCapture {
    /// The pixels the compositor wrote into the buffer.
    fn image(&self) -> Image {
        let file = std::fs::File::from(self.fd.try_clone().expect("dup the memfd"));
        let mut data = vec![0u8; (self.stride * self.height) as usize];
        file.read_exact_at(&mut data, 0).expect("read the memfd");
        // repack to a stride of width * 4
        let mut packed = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in data.chunks(self.stride as usize).take(self.height as usize) {
            packed.extend_from_slice(&row[..(self.width * 4) as usize]);
        }
        Image {
            width: self.width,
            height: self.height,
            fourcc: self.fourcc,
            data: packed,
        }
    }
}

/// The DRM format of a wl_shm format code (the first two are special).
fn shm_to_drm(code: u32) -> u32 {
    match code {
        0 => DRM_FORMAT_ARGB8888,
        1 => DRM_FORMAT_XRGB8888,
        other => other,
    }
}

impl Client {
    fn new(env: &Env) -> Client {
        let display = env.world.display();
        let tc = TestClient::connect(display);
        let (registry, globals) = tc.globals(display);
        let shm = CcWlShm::new(TestClient::bind(&registry, &globals, &WL_SHM_INTERFACE, 2));
        let output = CcWlOutput::new(TestClient::bind(
            &registry,
            &globals,
            &WL_OUTPUT_INTERFACE,
            4,
        ));
        tc.roundtrip(display);
        Client {
            tc,
            registry,
            globals,
            shm,
            output,
        }
    }

    /// A pool and a `width` x `height` buffer of the wl_shm format `format`.
    fn shm_buffer(&self, env: &Env, width: u32, height: u32, format: u32) -> ShmCapture {
        let stride = width * 4;
        let size = (stride * height) as usize;
        let fd =
            rustix::fs::memfd_create("hyperwm-capture-cursor", rustix::fs::MemfdFlags::CLOEXEC)
                .expect("memfd");
        // not 0: a capture that wrote nothing must not look like black
        let mut file = std::fs::File::from(fd);
        std::io::Write::write_all(&mut file, &vec![0x7f; size]).expect("fill the memfd");
        let fd = OwnedFd::from(file);
        let pool = CcWlShmPool::new(
            self.shm
                .send_create_pool(fd.as_fd(), size as i32)
                .expect("create_pool"),
        );
        let buffer = CcWlBuffer::new(
            pool.send_create_buffer(
                0,
                width as i32,
                height as i32,
                stride as i32,
                WlShmFormat(format),
            )
            .expect("create_buffer"),
        );
        self.tc.roundtrip(env.world.display());
        ShmCapture {
            fd,
            _pool: pool,
            buffer,
            width,
            height,
            stride,
            fourcc: shm_to_drm(format),
        }
    }

    /// A wlr-screencopy capture of the monitor (or of a region), and the
    /// monitor's frame that carries it out; the frame the client got.
    fn screencopy(
        &self,
        env: &Env,
        overlay_cursor: i32,
        region: Option<(i32, i32, i32, i32)>,
    ) -> (Image, Image) {
        let display = env.world.display();
        let manager = CcZwlrScreencopyManagerV1::new(TestClient::bind(
            &self.registry,
            &self.globals,
            &ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
            3,
        ));
        let proxy = match region {
            None => manager.send_capture_output(overlay_cursor, &self.output),
            Some((x, y, w, h)) => {
                manager.send_capture_output_region(overlay_cursor, &self.output, x, y, w, h)
            }
        }
        .expect("capture_output");
        let frame = CcZwlrScreencopyFrameV1::new(proxy);
        let format: Rc<Cell<Option<(u32, u32, u32)>>> = Rc::new(Cell::new(None));
        let f = format.clone();
        frame.set_buffer(move |_, code, w, h, _| f.set(Some((code.0, w, h))));
        let ready = Rc::new(Cell::new(false));
        let failed = Rc::new(Cell::new(false));
        let r = ready.clone();
        frame.set_ready(move |_, _, _, _| r.set(true));
        let f = failed.clone();
        frame.set_failed(move |_| f.set(true));
        self.tc.roundtrip(display);
        let (code, w, h) = format.get().expect("the frame announced a shm buffer");

        let capture = self.shm_buffer(env, w, h, code);
        frame.send_copy(&capture.buffer);
        self.tc.roundtrip(display);
        assert!(!ready.get() && !failed.get(), "copies wait for a commit");

        let shown = env.frame();
        assert!(
            env.world.run_until(2000, || {
                let _ = self.tc.conn.read_events();
                ready.get() || failed.get()
            }),
            "the frame was answered"
        );
        assert!(ready.get() && !failed.get(), "the frame is ready");
        (capture.image(), shown)
    }

    /// An ext-image-copy-capture capture of the output, with the option
    /// `options` (paint_cursors = 1), and the monitor's frame that carries it
    /// out.
    fn image_copy_capture(&self, env: &Env, options: u32) -> (Image, Image) {
        let display = env.world.display();
        let sources = CcExtOutputImageCaptureSourceManagerV1::new(TestClient::bind(
            &self.registry,
            &self.globals,
            &EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
            1,
        ));
        let source = CcExtImageCaptureSourceV1::new(
            sources
                .send_create_source(&self.output)
                .expect("create_source"),
        );
        let manager = CcExtImageCopyCaptureManagerV1::new(TestClient::bind(
            &self.registry,
            &self.globals,
            &EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE,
            1,
        ));
        let session = CcExtImageCopyCaptureSessionV1::new(
            manager
                .send_create_session(&source, ExtImageCopyCaptureManagerV1Options(options))
                .expect("create_session"),
        );
        let size: Rc<Cell<Option<(u32, u32)>>> = Rc::new(Cell::new(None));
        let s = size.clone();
        session.set_buffer_size(move |_, w, h| s.set(Some((w, h))));
        let formats: Rc<RefCell<Vec<u32>>> = Rc::default();
        let f = formats.clone();
        session.set_shm_format(move |_, code| f.borrow_mut().push(code.0));
        self.tc.roundtrip(display);
        let (w, h) = size.get().expect("the session announced a buffer size");
        let code = *formats
            .borrow()
            .first()
            .expect("the session announced a shm format");

        let frame = CcExtImageCopyCaptureFrameV1::new(session.send_create_frame().expect("frame"));
        let ready = Rc::new(Cell::new(false));
        let failed = Rc::new(Cell::new(false));
        let r = ready.clone();
        frame.set_ready(move |_| r.set(true));
        let f = failed.clone();
        frame.set_failed(move |_, _| f.set(true));
        let capture = self.shm_buffer(env, w, h, code);
        frame.send_attach_buffer(&capture.buffer);
        frame.send_damage_buffer(0, 0, w as i32, h as i32);
        frame.send_capture();
        self.tc.roundtrip(display);
        assert!(!ready.get() && !failed.get(), "copies wait for a commit");

        let shown = env.frame();
        assert!(
            env.world.run_until(2000, || {
                let _ = self.tc.conn.read_events();
                ready.get() || failed.get()
            }),
            "the frame was answered"
        );
        assert!(ready.get() && !failed.get(), "the frame is ready");
        std::mem::forget(manager);
        std::mem::forget(sources);
        (capture.image(), shown)
    }
}

// ---------------------------------------------------------------------------
// The cases
// ---------------------------------------------------------------------------

/// What every capture of the case's scene shows: the monitor's background,
/// with the cursor's square at `origin` (its top-left pixel in the image)
/// only where the case wants it. Pixels just outside the square are the
/// background either way.
fn assert_cursor(image: &Image, origin: (u32, u32), shown: bool, what: &str) {
    let (x, y) = origin;
    let inside = [
        (x, y),
        (x + CURSOR_SIZE - 1, y + CURSOR_SIZE - 1),
        (x + 7, y + 8),
    ];
    let expected = if shown { CURSOR } else { BACKGROUND };
    for (px, py) in inside {
        image.assert_rgb(px, py, expected, what);
    }
    let outside = [
        (x - 1, y),
        (x, y + CURSOR_SIZE),
        (x + CURSOR_SIZE, y + CURSOR_SIZE - 1),
        (x + CURSOR_SIZE - 1, y - 1),
    ];
    for (px, py) in outside {
        image.assert_rgb(px, py, BACKGROUND, &format!("{what}, around the cursor"));
    }
}

fn screencopy_without_overlay_cursor_has_no_software_cursor() {
    let Some(env) = Env::new("screencopy-off", &[]) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (captured, shown) = client.screencopy(&env, 0, None);
    let at = env.cursor_origin();
    assert_cursor(&shown, at, true, "the monitor's own frame");
    assert_cursor(&captured, at, false, "the capture without the cursor");
}

fn screencopy_with_overlay_cursor_has_the_cursor_once() {
    let Some(env) = Env::new("screencopy-on", &[]) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (captured, shown) = client.screencopy(&env, 1, None);
    let at = env.cursor_origin();
    assert_cursor(&shown, at, true, "the monitor's own frame");
    assert_cursor(&captured, at, true, "the capture with the cursor");
}

fn screencopy_region_follows_the_overlay_cursor_flag() {
    let region = (90, 90, 60, 50);
    let at = |env: &Env| {
        let (x, y) = env.cursor_origin();
        (x - region.0 as u32, y - region.1 as u32)
    };

    let Some(env) = Env::new("screencopy-region-off", &[]) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (captured, _) = client.screencopy(&env, 0, Some(region));
    assert_cursor(&captured, at(&env), false, "the region without the cursor");
    drop(client);
    drop(env);

    let Some(env) = Env::new("screencopy-region-on", &[]) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (captured, _) = client.screencopy(&env, 1, Some(region));
    assert_cursor(&captured, at(&env), true, "the region with the cursor");
}

fn image_copy_capture_without_paint_cursors_has_no_software_cursor() {
    let Some(env) = Env::new("icc-off", &[]) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (captured, shown) = client.image_copy_capture(&env, 0);
    let at = env.cursor_origin();
    assert_cursor(&shown, at, true, "the monitor's own frame");
    assert_cursor(&captured, at, false, "the capture without paint_cursors");
}

fn image_copy_capture_with_paint_cursors_has_the_cursor_once() {
    let Some(env) = Env::new("icc-on", &[]) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (captured, shown) = client.image_copy_capture(&env, 1);
    let at = env.cursor_origin();
    assert_cursor(&shown, at, true, "the monitor's own frame");
    assert_cursor(&captured, at, true, "the capture with paint_cursors");
}

/// The unmodified copy (`render:keep_unmodified_copy` 1) is a second colour
/// attachment the draws of the frame write to, the cursor's among them; the
/// copy a capture reads must not hold the cursor either. (This copy does not
/// hold the scene's clear colour, so only the cursor's colour is looked for.)
fn screencopy_without_overlay_cursor_with_the_unmodified_copy() {
    let Some(env) = Env::new(
        "screencopy-unmodified",
        &[("render:keep_unmodified_copy", ConfigData::Int(1))],
    ) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (captured, shown) = client.screencopy(&env, 0, None);
    let (x, y) = env.cursor_origin();
    assert_cursor(&shown, (x, y), true, "the monitor's own frame");
    for (px, py) in [
        (x, y),
        (x + 7, y + 8),
        (x + CURSOR_SIZE - 1, y + CURSOR_SIZE - 1),
    ] {
        let got = captured.rgba(px, py);
        assert_ne!(
            got[..3],
            CURSOR,
            "the capture without the cursor holds the cursor at ({px}, {py})"
        );
    }
}

/// A second output that mirrors the monitor shows the cursor too, at the
/// mirrored picture's scale: the copy the mirror reads holds no cursor, so
/// the mirroring output draws it.
fn mirrored_output_shows_the_software_cursor() {
    let Some(env) = Env::new("mirrored-output", &[]) else {
        return;
    };
    env.place_cursor();
    env.world.add_rule(MonitorRule {
        name: "HEADLESS-2".into(),
        resolution: v(160.0, 100.0),
        scale: 1.0,
        mirror_of: "HEADLESS-1".into(),
        ..MonitorRule::default()
    });
    let mirror = env.world.monitor("HEADLESS-2");
    assert!(mirror.is_mirror(), "HEADLESS-2 mirrors HEADLESS-1");
    mirror.zoom_anim_frame_counter.set(5);
    mirror.zoom_anim_progress.pin().set_value_and_warp(1.0);

    // the source frame fills the copy the mirror reads; the mirror's own frame follows
    let source = env.frame();
    assert_cursor(&source, env.cursor_origin(), true, "the source's own frame");
    let mirrored = env.frame_of(&mirror);
    mirrored.assert_rgb(10, 10, BACKGROUND, "the mirrored picture");
    // the 16 x 16 cursor at (100, 100) is 8 x 8 at (50, 50) in the half-size picture
    for (x, y) in [(51, 51), (56, 56), (54, 53)] {
        mirrored.assert_rgb(x, y, CURSOR, "the mirrored cursor");
    }
    for (x, y) in [(47, 47), (60, 60), (47, 56), (56, 47)] {
        mirrored.assert_rgb(x, y, BACKGROUND, "around the mirrored cursor");
    }
}

/// The pointer moves between two captures: the second capture has no trace
/// of the first position either (the mirror keeps what earlier frames drew
/// outside the damage).
fn screencopy_without_overlay_cursor_after_the_pointer_moved() {
    let Some(env) = Env::new("screencopy-moved", &[]) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (first, _) = client.screencopy(&env, 0, None);
    assert_cursor(&first, env.cursor_origin(), false, "the first capture");

    pointer_manager::mgr().pin().warp_to(v(200.0, 40.0));
    let (second, shown) = client.screencopy(&env, 0, None);
    assert_cursor(&shown, (200, 40), true, "the moved cursor on screen");
    assert_cursor(&second, (200, 40), false, "the new place");
    second.assert_rgb(
        env.cursor_origin().0 + 7,
        env.cursor_origin().1 + 8,
        BACKGROUND,
        "the old place",
    );
}

/// The cursor is drawn after the unmodified copy (with `render:keep_unmodified_copy`
/// on) was taken, into a framebuffer whose second attachment is that copy. The
/// next frame copies the damaged areas of it again, so a pixel the cursor left
/// there would show where the pointer was. None stays: every attachment is
/// cleared to transparent black when the framebuffer is invalidated after a
/// frame (`clear_after_invalidation`).
fn screencopy_without_overlay_cursor_with_the_unmodified_copy_after_the_pointer_moved() {
    let Some(env) = Env::new(
        "screencopy-unmodified-moved",
        &[("render:keep_unmodified_copy", ConfigData::Int(1))],
    ) else {
        return;
    };
    env.place_cursor();
    let client = Client::new(&env);
    let (first, _) = client.screencopy(&env, 0, None);
    let (x, y) = env.cursor_origin();
    for (px, py) in [(x, y), (x + 7, y + 8)] {
        assert_ne!(
            first.rgba(px, py)[..3],
            CURSOR,
            "the first capture at ({px}, {py})"
        );
    }

    pointer_manager::mgr().pin().warp_to(v(200.0, 40.0));
    let (second, shown) = client.screencopy(&env, 0, None);
    assert_cursor(&shown, (200, 40), true, "the moved cursor on screen");
    for (px, py) in [
        (x, y),
        (x + 7, y + 8),
        (x + CURSOR_SIZE - 1, y + CURSOR_SIZE - 1),
    ] {
        assert_ne!(
            second.rgba(px, py)[..3],
            CURSOR,
            "the old place holds the cursor at ({px}, {py})"
        );
    }
    for (px, py) in [(200, 40), (207, 48)] {
        assert_ne!(
            second.rgba(px, py)[..3],
            CURSOR,
            "the new place holds the cursor at ({px}, {py})"
        );
    }
}

/// The black background of the unmodified copy is not the cursor's doing: the
/// copy holds what the frame's draws write to the second attachment, and the
/// frame's background clear writes the first attachment only (as upstream's
/// does; the second is cleared to transparent black), so a bare pixel of the
/// copy is the same with and without a cursor.
fn unmodified_copy_background_is_independent_of_the_cursor() {
    let pixel = |tag: &str, cursor: bool| -> Option<[u8; 4]> {
        let env = Env::new(tag, &[("render:keep_unmodified_copy", ConfigData::Int(1))])?;
        if cursor {
            env.place_cursor();
        }
        let client = Client::new(&env);
        let (captured, _) = client.screencopy(&env, 0, None);
        Some(captured.rgba(10, 10))
    };
    let Some(without) = pixel("unmodified-no-cursor", false) else {
        return;
    };
    let Some(with) = pixel("unmodified-cursor", true) else {
        return;
    };
    assert_eq!(
        without, with,
        "a pixel far from the cursor in the unmodified copy"
    );
}

/// The mirrored output is rotated: the copy a mirroring output reads holds
/// the frame before the output's transform (the final blit applies it), and
/// the picture is scaled by the transformed size, so the mirrored cursor
/// needs no further rotation.
fn mirrored_rotated_output_shows_the_software_cursor() {
    let Some(env) = Env::with_transform("mirrored-rotated", &[], WlOutputTransform::_90) else {
        return;
    };
    let size = env.monitor.transformed_size.get();
    assert_eq!(size, v(200.0, 320.0), "the rotated monitor's frame");
    env.place_cursor();
    env.world.add_rule(MonitorRule {
        name: "HEADLESS-2".into(),
        resolution: v(160.0, 100.0),
        scale: 1.0,
        mirror_of: "HEADLESS-1".into(),
        ..MonitorRule::default()
    });
    let mirror = env.world.monitor("HEADLESS-2");
    assert!(mirror.is_mirror(), "HEADLESS-2 mirrors HEADLESS-1");
    mirror.zoom_anim_frame_counter.set(5);
    mirror.zoom_anim_progress.pin().set_value_and_warp(1.0);

    let _source = env.frame();
    let mirrored = env.frame_of(&mirror);
    // the 200 x 320 picture fits 160 x 100 at 0.3125: 62.5 x 100 from x = 48.75; the cursor's
    // 16 x 16 at (100, 100) is 5 x 5 at (80, 31.25)
    for (x, y) in [(81, 32), (83, 34), (82, 33)] {
        mirrored.assert_rgb(x, y, CURSOR, "the mirrored cursor");
    }
    for (x, y) in [(70, 33), (95, 33), (82, 20), (82, 50), (50, 5), (110, 95)] {
        mirrored.assert_rgb(x, y, BACKGROUND, "the picture around the mirrored cursor");
    }
}

/// A frame whose framebuffer is not offloaded (no copy for screen sharing
/// follows) draws its deferred elements in `end` all the same, instead of
/// dropping them.
fn simple_frame_draws_the_deferred_elements() {
    use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
    use hyperwm_compositor::helpers::color::ColorRgba;
    use hyperwm_compositor::output::monitor::Monitor;
    use hyperwm_compositor::render::framebuffer::IFramebuffer;
    use hyperwm_compositor::render::pass::pass_element::IPassElement;
    use hyperwm_compositor::render::pass::rect_pass_element::{RectData, RectPassElement};
    use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
    use hyperwm_utils::math::CBox;

    let Some(_env) = Env::new("simple-frame", &[]) else {
        return;
    };
    let monitor: MonitorSp = make_shared(Monitor::new(Sp::null()));
    monitor.self_.set(monitor.downgrade());
    monitor.name.set("SIMPLE-1".to_owned());
    monitor.position.set(v(0.0, 0.0));
    for size in [
        &monitor.size,
        &monitor.pixel_size,
        &monitor.transformed_size,
    ] {
        size.set(v(16.0, 16.0));
    }
    monitor.scale.set(1.0);
    monitor.drm_format.set(DRM_FORMAT_ARGB8888);
    monitor
        .image_description
        .set(get_default_image_description());
    monitor.damage.set_size(&v(16.0, 16.0));

    let fb = upcast!(VkFramebuffer::create("deferred test"), dyn IFramebuffer);
    assert!(fb.alloc(16, 16, DRM_FORMAT_ARGB8888));
    fb.set_image_description(get_default_image_description());

    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 16.0, 16.0);
    assert!(r.begin_full_fake_render(&monitor, &mut damage, fb.clone()));
    assert!(
        !r.context.vk.borrow().offloaded_framebuffer,
        "a simple frame draws into its framebuffer directly"
    );
    let element = upcast!(
        make_unique(RectPassElement::new(RectData {
            box_: CBox::new(4.0, 4.0, 8.0, 8.0),
            color: ColorRgba::new(0.0, 1.0, 0.0, 1.0),
            ..Default::default()
        })),
        dyn IPassElement
    );
    Renderer::add_deferred_pass_element(&r.context, element);
    G_VULKAN.pin().end(&r.context);
    r.finish_render();
    G_VULKAN.pin().finish();

    let mut out = vec![0u8; 16 * 16 * 4];
    assert!(G_VULKAN.pin().read_texture_pixels(
        &fb.get_texture(),
        0,
        0,
        16,
        16,
        DRM_FORMAT_ARGB8888,
        16 * 4,
        &mut out
    ));
    let at = |x: usize, y: usize| &out[(y * 16 + x) * 4..(y * 16 + x) * 4 + 4];
    // B, G, R, A in memory
    assert_eq!(at(8, 8), [0, 255, 0, 255], "inside the deferred rectangle");
    assert_ne!(at(1, 1), [0, 255, 0, 255], "outside the deferred rectangle");
}

/// Runs a case on a thread of its own: the compositor's globals are
/// thread-local.
fn on_thread(case: fn()) {
    let handle = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(case)
        .expect("a case thread");
    if let Err(panic) = handle.join() {
        std::panic::resume_unwind(panic);
    }
}

/// A named case.
pub type Case = (&'static str, Box<dyn Fn()>);

/// The cases, each on a thread of its own, to run next to the other lavapipe
/// cases of the file.
pub fn cases() -> Vec<Case> {
    let list: Vec<(&'static str, fn())> = vec![
        (
            "screencopy_without_overlay_cursor_has_no_software_cursor",
            screencopy_without_overlay_cursor_has_no_software_cursor,
        ),
        (
            "screencopy_with_overlay_cursor_has_the_cursor_once",
            screencopy_with_overlay_cursor_has_the_cursor_once,
        ),
        (
            "screencopy_region_follows_the_overlay_cursor_flag",
            screencopy_region_follows_the_overlay_cursor_flag,
        ),
        (
            "image_copy_capture_without_paint_cursors_has_no_software_cursor",
            image_copy_capture_without_paint_cursors_has_no_software_cursor,
        ),
        (
            "image_copy_capture_with_paint_cursors_has_the_cursor_once",
            image_copy_capture_with_paint_cursors_has_the_cursor_once,
        ),
        (
            "screencopy_without_overlay_cursor_with_the_unmodified_copy",
            screencopy_without_overlay_cursor_with_the_unmodified_copy,
        ),
        (
            "screencopy_without_overlay_cursor_after_the_pointer_moved",
            screencopy_without_overlay_cursor_after_the_pointer_moved,
        ),
        (
            "mirrored_output_shows_the_software_cursor",
            mirrored_output_shows_the_software_cursor,
        ),
        (
            "screencopy_without_overlay_cursor_with_the_unmodified_copy_after_the_pointer_moved",
            screencopy_without_overlay_cursor_with_the_unmodified_copy_after_the_pointer_moved,
        ),
        (
            "unmodified_copy_background_is_independent_of_the_cursor",
            unmodified_copy_background_is_independent_of_the_cursor,
        ),
        (
            "mirrored_rotated_output_shows_the_software_cursor",
            mirrored_rotated_output_shows_the_software_cursor,
        ),
        (
            "simple_frame_draws_the_deferred_elements",
            simple_frame_draws_the_deferred_elements,
        ),
    ];
    list.into_iter()
        .map(|(name, case)| (name, Box::new(move || on_thread(case)) as Box<dyn Fn()>))
        .collect()
}
