// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit render-core): the renderer
// (src/render/renderer.rs and the cursor drawing of the pointer manager)
// drawing a real scene on Mesa's lavapipe, read back and compared with colours
// derived here.
//
// - `render_monitor_full` on a monitor with a mapped window, a layer surface
//   and a popup: every element at the place the layout and the protocols put
//   it, the background around them.
// - The snapshots (`make_snapshot_fb_window`, `make_snapshot_fb_layer`,
//   `make_snapshot_fb_popup`) taken of that scene through real frames.
// - `render_fadeouts`: fade-outs drawn by the monitor's frame at their
//   alpha, in z order, with the dim around them.
// - The session lock: `render_lockscreen` with a client's lock, the desktop
//   until the lock is sent `locked`, `render_session_lock_surface` once the
//   lock surface is mapped, the primer once it went, the desktop again after
//   the unlock.
// - The cursor: `render_software_cursors_for` in the monitor's frame (the
//   headless backend has no cursor plane) and `render_hw_cursor_buffer` into
//   the cursor swapchain of an output whose backend offers a cursor plane.
// - `handle_fullscreen_settings`: the content type, the HDR choice of an
//   HDR-capable monitor (configured, and from the fullscreen surface's image
//   description), wide colour gamut and the CTM with and without a
//   fullscreen window.
// - Captures of an HDR output: the unmodified sRGB copy and the mirror
//   framebuffer hold SDR content exactly and HDR content with its reference
//   white at sRGB white.
// - The direct-scanout decisions of `render_monitor_full`: a solitary
//   fullscreen window that is blocked (by the user's setting, by a surface
//   without a buffer) is composited, an active scanout is left, and a client
//   dmabuf that nothing blocks is scanned out.
//
// The compositor is tests/kiosk_support's in-process one: hyperwm-backend's
// headless backend whose outputs' swapchains hold exportable lavapipe images
// (the allocator below), clients over socketpairs. Colour management is off,
// so straight sRGB colours reach the buffers unchanged and UNORM stores
// round(c * 255); pixels are compared with a tolerance of one step.
// Shadows, borders, blur and animations are off, so every box is the one the
// layout computes.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe (or without
// dmabuf export) every case prints `skipped:` and passes. Every case runs on
// a thread of its own, since the compositor's globals are thread-local.
// Nothing but CARGO_TARGET_TMPDIR is written.

mod kiosk_support;

use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::sync::OnceLock;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::backend::{
    BACKEND_CAPABILITY_POINTER, Backend, BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::buffer::buffer::{
    BufferBase, BufferType, DmabufAttrs, IBuffer, ShmAttrs, buffer_base_destructor,
};
use hyperwm_backend::output::output::{IOutput, OutputBase, OutputMode, PresentEvent};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::desktop::desktop_types::{LayerSurfaceSp, MonitorSp, MonitorWp, WindowSp};
use hyperwm_compositor::desktop::state::fadeout::{
    FadeoutBase, FadeoutPlane, FadeoutSource, IFadeout,
};
use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
use hyperwm_compositor::desktop::view::popup::Popup;
use hyperwm_compositor::desktop::view::surface_tree::popup_owner::IPopupOwner as _;
use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable as _;
use hyperwm_compositor::desktop::view::types::geometric_animated::GeometricAnimated;
use hyperwm_compositor::desktop::view::view::IView as _;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::cm_type::CmType;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::types::content_type::ContentType;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker as _;
use hyperwm_drm::fourcc::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_FORMAT_XBGR8888, DRM_FORMAT_XRGB8888,
};
use hyperwm_test_client::client::ext_session_lock_v1::{
    CcExtSessionLockManagerV1, CcExtSessionLockSurfaceV1, CcExtSessionLockV1,
    EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::{CcWlOutput, CcWlSurface, WL_OUTPUT_INTERFACE};
use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZWLR_LAYER_SHELL_V1_INTERFACE, ZwlrLayerShellV1Layer,
};
use hyperwm_test_client::client::xdg_shell::{
    CcXdgPopup, CcXdgPositioner, CcXdgSurface, CcXdgToplevel, XdgPositionerAnchor,
    XdgPositionerGravity,
};
use hyperwm_utils::math::{CBox, Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared, make_shared_cyclic, make_unique,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions, vk};
use kiosk_support::*;

// ---------------------------------------------------------------------------
// Buffers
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

impl TestDmabufBuffer {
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

/// An allocator of linear, exportable lavapipe images; it remembers every
/// buffer it handed out.
struct TestDmabufAllocator {
    backend: Wp<Backend>,
    ctx: Context,
    type_: AllocatorType,
    acquired: RefCell<Vec<Sp<TestDmabufBuffer>>>,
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
        let buffer = make_shared(TestDmabufBuffer {
            base: BufferBase::default(),
            attrs,
            dmabuf,
            _image: image,
        });
        buffer.base.size.set(params.size);
        self.acquired.borrow_mut().push(buffer.clone());
        upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> i32 {
        -1
    }

