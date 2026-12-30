// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section 7.
//
// The test support of the capture unit: the fakes (an output that is
// never committed, a buffer whose read-backs are recorded, a framebuffer that
// records them, an element renderer that records clears and textures, a
// renderbuffer that counts unbinds) and a renderer backend that runs the real
// render lifecycle and element dispatch without a GPU, plus the fixture of the
// session, frame and source tests. Every resource is private: an in-process
// display, clients over socketpairs, no socket on the file system, no
// renderer device, the user's session untouched.
//
// Checks inside the fakes are assertions: a failing check panics.
// The session test renderer is the renderer's backend (`IRendererImpl`) under a real `Renderer`.
// The test monitor is added to the real monitor tracker (`MonitorStateTracker::add`), with the pointer manager the addition reaches present.

#![allow(dead_code, clippy::too_many_arguments)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use hyperwm_backend::backend::DrmFormat;
use hyperwm_backend::backend::backend::IBackendImplementation;
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, DmabufAttrs, IBuffer, ShmAttrs,
};
use hyperwm_backend::output::output::{IOutput, OutputBase};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::{
    LayerSurfaceSp, MonitorSp, WindowSp, WorkspaceSp,
};
use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::helpers::cm::color_management::default_srgb_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionManager, G_DYNAMIC_PERMISSION_MANAGER,
};
use hyperwm_compositor::managers::screenshare::screenshare_manager::{
    G_SCREENSHARE_MANAGER, ScreenshareManager, mgr,
};
use hyperwm_compositor::managers::screenshare::workspace_capture_source::WorkspaceCaptureSource;
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::protocols::types::buffer::{
    CompositorBufferBase, CompositorBufferReference, ICompositorBuffer,
    compositor_buffer_lock_base, compositor_buffer_locked_base,
    compositor_buffer_send_release_base, compositor_buffer_unlock_base,
};
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::render::blur::provider::BlurContext;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::element_renderer::IElementRenderer;
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::pass::border_pass_element::BorderPassElement;
use hyperwm_compositor::render::pass::clear_pass_element::ClearPassElement;
use hyperwm_compositor::render::pass::framebuffer_element::FramebufferElement;
use hyperwm_compositor::render::pass::inner_glow_pass_element::InnerGlowPassElement;
use hyperwm_compositor::render::pass::pre_blur_element::PreBlurElement;
use hyperwm_compositor::render::pass::rect_pass_element::RectPassElement;
use hyperwm_compositor::render::pass::shadow_pass_element::ShadowPassElement;
use hyperwm_compositor::render::pass::tex_pass_element::TexPassElement;
use hyperwm_compositor::render::pass::texture_matte_element::TextureMatteElement;
use hyperwm_compositor::render::renderbuffer::{IRenderbuffer, RenderbufferBase};
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer, RendererType};
use hyperwm_compositor::render::sync_fd_manager::ISyncFdManager;
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_compositor::render::types::{RenderMode, RenderProjectionType, RenderResult};
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Display};

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

/// Serves every option with its default and `overrides` on top (the
/// window unit's `serve_options`); keep the slots alive for the test.
pub fn options(
    overrides: &[(&'static str, ConfigData)],
) -> HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef> {
    use hyperwm_compositor::config::config_value::{ConfigSlot, flush_caches, set_populate_hook};
    use hyperwm_compositor::config::typed_values::from_generic_value;
    use hyperwm_compositor::config::values::hyperwm_values::all_config_values;

    let mut slots = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    for (name, data) in overrides {
        slots.insert(name.to_string(), ConfigSlot::shared(data.clone(), false));
    }
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

// ---------------------------------------------------------------------------
// Fakes
// ---------------------------------------------------------------------------

/// `SessionTestOutput` / `CaptureTestOutput`: an output that is never
/// committed.
pub struct TestOutput {
    pub base: OutputBase,
}

impl Object for TestOutput {}
hyperwm_utils::impl_castable!(TestOutput: dyn IOutput);

impl IOutput for TestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        panic!("Unexpected output commit");
    }
    fn test(&self) -> bool {
        panic!("Unexpected output test");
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

/// `make_monitor(size)`: a monitor on a test output whose logical, pixel and
/// transformed sizes are `size`.
pub fn make_monitor(name: &str, size: Vector2D) -> MonitorSp {
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
    });
    output.base.name.set(name.to_string());
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.name.set(name.to_string());
    monitor.size.set(size);
    monitor.pixel_size.set(size);
    monitor.transformed_size.set(size);
    monitor
}

/// `SessionTestBuffer`: shm or dmabuf metadata only; read-backs are
/// recorded.
pub struct SessionTestBuffer {
    pub buffer_base: BufferBase,
    pub compositor_base: CompositorBufferBase,
    pub format: Cell<u32>,
    pub dma: Cell<bool>,
    pub readbacks: RefCell<Vec<CBox>>,
}

impl Object for SessionTestBuffer {}
hyperwm_utils::impl_castable!(SessionTestBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl IBuffer for SessionTestBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        if self.dma.get() {
            BufferType::Dmabuf
        } else {
            BufferType::Shm
        }
    }
    fn update(&self, _: &Region) {
        panic!("Unexpected buffer upload");
    }
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
    fn shm(&self) -> ShmAttrs {
        if self.dma.get() {
            return ShmAttrs::default();
        }
        let size = self.buffer_base.size.get();
        ShmAttrs {
            success: true,
            fd: -1,
            format: self.format.get(),
            size,
            stride: size.x as i32 * 4,
            offset: 0,
        }
    }
    fn dmabuf(&self) -> DmabufAttrs {
        // Metadata only: the fake renderbuffer never imports an FD.
        DmabufAttrs {
            success: self.dma.get(),
            size: self.buffer_base.size.get(),
            format: self.format.get(),
            ..DmabufAttrs::default()
        }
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

impl ICompositorBuffer for SessionTestBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// `SessionTestTexture`.
pub struct SessionTestTexture {
    pub base: TextureBase,
}

impl Object for SessionTestTexture {}
hyperwm_utils::impl_castable!(SessionTestTexture: dyn ITexture);

impl ITexture for SessionTestTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }
    fn ok(&self) -> bool {
        true
    }
    fn update(&self, _: u32, _: *mut u8, _: u32, _: &Region) {
        panic!("Unexpected texture upload");
    }
}

/// A texture of `size` with the sRGB description (`SessionTestTexture`).
pub fn session_texture(size: Vector2D) -> Sp<dyn ITexture> {
    let texture = make_shared(SessionTestTexture {
        base: TextureBase::default(),
    });
    texture.base.size.set(size);
    texture
        .base
        .image_description
        .set(default_srgb_image_description());
    upcast!(texture, dyn ITexture)
}

/// `SessionTestFramebuffer`: read-backs are recorded in the buffer rather
/// than allocating GPU storage or mapping SHM; `snapshot` makes it
/// `SessionTestSnapshotFramebuffer` (an allocation makes a texture).
pub struct SessionTestFramebuffer {
    pub base: FramebufferBase,
    pub snapshot: bool,
    /// The lenient renderer's read-back record (any buffer type); `None`
    /// records into the `SessionTestBuffer`.
    pub readbacks: Option<Rc<RefCell<Vec<CBox>>>>,
}

impl Object for SessionTestFramebuffer {}
hyperwm_utils::impl_castable!(SessionTestFramebuffer: dyn IFramebuffer);

impl IFramebuffer for SessionTestFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }
    fn release(&self) {
        self.base.fb_allocated.set(false);
    }
    fn read_pixels(
        &self,
        buffer: CompositorBufferReference,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> bool {
        let size = self.base.size.get();
        if let Some(readbacks) = &self.readbacks {
            assert!((x + width) as f64 <= size.x);
            assert!((y + height) as f64 <= size.y);
            assert_eq!(buffer.buffer.buffer_base().size.get(), size);
            readbacks
                .borrow_mut()
                .push(CBox::new(x as f64, y as f64, width as f64, height as f64));
            return true;
        }
        assert_eq!(buffer.buffer.buffer_base().size.get(), size);
        assert_eq!(buffer.buffer.shm().format, self.base.drm_format.get());
        assert!((x + width) as f64 <= size.x);
        assert!((y + height) as f64 <= size.y);
        let test =
            hyperwm_utils::memory::dynamic_pointer_cast::<SessionTestBuffer, _>(&buffer.buffer);
        test.readbacks.borrow_mut().push(CBox::new(
            x as f64,
            y as f64,
            width as f64,
            height as f64,
        ));
        true
    }
    fn bind(&self) {}
    fn add_stencil(&self, _: Sp<dyn ITexture>) {}
    fn internal_alloc(&self, width: i32, height: i32, format: DrmFormatCode) -> bool {
        if self.snapshot {
            let texture = session_texture(Vector2D::new(width as f64, height as f64));
            texture.texture_base().drm_format.set(format);
            self.base.tex.set(texture);
        }
        true
    }
}

/// Creates a `SessionTestFramebuffer`.
pub fn session_framebuffer() -> Sp<dyn IFramebuffer> {
    upcast!(
        make_shared(SessionTestFramebuffer {
            base: FramebufferBase::default(),
            snapshot: false,
            readbacks: None,
        }),
        dyn IFramebuffer
    )
}

/// Creates a `SessionTestSnapshotFramebuffer`.
pub fn snapshot_framebuffer() -> Sp<dyn IFramebuffer> {
    upcast!(
        make_shared(SessionTestFramebuffer {
            base: FramebufferBase::default(),
            snapshot: true,
            readbacks: None,
        }),
        dyn IFramebuffer
    )
}

/// One recorded clear.
#[derive(Clone)]
pub struct Clear {
    pub color: ColorRgba,
    pub damage: Region,
    pub framebuffer_size: Vector2D,
    pub export_size: Vector2D,
}

/// One recorded texture draw.
#[derive(Clone)]
pub struct Texture {
    pub texture: Wp<dyn ITexture>,
    pub surface: Wp<hyperwm_compositor::protocols::core::compositor::WlSurfaceResource>,
    pub box_: CBox,
}

/// `SessionTestElements`: records clears and textures; every other element
/// is unexpected.
#[derive(Default)]
pub struct SessionTestElements {
    pub clears: RefCell<Vec<Clear>>,
    pub textures: RefCell<Vec<Texture>>,
    /// The lenient renderer's rectangles (box, colour, rounding).
    pub rects: RefCell<Vec<(CBox, ColorRgba, i32)>>,
    /// Lenient: no capture-context checks, rectangles recorded.
    pub lenient: Cell<bool>,
}

impl Object for SessionTestElements {}
hyperwm_utils::impl_castable!(SessionTestElements: dyn IElementRenderer);