    fn type_(&self) -> AllocatorType {
        self.type_
    }
}

fn allocator(backend: Wp<Backend>, ctx: &Context, type_: AllocatorType) -> Sp<TestDmabufAllocator> {
    let ctx = ctx.clone();
    make_shared_cyclic::<TestDmabufAllocator>(|_| TestDmabufAllocator {
        backend,
        ctx,
        type_,
        acquired: RefCell::new(Vec::new()),
    })
}

/// A cursor image in CPU memory as the cursor manager's buffers hold one:
/// ARGB8888 pixels, `begin_data_ptr` giving the stride.
struct ShmBuffer {
    base: BufferBase,
    pixels: RefCell<Vec<u8>>,
}

impl Object for ShmBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(ShmBuffer: dyn IBuffer);

impl IBuffer for ShmBuffer {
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

/// An opaque `w` x `h` image of one colour as a CPU buffer.
fn shm_buffer(w: u32, h: u32, rgb: [u8; 3]) -> Sp<dyn IBuffer> {
    let pixels: Vec<u8> = (0..w * h).flat_map(|_| bgra(rgb)).collect();
    let buffer = make_shared(ShmBuffer {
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
    /// The red, green, blue and alpha bytes of pixel (`x`, `y`). For the X
    /// formats the alpha byte is whatever the image holds.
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

    /// A coarse map of the image for debugging (every 20th pixel).
    fn dump(&self) -> String {
        let mut out = String::new();
        for y in (0..self.height).step_by(20) {
            for x in (0..self.width).step_by(20) {
                let p = self.rgba(x, y);
                out += &format!("{:02x}{:02x}{:02x}{:02x} ", p[0], p[1], p[2], p[3]);
            }
            out += "\n";
        }
        out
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
            "{what}: pixel ({x}, {y}) is {:?}, expected {expected:?}\n{}",
            &got[..3],
            self.dump()
        );
    }

    /// Asserts pixel (`x`, `y`) of an image with alpha within one step.
    fn assert_rgba(&self, x: u32, y: u32, expected: [u8; 4], what: &str) {
        let got = self.rgba(x, y);
        let close = got
            .iter()
            .zip(expected.iter())
            .all(|(g, e)| g.abs_diff(*e) <= 1);
        assert!(
            close,
            "{what}: pixel ({x}, {y}) is {got:?}, expected {expected:?}\n{}",
            self.dump()
        );
    }
}

/// The B8G8R8A8 bytes (ARGB8888 in memory) of an opaque colour.
fn bgra(rgb: [u8; 3]) -> [u8; 4] {
    [rgb[2], rgb[1], rgb[0], 255]
}

/// `a` over `b` at `alpha` (both opaque, premultiplied blending):
/// round(a * alpha + b * (1 - alpha)) per channel.
fn over(a: [u8; 3], b: [u8; 3], alpha: f32) -> [u8; 3] {
    let mix = |a: u8, b: u8| (a as f32 * alpha + b as f32 * (1.0 - alpha)).round() as u8;
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

/// Reads a framebuffer back in its own format.
fn framebuffer_image(fb: &Sp<dyn IFramebuffer>) -> Image {
    let size = fb.framebuffer_base().size.get();
    let fourcc = fb.framebuffer_base().drm_format.get();
    let (width, height) = (size.x as u32, size.y as u32);
    let mut data = vec![0u8; (width * height * 4) as usize];
    assert!(G_VULKAN.pin().read_texture_pixels(
        &fb.get_texture(),
        0,
        0,
        width,
        height,
        fourcc,
        (width * 4) as usize,
        &mut data
    ));
    Image {
        width,
        height,
        fourcc,
        data,
    }
}

/// An opaque 4 x 4 texture of one colour (XRGB8888, as an opaque client
/// buffer gives), the picture of a client's surface.
fn texture(rgb: [u8; 3]) -> Sp<dyn ITexture> {
    let mut pixels: Vec<u8> = (0..16).flat_map(|_| bgra(rgb)).collect();
    let texture = G_RENDERER.pin().create_texture_pixels(
        DRM_FORMAT_XRGB8888,
        pixels.as_mut_ptr(),
        16,
        &v(4.0, 4.0),
        false,
        true,
    );
    assert!(texture.valid());
    texture
}

// The colours of the scene: none of them is a default of the compositor.

/// `misc:background_color`'s default, 0xff111111.
const BACKGROUND: [u8; 3] = [0x11, 0x11, 0x11];
const WINDOW: [u8; 3] = [200, 100, 50];
const POPUP: [u8; 3] = [50, 200, 100];
const LAYER: [u8; 3] = [100, 50, 200];
const LOCK: [u8; 3] = [30, 160, 220];
const CURSOR: [u8; 3] = [250, 20, 240];
const BLACK: [u8; 3] = [0, 0, 0];

// The geometry of the scene on a 320 x 200 monitor at scale 1:
// - the only tiled window lies inside general:gaps_out (20 by default):
//   (20, 20) to (300, 180), 280 x 160;
// - the layer surface (100 x 50, no anchor) is centred:
//   ((320 - 100) / 2, (200 - 50) / 2) = (110, 75);
// - the popup (40 x 30) hangs from the anchor point (10, 10) of its parent's
//   surface with the anchor top-left and the gravity bottom-right, so its
//   top-left corner is the window's (20, 20) + (10, 10) = (30, 30).
const MONITOR_SIZE: (u32, u32) = (320, 200);
const WINDOW_BOX: (f64, f64, f64, f64) = (20.0, 20.0, 280.0, 160.0);
const LAYER_BOX: (f64, f64, f64, f64) = (110.0, 75.0, 100.0, 50.0);
const POPUP_BOX: (f64, f64, f64, f64) = (30.0, 30.0, 40.0, 30.0);

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// The lavapipe context of the case's thread.
fn context() -> Option<Context> {
    if !lavapipe_or_skip() {
        return None;
    }
    let ctx = Context::new(&ContextOptions {
        application_name: "hyperwm-compositor render_core_scene".into(),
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
        // init_assets belongs to unit overlays; these frames draw no asset.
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

/// The in-process compositor with the renderer on lavapipe and real buffers
/// in the outputs' swapchains. The renderer goes first when the environment
/// is dropped; a case declares its clients after the environment, so that
/// they go before it.
struct Env {
    renderer: Option<RendererGuard>,
    world: World,
    ctx: Context,
}

impl Env {
    /// The world with the options of the header (`extra` on top), without a
    /// monitor.
    fn bare(tag: &str, extra: &[(&'static str, ConfigData)]) -> Option<Env> {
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
        let world = World::with_options(&format!("render-core-{tag}"), &options);
        // the headless outputs' swapchains (created with each output) hold lavapipe images
        let primary = allocator(world.backend.downgrade(), &ctx, AllocatorType::DrmDumb);
        world
            .backend
            .primary_allocator
            .set(upcast!(primary, dyn IAllocator));
        let renderer = RendererGuard::new(&ctx);
        Some(Env {
            renderer: Some(renderer),
            world,
            ctx,
        })
    }

    /// The world and its headless monitor HEADLESS-1 of 320 x 200 at scale 1
    /// with `rule`'s other fields.
    fn new(
        tag: &str,
        extra: &[(&'static str, ConfigData)],
        rule: MonitorRule,
    ) -> Option<(Env, MonitorSp)> {
        let env = Env::bare(tag, extra)?;
        env.world.add_rule(MonitorRule {
            name: "HEADLESS-1".into(),
            resolution: v(MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64),
            scale: 1.0,
            ..rule
        });
        let monitor = env.world.monitor("HEADLESS-1");
        assert_eq!(
            monitor.pixel_size.get(),
            v(MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64)
        );
        assert_eq!(monitor.scale.get(), 1.0);
        skip_startup_zoom(&monitor);
        Some((env, monitor))
    }

    /// Runs the compositor's pending work and one animation tick (with
    /// animations off every variable takes its goal on the tick).
    fn settle(&self) {
        self.world.dispatch();
        if let Some(animations) = hyperwm_compositor::animation::animation_manager::mgr().try_pin()
        {
            animations.tick();
        }
        self.world.dispatch();
    }

    fn display(&self) -> &hyperwm_wayland_server::Display {
        self.world.display()
    }

    /// One frame of `monitor` as the compositor draws an output
    /// (`render_monitor_full` with the commit), with its whole ring damaged;
    /// the buffer the frame committed, read back.
    fn frame(&self, monitor: &MonitorSp) -> Image {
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
        let buffer = dynamic_pointer_cast::<TestDmabufBuffer, _>(&buffer);
        assert!(buffer.valid(), "the committed buffer is a swapchain buffer");
        buffer.image(&self.ctx)
    }
}

/// A new monitor zooms in from 2x over its first frames (`zoom_factor`
/// returns 2 - progress until the startup animation ran); these cases look
/// at the scene at 1x, so the animation counts as done.
fn skip_startup_zoom(monitor: &MonitorSp) {
    monitor.zoom_anim_frame_counter.set(5);
    monitor.zoom_anim_progress.pin().set_value_and_warp(1.0);
}

impl Drop for Env {
    fn drop(&mut self) {
        fading_out_state().clear();
        self.renderer.take();
        let _ = &self.world;
    }
}

/// A server surface's picture: `texture` at `size` logical pixels, given on
/// every commit once `armed` (before the role's commit handler runs, as the
/// listener is registered before the role).
struct Picture {
    armed: Rc<Cell<bool>>,
    content: Rc<RefCell<(Sp<dyn ITexture>, Vector2D)>>,
    _listener: ListenerHandle,
}

fn picture(server: &Sp<WlSurfaceResource>, texture: Sp<dyn ITexture>, size: Vector2D) -> Picture {
    let armed = Rc::new(Cell::new(false));
    let content = Rc::new(RefCell::new((texture, size)));
    let a = armed.clone();
    let c = content.clone();
    let w = server.downgrade();
    let listener = server.events.commit.listen(move |_| {
        if !a.get() {
            return;
        }
        let Some(surface) = w.try_pin() else { return };
        let (texture, size) = c.borrow().clone();
        let mut current = surface.current.borrow_mut();
        current.texture = texture;
        current.size = size;
        current.buffer_size = v(4.0, 4.0);
    });
    Picture {
        armed,
        content,
        _listener: listener,
    }
}

/// The server side of a client's new surface.
fn new_surface(env: &Env, client: &Client) -> (Sp<CcWlSurface>, Sp<WlSurfaceResource>) {
    let surface = CcWlSurface::new(client.compositor.send_create_surface().expect("surface"));
    client.roundtrip(env.display());
    let server = WlSurfaceResource::from_resource(
        &client
            .tc
            .server_client
            .get_object(surface.proxy().unwrap().id())
            .expect("the server surface"),
    );
    (surface, server)
}

/// A mapped toplevel and the window the compositor made of it. Its surface
/// shows `WINDOW` at the size the layout gives the scene's window, so the
/// window's geometry (the surface's bounds: no xdg geometry is set) is the
/// window's box.
struct Toplevel {
    toplevel: Sp<CcXdgToplevel>,
    xdg: Sp<CcXdgSurface>,
    surface: Sp<CcWlSurface>,
    window: WindowSp,
    picture: Picture,
    /// Every xdg_surface.configure serial, and how many were acked.
    serials: Rc<RefCell<Vec<u32>>>,
    acked: Cell<usize>,
    /// The size of the last xdg_toplevel.configure.
    size: Rc<Cell<(i32, i32)>>,
}

impl Toplevel {
    /// Acks every configure as a client does: the surface takes the
    /// configured size (when the compositor names one) and commits, until no
    /// new configure comes.
    fn follow_configures(&self, env: &Env, client: &Client) {
        for _ in 0..10 {
            env.settle();
            client.roundtrip(env.display());
            let serials = self.serials.borrow().clone();
            if serials.len() == self.acked.get() {
                return;
            }
            self.acked.set(serials.len());
            let (w, h) = self.size.get();
            if w > 0 && h > 0 {
                self.picture.content.borrow_mut().1 = v(w as f64, h as f64);
            }
            self.xdg.send_ack_configure(*serials.last().unwrap());
            let size = self.picture.content.borrow().1;
            self.surface.send_damage(0, 0, size.x as i32, size.y as i32);
            self.surface.send_commit();
            client.roundtrip(env.display());
        }
        panic!("the configures do not settle");
    }

    /// Fullscreen (`on`) or tiled again, the configures followed.
    fn fullscreen(&self, env: &Env, client: &Client, on: bool) {
        let mode = if on {
            FullscreenMode::Fullscreen
        } else {
            FullscreenMode::None
        };
        fullscreen().set_fullscreen_mode(&self.window, Some(mode), Some(mode), None);
        self.follow_configures(env, client);
    }
}

/// The window of the scene: a mapped toplevel showing `WINDOW`.
fn window(env: &Env, client: &Client) -> Toplevel {
    let (surface, server) = new_surface(env, client);
    let picture = picture(&server, texture(WINDOW), v(WINDOW_BOX.2, WINDOW_BOX.3));
    let created = Rc::new(RefCell::new(Vec::<WindowSp>::new()));
    let c = created.clone();
    let _created = bus()
        .events
        .window
        .create
        .listen(move |w: &WindowSp| c.borrow_mut().push(w.clone()));
    let xdg = CcXdgSurface::new(client.wm_base.send_get_xdg_surface(&surface).expect("xdg"));
    let serials = Rc::new(RefCell::new(Vec::new()));
    let s = serials.clone();
    xdg.set_configure(move |_, serial| s.borrow_mut().push(serial));
    let toplevel = CcXdgToplevel::new(xdg.send_get_toplevel().expect("toplevel"));
    let size = Rc::new(Cell::new((0, 0)));
    let sz = size.clone();
    toplevel.set_configure(move |_, w, h, _| sz.set((w, h)));
    client.roundtrip(env.display());
    assert_eq!(created.borrow().len(), 1, "get_toplevel creates one window");
    let window = created.borrow()[0].clone();
    // the initial commit, without a picture
    surface.send_commit();
    client.roundtrip(env.display());
    assert!(
        !serials.borrow().is_empty(),
        "a configure after the initial commit"
    );
    picture.armed.set(true);
    let t = Toplevel {
        toplevel,
        xdg,
        surface,
        window,
        picture,
        serials,
        acked: Cell::new(0),
        size,
    };
    t.follow_configures(env, client);
    assert!(t.window.mapped(), "the toplevel mapped");
    // no fade-in in the way of the first frame
    t.window.alpha().warp(false);
    t
}

/// A mapped layer surface of `w` x `h` on `layer` (0 background to 3
/// overlay) without anchors, showing `rgb`.
struct Layer {
    _layer_surface: Sp<CcZwlrLayerSurfaceV1>,
    _shell: Sp<CcZwlrLayerShellV1>,
    _surface: Sp<CcWlSurface>,
    _picture: Picture,
}

fn layer(env: &Env, client: &Client, layer: u32, w: i32, h: i32, rgb: [u8; 3]) -> Layer {
    let shell = CcZwlrLayerShellV1::new(client.bind(&ZWLR_LAYER_SHELL_V1_INTERFACE, 5));
    let (surface, server) = new_surface(env, client);
    let picture = picture(&server, texture(rgb), v(w as f64, h as f64));
    let layer_surface = CcZwlrLayerSurfaceV1::new(
        shell
            .send_get_layer_surface(&surface, None, ZwlrLayerShellV1Layer(layer), "render-core")
            .expect("get_layer_surface"),
    );
    let serials = Rc::new(RefCell::new(Vec::new()));
    let s = serials.clone();
    layer_surface.set_configure(move |_, serial, _, _| s.borrow_mut().push(serial));
    layer_surface.send_set_size(w as u32, h as u32);
    surface.send_commit();
    client.roundtrip(env.display());
    let serial = *serials
        .borrow()
        .last()
        .expect("a configure after the initial commit");
    layer_surface.send_ack_configure(serial);
    picture.armed.set(true);
    surface.send_damage(0, 0, w, h);
    surface.send_commit();
    client.roundtrip(env.display());
    env.settle();
    Layer {
        _layer_surface: layer_surface,
        _shell: shell,
        _surface: surface,
        _picture: picture,
    }
}

/// The compositor's layer surface on `layer` of `monitor`.
fn server_layer(monitor: &MonitorSp, layer: usize) -> LayerSurfaceSp {
    let layers = monitor.layer_surface_layers[layer].snapshot();
    assert_eq!(layers.len(), 1, "one layer surface on layer {layer}");
    layers[0].lock()
}

/// A mapped popup of `w` x `h` whose top-left corner is the point (`x`, `y`)
/// of its parent's surface (`at` = (x, y, w, h)), showing `rgb`.
struct PopupSurface {
    _popup: Sp<CcXdgPopup>,
    _positioner: Sp<CcXdgPositioner>,
    _xdg: Sp<CcXdgSurface>,
    _surface: Sp<CcWlSurface>,
    _picture: Picture,
}

fn popup(
    env: &Env,
    client: &Client,
    parent: &Toplevel,
    at: (i32, i32, i32, i32),
    rgb: [u8; 3],
) -> PopupSurface {
    let (x, y, w, h) = at;
    let (surface, server) = new_surface(env, client);
    let picture = picture(&server, texture(rgb), v(w as f64, h as f64));
    let xdg = CcXdgSurface::new(client.wm_base.send_get_xdg_surface(&surface).expect("xdg"));
    let serials = Rc::new(RefCell::new(Vec::new()));
    let s = serials.clone();
    xdg.set_configure(move |_, serial| s.borrow_mut().push(serial));
    let positioner =
        CcXdgPositioner::new(client.wm_base.send_create_positioner().expect("positioner"));
    positioner.send_set_size(w, h);
    positioner.send_set_anchor_rect(x, y, 1, 1);
    positioner.send_set_anchor(XdgPositionerAnchor::TOP_LEFT);
    positioner.send_set_gravity(XdgPositionerGravity::BOTTOM_RIGHT);
    let popup = CcXdgPopup::new(
        xdg.send_get_popup(Some(&parent.xdg), &positioner)
            .expect("get_popup"),
    );
    surface.send_commit();
    client.roundtrip(env.display());
    let serial = *serials
        .borrow()
        .last()
        .expect("a configure after the initial commit");
    xdg.send_ack_configure(serial);
    picture.armed.set(true);
    surface.send_damage(0, 0, w, h);
    surface.send_commit();
    client.roundtrip(env.display());
    env.settle();
    PopupSurface {
        _popup: popup,
        _positioner: positioner,
        _xdg: xdg,
        _surface: surface,
        _picture: picture,
    }
}

/// The compositor's mapped popup of `window` (the popup tree's head is not
/// one).
fn server_popup(window: &WindowSp) -> Sp<Popup> {
    let head = window.popup_head();
    assert!(head.valid(), "the window has a popup tree");
    let mut found = Vec::new();
    head.breadthfirst(&mut |p| {
        if p != head && p.mapped() {
            found.push(p);
        }
    });
    assert_eq!(found.len(), 1, "one mapped popup");
    found.remove(0)
}

/// A point inside a box (x, y, w, h), `dx`, `dy` from its top-left corner.
fn at(b: (f64, f64, f64, f64), dx: f64, dy: f64) -> (u32, u32) {
    ((b.0 + dx) as u32, (b.1 + dy) as u32)
}

/// The centre of a box.
fn centre(b: (f64, f64, f64, f64)) -> (u32, u32) {
    ((b.0 + b.2 / 2.0) as u32, (b.1 + b.3 / 2.0) as u32)
}

/// The window, the layer and the popup of the scene on `monitor`.
struct Scene {
    window: Toplevel,
    popup: PopupSurface,
    layer: Layer,
}

fn scene(env: &Env, client: &Client, monitor: &MonitorSp) -> Scene {
    let window = window(env, client);
    assert!(window.window.monitor.get() == monitor.downgrade());
    let popup = popup(
        env,
        client,
        &window,
        (10, 10, POPUP_BOX.2 as i32, POPUP_BOX.3 as i32),
        POPUP,
    );
    let layer = layer(
        env,
        client,
        2,
        LAYER_BOX.2 as i32,
        LAYER_BOX.3 as i32,
        LAYER,
    );
    env.settle();
    Scene {
        window,
        popup,
        layer,
    }
}

/// Asserts that the layout put the scene where the header derives it.
fn assert_scene_geometry(monitor: &MonitorSp, s: &Scene) {
    let w = &s.window.window;
    assert!(w.mapped());
    assert_eq!(
        w.geometric.real_position.pin().value(),
        v(WINDOW_BOX.0, WINDOW_BOX.1),
        "the window inside gaps_out"
    );
    assert_eq!(
        w.geometric.real_size.pin().value(),
        v(WINDOW_BOX.2, WINDOW_BOX.3)
    );
    let popup = server_popup(w);
    assert_eq!(
        popup.coords_global(),
        v(POPUP_BOX.0, POPUP_BOX.1),
        "the popup at its anchor point"
    );
    let ls = server_layer(monitor, 2);
    assert!(ls.mapped());
    let geometry = ls.geometry.get();
    assert_eq!(
        (geometry.x, geometry.y, geometry.w, geometry.h),
        LAYER_BOX,
        "the layer centred"
    );
}

// ---------------------------------------------------------------------------
// render_monitor_full on a scene
// ---------------------------------------------------------------------------

/// The window, its popup above it, the layer on the top layer above both,
/// the background around them.
fn render_monitor_draws_the_window_the_popup_and_the_layer() {
    let Some((env, monitor)) = Env::new("scene", &[], MonitorRule::default()) else {
        return;
    };
    let client = env.world.desktop_client();
    let s = scene(&env, &client, &monitor);
    assert_scene_geometry(&monitor, &s);

    let image = env.frame(&monitor);
    assert_eq!((image.width, image.height), MONITOR_SIZE);
    // the background outside the window
    for (x, y) in [
        (0, 0),
        (319, 199),
        (10, 100),
        (310, 100),
        (160, 10),
        (160, 190),
    ] {
        image.assert_rgb(x, y, BACKGROUND, "the background");
    }
    // the window, inside its box and outside the popup and the layer
    for (dx, dy) in [
        (0.0, 0.0),
        (279.0, 159.0),
        (279.0, 0.0),
        (0.0, 159.0),
        (200.0, 120.0),
    ] {
        let (x, y) = at(WINDOW_BOX, dx, dy);
        image.assert_rgb(x, y, WINDOW, "the window");
    }
    // the popup over the window
    for (dx, dy) in [(0.0, 0.0), (39.0, 29.0), (20.0, 15.0)] {
        let (x, y) = at(POPUP_BOX, dx, dy);
        image.assert_rgb(x, y, POPUP, "the popup");
    }
    // just outside the popup: the window
    image.assert_rgb(70, 45, WINDOW, "right of the popup");
    image.assert_rgb(45, 60, WINDOW, "below the popup");
    // the layer over the window
    for (dx, dy) in [(0.0, 0.0), (99.0, 49.0), (50.0, 25.0)] {
        let (x, y) = at(LAYER_BOX, dx, dy);
        image.assert_rgb(x, y, LAYER, "the layer");
    }
    image.assert_rgb(109, 100, WINDOW, "left of the layer");
    image.assert_rgb(160, 125, WINDOW, "below the layer");

    // A second frame (the swapchain's other buffer) draws the same scene.
    let again = env.frame(&monitor);
    let (x, y) = centre(LAYER_BOX);
    again.assert_rgb(x, y, LAYER, "the layer in the second frame");
    again.assert_rgb(45, 40, POPUP, "the popup in the second frame");
    again.assert_rgb(250, 150, WINDOW, "the window in the second frame");
    again.assert_rgb(5, 5, BACKGROUND, "the background in the second frame");
    let _ = (&s.popup, &s.layer);
}

/// While a frame is open (here an off-screen one), `render_monitor_full`
/// draws and commits nothing; once it ended the next call does.
fn render_monitor_skips_while_a_frame_is_open() {
    let Some((env, monitor)) = Env::new("reentry", &[], MonitorRule::default()) else {
        return;
    };
    let output = monitor.output.get();
    let commits = Rc::new(Cell::new(0));
    let c = commits.clone();
    let _commit = output
        .output_base()
        .events
        .commit
        .listen(move |_| c.set(c.get() + 1));
    let r = G_RENDERER.pin();
    let fb = r.create_fb("render-core open frame");
    assert!(fb.alloc(8, 8, DRM_FORMAT_ARGB8888));
    let mut damage = Region::from_rect(0.0, 0.0, 8.0, 8.0);
    assert!(r.begin_full_fake_render(&monitor, &mut damage, fb));
    monitor.damage.damage_entire();
    r.render_monitor_full(&monitor, true);
    assert_eq!(commits.get(), 0, "no frame while another is open");
    r.abort_render();
    drop(r);
    let _ = env.frame(&monitor);
    assert_eq!(commits.get(), 1);
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

/// make_snapshot_fb(window): the window and its popup at their places on a
/// transparent monitor-sized framebuffer; nothing of the layer or the
/// background.
fn snapshot_of_the_window() {
    let Some((env, monitor)) = Env::new("snapshot-window", &[], MonitorRule::default()) else {
        return;
    };
    let client = env.world.desktop_client();
    let s = scene(&env, &client, &monitor);
    assert_scene_geometry(&monitor, &s);

    let fb = G_RENDERER
        .pin()
        .make_snapshot_fb_window(s.window.window.clone());
    assert!(fb.valid(), "a snapshot of a rendered window");
    assert!(
        !G_RENDERER.pin().context_active(),
        "the snapshot's frame ended"
    );
    let image = framebuffer_image(&fb);
    assert_eq!((image.width, image.height), MONITOR_SIZE);
    let clear = [0, 0, 0, 0];
    image.assert_rgba(5, 5, clear, "outside the window");
    image.assert_rgba(310, 190, clear, "outside the window");
    let [r, g, b] = WINDOW;
    image.assert_rgba(250, 150, [r, g, b, 255], "the window");
    let (x, y) = centre(LAYER_BOX);
    image.assert_rgba(x, y, [r, g, b, 255], "the window under the layer's place");
    let [r, g, b] = POPUP;
    image.assert_rgba(45, 40, [r, g, b, 255], "the popup");

    // Nor is one taken while a frame is open.
    let r = G_RENDERER.pin();
    let open = r.create_fb("render-core open frame");
    assert!(open.alloc(8, 8, DRM_FORMAT_ARGB8888));
    let mut damage = Region::from_rect(0.0, 0.0, 8.0, 8.0);
    assert!(r.begin_full_fake_render(&monitor, &mut damage, open));
    assert!(r.make_snapshot_fb_window(s.window.window.clone()).is_null());
    assert!(
        r.make_snapshot_fb_layer(server_layer(&monitor, 2))
            .is_null()
    );
    r.abort_render();
}

/// make_snapshot_fb(layer): the layer alone at its place.
fn snapshot_of_the_layer() {
    let Some((env, monitor)) = Env::new("snapshot-layer", &[], MonitorRule::default()) else {
        return;
    };
    let client = env.world.desktop_client();
    let s = scene(&env, &client, &monitor);
    assert_scene_geometry(&monitor, &s);

    let fb = G_RENDERER
        .pin()
        .make_snapshot_fb_layer(server_layer(&monitor, 2));
    assert!(fb.valid());
    let image = framebuffer_image(&fb);
    assert_eq!((image.width, image.height), MONITOR_SIZE);
    let [r, g, b] = LAYER;
    for (dx, dy) in [(0.0, 0.0), (99.0, 49.0), (50.0, 25.0)] {
        let (x, y) = at(LAYER_BOX, dx, dy);
        image.assert_rgba(x, y, [r, g, b, 255], "the layer");
    }
    for (x, y) in [
        (109, 100),
        (210, 100),
        (160, 74),
        (160, 125),
        (250, 150),
        (45, 40),
    ] {
        image.assert_rgba(x, y, [0, 0, 0, 0], "outside the layer");
    }
}

/// make_snapshot_fb(popup): the popup alone at its place.
fn snapshot_of_the_popup() {
    let Some((env, monitor)) = Env::new("snapshot-popup", &[], MonitorRule::default()) else {
        return;
    };
    let client = env.world.desktop_client();
    let s = scene(&env, &client, &monitor);
    assert_scene_geometry(&monitor, &s);

    let popup = server_popup(&s.window.window);
    let fb = G_RENDERER
        .pin()
        .make_snapshot_fb_popup_monitor(popup.downgrade());
    assert!(fb.valid());
    let image = framebuffer_image(&fb);
    assert_eq!((image.width, image.height), MONITOR_SIZE);
    let [r, g, b] = POPUP;
    for (dx, dy) in [(0.0, 0.0), (39.0, 29.0), (20.0, 15.0)] {
        let (x, y) = at(POPUP_BOX, dx, dy);
        image.assert_rgba(x, y, [r, g, b, 255], "the popup");
    }
    for (x, y) in [(29, 40), (70, 40), (45, 29), (45, 60), (250, 150)] {
        image.assert_rgba(x, y, [0, 0, 0, 0], "outside the popup");
    }
    // A workspace snapshot is only taken for a workspace capture (none here).
    use hyperwm_compositor::render::scene::scene_selection::SceneMode;
    assert!(
        G_RENDERER
            .pin()
            .make_snapshot_fb_popup(popup.downgrade(), SceneMode::WorkspaceWindows)
            .is_null()
    );
}

// ---------------------------------------------------------------------------
// Fade-outs
// ---------------------------------------------------------------------------

/// A fade-out with a fixed picture, box, alpha, plane and z index.
struct TestFadeout {
    base: FadeoutBase,
    geometric: GeometricAnimated,
    monitor: MonitorWp,
    plane: FadeoutPlane,
    z: i32,
    render_box: CBox,
    alpha: f32,
}

impl Object for TestFadeout {}
hyperwm_compositor::impl_geometric_animated!(TestFadeout, geometric);
hyperwm_utils::impl_castable!(
    TestFadeout: dyn IFadeout,
    dyn hyperwm_compositor::desktop::view::types::geometric::IGeometric
);

impl IFadeout for TestFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }
    fn monitor(&self) -> MonitorWp {
        self.monitor.clone()
    }
    fn plane(&self) -> FadeoutPlane {
        self.plane
    }
    fn z_index(&self) -> i32 {
        self.z
    }
    fn render_box(&self) -> CBox {
        self.render_box
    }
    fn alpha(&self) -> f32 {
        self.alpha
    }
    fn done(&self) -> bool {
        false
    }
}

fn fadeout(
    monitor: &MonitorSp,
    fb: Sp<dyn IFramebuffer>,
    plane: FadeoutPlane,
    z: i32,
    render_box: CBox,
    alpha: f32,
) -> Sp<TestFadeout> {
    let f = TestFadeout {
        base: FadeoutBase::default(),
        geometric: GeometricAnimated::new(),
        monitor: monitor.downgrade(),
        plane,
        z,
        render_box,
        alpha,
    };
    f.base.framebuffer.set(fb);
    f.base.source.borrow_mut().type_ = FadeoutSource::Window;
    make_shared(f)
}

/// A framebuffer of the monitor's size filled with `rgb` inside `fill` and
/// transparent elsewhere, drawn by an off-screen frame.
fn picture_fb(monitor: &MonitorSp, fill: CBox, rgb: [u8; 3]) -> Sp<dyn IFramebuffer> {
    use hyperwm_compositor::helpers::color::ColorRgba;
    use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
    use hyperwm_compositor::render::pass::rect_pass_element::RectData;
    let r = G_RENDERER.pin();
    let (w, h) = MONITOR_SIZE;
    let fb = r.create_fb("render-core fadeout picture");
    assert!(fb.alloc(w as i32, h as i32, DRM_FORMAT_ABGR8888));
    fb.set_image_description(monitor.work_buffer_image_description());
    let full = Region::from_rect(0.0, 0.0, w as f64, h as f64);
    let mut damage = full.copy();
    assert!(r.begin_full_fake_render(monitor, &mut damage, fb.clone()));
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
        },
        &full,
    );
    let c = |x: u8| x as f32 / 255.0;
    r.draw_rect(
        &r.context,
        &RectData {
            box_: fill,
            color: ColorRgba::new(c(rgb[0]), c(rgb[1]), c(rgb[2]), 1.0),
            ..Default::default()
        },
        &full,
    );
    let _ = r.end_render(None);
    G_VULKAN.pin().finish();
    fb
}

/// render_fadeouts in the monitor's frame: the snapshot of a closed window at
/// its alpha over what is under it, fade-outs in z order, the dim around one
/// and none of another monitor's.
fn render_fadeouts_in_the_monitor_frame() {
    let Some((env, monitor)) = Env::new("fadeouts", &[], MonitorRule::default()) else {
        return;
    };
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    assert_eq!(
        t.window.geometric.real_position.pin().value(),
        v(WINDOW_BOX.0, WINDOW_BOX.1)
    );
    // The real snapshot of the window, as its unmap takes it.
    let snapshot = G_RENDERER.pin().make_snapshot_fb_window(t.window.clone());
    assert!(snapshot.valid());
    // The window goes (its own fade-out is over at once: animations are off).
    t.toplevel.send_destroy();
    t.xdg.send_destroy();
    client.roundtrip(env.display());
    env.settle();
    assert!(!t.window.mapped());
    // An unmapped window is not drawn: it has no snapshot.
    assert!(
        G_RENDERER
            .pin()
            .make_snapshot_fb_window(t.window.clone())
            .is_null()
    );
    let first = env.frame(&monitor);
    first.assert_rgb(160, 100, BACKGROUND, "nothing left of the window");

    // The snapshot fading out at alpha 0.5 over the background.
    let full = CBox::new(0.0, 0.0, MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64);
    let window_fadeout = fadeout(&monitor, snapshot, FadeoutPlane::WindowTiled, 1, full, 0.5);
    fading_out_state().add(upcast!(window_fadeout.clone(), dyn IFadeout));
    let image = env.frame(&monitor);
    image.assert_rgb(
        160,
        100,
        over(WINDOW, BACKGROUND, 0.5),
        "the window's snapshot at alpha 0.5",
    );
    image.assert_rgb(
        25,
        25,
        over(WINDOW, BACKGROUND, 0.5),
        "the window's snapshot at alpha 0.5",
    );
    image.assert_rgb(5, 5, BACKGROUND, "outside the snapshot");

    // A fade-out of a higher z index is drawn above it, one of a lower z below
    // it, whatever the order they were added in.
    let above = fadeout(
        &monitor,
        picture_fb(&monitor, CBox::new(100.0, 50.0, 40.0, 40.0), LAYER),
        FadeoutPlane::WindowTiled,
        2,
        full,
        1.0,
    );
    let below = fadeout(
        &monitor,
        picture_fb(&monitor, CBox::new(180.0, 50.0, 40.0, 40.0), POPUP),
        FadeoutPlane::WindowTiled,
        0,
        full,
        1.0,
    );
    fading_out_state().add(upcast!(above, dyn IFadeout));
    fading_out_state().add(upcast!(below, dyn IFadeout));
    let image = env.frame(&monitor);
    image.assert_rgb(120, 70, LAYER, "the higher fade-out over the snapshot");
    image.assert_rgb(
        200,
        70,
        over(WINDOW, POPUP, 0.5),
        "the lower fade-out under the snapshot",
    );
    image.assert_rgb(
        160,
        150,
        over(WINDOW, BACKGROUND, 0.5),
        "the snapshot alone",
    );

    // A fade-out of another monitor is not drawn here.
    let other_monitor: MonitorSp = make_shared(Monitor::new(Sp::null()));
    let other = fadeout(
        &other_monitor,
        picture_fb(&monitor, CBox::new(0.0, 0.0, 10.0, 10.0), CURSOR),
        FadeoutPlane::LayerOverlay,
        9,
        full,
        1.0,
    );
    fading_out_state().add(upcast!(other, dyn IFadeout));
    // The dim around the window's fade-out: black at 0.5 over everything
    // drawn before it (the lower fade-out and the background).
    window_fadeout.base.effects.borrow_mut().dim_around_alpha = 0.5;
    let image = env.frame(&monitor);
    image.assert_rgb(5, 5, over(BLACK, BACKGROUND, 0.5), "the background dimmed");
    image.assert_rgb(
        160,
        150,
        over(WINDOW, over(BLACK, BACKGROUND, 0.5), 0.5),
        "the snapshot over the dim",
    );
    image.assert_rgb(
        200,
        70,
        over(WINDOW, over(BLACK, POPUP, 0.5), 0.5),
        "the lower fade-out dimmed",
    );
    image.assert_rgb(120, 70, LAYER, "the higher fade-out above the dim");
}

// ---------------------------------------------------------------------------
// The embedded shell's layers among the layer surfaces
// ---------------------------------------------------------------------------

/// A shell that hands over one opaque image per element and commits its
/// elements on the first frame of an output.
struct LayerShell {
    images: Vec<(u64, Rc<hyperwm_vulkan::Texture>)>,
    elements: Vec<hyperwm_embed::scene::Element>,
    committed: bool,
}

impl hyperwm_embed::Shell for LayerShell {
    fn registration(&self) -> hyperwm_embed::Registration {
        let mut r = hyperwm_embed::Registration::new("layer-order-shell");
        r.features.scene = true;
        r
    }

    fn registered(
        &mut self,
        _host: Rc<dyn hyperwm_embed::Host>,
        _snapshot: hyperwm_embed::Snapshot,
    ) {
    }

    fn render(
        &mut self,
        frame: &hyperwm_embed::render::FrameContext,
    ) -> hyperwm_embed::render::RenderOutcome {
        let mut outcome = hyperwm_embed::render::RenderOutcome::default();
        if self.committed {
            return outcome;
        }
        self.committed = true;
        outcome.images = self
            .images
            .iter()
            .map(|(id, t)| {
                hyperwm_embed::render::ShellImage::new(
                    hyperwm_embed::ImageId(*id),
                    t.image.raw,
                    t.image.format,
                    t.image.extent.width,
                    t.image.extent.height,
                )
            })
            .collect();
        outcome.commit = Some(hyperwm_embed::scene::SceneCommit::new(
            frame.output,
            self.elements.clone(),
        ));
        outcome
    }
}

/// An element of the shell on `layer` over `rect` showing image `image`.
fn shell_element(
    id: u64,
    layer: hyperwm_embed::scene::SceneLayer,
    rect: (f64, f64, f64, f64),
    image: u64,
) -> hyperwm_embed::scene::Element {
    let mut e = hyperwm_embed::scene::Element::new(
        hyperwm_embed::ElementId(id),
        layer,
        hyperwm_embed::geometry::Rect {
            x: rect.0,
            y: rect.1,
            width: rect.2,
            height: rect.3,
        },
    );
    e.image = Some(hyperwm_embed::ImageId(image));
    e
}

/// hyperwm-embed's scene order, back to front: the compositor's background,
/// the shell's Desktop layer, the clients' `background` (and `bottom`)
/// surfaces, the windows, the `top` surfaces, the shell's Panel layer
/// (docs/PICTURE.md section 4.8; the input side hit-tests in the same order).
///
/// The scene (all boxes x, y, w, h on the 320 x 200 monitor; layer surfaces
/// without anchors are centred):
/// - the shell's Desktop element over the whole monitor;
/// - a `background` surface of 200 x 100: (60, 50, 200, 100);
/// - a `top` surface of 100 x 50: (110, 75, 100, 50);
/// - the shell's Panel element: (150, 60, 100, 80).
fn shell_layers_sit_among_the_layer_surfaces() {
    let Some((env, monitor)) = Env::new("shell-layers", &[], MonitorRule::default()) else {
        return;
    };
    const DESKTOP: [u8; 3] = [20, 120, 220];
    const PANEL: [u8; 3] = [240, 200, 10];
    const BACKGROUND_SURFACE: [u8; 3] = [90, 210, 90];
    let client = env.world.desktop_client();
    let _background = layer(&env, &client, 0, 200, 100, BACKGROUND_SURFACE);
    let _top = layer(
        &env,
        &client,
        2,
        LAYER_BOX.2 as i32,
        LAYER_BOX.3 as i32,
        LAYER,
    );
    let solid = |rgb: [u8; 3]| {
        let data: Vec<u8> = (0..16)
            .flat_map(|_| [rgb[0], rgb[1], rgb[2], 255])
            .collect();
        // ABGR8888 is R, G, B, A in memory (opaque, so premultiplied).
        Rc::new(
            hyperwm_vulkan::Texture::from_pixels(&env.ctx, DRM_FORMAT_ABGR8888, 4, 4, 16, &data)
                .expect("an image"),
        )
    };
    let shell = LayerShell {
        images: vec![(1, solid(DESKTOP)), (2, solid(PANEL))],
        elements: vec![
            shell_element(
                1,
                hyperwm_embed::scene::SceneLayer::Desktop,
                (0.0, 0.0, 320.0, 200.0),
                1,
            ),
            shell_element(
                2,
                hyperwm_embed::scene::SceneLayer::Panel,
                (150.0, 60.0, 100.0, 80.0),
                2,
            ),
        ],
        committed: false,
    };
    let slot = Rc::new(RefCell::new(Some(shell)));
    let factory: hyperwm_embed::ShellFactory = Rc::new(move || {
        Box::new(slot.borrow_mut().take().expect("one shell")) as Box<dyn hyperwm_embed::Shell>
    });
    hyperwm_compositor::embed::registration::start_shell(
        factory,
        hyperwm_embed::RestartPolicy::default(),
    );

    let image = env.frame(&monitor);
    image.assert_rgb(
        5,
        5,
        DESKTOP,
        "the shell's Desktop layer over the compositor's background",
    );
    image.assert_rgb(
        70,
        60,
        BACKGROUND_SURFACE,
        "a client's background surface over the shell's Desktop layer",
    );
    image.assert_rgb(120, 100, LAYER, "the top surface outside the panel");
    image.assert_rgb(
        180,
        100,
        PANEL,
        "the shell's Panel layer over the top surface",
    );
    image.assert_rgb(
        240,
        130,
        PANEL,
        "the shell's Panel layer over the background surface",
    );
    image.assert_rgb(
        255,
        145,
        BACKGROUND_SURFACE,
        "the background surface outside the panel",
    );

    hyperwm_compositor::embed::registration::stop_shell();
    G_VULKAN.pin().finish();
}

// ---------------------------------------------------------------------------
// The session lock
// ---------------------------------------------------------------------------

/// A client's lock (misc:lockdead_screen_delay long enough that the lock
/// never counts as missing here):
/// - until the lock was sent `locked`, the desktop is still drawn (workspaces
///   stop once the lock screen was sent locked or finished);
/// - the mapped lock surface covers the monitor (render_session_lock_surface),
///   and that frame sends `locked`;
/// - a locked session whose lock surface went shows the primer, black;
/// - after the unlock the desktop is drawn again.
fn render_lockscreen_with_a_clients_lock() {
    let Some((env, monitor)) = Env::new(
        "lock",
        &[("misc:lockdead_screen_delay", ConfigData::Int(600_000))],
        MonitorRule::default(),
    ) else {
        return;
    };
    // the manager that takes clients' locks (kiosk_support's ignores them)
    G_SESSION_LOCK_MANAGER.set(SessionLockManager::create());
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    env.frame(&monitor)
        .assert_rgb(160, 100, WINDOW, "the desktop before the lock");

    let manager =
        CcExtSessionLockManagerV1::new(client.bind(&EXT_SESSION_LOCK_MANAGER_V1_INTERFACE, 1));
    let output = CcWlOutput::new(client.bind(&WL_OUTPUT_INTERFACE, 4));
    let lock = CcExtSessionLockV1::new(manager.send_lock().expect("lock"));
    let events = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let e = events.clone();
    lock.set_locked(move |_| e.borrow_mut().push("locked"));
    let e = events.clone();
    lock.set_finished(move |_| e.borrow_mut().push("finished"));
    client.roundtrip(env.display());
    let slm = || G_SESSION_LOCK_MANAGER.pin();
    assert!(slm().is_session_locked());
    assert!(!slm().client_locked(), "not sent locked yet");
    assert!(!slm().shall_consider_lock_missing());

    let pending = env.frame(&monitor);
    pending.assert_rgb(
        160,
        100,
        WINDOW,
        "the desktop until the lock is sent locked",
    );

    // The lock surface, mapped at the monitor's size.
    let (surface, server) = new_surface(&env, &client);
    let lock_surface = CcExtSessionLockSurfaceV1::new(
        lock.send_get_lock_surface(&surface, &output)
            .expect("get_lock_surface"),
    );
    let serials = Rc::new(RefCell::new(Vec::new()));
    let s = serials.clone();
    lock_surface.set_configure(move |_, serial, w, h| s.borrow_mut().push((serial, w, h)));
    client.roundtrip(env.display());
    let (serial, w, h) = *serials
        .borrow()
        .last()
        .expect("the lock surface's configure");
    assert_eq!(
        (w, h),
        MONITOR_SIZE,
        "the lock surface is configured to the monitor's size"
    );
    lock_surface.send_ack_configure(serial);
    client.roundtrip(env.display());
    {
        let mut current = server.current.borrow_mut();
        current.texture = texture(LOCK);
        current.size = v(MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64);
        current.buffer_size = v(4.0, 4.0);
    }
    server.events.commit.emit(());
    let id = monitor.id.get() as u64;
    assert!(slm().get_session_lock_surface_for_monitor(id).valid());

    let locked = env.frame(&monitor);
    for (x, y) in [(0, 0), (160, 100), (319, 199), (250, 150), (5, 5)] {
        locked.assert_rgb(x, y, LOCK, "the lock surface");
    }
    // the lock frame tells the client it is locked
    env.settle();
    client.roundtrip(env.display());
    assert_eq!(
        *events.borrow(),
        vec!["locked"],
        "the rendered lock surface sends locked"
    );
    assert!(slm().client_locked());

    // The lock surface goes, the lock stays: the primer alone.
    lock_surface.send_destroy();
    client.roundtrip(env.display());
    env.settle();
    assert!(slm().get_session_lock_surface_for_monitor(id).expired());
    let primer = env.frame(&monitor);
    for (x, y) in [(0, 0), (160, 100), (319, 199), (250, 150), (5, 5)] {
        primer.assert_rgb(x, y, BLACK, "the primer");
    }

    // The unlock: the desktop again.
    lock.send_unlock_and_destroy();
    client.roundtrip(env.display());
    env.settle();
    assert!(!slm().is_session_locked());
    let unlocked = env.frame(&monitor);
    unlocked.assert_rgb(160, 100, WINDOW, "the desktop after the unlock");
    unlocked.assert_rgb(5, 5, BACKGROUND, "the desktop after the unlock");
    let _ = (&t, &surface);
}

// ---------------------------------------------------------------------------
// The cursor
// ---------------------------------------------------------------------------

/// render_software_cursors_for: the headless backend has no cursor plane, so
/// the cursor is drawn into the monitor's frame at the pointer's position.
fn software_cursor_in_the_monitor_frame() {
    let Some((env, monitor)) = Env::new("sw-cursor", &[], MonitorRule::default()) else {
        return;
    };
    let pointer = pointer_manager::mgr().pin();
    G_RENDERER.pin().set_cursor_from_name("default");
    // a 16 x 16 cursor with its hotspot at the top-left corner, at (100, 100)
    pointer.warp_to(v(100.0, 100.0));
    pointer.set_cursor_buffer(shm_buffer(16, 16, CURSOR), &v(0.0, 0.0), 1.0);
    drop(pointer);

    let image = env.frame(&monitor);
    for (x, y) in [(100, 100), (115, 115), (107, 108)] {
        image.assert_rgb(x, y, CURSOR, "the cursor");
    }
    for (x, y) in [(99, 100), (116, 108), (108, 116), (108, 99)] {
        image.assert_rgb(x, y, BACKGROUND, "around the cursor");
    }

    // The pointer moves: the cursor follows.
    pointer_manager::mgr().pin().warp_to(v(200.0, 40.0));
    let moved = env.frame(&monitor);
    moved.assert_rgb(208, 48, CURSOR, "the moved cursor");
    moved.assert_rgb(108, 108, BACKGROUND, "the old place");

    // A hidden cursor (set_cursor_hidden: should_render_cursor is false and the
    // image is reset) is not drawn.
    G_RENDERER.pin().set_cursor_hidden(true);
    let hidden = env.frame(&monitor);
    hidden.assert_rgb(208, 48, BACKGROUND, "a hidden cursor");
}

/// A backend with a cursor plane (the backend's pointer capability) for the
/// hardware cursor case.
struct CursorBackend {
    allocator: Sp<dyn IAllocator>,
}

impl Object for CursorBackend {}
hyperwm_utils::impl_castable!(CursorBackend: dyn IBackendImplementation);

impl IBackendImplementation for CursorBackend {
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
        BACKEND_CAPABILITY_POINTER
    }
    fn on_ready(&self) {}
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        vec![DrmFormat {
            drm_format: DRM_FORMAT_ARGB8888,
            modifiers: vec![DRM_FORMAT_MOD_LINEAR],
        }]
    }
    fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        self.get_render_formats()
    }
    fn create_output(&self, _name: &str) -> bool {
        false
    }
    fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
        self.allocator.clone()
    }
    fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
        vec![self.allocator.clone()]
    }
    fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        Wp::null()
    }
    fn drm_render_node_fd(&self) -> i32 {
        -1
    }
}

/// An output of `CursorBackend` with a 64 x 64 cursor plane; it keeps the
/// cursor buffers it is given.
struct CursorOutput {
    base: OutputBase,
    backend: Sp<CursorBackend>,
    cursors: RefCell<Vec<Sp<dyn IBuffer>>>,
}

impl Object for CursorOutput {}
hyperwm_utils::impl_castable!(CursorOutput: dyn IOutput);

impl IOutput for CursorOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        let snapshot = self.base.state.snapshot();
        self.base.events.commit.emit(());
        self.base.state.consume(&snapshot);
        self.base.needs_frame.set(false);
        self.base.events.present.emit(PresentEvent {
            presented: true,
            ..PresentEvent::default()
        });
        true
    }
    fn test(&self) -> bool {
        true
    }
    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        upcast!(self.backend.clone(), dyn IBackendImplementation)
    }
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        self.backend.get_render_formats()
    }
    fn set_cursor(&self, buffer: Sp<dyn IBuffer>, _hotspot: &Vector2D) -> bool {
        self.cursors.borrow_mut().push(buffer);
        true
    }
    fn has_cursor_plane(&self) -> bool {
        true
    }
    fn cursor_plane_size(&self) -> Vector2D {
        v(64.0, 64.0)
    }
    fn pending_page_flip(&self) -> bool {
        false
    }
    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// render_hw_cursor_buffer: the cursor drawn into a buffer of the cursor