impl IElementRenderer for SessionTestElements {
    fn draw_border(&self, _: &RenderContext, _: Wp<BorderPassElement>, _: &Region) {
        panic!("Unexpected border draw");
    }
    fn draw_clear(&self, ctx: &RenderContext, element: Wp<ClearPassElement>, damage: &Region) {
        if !self.lenient.get() {
            assert!(ctx.rendering_capture.get());
            assert!(ctx.block_surface_feedback.get());
        }
        let data = ctx.data.borrow();
        self.clears.borrow_mut().push(Clear {
            color: element.pin().data.color,
            damage: damage.copy(),
            framebuffer_size: data.current_fb.framebuffer_base().size.get(),
            export_size: data.out_fb.framebuffer_base().size.get(),
        });
    }
    fn draw_framebuffer(&self, _: &RenderContext, _: Wp<FramebufferElement>, _: &Region) {
        panic!("Unexpected framebuffer draw");
    }
    fn draw_pre_blur(&self, _: &RenderContext, _: Wp<PreBlurElement>, _: &Region) {
        panic!("Unexpected blur draw");
    }
    fn draw_rect(&self, _: &RenderContext, element: Wp<RectPassElement>, _: &Region) {
        assert!(self.lenient.get(), "Unexpected rectangle draw");
        let element = element.pin();
        let data = element.data.borrow();
        self.rects
            .borrow_mut()
            .push((data.box_, data.color, data.round));
    }
    fn draw_shadow(&self, _: &RenderContext, _: Wp<ShadowPassElement>, _: &Region) {
        panic!("Unexpected shadow draw");
    }
    fn draw_inner_glow(&self, _: &RenderContext, _: Wp<InnerGlowPassElement>, _: &Region) {
        panic!("Unexpected glow draw");
    }
    fn draw_tex(&self, ctx: &RenderContext, element: Wp<TexPassElement>, _: &Region) {
        if !self.lenient.get() {
            assert!(ctx.rendering_capture.get());
            assert!(ctx.block_surface_feedback.get());
            assert!(ctx.data.borrow().block_screen_shader);
        }
        let element = element.pin();
        let data = element.data.borrow();
        self.textures.borrow_mut().push(Texture {
            texture: data.tex.downgrade(),
            surface: data.surface.downgrade(),
            box_: data.box_,
        });
    }
    fn draw_texture_matte(&self, _: &RenderContext, _: Wp<TextureMatteElement>, _: &Region) {
        panic!("Unexpected texture matte draw");
    }
}

/// `SessionTestRenderbuffer`.
pub struct SessionTestRenderbuffer {
    pub base: RenderbufferBase,
    pub unbinds: Rc<Cell<i32>>,
    pub lenient: bool,
}

impl Object for SessionTestRenderbuffer {}
hyperwm_utils::impl_castable!(SessionTestRenderbuffer: dyn IRenderbuffer);

impl IRenderbuffer for SessionTestRenderbuffer {
    fn renderbuffer_base(&self) -> &RenderbufferBase {
        &self.base
    }
    fn bind(&self) {}
    fn unbind(&self) {
        let renderer = G_RENDERER.pin();
        if !self.lenient {
            assert!(renderer.context().rendering_capture.get());
            assert!(renderer.context().block_surface_feedback.get());
        }
        self.unbinds.set(self.unbinds.get() + 1);
    }
}

/// The counters of `SessionTestRenderer`.
#[derive(Default)]
pub struct RendererStats {
    pub begins: Cell<i32>,
    pub ends: Cell<i32>,
    pub dma_begins: Cell<i32>,
    pub unbinds: Rc<Cell<i32>>,
    pub pass_starts: Cell<i32>,
    pub blurs: Cell<i32>,
    pub resources: RefCell<Vec<Wp<hyperwm_compositor::render::scene_resources::SceneResources>>>,
    /// The lenient renderer's read-backs.
    pub readbacks: Rc<RefCell<Vec<CBox>>>,
    /// The lenient renderer's dmabuf renders (`init_render_buffer` calls).
    pub dma_targets: RefCell<Vec<Vector2D>>,
}

/// `SessionTestRenderer`: exercises the real render lifecycle and element
/// dispatch without a GPU backend.
pub struct SessionTestRenderer {
    pub elements: Up<SessionTestElements>,
    pub stats: Rc<RendererStats>,
    /// Lenient (HyperWM's protocol tests): monitor, region and window
    /// captures run too, without the workspace capture checks.
    pub lenient: bool,
}

impl Object for SessionTestRenderer {}
hyperwm_utils::impl_castable!(SessionTestRenderer: dyn IRendererImpl);

impl SessionTestRenderer {
    fn expect_capture(ctx: &RenderContext) {
        assert!(ctx.active());
        assert!(ctx.rendering_capture.get());
        assert!(ctx.block_surface_feedback.get());
        assert!(!ctx.rendering_snapshot.get());
        assert!(ctx.read_only_effects());
        assert!(!ctx.swapchain_acquired.get());
    }

    fn expect_capture_target(ctx: &RenderContext) {
        let out_fb = ctx.data.borrow().out_fb.clone();
        assert!(out_fb.valid());
        assert!(out_fb.image_description() == default_srgb_image_description());
        assert_eq!(
            out_fb.framebuffer_base().drm_format.get(),
            DRM_FORMAT_ARGB8888
        );
    }

    fn prepare_target(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        fb: Sp<dyn IFramebuffer>,
        simple: bool,
    ) {
        if self.lenient {
            self.stats.begins.set(self.stats.begins.get() + 1);
            let size = if simple {
                fb.framebuffer_base().size.get()
            } else {
                monitor.transformed_size.get()
            };
            let main = session_framebuffer();
            main.alloc(size.x as i32, size.y as i32, DRM_FORMAT_ARGB8888);
            {
                let mut data = ctx.data.borrow_mut(); // leaf
                data.current_fb = main.clone();
                data.main_fb = main;
                data.out_fb = fb;
                if !simple {
                    data.fb_size = size;
                }
            }
            r.set_damage(ctx, damage, None);
            return;
        }
        assert!(ctx.active());
        assert!(!simple);
        assert_eq!(
            ctx.data.borrow().projection_type,
            RenderProjectionType::Monitor
        );
        let resources = ctx.scene_resources();
        assert!(resources.valid());
        assert!(resources.isolated());
        assert!(resources != monitor.resources().pin().scene_resources());
        let description = resources
            .buffer_description()
            .clone()
            .expect("a buffer description");
        assert_eq!(description.format, DRM_FORMAT_ARGB8888);
        assert!(description.image_description == default_srgb_image_description());
        let blur = resources.blur_framebuffer();
        assert!(blur.valid());
        assert_eq!(
            blur.framebuffer_base().drm_format.get(),
            DRM_FORMAT_ARGB8888
        );
        assert!(blur.image_description() == default_srgb_image_description());
        self.stats
            .resources
            .borrow_mut()
            .push(resources.downgrade());
        self.stats.begins.set(self.stats.begins.get() + 1);
        // Keep output and working FB distinct so setting only currentFB's
        // description cannot accidentally satisfy the DMA output assertion.
        let main = session_framebuffer();
        let size = monitor.transformed_size.get();
        main.alloc(size.x as i32, size.y as i32, DRM_FORMAT_ARGB8888);
        main.set_image_description(description.image_description.clone());
        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.current_fb = main.clone();
            data.main_fb = main;
            data.out_fb = fb;
            data.fb_size = size;
        }
        r.set_damage(ctx, damage, None);
    }
}

impl IRendererImpl for SessionTestRenderer {
    fn type_(&self) -> RendererType {
        RendererType::Gl
    }

    fn end_render(&self, r: &Renderer, callback: Option<Box<dyn FnOnce()>>) -> RenderResult {
        let ctx = r.context();
        assert!(ctx.active());
        if !self.lenient {
            assert!(ctx.data.borrow().block_screen_shader);
            Self::expect_capture(ctx);
            Self::expect_capture_target(ctx);
        }
        self.stats.ends.set(self.stats.ends.get() + 1);
        // Match the backend's deferred dispatch, including surface feedback guards.
        let damage = ctx.data.borrow().damage.copy();
        Renderer::current_pass(ctx).pin().render(ctx, &damage);
        if !self.lenient {
            Self::expect_capture(ctx);
        }
        r.finish_render();
        if let Some(callback) = callback {
            callback();
        }
        RenderResult::default()
    }

    fn start_render_pass(&self, _: &Renderer, ctx: &RenderContext) {
        if !self.lenient {
            Self::expect_capture(ctx);
        }
        self.stats.pass_starts.set(self.stats.pass_starts.get() + 1);
    }

    fn render_text(
        &self,
        _: &Renderer,
        _: &str,
        _: ColorRgba,
        _: i32,
        _: bool,
        _: &str,
        _: i32,
        _: i32,
    ) -> Sp<dyn ITexture> {
        if self.lenient {
            // a placeholder of the text's place (the denied-share texture)
            return session_texture(Vector2D::new(300.0, 30.0));
        }
        Sp::null() // init_assets must not load fonts in this fixture.
    }

    fn create_sync_fd_manager(&self, _: &Renderer) -> Up<dyn ISyncFdManager> {
        Up::null()
    }

    fn element_renderer(&self, _: &Renderer) -> Wp<dyn IElementRenderer> {
        upcast!(self.elements.downgrade(), dyn IElementRenderer)
    }

    fn create_stencil_texture(&self, _: &Renderer, _: i32, _: i32) -> Sp<dyn ITexture> {
        Sp::null()
    }

    fn create_texture_empty(&self, _: &Renderer, _: bool) -> Sp<dyn ITexture> {
        Sp::null()
    }

    fn create_texture_pixels(
        &self,
        _: &Renderer,
        _: u32,
        _: *mut u8,
        _: u32,
        _: &Vector2D,
        _: bool,
        _: bool,
    ) -> Sp<dyn ITexture> {
        Sp::null()
    }

    fn create_texture_dmabuf(&self, _: &Renderer, _: &DmabufAttrs, _: bool) -> Sp<dyn ITexture> {
        Sp::null()
    }

    fn create_texture_argb(&self, _: &Renderer, _: i32, _: i32, _: &[u8]) -> Sp<dyn ITexture> {
        Sp::null()
    }

    fn create_texture_lut3d(&self, _: &Renderer, _: &[f32], _: usize) -> Sp<dyn ITexture> {
        Sp::null()
    }

    fn explicit_sync_supported(&self, _: &Renderer) -> bool {
        false
    }

    fn fp16_supported(&self, _: &Renderer) -> bool {
        false
    }

    fn get_drm_formats(&self, _: &Renderer) -> Vec<DrmFormat> {
        Vec::new()
    }

    fn get_drm_format_modifiers(&self, _: &Renderer, _: u32) -> Vec<u64> {
        Vec::new()
    }

    fn create_fb(&self, _: &Renderer, _: &str) -> Sp<dyn IFramebuffer> {
        if self.lenient {
            return upcast!(
                make_shared(SessionTestFramebuffer {
                    base: FramebufferBase::default(),
                    snapshot: true,
                    readbacks: Some(self.stats.readbacks.clone()),
                }),
                dyn IFramebuffer
            );
        }
        session_framebuffer()
    }

    fn disable_scissor(&self, _: &Renderer) {}

    fn blend(&self, _: &Renderer, _: bool) {}

    fn draw_shadow(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: f32,
        _: &WindowRenderPresentation,
    ) {
    }

    fn draw_shadow_lerp(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: &GradientValueData,
        _: f32,
        _: f32,
        _: &WindowRenderPresentation,
    ) {
    }

    fn draw_glow(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: f32,
    ) {
    }

    fn draw_glow_lerp(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: &CBox,
        _: i32,
        _: f32,
        _: i32,
        _: &GradientValueData,
        _: &GradientValueData,
        _: f32,
        _: f32,
    ) {
    }

    fn set_viewport(&self, _: &Renderer, _: i32, _: i32, _: i32, _: i32) {}

    fn blur_framebuffer(
        &self,
        _: &Renderer,
        _: &RenderContext,
        _: Sp<dyn IFramebuffer>,
        _: f32,
        _: &Region,
        _: &BlurContext,
    ) -> Sp<dyn IFramebuffer> {
        self.stats.blurs.set(self.stats.blurs.get() + 1);
        Sp::null()
    }

    fn refresh_blur_provider(&self, _: &Renderer) {}

    fn expand_blur_damage(&self, _: &Renderer, _: &mut Region, _: f32) {}

    fn blur_provider_is_animated(&self, _: &Renderer, _: &RenderContext) -> bool {
        false
    }

    fn blur_provider_requires_live_blur(&self, _: &Renderer) -> bool {
        false
    }

    fn reload_shaders(&self, _: &Renderer, _: &str) -> bool {
        false
    }

    fn render_off_to_main(&self, _: &Renderer, _: &RenderContext, _: Sp<dyn IFramebuffer>) {}

    fn get_or_create_renderbuffer_internal(
        &self,
        _: &Renderer,
        _: Sp<dyn IBuffer>,
        _: u32,
    ) -> Sp<dyn IRenderbuffer> {
        Sp::null()
    }