/// swapchain (the plane's 64 x 64) at its top-left corner, transparent
/// elsewhere, and handed to the output's cursor plane.
fn hardware_cursor_buffer() {
    let Some(env) = Env::bare("hw-cursor", &[]) else {
        return;
    };
    let cursor_allocator = allocator(env.world.backend.downgrade(), &env.ctx, AllocatorType::Gbm);
    let backend = make_shared(CursorBackend {
        allocator: upcast!(cursor_allocator.clone(), dyn IAllocator),
    });
    let output = make_shared(CursorOutput {
        base: OutputBase::default(),
        backend: backend.clone(),
        cursors: RefCell::new(Vec::new()),
    });
    output.base.name.set("CURSOR-1".into());
    output.base.physical_size.set(v(480.0, 270.0));
    output.base.modes.push(make_shared(OutputMode {
        pixel_size: v(MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64),
        refresh_rate: 60000,
        preferred: true,
        mode_info: None,
    }));
    output.base.swapchain.set(Swapchain::create(
        upcast!(cursor_allocator.clone(), dyn IAllocator),
        upcast!(backend.clone(), dyn IBackendImplementation),
    ));
    env.world.add_rule(MonitorRule {
        name: "CURSOR-1".into(),
        scale: 1.0,
        ..MonitorRule::default()
    });
    monitor_state().add_output(upcast!(output.clone(), dyn IOutput));
    env.world.dispatch();
    let monitor = monitor_state()
        .all_monitors()
        .into_iter()
        .find(|m| m.name.get() == "CURSOR-1")
        .expect("the monitor of the output");
    assert!(monitor.enabled.get());
    assert!(
        !monitor.should_use_software_cursors(),
        "lavapipe is no NVIDIA device"
    );

    let pointer = pointer_manager::mgr().pin();
    G_RENDERER.pin().set_cursor_from_name("default");
    pointer.warp_to(v(10.0, 10.0));
    pointer.set_cursor_buffer(shm_buffer(16, 16, CURSOR), &v(0.0, 0.0), 1.0);
    drop(pointer);
    G_VULKAN.pin().finish();

    let cursors = output.cursors.borrow().clone();
    let last = cursors
        .last()
        .cloned()
        .expect("the cursor plane got a buffer");
    assert!(last.valid(), "the cursor plane shows a cursor");
    let buffer = dynamic_pointer_cast::<TestDmabufBuffer, _>(&last);
    assert!(buffer.valid(), "the buffer comes from the cursor swapchain");
    assert_eq!(
        buffer.base.size.get(),
        v(64.0, 64.0),
        "the cursor swapchain has the plane's size"
    );
    let image = buffer.image(&env.ctx);
    let [r, g, b] = CURSOR;
    for (x, y) in [(0, 0), (15, 15), (8, 3)] {
        image.assert_rgba(x, y, [r, g, b, 255], "the cursor");
    }
    for (x, y) in [(16, 0), (0, 16), (40, 40), (63, 63)] {
        image.assert_rgba(x, y, [0, 0, 0, 0], "outside the cursor");
    }
    assert!(
        !G_RENDERER.pin().context_active(),
        "the cursor's frame ended"
    );

    // The frame of the monitor draws no software cursor over a hardware one.
    let frame = env.frame(&monitor);
    frame.assert_rgb(12, 12, BACKGROUND, "no software cursor in the frame");
    let _ = &cursor_allocator;
}