    fn init_render_buffer(
        &self,
        _: &Renderer,
        ctx: &RenderContext,
        buffer: Sp<dyn IBuffer>,
        format: u32,
    ) -> bool {
        assert!(buffer.dmabuf().success);
        let size = buffer.buffer_base().size.get();
        self.stats.dma_targets.borrow_mut().push(size);
        let dma_format = buffer.dmabuf().format;
        let framebuffer = session_framebuffer();
        framebuffer.alloc(size.x as i32, size.y as i32, dma_format);
        let renderbuffer = make_shared(SessionTestRenderbuffer {
            base: RenderbufferBase::new(buffer, format),
            unbinds: self.stats.unbinds.clone(),
            lenient: self.lenient,
        });
        renderbuffer.base.framebuffer.set(framebuffer);
        renderbuffer.base.good.set(true);
        ctx.current_renderbuffer
            .set(upcast!(renderbuffer, dyn IRenderbuffer));
        true
    }

    fn begin_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        simple: bool,
    ) -> bool {
        assert_eq!(ctx.mode.get(), RenderMode::ToBuffer);
        self.stats.dma_begins.set(self.stats.dma_begins.get() + 1);
        let fb = ctx.current_renderbuffer.get().get_fb();
        self.prepare_target(r, ctx, monitor, damage, fb, simple);
        true
    }

    fn begin_full_fake_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        fb: Sp<dyn IFramebuffer>,
        simple: bool,
    ) -> bool {
        // The fixture renders captures only; the snapshot a layer or window
        // takes when it goes (a simple full-fake render) is refused, so its
        // fadeout has no picture.
        if !self.lenient && simple && !ctx.rendering_capture.get() && !ctx.read_only_effects() {
            return false;
        }
        assert_eq!(ctx.mode.get(), RenderMode::FullFake);
        self.prepare_target(r, ctx, monitor, damage, fb, simple);
        true
    }
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

/// `WorkspaceCaptureSessionTest`: the compositor's configuration-only
/// globals, the session test renderer, a fresh screen sharing manager, a
/// 90-degree scale-2 monitor (transformed 1080x1920) and workspace 73 on it.
pub struct SessionEnv {
    pub slots: HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef>,
    pub display: Display,
    pub stats: Rc<RendererStats>,
    pub monitor: MonitorSp,
    pub workspace: WorkspaceSp,
}

impl SessionEnv {
    /// `SetUp()`.
    pub fn new(overrides: &[(&'static str, ConfigData)]) -> SessionEnv {
        Self::with_mode(overrides, false)
    }

    /// The fixture with the lenient renderer (HyperWM's protocol tests).
    pub fn lenient(overrides: &[(&'static str, ConfigData)]) -> SessionEnv {
        Self::with_mode(overrides, true)
    }

    fn with_mode(overrides: &[(&'static str, ConfigData)], lenient: bool) -> SessionEnv {
        reset_bus();
        let _ = layer_state();
        let _ = window_state();
        let _ = other_view_state();
        let _ = fading_out_state();
        let slots = options(overrides);
        let display = Display::create().expect("wl_display_create");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(comp));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        {
            use hyperwm_compositor::protocols::core::compositor::{
                PROTO_COMPOSITOR, WlCompositorProtocol,
            };
            use hyperwm_compositor::protocols::fractional_scale::{
                FractionalScaleProtocol, PROTO_FRACTIONAL,
            };
            PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
                WlCompositorProtocol::new(
                    this,
                    &hyperwm_protocols::wayland::WL_COMPOSITOR_INTERFACE,
                    6,
                    "WLCompositor",
                )
            }));
            PROTO_FRACTIONAL.set(make_unique_cyclic(|this| {
                FractionalScaleProtocol::new(
                    this,
                    &hyperwm_protocols::fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE,
                    1,
                    "FractionalScale",
                )
            }));
        }

        let stats = Rc::new(RendererStats::default());
        let elements = make_unique(SessionTestElements::default());
        elements.lenient.set(lenient);
        let backend = make_unique(SessionTestRenderer {
            elements,
            stats: stats.clone(),
            lenient,
        });
        G_RENDERER.set(make_unique(Renderer::new(upcast!(
            backend,
            dyn IRendererImpl
        ))));
        G_SCREENSHARE_MANAGER.set(make_unique(ScreenshareManager::new()));

        let monitor = make_monitor("workspace-session-test", Vector2D::new(1080.0, 1920.0));
        monitor.size.set(Vector2D::new(540.0, 960.0));
        monitor.pixel_size.set(Vector2D::new(1920.0, 1080.0));
        monitor.scale.set(2.0);
        monitor.transform.set(wayland::WlOutputTransform::_90);
        let workspace = RegularWorkspace::create(
            WorkspaceNumberedId::new(73),
            monitor.clone(),
            "Capture workspace".to_string(),
            true,
        );

        SessionEnv {
            slots,
            display,
            stats,
            monitor,
            workspace,
        }
    }

    /// Sets an option for the rest of the test.
    pub fn set(&self, name: &str, data: ConfigData) {
        self.slots
            .get(name)
            .unwrap_or_else(|| panic!("option {name}"))
            .set_data(data);
        hyperwm_compositor::config::config_value::flush_caches();
    }

    /// `source(mode = 0)`.
    pub fn source(&self, mode: u32) -> Sp<WorkspaceCaptureSource> {
        WorkspaceCaptureSource::create(self.workspace.clone(), mode)
    }

    /// The session test renderer's element recorder.
    pub fn elements(&self) -> Wp<SessionTestElements> {
        let renderer = G_RENDERER.pin();
        let elements = renderer.element_renderer();
        hyperwm_utils::memory::dynamic_pointer_cast::<SessionTestElements, _>(&elements)
    }

    /// Runs the event loop's pending work.
    pub fn dispatch(&self) {
        self.display.get_event_loop().dispatch(0).expect("dispatch");
    }
}

impl Drop for SessionEnv {
    /// `TearDown()`.
    fn drop(&mut self) {
        self.display.destroy_clients();
        G_SCREENSHARE_MANAGER.reset();
        self.workspace.reset();
        self.monitor.reset();
        G_RENDERER.reset();
        hyperwm_compositor::protocols::fractional_scale::PROTO_FRACTIONAL.reset();
        hyperwm_compositor::protocols::core::compositor::PROTO_COMPOSITOR.reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        reset_bus();
    }
}

/// A client of the display that never sends anything: the server end of a
/// socketpair.
pub struct RawClient {
    pub client: Client,
    pub socket: Option<UnixStream>,
    display: Display,
    next_id: Cell<u32>,
}

/// One event read off a raw client's socket: `[object id, size << 16 |
/// opcode, payload...]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEvent {
    pub object_id: u32,
    pub opcode: u32,
    pub payload: Vec<u32>,
}

impl RawClient {
    pub fn new(display: &Display) -> RawClient {
        let (client_end, server_end) = UnixStream::pair().expect("socketpair");
        client_end.set_nonblocking(true).expect("nonblocking");
        let client = display
            .create_client(OwnedFd::from(server_end))
            .expect("create_client");
        RawClient {
            client,
            socket: Some(client_end),
            display: display.clone(),
            next_id: Cell::new(2),
        }
    }

    /// `request(words)`: writes one request (`[object id, size << 16 |
    /// opcode, args...]`) and runs one non-blocking dispatch.
    pub fn request(&self, id: u32, opcode: u32, args: &[u32]) {
        use std::io::Write as _;
        let mut message: Vec<u32> = vec![id, (((args.len() + 2) * 4) as u32) << 16 | opcode];
        message.extend_from_slice(args);
        let bytes: Vec<u8> = message.iter().flat_map(|w| w.to_ne_bytes()).collect();
        let mut socket = self.socket.as_ref().expect("socket");
        socket.write_all(&bytes).expect("send request");
        self.display.get_event_loop().dispatch(0).expect("dispatch");
    }

    /// A wire string argument: its length (with the terminating NUL), then
    /// the bytes padded to 32 bits.
    pub fn string(text: &str) -> Vec<u32> {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let mut words = vec![(text.len() + 1) as u32];
        words.extend(
            bytes
                .chunks(4)
                .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])),
        );
        words
    }

    /// `receive_events`: flushes the client and parses every event waiting on
    /// the socket.
    pub fn read_events(&self) -> Vec<RawEvent> {
        use std::io::{ErrorKind, Read as _};
        if self.client.is_alive() {
            self.client.flush();
        }
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 1024];
        let mut socket = self.socket.as_ref().expect("socket");
        loop {
            match socket.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => panic!("recv: {e}"),
            }
        }

        let word = |b: &[u8]| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]);
        let mut events = Vec::new();
        let mut offset = 0;
        while offset < bytes.len() {
            assert!(bytes.len() - offset >= 8);
            let object_id = word(&bytes[offset..]);
            let header = word(&bytes[offset + 4..]);
            let size = (header >> 16) as usize;
            assert!(size >= 8);
            assert_eq!(size % 4, 0);
            assert!(size <= bytes.len() - offset);
            let payload = bytes[offset + 8..offset + size]
                .chunks(4)
                .map(word)
                .collect();
            events.push(RawEvent {
                object_id,
                opcode: header & 0xFFFF,
                payload,
            });
            offset += size;
        }
        events
    }

    /// Drops the socket and runs one dispatch: the server notices the hang-up.
    pub fn disconnect(&mut self) {
        self.socket = None;
        self.display.get_event_loop().dispatch(0).expect("dispatch");
    }

    /// The next object id.
    pub fn next_id(&self) -> u32 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }
}

/// The workspace capture frame fixture: the session fixture with the monitor in the
/// monitor state, a permission manager, a session lock manager and protocol,
/// the fadeout state, the options the tests set, an XRGB8888 output format
/// and a client.
pub struct FrameEnv {
    pub client: RawClient,
    pub env: SessionEnv,
}

impl std::ops::Deref for FrameEnv {
    type Target = SessionEnv;
    fn deref(&self) -> &SessionEnv {
        &self.env
    }
}

impl FrameEnv {
    /// `SetUp()`.
    pub fn new() -> FrameEnv {
        Self::with_options(&[])
    }