// ---------------------------------------------------------------------------
// handle_fullscreen_settings
// ---------------------------------------------------------------------------

/// The rule of an HDR-capable monitor (supports_wide_color and supports_hdr
/// forced on: the headless output has no EDID).
fn hdr_capable() -> MonitorRule {
    MonitorRule {
        supports_wide_color: 1,
        supports_hdr: 1,
        cm_type: CmType::Srgb,
        ..MonitorRule::default()
    }
}

/// DRM_MODE_CONTENT_TYPE_GRAPHICS and DRM_MODE_CONTENT_TYPE_GAME
/// (include/uapi/drm/drm_mode.h).
const DRM_CONTENT_TYPE_GRAPHICS: u16 = 1;
const DRM_CONTENT_TYPE_GAME: u16 = 4;
/// The EOTF of HDMI's static metadata (CTA-861-G): traditional gamma SDR
/// and SMPTE ST 2084.
const EOTF_SDR: u8 = 0;
const EOTF_ST2084: u8 = 2;

/// The content type of the fullscreen window, the HDR metadata a monitor
/// configured for HDR gets (auto HDR, render:cm_auto_hdr 1), wide colour
/// gamut with it, and the SDR restore.
fn fullscreen_settings_content_type_and_hdr() {
    let Some((env, monitor)) = Env::new("fs-hdr", &[], hdr_capable()) else {
        return;
    };
    assert!(monitor.supports_hdr());
    assert!(!monitor.in_hdr());
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    t.window.set_content_type(ContentType::Game);
    t.fullscreen(&env, &client, true);
    assert!(fullscreen().get_fullscreen_window_monitor(&monitor, true) == t.window);

    let r = G_RENDERER.pin();
    let state = monitor.output.get().output_base().state.clone();

    // SDR: no HDR metadata; the game is reported.
    r.handle_fullscreen_settings(&monitor);
    assert_eq!(
        state.state().hdr_metadata.hdmi_metadata_type1.eotf,
        EOTF_SDR
    );
    assert_eq!(state.state().content_type, DRM_CONTENT_TYPE_GAME);
    assert!(!state.state().wide_color_gamut);
    assert!(monitor.previous_fs_window.get() == t.window.downgrade());
    assert!(!monitor.in_hdr());

    // The monitor configured for HDR: the auto HDR switch applies the HDR
    // preset and the monitor's PQ metadata; wide colour gamut follows.
    monitor.cm_type.set(CmType::Hdr);
    r.handle_fullscreen_settings(&monitor);
    assert_eq!(
        state.state().hdr_metadata.hdmi_metadata_type1.eotf,
        EOTF_ST2084
    );
    assert!(monitor.in_hdr());
    assert!(
        state.state().wide_color_gamut,
        "HDR wants wide colour gamut"
    );

    // Back to SDR: the SDR metadata and no wide colour gamut.
    monitor.cm_type.set(CmType::Srgb);
    r.handle_fullscreen_settings(&monitor);
    assert_eq!(
        state.state().hdr_metadata.hdmi_metadata_type1.eotf,
        EOTF_SDR
    );
    assert!(!monitor.in_hdr());
    assert!(!state.state().wide_color_gamut);

    // Without the fullscreen window: no content (graphics), no previous window.
    t.fullscreen(&env, &client, false);
    r.handle_fullscreen_settings(&monitor);
    assert_eq!(state.state().content_type, DRM_CONTENT_TYPE_GRAPHICS);
    assert!(monitor.previous_fs_window.get().expired());
}