    pub fn with_options(extra: &[(&'static str, ConfigData)]) -> FrameEnv {
        Self::with_mode(extra, false)
    }

    /// The frame fixture with the lenient renderer.
    pub fn lenient(extra: &[(&'static str, ConfigData)]) -> FrameEnv {
        Self::with_mode(extra, true)
    }

    fn with_mode(extra: &[(&'static str, ConfigData)], lenient: bool) -> FrameEnv {
        let mut overrides = vec![
            ("ecosystem:enforce_permissions", ConfigData::Int(0)),
            ("misc:disable_default_wallpaper", ConfigData::Int(1)),
            ("misc:background_color", ConfigData::Int(0)),
            ("render:xp_mode", ConfigData::Int(0)),
            ("debug:pass", ConfigData::Int(0)),
            ("decoration:blur:enabled", ConfigData::Int(0)),
            // the test process's environment must not hand a window an initial workspace token
            ("misc:initial_workspace_tracking", ConfigData::Int(0)),
        ];
        overrides.extend_from_slice(extra);
        let env = SessionEnv::with_mode(&overrides, lenient);

        {
            use hyperwm_compositor::protocols::session_lock::{
                PROTO_SESSION_LOCK, SessionLockProtocol,
            };
            PROTO_SESSION_LOCK.set(make_unique_cyclic(|this| {
                SessionLockProtocol::new(
                    this,
                    &hyperwm_protocols::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
                    1,
                    "workspace-capture-lock-test",
                )
            }));
        }
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(DynamicPermissionManager::new()));

        // MonitorStateTracker::add reaches the pointer manager (the cursor
        // warp of the first monitor); it stays for the test.
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));
        monitor_state().add(env.monitor.clone());
        // Monitor::on_connect announces it (the monitor state then lists it as active)
        hyperwm_compositor::event::event_bus::bus()
            .events
            .monitor
            .added
            .emit(env.monitor.clone());
        let output = env.monitor.output.get();
        output
            .output_base()
            .state
            .set_format(hyperwm_drm::DRM_FORMAT_XRGB8888);

        let client = RawClient::new(&env.display);
        FrameEnv { client, env }
    }

    /// `buffer(size, format = DRM_FORMAT_ARGB8888, dma = false)`.
    pub fn buffer(&self, size: Vector2D, format: u32, dma: bool) -> Sp<SessionTestBuffer> {
        let buffer = make_shared(SessionTestBuffer {
            buffer_base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            format: Cell::new(format),
            dma: Cell::new(dma),
            readbacks: RefCell::new(Vec::new()),
        });
        buffer.buffer_base.size.set(size);
        let wire = wayland::WlBuffer::new(&self.client.client, 1, self.client.next_id());
        buffer
            .compositor_base
            .resource
            .set(WlBufferResource::create(wire.downgrade()));
        buffer
            .compositor_base
            .resource
            .pin()
            .buffer
            .set(upcast!(buffer.downgrade(), dyn ICompositorBuffer));
        assert!(buffer.compositor_base.resource.pin().good());
        buffer
    }

    /// A wl_surface resource of the client, version 6.
    pub fn surface(
        &self,
        size: Vector2D,
    ) -> Sp<hyperwm_compositor::protocols::core::compositor::WlSurfaceResource> {
        use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
        let id = self.client.next_id();
        let client = self.client.client.clone();
        let surface = hyperwm_utils::memory::make_shared_cyclic(|this| {
            WlSurfaceResource::new(this, wayland::WlSurface::new(&client, 6, id))
        });
        surface.self_.set(surface.downgrade());
        {
            let mut current = surface.current.borrow_mut(); // leaf
            current.size = size;
            current.buffer_size = size;
            current.texture = session_texture(size);
        }
        surface
    }

    /// The buffer as the frames take it.
    pub fn compositor_buffer(buffer: &Sp<SessionTestBuffer>) -> Sp<dyn ICompositorBuffer> {
        upcast!(buffer.clone(), dyn ICompositorBuffer)
    }

    /// `renderer()`'s counters.
    pub fn stats(&self) -> Rc<RendererStats> {
        self.env.stats.clone()
    }

    /// The screen sharing manager.
    pub fn mgr(&self) -> hyperwm_utils::memory::Pinned<ScreenshareManager> {
        mgr().pin()
    }
}

impl Drop for FrameEnv {
    /// `TearDown()`.
    fn drop(&mut self) {
        self.env.display.destroy_clients();
        monitor_state().finish();
        reset_monitor_state();
        pointer_manager::mgr().reset();
        G_DYNAMIC_PERMISSION_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        hyperwm_compositor::protocols::session_lock::PROTO_SESSION_LOCK.reset();
    }
}

/// `WorkspaceCaptureSceneTest`: the frame fixture with the presentation and
/// lock-notify protocols and the scene's surfaces and layer surfaces.
pub struct SceneEnv {
    pub surfaces:
        RefCell<Vec<Sp<hyperwm_compositor::protocols::core::compositor::WlSurfaceResource>>>,
    pub layer_resources:
        RefCell<Vec<Sp<hyperwm_compositor::protocols::layer_shell::LayerShellResource>>>,
    pub layers: RefCell<Vec<LayerSurfaceSp>>,
    pub frame: FrameEnv,
}

impl std::ops::Deref for SceneEnv {
    type Target = FrameEnv;
    fn deref(&self) -> &FrameEnv {
        &self.frame
    }
}

impl SceneEnv {
    /// `SetUp()`.
    pub fn new() -> SceneEnv {
        Self::with_options(&[])
    }

    pub fn with_options(extra: &[(&'static str, ConfigData)]) -> SceneEnv {
        use hyperwm_compositor::protocols::lock_notify::{LockNotifyProtocol, PROTO_LOCK_NOTIFY};
        use hyperwm_compositor::protocols::presentation_time::{
            PROTO_PRESENTATION, PresentationProtocol,
        };

        let frame = FrameEnv::with_options(extra);
        PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
            PresentationProtocol::new(
                this,
                &hyperwm_protocols::presentation_time::WP_PRESENTATION_INTERFACE,
                2,
                "workspace-capture-presentation-test",
            )
        }));
        PROTO_LOCK_NOTIFY.set(make_unique_cyclic(|this| {
            LockNotifyProtocol::new(
                this,
                &hyperwm_protocols::hyperwm_lock_notify_v1::HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
                1,
                "workspace-capture-lock-notify-test",
            )
        }));
        {
            use hyperwm_compositor::protocols::layer_shell::{
                LayerShellProtocol, PROTO_LAYER_SHELL,
            };
            PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
                LayerShellProtocol::new(
                    this,
                    &hyperwm_protocols::wlr_layer_shell_unstable_v1::ZWLR_LAYER_SHELL_V1_INTERFACE,
                    5,
                    "workspace-capture-layer-shell-test",
                )
            }));
        }
        // the layer surfaces open on the focused monitor
        hyperwm_compositor::desktop::state::focus_state::focus_state()
            .raw_monitor_focus(frame.monitor.clone());
        SceneEnv {
            surfaces: RefCell::new(Vec::new()),
            layer_resources: RefCell::new(Vec::new()),
            layers: RefCell::new(Vec::new()),
            frame,
        }
    }

    /// `surface(size = {40, 30})`: a surface with a texture and one pending
    /// frame callback.
    pub fn scene_surface(
        &self,
        size: Vector2D,
    ) -> Sp<hyperwm_compositor::protocols::core::compositor::WlSurfaceResource> {
        let surface = self.frame.surface(size);
        self.add_frame_callback(&surface);
        self.surfaces.borrow_mut().push(surface.clone());
        surface
    }

    /// Queues one frame callback on `surface` (into the surface's current state).
    pub fn add_frame_callback(
        &self,
        surface: &Sp<hyperwm_compositor::protocols::core::compositor::WlSurfaceResource>,
    ) {
        use hyperwm_compositor::protocols::core::compositor::WlCallbackResource;
        let callback = make_shared(WlCallbackResource::new(wayland::WlCallback::new(
            &self.frame.client.client,
            1,
            self.frame.client.next_id(),
        )));
        surface.current.borrow_mut().callbacks.push(callback);
    }

    /// `layer(plane, position = {10, 20})`: a mapped layer surface on the
    /// monitor (see the test file's header).
    pub fn layer(
        &self,
        plane: hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer,
        position: Vector2D,
    ) -> LayerSurfaceSp {
        use hyperwm_compositor::desktop::view::layer_surface::{LayerAlpha, LayerSurface};
        use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable;
        use hyperwm_compositor::desktop::view::view::IView as _;
        use hyperwm_compositor::protocols::layer_shell::LayerShellResource;

        let surf = self.scene_surface(Vector2D::new(40.0, 30.0));
        let wire = hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerSurfaceV1::new(
            &self.frame.client.client,
            4,
            self.frame.client.next_id(),
        );
        let resource = hyperwm_utils::memory::make_shared_cyclic(|this| {
            LayerShellResource::new(
                this,
                wire,
                surf.clone(),
                "workspace-capture-test".to_string(),
                self.frame.monitor.clone(),
                plane,
            )
        });
        let layer = LayerSurface::create(resource.clone());
        resource.mapped.set(true);
        resource.events.map.emit(());
        // the map sent the surface's frame callbacks; the test's own comes after it
        // (the mapped flags are seeded without running the map)
        surf.current.borrow_mut().callbacks.clear();
        self.add_frame_callback(&surf);
        layer
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(position + self.frame.monitor.position.get());
        layer
            .geometric
            .size_animation()
            .pin()
            .set_value_and_warp(surf.current.borrow().size);
        IAlphaModifiable::alpha(&*layer)
            .get(LayerAlpha::Fade as u8)
            .pin()
            .set_value_and_warp(1.0);
        self.layer_resources.borrow_mut().push(resource);
        self.layers.borrow_mut().push(layer.clone());
        assert!(layer.mapped());
        assert!(layer.monitor.get() == self.frame.monitor);
        layer
    }

    /// `drawn_surfaces()`.
    pub fn drawn_surfaces(
        &self,
    ) -> Vec<Wp<hyperwm_compositor::protocols::core::compositor::WlSurfaceResource>> {
        self.elements()
            .pin()
            .textures
            .borrow()
            .iter()
            .filter(|t| t.surface.valid())
            .map(|t| t.surface.clone())
            .collect()
    }

    /// `expect_unpaced(surface)`.
    pub fn expect_unpaced(
        &self,
        surface: &Sp<hyperwm_compositor::protocols::core::compositor::WlSurfaceResource>,
    ) {
        let current = surface.current.borrow();
        assert_eq!(current.callbacks.len(), 1);
        assert!(current.callbacks[0].good());
    }

    /// The snapshot of the popup.
    pub fn popup_snapshot(&self) -> Sp<dyn IFramebuffer> {
        let snapshot = snapshot_framebuffer();
        let size = self.frame.monitor.transformed_size.get();
        assert!(snapshot.alloc(size.x as i32, size.y as i32, DRM_FORMAT_ARGB8888));
        snapshot.set_image_description(default_srgb_image_description());
        snapshot
    }

    /// `release_layer(layer)`.
    pub fn release_layer(&self, layer: &mut LayerSurfaceSp) {
        self.layers.borrow_mut().retain(|l| l != layer);
        // the layer state lists live layer surfaces (the test layers are not listed)
        hyperwm_compositor::desktop::state::layer_state::layer_state().remove_safe(layer);
        layer.reset();
    }
}