/// The fullscreen window's own HDR (the fullscreen-window branch): a surface
/// with a PQ image description (color-management-v1) on an SDR-configured,
/// HDR-capable monitor switches it to HDR (render:cm_auto_hdr 1: the HDR
/// preset, the monitor's PQ metadata); the surface going back to no
/// description restores SDR; the window rule no_auto_hdr is not set.
fn fullscreen_settings_hdr_surface() {
    use hyperwm_test_client::client::color_management_v1 as cm;
    let Some((env, monitor)) = Env::new(
        "fs-hdr-surface",
        &[("render:cm_enabled", ConfigData::Bool(true))],
        hdr_capable(),
    ) else {
        return;
    };
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    t.fullscreen(&env, &client, true);
    let manager = cm::CcWpColorManagerV1::new(client.bind(&cm::WP_COLOR_MANAGER_V1_INTERFACE, 1));
    let cm_surface = cm::CcWpColorManagementSurfaceV1::new(
        manager.send_get_surface(&t.surface).expect("get_surface"),
    );
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        manager.send_create_parametric_creator().expect("creator"),
    );
    creator.send_set_tf_named(cm::WpColorManagerV1TransferFunction::ST2084_PQ);
    creator.send_set_primaries_named(cm::WpColorManagerV1Primaries::BT2020);
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    client.roundtrip(env.display());
    cm_surface
        .send_set_image_description(&description, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    // the description is latched on the next wl_surface.commit
    t.surface.send_commit();
    client.roundtrip(env.display());

    let r = G_RENDERER.pin();
    let state = monitor.output.get().output_base().state.clone();
    assert_eq!(monitor.cm_type.get(), CmType::Srgb);
    r.handle_fullscreen_settings(&monitor);
    assert!(
        monitor.in_hdr(),
        "the HDR surface switched the monitor to HDR"
    );
    assert_eq!(
        state.state().hdr_metadata.hdmi_metadata_type1.eotf,
        EOTF_ST2084
    );
    assert!(state.state().wide_color_gamut);
    assert_eq!(
        monitor.cm_type.get(),
        CmType::Srgb,
        "the configured type stays"
    );

    cm_surface.send_unset_image_description();
    t.surface.send_commit();
    client.roundtrip(env.display());
    r.handle_fullscreen_settings(&monitor);
    assert!(!monitor.in_hdr(), "SDR again without the HDR surface");
    assert_eq!(
        state.state().hdr_metadata.hdmi_metadata_type1.eotf,
        EOTF_SDR
    );
    assert!(!state.state().wide_color_gamut);
}

/// Asserts a matrix is the identity up to rounding (the CTM of a
/// fullscreen sRGB surface on an sRGB monitor is the primaries' conversion
/// matrix, the identity computed in floating point).
fn assert_identity(m: &Mat3x3) {
    let identity = Mat3x3::identity();
    let close = m
        .get_matrix()
        .iter()
        .zip(identity.get_matrix().iter())
        .all(|(a, b)| (a - b).abs() < 1e-6);
    assert!(close, "{m:?} is the identity");
}

/// The CTM: an updated CTM reaches the output without a fullscreen window;
/// with render:non_shader_cm 1 (always) a fullscreen game window gets the
/// identity instead (render:non_shader_cm_interop 2 keeps the CTM only for
/// content without a type), and the CTM comes back when the window leaves
/// fullscreen.
fn fullscreen_settings_ctm() {
    let Some((env, monitor)) = Env::new(
        "fs-ctm",
        &[("render:non_shader_cm", ConfigData::Int(1))],
        MonitorRule::default(),
    ) else {
        return;
    };
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    let r = G_RENDERER.pin();
    let state = monitor.output.get().output_base().state.clone();
    let tint = Mat3x3::from_array([0.5, 0.0, 0.0, 0.0, 0.75, 0.0, 0.0, 0.0, 1.0]);

    // No fullscreen window, an updated CTM: it reaches the output.
    monitor.ctm.set(tint);
    monitor.ctm_updated.set(true);
    r.handle_fullscreen_settings(&monitor);
    assert_eq!(state.state().ctm, tint);
    assert!(!monitor.ctm_updated.get());
    assert!(!monitor.no_shader_ctm.get());

    // A fullscreen game: the identity CTM instead.
    t.window.set_content_type(ContentType::Game);
    t.fullscreen(&env, &client, true);
    r.handle_fullscreen_settings(&monitor);
    assert_identity(&state.state().ctm);
    assert!(monitor.no_shader_ctm.get());
    assert!(!monitor.ctm_updated.get());

    // A second call with the same window changes nothing.
    r.handle_fullscreen_settings(&monitor);
    assert_identity(&state.state().ctm);

    // The window leaves fullscreen: the CTM is restored.
    t.fullscreen(&env, &client, false);
    r.handle_fullscreen_settings(&monitor);
    assert!(!monitor.no_shader_ctm.get());
    assert_eq!(state.state().ctm, tint);
}

// ---------------------------------------------------------------------------
// Captures of an HDR output
// ---------------------------------------------------------------------------

/// The light (cd/m²) of a PQ code value (SMPTE ST 2084 EOTF).
fn pq_nits(code: f64) -> f64 {
    let (m1, m2) = (2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0);
    let (c1, c2, c3) = (
        3424.0 / 4096.0,
        2413.0 / 4096.0 * 32.0,
        2392.0 / 4096.0 * 32.0,
    );
    let p = code.powf(1.0 / m2);
    10000.0 * ((p - c1).max(0.0) / (c2 - c3 * p)).powf(1.0 / m1)
}