impl Drop for SceneEnv {
    /// `TearDown()`.
    fn drop(&mut self) {
        self.frame.elements().pin().textures.borrow_mut().clear();
        // one at a time, while every other layer's resources are still alive
        // (a layer that goes rearranges its monitor's layers)
        let layers = std::mem::take(&mut *self.layers.borrow_mut());
        for layer in layers {
            hyperwm_compositor::desktop::state::layer_state::layer_state().remove_safe(&layer);
            drop(layer);
        }
        self.layer_resources.borrow_mut().clear();
        self.surfaces.borrow_mut().clear();
        self.frame.env.display.destroy_clients();
        hyperwm_compositor::protocols::layer_shell::PROTO_LAYER_SHELL.reset();
        hyperwm_compositor::protocols::presentation_time::PROTO_PRESENTATION.reset();
        hyperwm_compositor::protocols::lock_notify::PROTO_LOCK_NOTIFY.reset();
    }
}

/// `expect_clear(index, color, size)`.
pub fn expect_clear(
    elements: &SessionTestElements,
    index: usize,
    color: ColorRgba,
    size: Vector2D,
) {
    let clears = elements.clears.borrow();
    assert!(index < clears.len(), "clear {index} of {}", clears.len());
    let clear = &clears[index];
    // Element dispatch performs an sRGB color-conversion round trip.
    assert!((clear.color.r - color.r).abs() <= 1e-5);
    assert!((clear.color.g - color.g).abs() <= 1e-5);
    assert!((clear.color.b - color.b).abs() <= 1e-5);
    assert_eq!(clear.color.a, color.a);
    assert_eq!(clear.framebuffer_size, size);
    let full = Region::from_box(&CBox::from_pos_size(Vector2D::default(), size));
    assert!(clear.damage.copy().subtract(&full).empty());
    assert!(full.copy().subtract(&clear.damage).empty());
}

/// Every layer surface and window a test made, for the drop order.
#[derive(Default)]
pub struct Views {
    pub layers: Vec<LayerSurfaceSp>,
    pub windows: Vec<WindowSp>,
}