/// The sRGB encoding of a linear value in 0..1 (IEC 61966-2-1).
fn srgb_encode(linear: f64) -> f64 {
    if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// The PQ code of the HDR layer: about 101.7 cd/m², half of HDR reference
/// white (203 cd/m²).
const PQ_HALF_WHITE: u8 = 130;

/// A capture of an HDR output is an sRGB SDR image (docs/PICTURE.md, the
/// capture encoding): on a monitor in the HDR preset (PQ, a 1000 cd/m²
/// panel), a frame drawn while a copy is wanted keeps the unmodified sRGB
/// copy (the mirror attachment) also without SDR modifications, and the
/// monitor's mirror framebuffer, which mirrors and captures copy, holds
///
/// - an SDR window exactly (its own code values), with and without SDR
///   modifications (`sdr_max_luminance`);
/// - a PQ layer surface with HDR reference white at sRGB white: its code 130
///   (101.7 cd/m²) is linear 101.7 / 203 = 0.501, sRGB-encoded 188.
///
/// A mirror of the output (an entry in `mirrors`) wants the copy here, as a
/// capture's pending frame does: both go through `needs_a_copy_fb`, the copy
/// and `save_buffer_for_mirror`. Upstream had no copy without SDR
/// modifications and converted the whole HDR frame back through the tone
/// mapping (SDR white about code 191), and its copy clipped HDR content at
/// the SDR range (the layer at 255).
fn capture_of_an_hdr_output_is_srgb_with_sdr_content_exact() {
    use hyperwm_compositor::helpers::cm::color_management::TransferFunction;
    use hyperwm_test_client::client::color_management_v1 as cm;
    let Some((env, monitor)) = Env::new(
        "capture-hdr",
        &[("render:cm_enabled", ConfigData::Bool(true))],
        MonitorRule {
            cm_type: CmType::Hdr,
            max_luminance: 1000,
            ..hdr_capable()
        },
    ) else {
        return;
    };
    assert_eq!(
        monitor
            .image_description
            .get()
            .pin()
            .value()
            .transfer_function,
        TransferFunction::St2084Pq,
        "the monitor is in the HDR preset"
    );
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    let (w, h) = (LAYER_BOX.2 as i32, LAYER_BOX.3 as i32);
    let hdr = layer(&env, &client, 3, w, h, [PQ_HALF_WHITE; 3]);
    let manager = cm::CcWpColorManagerV1::new(client.bind(&cm::WP_COLOR_MANAGER_V1_INTERFACE, 1));
    let cm_surface = cm::CcWpColorManagementSurfaceV1::new(
        manager
            .send_get_surface(&hdr._surface)
            .expect("get_surface"),
    );
    let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
        manager.send_create_parametric_creator().expect("creator"),
    );
    creator.send_set_tf_named(cm::WpColorManagerV1TransferFunction::ST2084_PQ);
    creator.send_set_primaries_named(cm::WpColorManagerV1Primaries::BT2020);
    let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
    client.roundtrip(env.display());
    cm_surface
        .send_set_image_description(&description, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
    hdr._surface.send_damage(0, 0, w, h);
    hdr._surface.send_commit();
    client.roundtrip(env.display());
    env.settle();

    monitor.mirrors.borrow_mut().push(MonitorWp::null());
    assert!(monitor.needs_a_copy_fb());
    assert!(
        monitor.needs_unmodified_copy(),
        "an HDR output keeps the copy for a capture without SDR modifications"
    );

    let layer_code = {
        let linear = (pq_nits(f64::from(PQ_HALF_WHITE) / 255.0) / 203.0).min(1.0);
        (srgb_encode(linear) * 255.0).round() as u8
    };
    assert_eq!(layer_code, 188);
    let (lx, ly) = centre(LAYER_BOX);
    let check = |what: &str| {
        let copy = framebuffer_image(&monitor.resources().pin().mirror_fb());
        for (x, y) in [(30, 30), (250, 150), (40, 170)] {
            copy.assert_rgb(x, y, WINDOW, &format!("{what}: the SDR window exactly"));
        }
        copy.assert_rgb(
            lx,
            ly,
            [layer_code; 3],
            &format!("{what}: the PQ layer with reference white at sRGB white"),
        );
        copy.assert_rgb(5, 5, BACKGROUND, &format!("{what}: the background"));
    };

    env.frame(&monitor);
    check("without SDR modifications");

    // SDR modifications brighten SDR content on the panel, not in the copy.
    monitor.sdr_max_luminance.set(203);
    monitor.sdr_brightness.set(1.2);
    env.frame(&monitor);
    check("with SDR modifications");

    monitor.mirrors.borrow_mut().clear();
    let _ = (&t, &cm_surface);
}

// ---------------------------------------------------------------------------
// The direct-scanout decisions of render_monitor_full
// ---------------------------------------------------------------------------

/// The environment of the scanout cases: a fullscreen window covering the
/// monitor, the solitary client.
fn scanout_env(
    tag: &str,
    extra: &[(&'static str, ConfigData)],
) -> Option<(Env, MonitorSp, Client, Toplevel)> {
    let (env, monitor) = Env::new(tag, extra, MonitorRule::default())?;
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    // the fullscreen window covers the monitor
    t.fullscreen(&env, &client, true);
    assert_eq!(
        t.window.geometric.real_size.pin().value(),
        v(MONITOR_SIZE.0 as f64, MONITOR_SIZE.1 as f64)
    );
    monitor.recheck_solitary();
    assert!(
        monitor.solitary_client.get() == t.window.downgrade(),
        "the solitary client (blocked: {:#x})",
        monitor.is_solitary_blocked(true)
    );
    assert!(monitor.can_attempt_direct_scanout_fast());
    Some((env, monitor, client, t))
}

/// A solitary fullscreen window is a scanout candidate; render:direct_scanout
/// 0 (the default) blocks the scanout, so the frame is composited after the
/// fullscreen settings ran. Without a candidate nothing is attempted.
fn direct_scanout_blocked_by_the_user() {
    let Some((env, monitor, client, t)) = scanout_env("ds-user", &[]) else {
        return;
    };
    assert_eq!(monitor.is_ds_blocked(false), Monitor::DS_BLOCK_USER);
    let image = env.frame(&monitor);
    for (x, y) in [(0, 0), (319, 199), (160, 100)] {
        image.assert_rgb(x, y, WINDOW, "the composited fullscreen window");
    }
    assert!(monitor.last_scanout.get().expired());
    assert!(
        monitor.previous_fs_window.get() == t.window.downgrade(),
        "the fullscreen settings ran"
    );

    // No candidate: no scanout to attempt.
    t.fullscreen(&env, &client, false);
    monitor.recheck_solitary();
    assert!(monitor.solitary_client.get().expired());
    assert!(!monitor.can_attempt_direct_scanout_fast());
    assert_eq!(monitor.is_ds_blocked(false), Monitor::DS_BLOCK_CANDIDATE);
}

/// render:direct_scanout 1 with a surface that has a texture but no client
/// buffer: blocked, composited; a scanout that was active is left
/// (handle_d_sleave: the blur is redone, the frame composited).
fn direct_scanout_blocked_by_the_surface_and_left() {
    let Some((env, monitor, _client, t)) = scanout_env(
        "ds-surface",
        &[("render:direct_scanout", ConfigData::Int(1))],
    ) else {
        return;
    };
    assert_eq!(monitor.is_ds_blocked(false), Monitor::DS_BLOCK_SURFACE);
    let image = env.frame(&monitor);
    image.assert_rgb(
        160,
        100,
        WINDOW,
        "composited while the surface cannot be scanned out",
    );
    assert!(monitor.last_scanout.get().expired());

    monitor.direct_scanout_is_active.set(true);
    monitor.blur_fb_dirty.set(false);
    let image = env.frame(&monitor);
    assert!(!monitor.direct_scanout_is_active.get(), "handleDSleave ran");
    assert!(monitor.blur_fb_dirty.get());
    image.assert_rgb(160, 100, WINDOW, "composited after leaving the scanout");
    image.assert_rgb(0, 0, WINDOW, "composited after leaving the scanout");
    let _ = &t;
}

/// The linux-dmabuf global with the renderer's formats, as the protocol
/// manager creates it when the renderer offers dmabuf formats (the world's
/// protocol manager was built before the renderer existed).
fn install_linux_dmabuf() {
    use hyperwm_compositor::protocols::linux_dmabuf::{
        DmabufFormatTable, DmabufTranche, LinuxDmaBufV1Protocol, PROTO_LINUX_DMA,
    };
    PROTO_LINUX_DMA.set(hyperwm_utils::memory::make_unique_cyclic(|this| {
        LinuxDmaBufV1Protocol::new(
            this,
            &hyperwm_protocols::linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
            5,
            "LinuxDMABUF",
        )
    }));
    let formats = G_RENDERER.pin().get_drm_formats();
    assert!(!formats.is_empty(), "the renderer imports dmabufs");
    let proto = PROTO_LINUX_DMA.pin();
    // any device number: nothing opens it
    proto.main_device.set(0xE280);
    proto.format_table.set(make_unique(DmabufFormatTable::new(
        DmabufTranche {
            device: 0xE280,
            formats,
            ..DmabufTranche::default()
        },
        Vec::new(),
    )));
}

/// A scanout that goes through: the solitary fullscreen window's surface
/// holds a client dmabuf of the monitor's pixel size, format and transform,
/// so render_monitor_full commits that buffer itself (attempt_direct_scanout)
/// instead of compositing a frame.
fn direct_scanout_of_a_client_dmabuf() {
    use hyperwm_test_client::client::linux_dmabuf_v1::{
        CcZwpLinuxBufferParamsV1, CcZwpLinuxDmabufV1, ZWP_LINUX_DMABUF_V1_INTERFACE,
        ZwpLinuxBufferParamsV1Flags,
    };
    use hyperwm_test_client::client::wayland::CcWlBuffer;
    use std::os::fd::AsFd;
    let Some((env, monitor, client, t)) = scanout_env(
        "ds-dmabuf",
        &[("render:direct_scanout", ConfigData::Int(1))],
    ) else {
        return;
    };
    install_linux_dmabuf();
    let (w, h) = MONITOR_SIZE;
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::SAMPLED;
    let image = hyperwm_vulkan::image::Image::new_exportable(
        &env.ctx,
        w,
        h,
        DRM_FORMAT_XRGB8888,
        &[DRM_FORMAT_MOD_LINEAR],
        usage,
    )
    .expect("an exportable image");
    let dmabuf = image.export_dmabuf().expect("a dmabuf");
    client.roundtrip(env.display());
    let manager = CcZwpLinuxDmabufV1::new(client.bind(&ZWP_LINUX_DMABUF_V1_INTERFACE, 5));
    let params =
        CcZwpLinuxBufferParamsV1::new(manager.send_create_params().expect("create_params"));
    for (i, plane) in dmabuf.planes.iter().enumerate() {
        params.send_add(
            plane.fd.as_fd(),
            i as u32,
            plane.offset,
            plane.stride,
            (dmabuf.modifier >> 32) as u32,
            dmabuf.modifier as u32,
        );
    }
    let proxy = params
        .send_create_immed(
            w as i32,
            h as i32,
            dmabuf.fourcc,
            ZwpLinuxBufferParamsV1Flags(0),
        )
        .expect("create_immed");
    let buffer = CcWlBuffer::new(proxy.clone());
    client.roundtrip(env.display());

    // The client's buffer replaces the test picture.
    t.picture.armed.set(false);
    t.surface.send_attach(Some(&buffer), 0, 0);
    t.surface.send_damage(0, 0, w as i32, h as i32);
    t.surface.send_commit();
    client.roundtrip(env.display());
    env.settle();
    let server_surface = t.window.wl_surface().resource();
    let (texture, server_buffer) = server_surface
        .current
        .with(|c| (c.texture.clone(), c.buffer.buffer.clone()));
    assert!(
        server_buffer.valid(),
        "the surface holds the client's buffer"
    );
    assert!(
        texture.valid() && texture.is_dma(),
        "imported as a dmabuf texture"
    );
    monitor.recheck_solitary();
    assert!(monitor.solitary_client.get() == t.window.downgrade());
    assert_eq!(monitor.is_ds_blocked(true), 0, "nothing blocks the scanout");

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
    G_RENDERER.pin().render_monitor_full(&monitor, true);
    let client_buffer: Sp<dyn IBuffer> = dynamic_pointer_cast::<dyn IBuffer, _>(&server_buffer);
    assert!(client_buffer.valid());
    assert!(
        *committed.borrow() == client_buffer,
        "the output scans the client's buffer out"
    );
    assert!(
        monitor.last_scanout.get() == t.window.downgrade(),
        "the scanout is recorded"
    );
    let _ = (&image, &params);
}

// ---------------------------------------------------------------------------
// HDR outputs (HyperWM deviations, docs/PICTURE.md)
// ---------------------------------------------------------------------------

/// HDR support goes away (a rule turns it off) while the output carries the
/// PQ infoframe: the next fullscreen settings restore the SDR metadata and
/// wide colour gamut goes off.
fn fullscreen_settings_restore_sdr_when_hdr_support_goes() {
    let Some((_env, monitor)) = Env::new("fs-hdr-lost", &[], hdr_capable()) else {
        return;
    };
    let r = G_RENDERER.pin();
    let state = monitor.output.get().output_base().state.clone();
    monitor.cm_type.set(CmType::Hdr);
    r.handle_fullscreen_settings(&monitor);
    assert!(monitor.in_hdr());
    assert_eq!(
        state.state().hdr_metadata.hdmi_metadata_type1.eotf,
        EOTF_ST2084
    );

    let rule = monitor.active_monitor_rule.get();
    monitor.apply_monitor_rule_soft(MonitorRule {
        supports_hdr: -1,
        cm_type: CmType::Hdr,
        ..rule
    });
    assert!(!monitor.supports_hdr());
    assert_eq!(monitor.cm_type.get(), CmType::Srgb);
    assert!(monitor.in_hdr(), "the PQ infoframe is still in the state");

    r.handle_fullscreen_settings(&monitor);
    assert_eq!(
        state.state().hdr_metadata.hdmi_metadata_type1.eotf,
        EOTF_SDR
    );
    assert!(!monitor.in_hdr());
    assert!(!state.state().wide_color_gamut);
}

/// A fullscreen client dmabuf on an HDR output: a PQ surface in the
/// output's BT.2020 primaries is not blocked by colour management, an HLG
/// surface (no HLG infoframe) and a PQ surface in P3 primaries (they need
/// the gamut conversion) are.
fn direct_scanout_of_hdr_surfaces_needing_colour_management() {
    use hyperwm_test_client::client::color_management_v1 as cm;
    use hyperwm_test_client::client::linux_dmabuf_v1::{
        CcZwpLinuxBufferParamsV1, CcZwpLinuxDmabufV1, ZWP_LINUX_DMABUF_V1_INTERFACE,
        ZwpLinuxBufferParamsV1Flags,
    };
    use hyperwm_test_client::client::wayland::CcWlBuffer;
    use std::os::fd::AsFd;
    let Some((env, monitor)) = Env::new(
        "ds-hdr",
        &[
            ("render:direct_scanout", ConfigData::Int(1)),
            ("render:cm_enabled", ConfigData::Bool(true)),
        ],
        hdr_capable(),
    ) else {
        return;
    };
    let client = env.world.desktop_client();
    let t = window(&env, &client);
    t.fullscreen(&env, &client, true);
    monitor.recheck_solitary();
    assert!(
        monitor.solitary_client.get() == t.window.downgrade(),
        "the solitary client (blocked: {:#x})",
        monitor.is_solitary_blocked(true)
    );
    // a 10-bit output: no wide colour notification covers the window
    monitor.enabled_10bit.set(true);
    monitor.cm_type.set(CmType::Hdr);
    G_RENDERER.pin().handle_fullscreen_settings(&monitor);
    assert!(monitor.in_hdr());

    install_linux_dmabuf();
    let (w, h) = MONITOR_SIZE;
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::SAMPLED;
    let image = hyperwm_vulkan::image::Image::new_exportable(
        &env.ctx,
        w,
        h,
        DRM_FORMAT_XRGB8888,
        &[DRM_FORMAT_MOD_LINEAR],
        usage,
    )
    .expect("an exportable image");
    let dmabuf = image.export_dmabuf().expect("a dmabuf");
    client.roundtrip(env.display());
    let manager = CcZwpLinuxDmabufV1::new(client.bind(&ZWP_LINUX_DMABUF_V1_INTERFACE, 5));
    let params =
        CcZwpLinuxBufferParamsV1::new(manager.send_create_params().expect("create_params"));
    for (i, plane) in dmabuf.planes.iter().enumerate() {
        params.send_add(
            plane.fd.as_fd(),
            i as u32,
            plane.offset,
            plane.stride,
            (dmabuf.modifier >> 32) as u32,
            dmabuf.modifier as u32,
        );
    }
    let proxy = params
        .send_create_immed(
            w as i32,
            h as i32,
            dmabuf.fourcc,
            ZwpLinuxBufferParamsV1Flags(0),
        )
        .expect("create_immed");
    let buffer = CcWlBuffer::new(proxy.clone());
    client.roundtrip(env.display());
    t.picture.armed.set(false);
    t.surface.send_attach(Some(&buffer), 0, 0);
    t.surface.send_damage(0, 0, w as i32, h as i32);
    t.surface.send_commit();
    client.roundtrip(env.display());
    env.settle();
    monitor.recheck_solitary();
    assert!(
        monitor.solitary_client.get() == t.window.downgrade(),
        "the solitary client with its buffer (blocked: {:#x})",
        monitor.is_solitary_blocked(true)
    );

    let cm_manager =
        cm::CcWpColorManagerV1::new(client.bind(&cm::WP_COLOR_MANAGER_V1_INTERFACE, 1));
    let cm_surface = cm::CcWpColorManagementSurfaceV1::new(
        cm_manager
            .send_get_surface(&t.surface)
            .expect("get_surface"),
    );
    let blocked_by_cm = |tf: cm::WpColorManagerV1TransferFunction,
                         primaries: cm::WpColorManagerV1Primaries|
     -> bool {
        let creator = cm::CcWpImageDescriptionCreatorParamsV1::new(
            cm_manager
                .send_create_parametric_creator()
                .expect("creator"),
        );
        creator.send_set_tf_named(tf);
        creator.send_set_primaries_named(primaries);
        let description = cm::CcWpImageDescriptionV1::new(creator.send_create().expect("create"));
        client.roundtrip(env.display());
        cm_surface
            .send_set_image_description(&description, cm::WpColorManagerV1RenderIntent::PERCEPTUAL);
        t.surface.send_commit();
        client.roundtrip(env.display());
        env.settle();
        monitor.is_ds_blocked(true) & Monitor::DS_BLOCK_CM != 0
    };

    assert!(
        !blocked_by_cm(
            cm::WpColorManagerV1TransferFunction::ST2084_PQ,
            cm::WpColorManagerV1Primaries::BT2020,
        ),
        "PQ in the output's primaries is scanned out as it is"
    );
    assert!(
        blocked_by_cm(
            cm::WpColorManagerV1TransferFunction::HLG,
            cm::WpColorManagerV1Primaries::BT2020,
        ),
        "HLG has no infoframe"
    );
    assert!(
        blocked_by_cm(
            cm::WpColorManagerV1TransferFunction::ST2084_PQ,
            cm::WpColorManagerV1Primaries::DCI_P3,
        ),
        "PQ in other primaries needs the gamut conversion"
    );
    let _ = (&image, &params);
}

/// The converted colours of solid fills follow the monitor's SDR range: a
/// changed maximum converts white again instead of reusing the cached
/// conversion.
fn converted_colors_follow_the_monitor_sdr_range() {
    use hyperwm_compositor::helpers::color::ColorRgba;
    use hyperwm_compositor::helpers::transfer_function::Tf;
    let Some((_env, monitor)) = Env::new(
        "converted-colors",
        &[("render:cm_enabled", ConfigData::Bool(true))],
        hdr_capable(),
    ) else {
        return;
    };
    monitor.apply_cm_type(CmType::Hdr, Tf::Default);
    let r = G_RENDERER.pin();
    let ctx = r.context();
    assert!(!ctx.data.borrow().current_fb.valid(), "outside a frame");
    ctx.data.borrow_mut().monitor = monitor.downgrade();

    let white = ColorRgba::new(1.0, 1.0, 1.0, 1.0);
    monitor.sdr_max_luminance.set(80);
    let at_80 = r.get_converted_color(ctx, &white);
    monitor.sdr_max_luminance.set(203);
    let at_203 = r.get_converted_color(ctx, &white);
    monitor.sdr_max_luminance.set(80);
    let again_80 = r.get_converted_color(ctx, &white);
    ctx.data.borrow_mut().monitor = Wp::null();

    assert!(
        at_203.r > at_80.r,
        "SDR white at 203 nits ({}) is brighter than at 80 ({})",
        at_203.r,
        at_80.r
    );
    assert_eq!(again_80.r, at_80.r);
}

// ---------------------------------------------------------------------------

/// A case wrapped to run on a thread of its own.
type Case = Box<dyn Fn()>;

/// Runs `case` on a thread of its own (the compositor's globals are
/// thread-local).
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
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // SAFETY: no other thread exists yet.
        unsafe {
            use_lavapipe();
        }
    });
    let cases: Vec<(&str, fn())> = vec![
        (
            "render_monitor_draws_the_window_the_popup_and_the_layer",
            render_monitor_draws_the_window_the_popup_and_the_layer,
        ),
        (
            "render_monitor_skips_while_a_frame_is_open",
            render_monitor_skips_while_a_frame_is_open,
        ),
        ("snapshot_of_the_window", snapshot_of_the_window),
        ("snapshot_of_the_layer", snapshot_of_the_layer),
        ("snapshot_of_the_popup", snapshot_of_the_popup),
        (
            "render_fadeouts_in_the_monitor_frame",
            render_fadeouts_in_the_monitor_frame,
        ),
        (
            "shell_layers_sit_among_the_layer_surfaces",
            shell_layers_sit_among_the_layer_surfaces,
        ),
        (
            "render_lockscreen_with_a_clients_lock",
            render_lockscreen_with_a_clients_lock,
        ),
        (
            "software_cursor_in_the_monitor_frame",
            software_cursor_in_the_monitor_frame,
        ),
        ("hardware_cursor_buffer", hardware_cursor_buffer),
        (
            "fullscreen_settings_content_type_and_hdr",
            fullscreen_settings_content_type_and_hdr,
        ),
        (
            "fullscreen_settings_hdr_surface",
            fullscreen_settings_hdr_surface,
        ),
        ("fullscreen_settings_ctm", fullscreen_settings_ctm),
        (
            "fullscreen_settings_restore_sdr_when_hdr_support_goes",
            fullscreen_settings_restore_sdr_when_hdr_support_goes,
        ),
        (
            "converted_colors_follow_the_monitor_sdr_range",
            converted_colors_follow_the_monitor_sdr_range,
        ),
        (
            "capture_of_an_hdr_output_is_srgb_with_sdr_content_exact",
            capture_of_an_hdr_output_is_srgb_with_sdr_content_exact,
        ),
        (
            "direct_scanout_blocked_by_the_user",
            direct_scanout_blocked_by_the_user,
        ),
        (
            "direct_scanout_blocked_by_the_surface_and_left",
            direct_scanout_blocked_by_the_surface_and_left,
        ),
        (
            "direct_scanout_of_a_client_dmabuf",
            direct_scanout_of_a_client_dmabuf,
        ),
        (
            "direct_scanout_of_hdr_surfaces_needing_colour_management",
            direct_scanout_of_hdr_surfaces_needing_colour_management,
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
}
