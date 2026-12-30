// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The request handlers run on an isolated Wayland display with pipes as plane
// fds; the client side writes raw wire messages on its end of a socketpair.
// No renderer, DRM device or session is required: the
// buffer tests install a fake renderer as the stub renderer's dmabuf
// importer.
//
// The fixtures are functions returning the fixture; globals are thread-local, so each test starts empty. The tests of this file compare descriptor numbers (closed, reused), so they take one lock and never run at once.
// The test importer is an `IDmabufImporter` installed into the renderer without a backend (`Renderer::default()`); its checks on open plane fds inside the callback are recorded and asserted after the call. A flag makes the import panic, and the test catches the unwind.
// The lifecycle renderer (a test importer with lifecycle hooks) is a backend of the renderer (`IRendererImpl`) installed with `Renderer::new`; the two buffer render cases use the renderer without a backend that the buffer tests install. Failures are panics caught with `catch_unwind`; the stop-render marker is a panic payload.
// The render lifecycle tests' configuration is every option of `all_config_values()` served at its default through the config values' populate hook (as tests/monitor.rs does); `*value.ptr() = x` writes the served slot.

use std::cell::{Cell, RefCell};
use std::io::IoSlice;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::Mutex;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::{Swapchain, SwapchainOptions};
use hyperwm_backend::backend::IBackendImplementation;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendType, DrmFormat,
};
use hyperwm_backend::buffer::buffer::DmabufAttrs;
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::output::output::{IOutput, OutputBase};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::helpers::cm::color_management::{
    ImageDescription, default_hdr_image_description, default_srgb_image_description,
    linear_image_description,
};
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::linux_dmabuf::{
    LinuxDmaBufParamsResource, LinuxDmaBufV1Protocol, PROTO_LINUX_DMA,
};
use hyperwm_compositor::protocols::mesa_drm::{MesaDrmProtocol, MesaDrmResource, PROTO_MESA_DRM};
use hyperwm_compositor::protocols::types::buffer::ICompositorBuffer;
use hyperwm_compositor::protocols::types::buffer::{
    CompositorBufferBase, CompositorBufferReference,
};
use hyperwm_compositor::protocols::types::dma_buffer::DmaBuffer;
use hyperwm_compositor::protocols::types::wl_buffer::WlBufferResource;
use hyperwm_compositor::render::blur::provider::BlurContext;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::element_renderer::IElementRenderer;
use hyperwm_compositor::render::framebuffer::{
    DEFAULT_ALLOC_FORMAT, FramebufferBase, IFramebuffer,
};
use hyperwm_compositor::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use hyperwm_compositor::render::renderbuffer::{IRenderbuffer, RenderbufferBase};
use hyperwm_compositor::render::renderer::{
    G_RENDERER, IDmabufImporter, Renderer, set_dmabuf_importer,
};
use hyperwm_compositor::render::renderer::{IRendererImpl, RendererType};
use hyperwm_compositor::render::scene_resources::{SceneBufferDescription, SceneResources};
use hyperwm_compositor::render::sync_fd_manager::ISyncFdManager;
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_compositor::render::types::{
    RenderMode, RenderOptions, RenderProjectionType, RenderResult,
};
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_drm::fourcc::{DRM_FORMAT_MOD_INVALID, DRM_FORMAT_XRGB8888};
use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_XRGB2101010};
use hyperwm_protocols::{linux_dmabuf_v1, wayland_drm};
use hyperwm_utils::math::Region;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Wp;
use hyperwm_utils::memory::{
    Object, Sp, Up, make_shared, make_shared_cyclic, make_unique, make_unique_cyclic,
};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Display};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// The tests compare descriptor numbers, which a concurrently running test
/// could reuse: they run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `CDMABUFParamsTest`.
struct ParamsTest {
    display: Display,
    socket: Option<UnixStream>,
    params: Rc<RefCell<Up<LinuxDmaBufParamsResource>>>,
    /// Owned by `display`.
    client: Client,
    _serial: std::sync::MutexGuard<'static, ()>,
}

impl ParamsTest {
    /// `SetUp`.
    fn set_up() -> ParamsTest {
        let guard = serial();
        let display = Display::create().expect("wl_display_create");

        let (server_socket, socket) = UnixStream::pair().expect("socketpair");
        let client = display
            .create_client(OwnedFd::from(server_socket))
            .expect("wl_client_create");

        let resource = linux_dmabuf_v1::ZwpLinuxBufferParamsV1::new(&client, 5, 2);
        assert!(resource.resource().is_some());
        let params = make_unique_cyclic(|this| LinuxDmaBufParamsResource::new(this, resource));
        assert!(params.good());
        let wire = params.wire();
        let params = Rc::new(RefCell::new(params));

        // This fixture owns params instead of the global protocol manager.
        let slot = Rc::downgrade(&params);
        wire.set_on_destroy(move |_| {
            if let Some(slot) = slot.upgrade() {
                let old = std::mem::replace(&mut *slot.borrow_mut(), Up::null());
                drop(old);
            }
        });
        drop(wire);

        ParamsTest {
            display,
            socket: Some(socket),
            params,
            client,
            _serial: guard,
        }
    }

    /// Drops the params resource.
    fn reset_params(&self) {
        let old = std::mem::replace(&mut *self.params.borrow_mut(), Up::null());
        drop(old);
    }

    /// Reads the params resource (no dispatch happens while `f` runs).
    fn with_params<R>(&self, f: impl FnOnce(&LinuxDmaBufParamsResource) -> R) -> R {
        let params = self.params.borrow();
        f(&params)
    }

    fn has_params(&self) -> bool {
        self.params.borrow().valid()
    }

    fn dispatch(&self) {
        self.display
            .get_event_loop()
            .dispatch(0)
            .expect("wl_event_loop_dispatch");
    }

    /// `add_plane`: Wayland FDs travel in SCM_RIGHTS, not in the message body.
    fn add_plane(&self, plane: u32, modifier: u64, offset: u32, stride: u32) -> OwnedFd {
        let request = [
            2,
            ((7 * 4) << 16) | 1,
            plane,
            offset,
            stride,
            (modifier >> 32) as u32,
            modifier as u32,
        ];
        self.send_fd_request(&request)
    }

    /// `add_plane(plane, reader)` with the default arguments.
    fn add_plane_default(&self, plane: u32) -> OwnedFd {
        self.add_plane(plane, 0, 0, 4)
    }

    /// Sends the request with the write end of a fresh pipe; returns
    /// the read end.
    fn send_fd_request(&self, request: &[u32]) -> OwnedFd {
        let (reader, writer) = rustix::pipe::pipe_with(
            rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK,
        )
        .expect("pipe2");

        let bytes: Vec<u8> = request.iter().flat_map(|w| w.to_ne_bytes()).collect();
        let fds = [writer.as_fd()];
        let mut space = [MaybeUninit::<u8>::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        assert!(control.push(SendAncillaryMessage::ScmRights(&fds)));
        let sent = rustix::net::sendmsg(
            self.socket.as_ref().expect("socket"),
            &[IoSlice::new(&bytes)],
            &mut control,
            SendFlags::NOSIGNAL,
        )
        .expect("sendmsg");
        assert_eq!(sent, bytes.len());
        drop(writer);
        self.dispatch();
        reader
    }

    /// `create_buffer`: `create_immed` with the new id 3.
    fn create_buffer(&self, width: i32, height: i32, flags: u32) {
        let request = [
            2,
            ((7 * 4) << 16) | 3,
            3,
            width as u32,
            height as u32,
            DRM_FORMAT_XRGB8888,
            flags,
        ];
        let bytes: Vec<u8> = request.iter().flat_map(|w| w.to_ne_bytes()).collect();
        let sent = rustix::net::send(
            self.socket.as_ref().expect("socket"),
            &bytes,
            SendFlags::NOSIGNAL,
        )
        .expect("send");
        assert_eq!(sent, bytes.len());
        self.dispatch();
    }

    /// `TearDown`.
    fn tear_down(&self) {
        self.reset_params();
        self.display.destroy_clients();
    }
}

impl Drop for ParamsTest {
    fn drop(&mut self) {
        self.tear_down();
    }
}

/// `expect_open`: the pipe's write end is still open somewhere.
fn expect_open(reader: &OwnedFd) {
    let mut byte = [0u8; 1];
    assert_eq!(
        rustix::io::read(reader, &mut byte),
        Err(rustix::io::Errno::AGAIN)
    );
}

/// `expect_closed`: every write end is closed.
fn expect_closed(reader: &OwnedFd) {
    let mut byte = [0u8; 1];
    assert_eq!(rustix::io::read(reader, &mut byte), Ok(0));
}

/// `fcntl(fd, F_GETFD) != -1`.
fn fd_is_open(fd: RawFd) -> bool {
    if fd < 0 {
        return false;
    }
    // SAFETY: only queried; the descriptor number is not used for I/O.
    rustix::io::fcntl_getfd(unsafe { BorrowedFd::borrow_raw(fd) }).is_ok()
}

#[test]
fn dmabuf_params_test_new_params_have_no_plane_descriptors() {
    let t = ParamsTest::set_up();
    t.with_params(|params| {
        assert!(params.attrs.borrow().success);
        for fd in params.attrs.borrow().fds {
            assert_eq!(fd, -1);
        }
    });
}

#[test]
fn dmabuf_params_test_abandoned_params_close_all_planes() {
    let t = ParamsTest::set_up();
    let mut readers = Vec::new();
    for plane in 0..4 {
        readers.push(t.add_plane_default(plane));
        expect_open(readers.last().unwrap());
    }

    t.reset_params();
    for reader in &readers {
        expect_closed(reader);
    }
}

#[test]
fn dmabuf_params_test_abandoned_sparse_params_close_plane() {
    let t = ParamsTest::set_up();
    let reader = t.add_plane_default(3);
    expect_open(&reader);
    t.reset_params();
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_client_disconnect_closes_planes() {
    let mut t = ParamsTest::set_up();
    let reader = t.add_plane_default(0);
    expect_open(&reader);
    t.socket = None;
    t.dispatch();
    assert!(!t.has_params());
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_attribute_copies_do_not_own_planes() {
    let t = ParamsTest::set_up();
    let reader = t.add_plane_default(0);
    assert!(t.has_params());
    {
        let attrs = t.with_params(|params| params.attrs.get());
        assert!(fd_is_open(attrs.fds[0]));
    }
    expect_open(&reader);
    t.reset_params();
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_out_of_range_plane_closes_incoming_fd() {
    let t = ParamsTest::set_up();
    let reader = t.add_plane_default(4);
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_already_used_params_close_incoming_fd() {
    let t = ParamsTest::set_up();
    t.with_params(|params| params.used.set(true));
    let reader = t.add_plane_default(0);
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_duplicate_plane_closes_incoming_fd() {
    let t = ParamsTest::set_up();
    let first = t.add_plane_default(0);
    let duplicate = t.add_plane_default(0);
    expect_closed(&duplicate);
    t.reset_params();
    expect_closed(&first);
}

#[test]
fn dmabuf_params_test_mismatched_modifier_closes_incoming_fd() {
    let t = ParamsTest::set_up();
    let first = t.add_plane(0, 1, 0, 4);
    let mismatch = t.add_plane(1, 2, 0, 4);
    expect_closed(&mismatch);
    t.reset_params();
    expect_closed(&first);
}

#[test]
fn dmabuf_params_test_missing_first_plane_closes_fd_on_destruction() {
    let t = ParamsTest::set_up();
    let reader = t.add_plane_default(1);
    t.create_buffer(1, 1, 0);
    t.reset_params();
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_plane_gap_closes_fds_on_destruction() {
    let t = ParamsTest::set_up();
    let first = t.add_plane_default(0);
    let third = t.add_plane_default(2);
    t.create_buffer(1, 1, 0);
    t.reset_params();
    expect_closed(&first);
    expect_closed(&third);
}

#[test]
fn dmabuf_params_test_invalid_dimensions_close_fd_on_destruction() {
    let t = ParamsTest::set_up();
    let reader = t.add_plane_default(0);
    t.create_buffer(0, 1, 0);
    t.reset_params();
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_size_overflow_closes_fd_on_destruction() {
    let t = ParamsTest::set_up();
    let reader = t.add_plane(0, 0, u32::MAX, 4);
    t.create_buffer(1, 1, 0);
    t.reset_params();
    expect_closed(&reader);
}

#[test]
fn dmabuf_params_test_unsupported_flags_close_fd_on_destruction() {
    let t = ParamsTest::set_up();
    let reader = t.add_plane_default(0);
    t.create_buffer(1, 1, 1);
    t.reset_params();
    expect_closed(&reader);
}

/// `CDMABUFTestTexture`.
struct TestTexture {
    base: TextureBase,
    valid: bool,
    unexpected_gpu_operations: Cell<u32>,
}

impl Object for TestTexture {}
hyperwm_utils::impl_castable!(TestTexture: dyn ITexture);

impl ITexture for TestTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, _: u32, _: *mut u8, _: u32, _: &Region) {
        // ADD_FAILURE() << "Unexpected GPU operation"
        self.unexpected_gpu_operations
            .set(self.unexpected_gpu_operations.get() + 1);
    }

    fn ok(&self) -> bool {
        self.valid
    }
}

/// `CDMABUFTestRenderer`: only texture import and format advertisement
/// participate in these tests.
#[derive(Default)]
struct TestRenderer {
    fail_import: Cell<bool>,
    throw_on_import: Cell<bool>,
    valid_texture: Cell<bool>,
    imports: RefCell<Vec<DmabufAttrs>>,
    /// Imports that saw a closed plane descriptor (checked inside
    /// `create_texture`).
    closed_planes_seen: Cell<u32>,
    /// The importer's DRM formats (none by default; some tests set some).
    formats: RefCell<Vec<DrmFormat>>,
}

impl IDmabufImporter for TestRenderer {
    fn create_texture(&self, attrs: &DmabufAttrs, _opaque: bool) -> Sp<dyn ITexture> {
        self.imports.borrow_mut().push(attrs.clone());
        for i in 0..attrs.planes.max(0) as usize {
            if !fd_is_open(attrs.fds[i]) {
                self.closed_planes_seen
                    .set(self.closed_planes_seen.get() + 1);
            }
        }
        if self.throw_on_import.get() {
            panic!("Injected DMA-BUF import exception");
        }
        if self.fail_import.get() {
            return Sp::default();
        }
        hyperwm_utils::upcast!(
            make_shared(TestTexture {
                base: TextureBase::default(),
                valid: self.valid_texture.get(),
                unexpected_gpu_operations: Cell::new(0),
            }),
            dyn ITexture
        )
    }

    fn drm_formats(&self) -> Vec<DrmFormat> {
        self.formats.borrow().clone()
    }
}

/// `CDMABUFBufferTest`.
struct BufferTest {
    params: ParamsTest,
    renderer: Rc<TestRenderer>,
}

impl BufferTest {
    /// `SetUp`.
    fn set_up() -> BufferTest {
        let params = ParamsTest::set_up();

        reset_bus();
        // Config-only construction avoids compositor startup and all session setup.
        G_COMPOSITOR.set(make_unique(Compositor::new(true)));
        let compositor = G_COMPOSITOR.pin();
        compositor.wl_display.set(Some(params.display.clone()));
        compositor
            .wl_event_loop
            .set(Some(params.display.get_event_loop()));
        compositor.drm.borrow_mut().fd = -1;
        compositor.drm_render_node.borrow_mut().fd = -1;
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Null,
                ..Default::default()
            }],
            &BackendOptions::default(),
        );
        assert!(backend.valid());
        compositor.backend.set(backend);
        drop(compositor);

        let display = params.display.clone();
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
            &display,
            &display.get_event_loop(),
        ));

        let renderer = Rc::new(TestRenderer {
            valid_texture: Cell::new(true),
            ..Default::default()
        });
        G_RENDERER.set(make_unique(Renderer::default()));
        set_dmabuf_importer(Some(renderer.clone()));

        // Do not emit ready: it would initialize real DRM format tables/devices.
        PROTO_LINUX_DMA.set(make_unique_cyclic(|this| {
            LinuxDmaBufV1Protocol::new(
                this,
                &linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                5,
                "dmabuf-test",
            )
        }));
        PROTO_MESA_DRM.set(make_unique_cyclic(|this| {
            MesaDrmProtocol::new(this, &wayland_drm::WL_DRM_INTERFACE, 2, "mesa-test")
        }));

        BufferTest { params, renderer }
    }

    fn renderer(&self) -> &TestRenderer {
        &self.renderer
    }

    /// `created_buffer`.
    fn created_buffer(&self) -> Sp<dyn ICompositorBuffer> {
        let Some(resource) = self.params.client.get_object(3) else {
            return Sp::default();
        };
        WlBufferResource::from_resource(&resource)
            .buffer
            .get()
            .lock()
    }
}

impl Drop for BufferTest {
    /// `TearDown`.
    fn drop(&mut self) {
        self.params.tear_down();

        PROTO_LINUX_DMA.reset();
        PROTO_MESA_DRM.reset();
        set_dmabuf_importer(None);
        G_RENDERER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        reset_bus();
    }
}

// Reuse the inert renderer to exercise lifecycle entrypoints without a GPU.
#[test]
fn dmabuf_buffer_test_nested_render_begin_does_not_touch_active_session() {
    let t = BufferTest::set_up();
    let _ = t.renderer();
    let renderer = G_RENDERER.pin();
    let context = renderer.context();
    assert!(context.begin(Sp::null()));
    context.mode.set(RenderMode::ToBufferReadOnly);
    context.data.borrow_mut().mouse_zoom_factor = 2.0;
    context.pass.add(upcast!(
        make_unique(ClearPassElement::new(ClearData::default())),
        dyn IPassElement
    ));

    let mut damage = region(1.0, 2.0, 3.0, 4.0);
    // Invalid inputs must never be consulted when another session is active.
    assert!(!renderer.begin_full_fake_render(&Sp::null(), &mut damage, Sp::null()));
    assert!(!renderer.begin_render_to_buffer(&Sp::null(), &mut damage, Sp::null(), false));
    assert!(!renderer.make_snapshot_fb_window(Sp::null()).valid());
    assert!(!renderer.make_snapshot_fb_layer(Sp::null()).valid());
    assert!(!renderer.make_snapshot_fb_popup_monitor(Wp::null()).valid());
    assert!(context.active());
    assert!(context.pass.single());
    assert_eq!(context.mode.get(), RenderMode::ToBufferReadOnly);
    assert_eq!(context.data.borrow().mouse_zoom_factor, 2.0);
    assert_eq!(damage.get_extents(), CBox::new(1.0, 2.0, 3.0, 4.0));
    renderer.abort_render();
}

#[test]
fn dmabuf_buffer_test_abort_render_releases_pass_and_allows_reuse() {
    let _t = BufferTest::set_up();
    let renderer = G_RENDERER.pin();
    let context = renderer.context();
    assert!(context.begin(Sp::null()));
    let texture = test_texture(true);
    let retained = texture.downgrade();
    context.pass.add(upcast!(
        make_unique(TexPassElement::new(TexRenderData {
            tex: texture.clone(),
            ..TexRenderData::default()
        })),
        dyn IPassElement
    ));
    drop(texture);
    assert!(!retained.expired());

    renderer.abort_render();
    assert!(!context.active());
    assert!(retained.expired());
    renderer.abort_render();
    assert!(!context.active());
    assert!(context.begin(Sp::null()));
    renderer.abort_render();
}

fn region(x: f64, y: f64, w: f64, h: f64) -> Region {
    Region::from_box(&CBox::new(x, y, w, h))
}

fn test_texture(valid: bool) -> Sp<dyn ITexture> {
    upcast!(
        make_shared(TestTexture {
            base: TextureBase::default(),
            valid,
            unexpected_gpu_operations: Cell::new(0),
        }),
        dyn ITexture
    )
}

/// `LifecycleFramebuffer`.
#[derive(Default)]
struct LifecycleFramebuffer {
    base: FramebufferBase,
    fail_allocation: Cell<bool>,
}

impl Object for LifecycleFramebuffer {}
hyperwm_utils::impl_castable!(LifecycleFramebuffer: dyn IFramebuffer);

impl IFramebuffer for LifecycleFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }
    fn release(&self) {
        self.base.tex.reset();
        self.base.fb_allocated.set(false);
    }
    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        panic!("Unexpected readback");
    }
    fn bind(&self) {}
    fn add_stencil(&self, tex: Sp<dyn ITexture>) {
        self.base.stencil_tex.set(tex);
    }
    fn internal_alloc(&self, w: i32, h: i32, _: DrmFormatCode) -> bool {
        if self.fail_allocation.get() {
            return false;
        }
        let tex = test_texture(true);
        tex.texture_base()
            .size
            .set(Vector2D::new(w as f64, h as f64));
        self.base.tex.set(tex);
        true
    }
}

fn lifecycle_framebuffer() -> Sp<LifecycleFramebuffer> {
    make_shared(LifecycleFramebuffer::default())
}

fn as_fb(fb: &Sp<LifecycleFramebuffer>) -> Sp<dyn IFramebuffer> {
    upcast!(fb.clone(), dyn IFramebuffer)
}

/// `LifecycleBuffer`.
#[derive(Default)]
struct LifecycleBuffer {
    buffer_base: BufferBase,
    compositor_base: CompositorBufferBase,
}

impl Object for LifecycleBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.buffer_base);
    }
}
hyperwm_utils::impl_castable!(LifecycleBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl IBuffer for LifecycleBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        BufferType::Misc
    }
    fn update(&self, _: &Region) {
        panic!("Unexpected buffer update");
    }
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
}

impl ICompositorBuffer for LifecycleBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// `LifecycleOutput`.
#[derive(Default)]
struct LifecycleOutput {
    base: OutputBase,
}

impl Object for LifecycleOutput {}
hyperwm_utils::impl_castable!(LifecycleOutput: dyn IOutput);

impl IOutput for LifecycleOutput {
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

/// `LifecycleAllocator`: the real three-buffer rotation observes missing or
/// double rollback without a DRM allocator.
#[derive(Default)]
struct LifecycleAllocator {
    buffers: RefCell<Vec<Sp<dyn IBuffer>>>,
}

impl Object for LifecycleAllocator {}
hyperwm_utils::impl_castable!(LifecycleAllocator: dyn IAllocator);

impl IAllocator for LifecycleAllocator {
    fn acquire(&self, _: &AllocatorBufferParams, _: Sp<Swapchain>) -> Sp<dyn IBuffer> {
        let buffer: Sp<dyn IBuffer> = upcast!(make_shared(LifecycleBuffer::default()), dyn IBuffer);
        self.buffers.borrow_mut().push(buffer.clone());
        buffer
    }
    fn get_backend(&self) -> Sp<Backend> {
        G_COMPOSITOR.pin().backend.get()
    }
    fn drm_fd(&self) -> RawFd {
        -1
    }
    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

/// `LifecycleRenderbuffer`.
struct LifecycleRenderbuffer {
    base: RenderbufferBase,
    unbinds: Rc<Cell<i32>>,
}

impl Object for LifecycleRenderbuffer {}
hyperwm_utils::impl_castable!(LifecycleRenderbuffer: dyn IRenderbuffer);

impl IRenderbuffer for LifecycleRenderbuffer {
    fn renderbuffer_base(&self) -> &RenderbufferBase {
        &self.base
    }
    fn bind(&self) {}
    fn unbind(&self) {
        self.unbinds.set(self.unbinds.get() + 1);
    }
}

/// The failure the lifecycle renderer injects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    None,
    InitBuffer,
    BeginFalse,
    BeginThrow,
    FullFakeFalse,
    FullFakeThrow,
}

/// `LifecycleRenderer` (with `CDMABUFTestRenderer`'s inert interface).
struct LifecycleRenderer {
    failure: Cell<Failure>,
    inits: Cell<i32>,
    begins: Cell<i32>,
    fake_begins: Cell<i32>,
    unbinds: Rc<Cell<i32>>,
    renderbuffer: RefCell<Wp<dyn IRenderbuffer>>,
    targets: RefCell<[Wp<dyn IFramebuffer>; 3]>,
    pass_texture: RefCell<Wp<dyn ITexture>>,
}

impl Default for LifecycleRenderer {
    fn default() -> Self {
        LifecycleRenderer {
            failure: Cell::new(Failure::None),
            inits: Cell::new(0),
            begins: Cell::new(0),
            fake_begins: Cell::new(0),
            unbinds: Rc::new(Cell::new(0)),
            renderbuffer: RefCell::new(Wp::null()),
            targets: RefCell::new([Wp::null(), Wp::null(), Wp::null()]),
            pass_texture: RefCell::new(Wp::null()),
        }
    }
}

impl Object for LifecycleRenderer {}
hyperwm_utils::impl_castable!(LifecycleRenderer: dyn IRendererImpl);

impl LifecycleRenderer {
    /// `retain_pass_state`.
    fn retain_pass_state(&self, r: &Renderer, ctx: &RenderContext, damage: &Region) {
        assert!(ctx.active());
        assert!(ctx.data.borrow().damage.empty());
        assert!(ctx.data.borrow().final_damage.empty());
        {
            let mut data = ctx.data.borrow_mut();
            data.current_fb = as_fb(&lifecycle_framebuffer());
            data.main_fb = as_fb(&lifecycle_framebuffer());
            data.out_fb = as_fb(&lifecycle_framebuffer());
            *self.targets.borrow_mut() = [
                data.current_fb.downgrade(),
                data.main_fb.downgrade(),
                data.out_fb.downgrade(),
            ];
        }
        let texture = test_texture(true);
        *self.pass_texture.borrow_mut() = texture.downgrade();
        ctx.pass.add(upcast!(
            make_unique(TexPassElement::new(TexRenderData {
                tex: texture,
                ..TexRenderData::default()
            })),
            dyn IPassElement
        ));
        r.set_damage(ctx, damage, None);
    }
}

#[allow(clippy::too_many_arguments)]
impl IRendererImpl for LifecycleRenderer {
    fn type_(&self) -> RendererType {
        RendererType::Gl
    }
    fn end_render(&self, _: &Renderer, _: Option<Box<dyn FnOnce()>>) -> RenderResult {
        RenderResult::default()
    }
    fn create_sync_fd_manager(&self, _: &Renderer) -> Up<dyn ISyncFdManager> {
        Up::null()
    }
    fn element_renderer(&self, _: &Renderer) -> Wp<dyn IElementRenderer> {
        Wp::null()
    }
    fn create_stencil_texture(&self, _: &Renderer, w: i32, h: i32) -> Sp<dyn ITexture> {
        let texture = test_texture(true);
        texture
            .texture_base()
            .size
            .set(Vector2D::new(w as f64, h as f64));
        texture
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
        as_fb(&lifecycle_framebuffer())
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
        r: &Renderer,
        ctx: &RenderContext,
        buffer: Sp<dyn IBuffer>,
        format: u32,
    ) -> bool {
        self.inits.set(self.inits.get() + 1);
        assert!(ctx.active());
        assert_eq!(format, DRM_FORMAT_XRGB8888);
        let rb = make_shared(LifecycleRenderbuffer {
            base: RenderbufferBase::new(buffer, format),
            unbinds: self.unbinds.clone(),
        });
        rb.base.framebuffer.set(as_fb(&lifecycle_framebuffer()));
        rb.base.good.set(true);
        let rb: Sp<dyn IRenderbuffer> = upcast!(rb, dyn IRenderbuffer);
        ctx.current_renderbuffer.set(rb.clone());
        *self.renderbuffer.borrow_mut() = rb.downgrade();
        if self.failure.get() != Failure::InitBuffer {
            return true;
        }
        // Fail with partial state retained so the production cleanup must release it.
        self.retain_pass_state(r, ctx, &region(1.0, 2.0, 3.0, 4.0));
        false
    }

    fn begin_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        _: &MonitorSp,
        damage: &mut Region,
        _: bool,
    ) -> bool {
        self.begins.set(self.begins.get() + 1);
        self.retain_pass_state(r, ctx, damage);
        if self.failure.get() == Failure::BeginThrow {
            panic!("Injected render begin exception");
        }
        self.failure.get() != Failure::BeginFalse
    }

    fn begin_full_fake_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        _: &MonitorSp,
        damage: &mut Region,
        fb: Sp<dyn IFramebuffer>,
        simple: bool,
    ) -> bool {
        self.fake_begins.set(self.fake_begins.get() + 1);
        if simple {
            assert_eq!(ctx.data.borrow().fb_size, fb.framebuffer_base().size.get());
        } else {
            assert_eq!(
                ctx.data.borrow().projection_type,
                RenderProjectionType::Monitor
            );
        }
        assert!(!ctx.current_buffer.valid());
        assert!(!ctx.swapchain_acquired.get());
        self.retain_pass_state(r, ctx, damage);
        ctx.data.borrow_mut().out_fb = fb.clone();
        self.targets.borrow_mut()[2] = fb.downgrade();
        if self.failure.get() == Failure::FullFakeThrow {
            panic!("Injected full-fake begin exception");
        }
        self.failure.get() != Failure::FullFakeFalse
    }
}

/// Serves every option at its default (`all_config_values()`), as a
/// config manager with the defaults would.
fn serve_options() -> HashMap<String, ConfigSlotRef> {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

/// `RenderLifecycleTest`.
struct RenderLifecycleTest {
    monitor: MonitorSp,
    allocator: Sp<LifecycleAllocator>,
    options: HashMap<String, ConfigSlotRef>,
    // Dropped last.
    buffer_test: BufferTest,
}

impl RenderLifecycleTest {
    /// `SetUp`.
    fn set_up() -> RenderLifecycleTest {
        let buffer_test = BufferTest::set_up();
        // the renderer is the lifecycle renderer.
        set_dmabuf_importer(None);
        G_RENDERER.set(make_unique(Renderer::new(upcast!(
            make_unique(LifecycleRenderer::default()),
            dyn IRendererImpl
        ))));
        if let Some(ticker) = G_RENDERER.pin().cursor_ticker.borrow().as_ref() {
            let _ = ticker.timer_update(0);
        }
        let options = serve_options();

        let output = make_shared(LifecycleOutput::default());
        output.base.name.set("render-lifecycle-test".to_string());
        output.base.state.set_format(DRM_FORMAT_XRGB8888);
        let allocator = make_shared(LifecycleAllocator::default());
        let swapchain = Swapchain::create(upcast!(allocator.clone(), dyn IAllocator), Sp::null());
        assert!(swapchain.reconfigure(&SwapchainOptions {
            length: 3,
            size: Vector2D::new(64.0, 48.0),
            format: DRM_FORMAT_XRGB8888,
            ..SwapchainOptions::default()
        }));
        output.base.swapchain.set(swapchain);
        let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
        monitor.self_.set(monitor.downgrade());
        let size = Vector2D::new(64.0, 48.0);
        monitor.size.set(size);
        monitor.pixel_size.set(size);
        monitor.transformed_size.set(size);

        RenderLifecycleTest {
            monitor,
            allocator,
            options,
            buffer_test,
        }
    }

    fn renderer(&self) -> hyperwm_utils::memory::Pinned<Renderer> {
        let _ = &self.buffer_test;
        G_RENDERER.pin()
    }

    fn lifecycle(&self) -> hyperwm_utils::memory::Pinned<LifecycleRenderer> {
        let renderer = G_RENDERER.pin();
        let backend: Wp<dyn IRendererImpl> = renderer.backend.downgrade();
        hyperwm_utils::memory::dynamic_pointer_cast::<LifecycleRenderer, _>(&backend).pin()
    }

    /// Sets a served option's value.
    fn set_option(&self, name: &str, value: ConfigData) {
        self.options[name].set_data(value);
    }

    /// The `n`th buffer the allocator handed out.
    fn allocated(&self, n: usize) -> Sp<dyn IBuffer> {
        self.allocator.buffers.borrow()[n].clone()
    }

    /// The output's swapchain's next buffer.
    fn next_buffer(&self) -> Sp<dyn IBuffer> {
        self.monitor
            .output
            .get()
            .output_base()
            .swapchain
            .get()
            .next(None)
    }

    /// `expect_clean`.
    fn expect_clean(&self) {
        let renderer = self.renderer();
        let ctx = renderer.context();
        assert!(!ctx.active());
        assert!(!ctx.current_buffer.valid());
        assert!(!ctx.current_renderbuffer.valid());
        assert!(!ctx.swapchain_acquired.get());
        {
            let data = ctx.data.borrow();
            assert!(!data.monitor.valid());
            assert!(!data.current_fb.valid());
            assert!(!data.main_fb.valid());
            assert!(!data.out_fb.valid());
            assert!(data.damage.empty());
            assert!(data.final_damage.empty());
        }
        let lifecycle = self.lifecycle();
        assert!(lifecycle.renderbuffer.borrow().expired());
        assert!(lifecycle.pass_texture.borrow().expired());
        for target in lifecycle.targets.borrow().iter() {
            assert!(target.expired());
        }
    }
}

impl Drop for RenderLifecycleTest {
    /// `TearDown`.
    fn drop(&mut self) {
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.abort_render();
        }
        self.monitor = Sp::null();
        self.allocator = Sp::null();
        set_populate_hook(None);
        flush_caches();
    }
}

/// The payload of `StopRender`.
struct StopRender;

#[test]
fn render_lifecycle_test_isolated_blur_selection_never_reads_or_completes_monitor_blur() {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources();
    let monitor_texture = monitor_resources.pin().blur_fb.get_texture();
    assert!(monitor_texture.valid());
    t.monitor.blur_fb_dirty.set(true);
    t.monitor.blur_fb_should_render.set(true);
    let framebuffer = lifecycle_framebuffer();
    let resources = make_shared(SceneResources::new_isolated(as_fb(&framebuffer), None));
    let renderer = t.renderer();
    let ctx = renderer.context();
    assert!(ctx.begin(resources.clone()));
    ctx.data.borrow_mut().monitor = t.monitor.downgrade();

    assert!(!renderer.get_blur_texture(ctx).valid());
    assert!(resources.prepare(
        &Vector2D::new(64.0, 48.0),
        DRM_FORMAT_XRGB8888,
        Default::default()
    ));
    assert!(!renderer.get_blur_texture(ctx).valid());
    resources.set_blur_queued(true);
    resources.complete_pre_blur();
    assert!(renderer.get_blur_texture(ctx) == framebuffer.get_texture());
    assert!(renderer.get_blur_texture(ctx) != monitor_texture);
    assert!(!resources.blur_dirty());
    assert!(!resources.blur_queued());
    assert!(t.monitor.blur_fb_dirty.get());
    assert!(t.monitor.blur_fb_should_render.get());
    resources.set_blur_dirty(true);
    assert!(!renderer.get_blur_texture(ctx).valid());
    assert!(monitor_resources.pin().blur_fb.get_texture() == monitor_texture);
}

#[test]
fn render_lifecycle_test_isolated_draw_scopes_do_not_write_back_monitor_flags() {
    let t = RenderLifecycleTest::set_up();
    let resources = make_shared(SceneResources::new_isolated(
        as_fb(&lifecycle_framebuffer()),
        None,
    ));
    let renderer = t.renderer();
    let ctx = renderer.context();
    assert!(ctx.begin(resources.clone()));
    ctx.data.borrow_mut().monitor = t.monitor.downgrade();
    for initial in [false, true] {
        t.monitor.blur_fb_dirty.set(initial);
        t.monitor.blur_fb_should_render.set(initial);
        resources.set_blur_queued(initial);
        {
            let _outer = ctx.save_draw_state();
            resources.set_blur_queued(!initial);
            {
                let _inner = ctx.save_draw_state();
                resources.set_blur_queued(initial);
                t.monitor.blur_fb_dirty.set(!initial);
                t.monitor.blur_fb_should_render.set(!initial);
            }
            assert_eq!(resources.blur_queued(), !initial, "{initial}");
            assert_eq!(t.monitor.blur_fb_dirty.get(), !initial, "{initial}");
            assert_eq!(t.monitor.blur_fb_should_render.get(), !initial, "{initial}");
        }
        assert_eq!(resources.blur_queued(), initial, "{initial}");
        assert_eq!(t.monitor.blur_fb_dirty.get(), !initial, "{initial}");
        assert_eq!(t.monitor.blur_fb_should_render.get(), !initial, "{initial}");
    }
}

#[test]
fn render_lifecycle_test_default_render_begin_selects_actual_monitor_resource_adapter() {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources();
    let mut damage = region(0.0, 0.0, 64.0, 48.0);
    let renderer = t.renderer();
    assert!(renderer.begin_render(
        &t.monitor,
        &mut damage,
        RenderMode::ToBuffer,
        upcast!(
            make_shared(LifecycleBuffer::default()),
            dyn ICompositorBuffer
        ),
        Sp::null(),
        false,
        &RenderOptions::default(),
        None,
    ));
    let ctx = renderer.context();
    assert!(ctx.scene_resources() == monitor_resources.pin().scene_resources());
    assert!(ctx.scene_resources().valid());
    assert!(!ctx.scene_resources().isolated());
    assert!(ctx.scene_resources().blur_framebuffer() == monitor_resources.pin().blur_fb);
    assert!(renderer.get_blur_texture(ctx) == monitor_resources.pin().blur_fb.get_texture());
    t.monitor.blur_fb_dirty.set(true);
    t.monitor.blur_fb_should_render.set(true);
    {
        let _scope = ctx.save_draw_state();
        ctx.scene_resources().complete_pre_blur();
        assert!(!t.monitor.blur_fb_dirty.get());
        assert!(!t.monitor.blur_fb_should_render.get());
    }
    assert!(!t.monitor.blur_fb_dirty.get());
    assert!(t.monitor.blur_fb_should_render.get());
}

#[test]
fn render_lifecycle_test_unselected_context_retains_legacy_monitor_blur_and_queue_restoration() {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources();
    let renderer = t.renderer();
    let ctx = renderer.context();
    assert!(ctx.begin(Sp::null()));
    assert!(!renderer.get_blur_texture(ctx).valid());
    ctx.data.borrow_mut().monitor = t.monitor.downgrade();
    assert!(renderer.get_blur_texture(ctx) == monitor_resources.pin().blur_fb.get_texture());
    for queued in [false, true] {
        t.monitor.blur_fb_dirty.set(true);
        t.monitor.blur_fb_should_render.set(queued);
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _scope = ctx.save_draw_state();
            t.monitor.blur_fb_should_render.set(!queued);
            t.monitor.blur_fb_dirty.set(false);
            ctx.data.borrow_mut().monitor = Wp::null();
            panic!("Injected legacy draw exception");
        }));
        assert!(result.is_err());
        assert!(
            ctx.data.borrow().monitor == t.monitor.downgrade(),
            "{queued}"
        );
        assert_eq!(t.monitor.blur_fb_should_render.get(), queued);
        assert!(!t.monitor.blur_fb_dirty.get(), "{queued}");
    }
}

#[test]
fn render_lifecycle_test_isolated_pre_blur_marker_uses_prepared_dirty_allocation_before_queue_or_contents()
 {
    let t = RenderLifecycleTest::set_up();
    t.set_option("decoration:blur:enabled", ConfigData::Bool(true));
    t.set_option("decoration:blur:new_optimizations", ConfigData::Bool(true));
    t.set_option("decoration:blur:xray", ConfigData::Bool(true));
    assert!(t.monitor.resources().pin().blur_fb.get_texture().valid());
    t.monitor.blur_fb_dirty.set(true);
    t.monitor.blur_fb_should_render.set(true);
    let legacy = RenderContext::new();
    assert!(legacy.begin(Sp::null()));
    legacy.data.borrow_mut().monitor = t.monitor.downgrade();
    let resources = make_shared(SceneResources::new_isolated(
        as_fb(&lifecycle_framebuffer()),
        None,
    ));
    let renderer = t.renderer();
    let ctx = renderer.context();
    assert!(ctx.begin(resources.clone()));
    ctx.data.borrow_mut().monitor = t.monitor.downgrade();

    assert!(renderer.pre_blur_queued_ctx(&legacy));
    assert!(!renderer.pre_blur_queued_ctx(ctx));
    assert!(!renderer.should_use_new_blur_optimizations(ctx, Sp::null(), Sp::null()));
    assert!(resources.prepare(
        &Vector2D::new(64.0, 48.0),
        DRM_FORMAT_XRGB8888,
        Default::default()
    ));
    assert!(!resources.blur_queued());
    assert!(!renderer.get_blur_texture(ctx).valid());
    assert!(renderer.pre_blur_queued_ctx(ctx));
    assert!(renderer.should_use_new_blur_optimizations(ctx, Sp::null(), Sp::null()));

    t.set_option("decoration:blur:new_optimizations", ConfigData::Bool(false));
    assert!(!renderer.pre_blur_queued_ctx(&legacy));
    assert!(renderer.pre_blur_queued_ctx(ctx));
    t.set_option("decoration:blur:new_optimizations", ConfigData::Bool(true));
    t.monitor.blur_fb_should_render.set(false);
    assert!(!renderer.pre_blur_queued_ctx(&legacy));
    assert!(renderer.pre_blur_queued_ctx(ctx));
    t.monitor.blur_fb_should_render.set(true);
    t.monitor.blur_fb_dirty.set(false);
    assert!(!renderer.pre_blur_queued_ctx(&legacy));
    assert!(renderer.pre_blur_queued_ctx(ctx));
    t.monitor.blur_fb_dirty.set(true);
    t.set_option("decoration:blur:enabled", ConfigData::Bool(false));
    assert!(!renderer.pre_blur_queued_ctx(&legacy));
    assert!(!renderer.pre_blur_queued_ctx(ctx));
    t.set_option("decoration:blur:enabled", ConfigData::Bool(true));

    resources.complete_pre_blur();
    resources.set_blur_queued(true);
    assert!(!renderer.pre_blur_queued_ctx(ctx));
    resources.set_blur_dirty(true);
    assert!(renderer.pre_blur_queued_ctx(ctx));
    assert!(!resources.prepare(
        &Vector2D::new(0.0, 48.0),
        DRM_FORMAT_XRGB8888,
        Default::default()
    ));
    assert!(!renderer.pre_blur_queued_ctx(ctx));
    assert!(!renderer.should_use_new_blur_optimizations(ctx, Sp::null(), Sp::null()));
    assert!(renderer.pre_blur_queued_ctx(&legacy));
}

#[test]
fn render_lifecycle_test_missing_isolated_blur_source_never_falls_back_to_monitor_framebuffer() {
    let t = RenderLifecycleTest::set_up();
    let monitor_framebuffer = t.monitor.resources().pin().blur_fb.clone();
    assert!(monitor_framebuffer.get_texture().valid());
    t.monitor.blur_fb_dirty.set(true);
    t.monitor.blur_fb_should_render.set(true);
    let framebuffer = lifecycle_framebuffer();
    let resources = make_shared(SceneResources::new_isolated(as_fb(&framebuffer), None));
    let renderer = t.renderer();
    let ctx = renderer.context();
    assert!(ctx.begin(resources.clone()));
    ctx.data.borrow_mut().monitor = t.monitor.downgrade();
    assert!(!ctx.data.borrow().current_fb.valid());
    let damage = region(0.0, 0.0, 64.0, 48.0);
    assert!(
        !renderer
            .blur_main_framebuffer(ctx, 1.0, &damage, &BlurContext::default())
            .valid()
    );
    assert!(resources.prepare(
        &Vector2D::new(64.0, 48.0),
        DRM_FORMAT_XRGB8888,
        Default::default()
    ));
    resources.set_blur_queued(true);
    assert!(
        !renderer
            .blur_main_framebuffer(ctx, 1.0, &damage, &BlurContext::default())
            .valid()
    );
    renderer.pre_blur_for_current_monitor(ctx, &damage);
    assert!(resources.blur_dirty());
    assert!(resources.blur_queued());
    assert!(!resources.blur_texture().valid());
    assert!(t.monitor.blur_fb_dirty.get());
    assert!(t.monitor.blur_fb_should_render.get());

    resources.complete_pre_blur();
    assert!(
        renderer.blur_main_framebuffer(ctx, 1.0, &damage, &BlurContext::default())
            == as_fb(&framebuffer)
    );
    assert!(as_fb(&framebuffer) != monitor_framebuffer);
    resources.set_blur_dirty(true);
    assert!(
        !renderer
            .blur_main_framebuffer(ctx, 1.0, &damage, &BlurContext::default())
            .valid()
    );
}

#[test]
fn render_lifecycle_test_isolated_begin_uses_full_target_damage_and_preserves_monitor_resources() {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources().pin();
    let mirror_framebuffer = monitor_resources.mirror_fb();
    let mirror_texture = mirror_framebuffer.get_texture();
    assert!(mirror_texture.valid());
    monitor_resources.mirror_tex.set(test_texture(true));
    let mirror_attachment = monitor_resources.mirror_tex.get();
    let monitor_blur_texture = monitor_resources.blur_fb.get_texture();
    t.monitor.damage.set_size(&t.monitor.transformed_size.get());
    t.monitor.damage.rotate();
    t.monitor.damage.damage_box(&CBox::new(1.0, 2.0, 3.0, 4.0));
    let output_buffer: Sp<dyn IBuffer> =
        upcast!(make_shared(LifecycleBuffer::default()), dyn IBuffer);
    t.monitor
        .output
        .get()
        .output_base()
        .state
        .set_buffer(output_buffer.clone());

    for mode in [
        RenderMode::FullFake,
        RenderMode::ToBuffer,
        RenderMode::ToBufferReadOnly,
    ] {
        for stale in [false, true] {
            let trace = format!("{mode:?} {stale}");
            monitor_resources.mark_mirror_fb_updated();
            if stale {
                monitor_resources.mark_mirror_fb_stale_damage(&region(5.0, 6.0, 7.0, 8.0));
            }
            let mirror_damage = monitor_resources.pending_mirror_fb_damage();
            t.monitor.blur_fb_dirty.set(!stale);
            t.monitor.blur_fb_should_render.set(stale);
            let expect_monitor_unchanged = || {
                assert!(monitor_resources.has_mirror_fb(), "{trace}");
                assert!(mirror_framebuffer.is_allocated(), "{trace}");
                assert!(
                    mirror_framebuffer.get_texture() == mirror_texture,
                    "{trace}"
                );
                assert!(
                    monitor_resources.mirror_tex.get() == mirror_attachment,
                    "{trace}"
                );
                let pending = monitor_resources.pending_mirror_fb_damage();
                assert_eq!(
                    pending.get_extents(),
                    mirror_damage.get_extents(),
                    "{trace}"
                );
                assert!(
                    monitor_resources.blur_fb.get_texture() == monitor_blur_texture,
                    "{trace}"
                );
                assert_eq!(t.monitor.blur_fb_dirty.get(), !stale, "{trace}");
                assert_eq!(t.monitor.blur_fb_should_render.get(), stale, "{trace}");
                assert_eq!(
                    t.monitor.damage.get_buffer_damage(1).get_extents(),
                    CBox::new(1.0, 2.0, 3.0, 4.0),
                    "{trace}"
                );
                assert!(
                    t.monitor.output.get().output_base().state.state().buffer == output_buffer,
                    "{trace}"
                );
            };

            let private_framebuffer = lifecycle_framebuffer();
            let resources = make_shared(SceneResources::new_isolated(
                as_fb(&private_framebuffer),
                None,
            ));
            assert!(resources.prepare(
                &Vector2D::new(16.0, 12.0),
                DRM_FORMAT_XRGB8888,
                Default::default()
            ));
            resources.complete_pre_blur();
            resources.set_blur_queued(true);
            let mut target = if mode == RenderMode::FullFake {
                lifecycle_framebuffer()
            } else {
                Sp::null()
            };
            let buffer: Sp<dyn ICompositorBuffer> = if mode == RenderMode::FullFake {
                Sp::null()
            } else {
                upcast!(
                    make_shared(LifecycleBuffer::default()),
                    dyn ICompositorBuffer
                )
            };
            assert!(
                !target.valid()
                    || target.alloc(
                        if stale { 96 } else { 16 },
                        if stale { 72 } else { 12 },
                        DEFAULT_ALLOC_FORMAT
                    )
            );
            let target_damage = CBox::from_pos_size(
                Vector2D::default(),
                if target.valid() {
                    target.base.size.get()
                } else {
                    t.monitor.transformed_size.get()
                },
            );
            let options = RenderOptions {
                scene_resources: resources.clone(),
                ..RenderOptions::default()
            };
            let mut damage = region(2.0, 3.0, 4.0, 5.0);
            let renderer = t.renderer();
            let target_fb: Sp<dyn IFramebuffer> = if target.valid() {
                as_fb(&target)
            } else {
                Sp::null()
            };
            assert!(
                renderer.begin_render(
                    &t.monitor,
                    &mut damage,
                    mode,
                    buffer.clone(),
                    target_fb,
                    target.valid(),
                    &options,
                    None
                ),
                "{trace}"
            );
            let ctx = renderer.context();
            assert!(ctx.scene_resources() == resources, "{trace}");
            assert!(ctx.read_only_effects(), "{trace}");
            assert_eq!(ctx.mode.get(), mode, "{trace}");
            assert!(!ctx.swapchain_acquired.get(), "{trace}");
            assert!(ctx.current_buffer.get() == buffer, "{trace}");
            assert_eq!(damage.get_extents(), target_damage, "{trace}");
            assert_eq!(
                ctx.data.borrow().damage.get_extents(),
                target_damage,
                "{trace}"
            );
            assert_eq!(
                ctx.data.borrow().final_damage.get_extents(),
                target_damage,
                "{trace}"
            );
            assert_eq!(
                private_framebuffer.base.size.get(),
                t.monitor.transformed_size.get(),
                "{trace}"
            );
            assert_eq!(
                private_framebuffer.base.drm_format.get(),
                monitor_resources
                    .blur_fb
                    .framebuffer_base()
                    .drm_format
                    .get(),
                "{trace}"
            );
            assert!(
                private_framebuffer.image_description()
                    == monitor_resources.blur_fb.image_description(),
                "{trace}"
            );
            assert!(
                renderer.work_buffer_image_description(ctx)
                    == t.monitor.work_buffer_image_description(),
                "{trace}"
            );
            assert!(resources.can_precompute_blur(), "{trace}");
            assert!(resources.blur_dirty(), "{trace}");
            assert!(!resources.blur_queued(), "{trace}");
            assert!(!resources.blur_texture().valid(), "{trace}");
            expect_monitor_unchanged();

            target = Sp::null();
            let _ = &target;
            renderer.abort_render();
            drop(renderer);
            t.expect_clean();
            assert!(!t.renderer().context().scene_resources().valid(), "{trace}");
            expect_monitor_unchanged();
        }
    }
    assert!(t.next_buffer() == t.allocated(1));
}

#[test]
fn render_lifecycle_test_isolated_begin_rejects_unsafe_modes_and_missing_external_destinations() {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources().pin();
    let mirror_framebuffer = monitor_resources.mirror_fb();
    let mirror_texture = mirror_framebuffer.get_texture();
    monitor_resources.mark_mirror_fb_updated();
    monitor_resources.mark_mirror_fb_stale_damage(&region(5.0, 6.0, 7.0, 8.0));
    t.monitor.blur_fb_dirty.set(false);
    t.monitor.blur_fb_should_render.set(true);
    let resources = make_shared(SceneResources::new_isolated(
        as_fb(&lifecycle_framebuffer()),
        None,
    ));
    assert!(resources.prepare(
        &Vector2D::new(16.0, 12.0),
        DRM_FORMAT_XRGB8888,
        Default::default()
    ));
    resources.complete_pre_blur();
    resources.set_blur_queued(true);
    let private_texture = resources.blur_texture();
    let options = RenderOptions {
        scene_resources: resources.clone(),
        ..RenderOptions::default()
    };
    let target = lifecycle_framebuffer();
    assert!(target.alloc(16, 12, DEFAULT_ALLOC_FORMAT));
    let buffer: Sp<dyn ICompositorBuffer> = upcast!(
        make_shared(LifecycleBuffer::default()),
        dyn ICompositorBuffer
    );

    for mode in [
        RenderMode::Normal,
        RenderMode::FullFake,
        RenderMode::ToBuffer,
        RenderMode::ToBufferReadOnly,
    ] {
        let mut damage = region(2.0, 3.0, 4.0, 5.0);
        // NORMAL is forbidden even with both destinations. Other modes receive
        // only the wrong destination type, so they must not acquire a swapchain.
        let renderer = t.renderer();
        assert!(
            !renderer.begin_render(
                &t.monitor,
                &mut damage,
                mode,
                if mode == RenderMode::Normal || mode == RenderMode::FullFake {
                    buffer.clone()
                } else {
                    Sp::null()
                },
                if mode == RenderMode::FullFake {
                    Sp::null()
                } else {
                    as_fb(&target)
                },
                false,
                &options,
                None
            ),
            "{mode:?}"
        );
        drop(renderer);
        t.expect_clean();
        assert!(!t.renderer().context().scene_resources().valid());
        assert_eq!(damage.get_extents(), CBox::new(2.0, 3.0, 4.0, 5.0));
        assert!(resources.blur_texture() == private_texture);
        assert!(!resources.blur_dirty());
        assert!(resources.blur_queued());
        assert!(mirror_framebuffer.is_allocated());
        assert!(mirror_framebuffer.get_texture() == mirror_texture);
        assert_eq!(
            monitor_resources.pending_mirror_fb_damage().get_extents(),
            CBox::new(5.0, 6.0, 7.0, 8.0)
        );
        assert!(!t.monitor.blur_fb_dirty.get());
        assert!(t.monitor.blur_fb_should_render.get());
    }
    let lifecycle = t.lifecycle();
    assert_eq!(lifecycle.inits.get(), 0);
    assert_eq!(lifecycle.begins.get(), 0);
    assert_eq!(lifecycle.fake_begins.get(), 0);
    assert!(t.next_buffer() == t.allocated(1));
}

#[test]
fn render_lifecycle_test_explicit_scene_begin_routes_preblur_and_all_scratch_without_changing_monitor_state()
 {
    let t = RenderLifecycleTest::set_up();
    let mut icc = default_srgb_image_description().pin().value().clone();
    icc.icc.present = true;
    let descriptor = SceneBufferDescription {
        format: DRM_FORMAT_ARGB8888,
        image_description: default_srgb_image_description(),
    };
    let resources = make_shared(SceneResources::new_isolated(
        as_fb(&lifecycle_framebuffer()),
        Some(descriptor.clone()),
    ));
    let target = lifecycle_framebuffer();
    assert!(target.alloc(32, 24, descriptor.format));
    target.set_image_description(descriptor.image_description.clone());

    for monitor_description in [
        default_hdr_image_description(),
        ImageDescription::from_data(&icc),
    ] {
        t.monitor.image_description.set(monitor_description.clone());
        t.monitor
            .output
            .get()
            .output_base()
            .state
            .set_format(DRM_FORMAT_XRGB2101010);
        let monitor_resources = t.monitor.resources().pin();
        let monitor_work_desc = t.monitor.work_buffer_image_description();
        let monitor_blur = monitor_resources.blur_fb.get_texture();
        let mirror_framebuffer = monitor_resources.mirror_fb();
        let mirror_texture = mirror_framebuffer.get_texture();
        let mirror = test_texture(true);
        monitor_resources.mirror_tex.set(mirror.clone());
        monitor_resources.mark_mirror_fb_updated();
        monitor_resources.mark_mirror_fb_stale_damage(&region(5.0, 6.0, 7.0, 8.0));
        t.monitor.blur_fb_dirty.set(false);
        t.monitor.blur_fb_should_render.set(true);
        t.monitor.damage.set_size(&t.monitor.transformed_size.get());
        t.monitor.damage.rotate();

        // Fill both pools with attached monitor-format buffers so explicit
        // acquisition must also exercise reuse across a format change.
        for size in [None, Some(Vector2D::new(16.0, 12.0))] {
            let mut held = Vec::new();
            for _ in 0..8 {
                let work = match size {
                    Some(size) => monitor_resources.get_unused_work_buffer_size(&size),
                    None => monitor_resources.get_unused_work_buffer(),
                };
                assert!(work.valid());
                work.enable_mirror(mirror.clone());
                held.push(work);
            }
        }

        let mut damage = region(1.0, 2.0, 3.0, 4.0);
        let options = RenderOptions {
            scene_resources: resources.clone(),
            ..RenderOptions::default()
        };
        let renderer = t.renderer();
        assert!(renderer.begin_render(
            &t.monitor,
            &mut damage,
            RenderMode::FullFake,
            Sp::null(),
            as_fb(&target),
            false,
            &options,
            None
        ));
        let ctx = renderer.context();
        assert!(ctx.read_only_effects());
        assert_eq!(damage.get_extents(), CBox::new(0.0, 0.0, 64.0, 48.0));
        assert!(renderer.work_buffer_image_description(ctx) == descriptor.image_description);
        assert_eq!(
            resources.blur_framebuffer().framebuffer_base().size.get(),
            t.monitor.transformed_size.get()
        );
        assert_eq!(
            resources
                .blur_framebuffer()
                .framebuffer_base()
                .drm_format
                .get(),
            descriptor.format
        );
        assert!(resources.blur_framebuffer().image_description() == descriptor.image_description);
        assert!(!resources.blur_texture().valid());

        for size in [None, Some(Vector2D::new(16.0, 12.0))] {
            let work = renderer.get_work_buffer(ctx, size);
            assert!(work.valid());
            assert_eq!(
                work.framebuffer_base().size.get(),
                size.unwrap_or(t.monitor.transformed_size.get())
            );
            assert_eq!(work.framebuffer_base().drm_format.get(), descriptor.format);
            assert!(work.image_description() == descriptor.image_description);
            assert!(!work.get_mirror_texture().valid());
            if size.is_some() {
                assert!(!work.get_stencil_tex().valid());
            } else {
                assert!(work.get_stencil_tex() == monitor_resources.stencil_tex);
            }
            assert!(monitor_resources.stencil_tex.valid());
            assert_eq!(
                monitor_resources.stencil_tex.texture_base().size.get(),
                t.monitor.transformed_size.get()
            );
        }
        assert!(
            !renderer
                .get_work_buffer(ctx, Some(Vector2D::new(0.0, 12.0)))
                .valid()
        );
        resources.complete_pre_blur();
        assert!(resources.blur_texture().valid());
        assert!(
            resources
                .blur_texture()
                .texture_base()
                .image_description
                .get()
                == descriptor.image_description
        );
        renderer.abort_render();

        assert!(ctx.begin(monitor_resources.scene_resources()));
        ctx.data.borrow_mut().monitor = t.monitor.downgrade();
        assert!(renderer.work_buffer_image_description(ctx) == monitor_work_desc);
        for size in [None, Some(Vector2D::new(16.0, 12.0))] {
            let work = renderer.get_work_buffer(ctx, size);
            assert!(work.valid());
            assert_eq!(
                work.framebuffer_base().drm_format.get(),
                DRM_FORMAT_XRGB2101010
            );
            assert!(work.image_description() == monitor_work_desc);
            assert!(work.get_mirror_texture() == mirror);
        }
        ctx.reset();
        assert!(renderer.work_buffer_image_description(ctx) == linear_image_description());
        assert!(t.monitor.image_description.get() == monitor_description);
        assert!(monitor_resources.blur_fb.get_texture() == monitor_blur);
        assert!(monitor_resources.blur_fb.image_description() == monitor_work_desc);
        assert!(!t.monitor.blur_fb_dirty.get());
        assert!(t.monitor.blur_fb_should_render.get());
        assert!(!t.monitor.damage.has_changed());
        assert!(monitor_resources.mirror_tex.get() == mirror);
        assert!(mirror_framebuffer.get_texture() == mirror_texture);
        assert_eq!(
            monitor_resources.pending_mirror_fb_damage().get_extents(),
            CBox::new(5.0, 6.0, 7.0, 8.0)
        );
    }
}

#[test]
fn render_lifecycle_test_invalid_explicit_scene_descriptor_fails_begin_and_scratch_without_monitor_fallback()
 {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources().pin();
    let monitor_blur = monitor_resources.blur_fb.get_texture();
    let mirror_framebuffer = monitor_resources.mirror_fb();
    let mirror_texture = mirror_framebuffer.get_texture();
    monitor_resources.mark_mirror_fb_updated();
    t.monitor.blur_fb_dirty.set(false);
    t.monitor.blur_fb_should_render.set(true);
    let target = lifecycle_framebuffer();
    assert!(target.alloc(32, 24, DEFAULT_ALLOC_FORMAT));

    for descriptor in [
        SceneBufferDescription {
            format: DRM_FORMAT_INVALID,
            image_description: default_srgb_image_description(),
        },
        SceneBufferDescription {
            format: DRM_FORMAT_ARGB8888,
            image_description: Default::default(),
        },
    ] {
        let resources = make_shared(SceneResources::new_isolated(
            as_fb(&lifecycle_framebuffer()),
            Some(descriptor),
        ));
        let options = RenderOptions {
            scene_resources: resources.clone(),
            ..RenderOptions::default()
        };
        let mut damage = region(1.0, 2.0, 3.0, 4.0);
        let renderer = t.renderer();
        assert!(!renderer.begin_render(
            &t.monitor,
            &mut damage,
            RenderMode::FullFake,
            Sp::null(),
            as_fb(&target),
            false,
            &options,
            None
        ));
        drop(renderer);
        t.expect_clean();
        assert_eq!(damage.get_extents(), CBox::new(1.0, 2.0, 3.0, 4.0));
        assert!(!resources.can_precompute_blur());
        let renderer = t.renderer();
        let ctx = renderer.context();
        assert!(ctx.begin(resources.clone()));
        ctx.data.borrow_mut().monitor = t.monitor.downgrade();
        assert!(!renderer.get_work_buffer(ctx, None).valid());
        assert!(
            !renderer
                .get_work_buffer(ctx, Some(Vector2D::new(16.0, 12.0)))
                .valid()
        );
        ctx.reset();
        assert!(monitor_resources.blur_fb.get_texture() == monitor_blur);
        assert!(mirror_framebuffer.get_texture() == mirror_texture);
        assert!(monitor_resources.pending_mirror_fb_damage().empty());
        assert!(!t.monitor.blur_fb_dirty.get());
        assert!(t.monitor.blur_fb_should_render.get());
    }
    let lifecycle = t.lifecycle();
    assert_eq!(lifecycle.inits.get(), 0);
    assert_eq!(lifecycle.fake_begins.get(), 0);
}

#[test]
fn render_lifecycle_test_failed_isolated_prepare_cleans_context_without_changing_monitor_state() {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources().pin();
    let mirror_framebuffer = monitor_resources.mirror_fb();
    let mirror_texture = mirror_framebuffer.get_texture();
    let blur_texture = monitor_resources.blur_fb.get_texture();
    monitor_resources.mark_mirror_fb_updated();
    monitor_resources.mark_mirror_fb_stale_damage(&region(5.0, 6.0, 7.0, 8.0));
    t.monitor.blur_fb_dirty.set(false);
    t.monitor.blur_fb_should_render.set(true);
    t.monitor.damage.set_size(&t.monitor.transformed_size.get());
    t.monitor.damage.rotate();
    let private_framebuffer = lifecycle_framebuffer();
    let resources = make_shared(SceneResources::new_isolated(
        as_fb(&private_framebuffer),
        None,
    ));
    assert!(resources.prepare(
        &Vector2D::new(16.0, 12.0),
        DRM_FORMAT_XRGB8888,
        Default::default()
    ));
    resources.complete_pre_blur();
    private_framebuffer.fail_allocation.set(true);
    let options = RenderOptions {
        scene_resources: resources.clone(),
        ..RenderOptions::default()
    };
    let target = lifecycle_framebuffer();
    assert!(target.alloc(16, 12, DEFAULT_ALLOC_FORMAT));
    let mut damage = region(2.0, 3.0, 4.0, 5.0);

    let renderer = t.renderer();
    assert!(!renderer.begin_render(
        &t.monitor,
        &mut damage,
        RenderMode::FullFake,
        Sp::null(),
        as_fb(&target),
        true,
        &options,
        None
    ));
    drop(renderer);
    t.expect_clean();
    assert!(!t.renderer().context().scene_resources().valid());
    assert!(!resources.can_precompute_blur());
    assert!(!resources.blur_texture().valid());
    assert!(resources.blur_dirty());
    assert_eq!(damage.get_extents(), CBox::new(2.0, 3.0, 4.0, 5.0));
    assert!(mirror_framebuffer.is_allocated());
    assert!(mirror_framebuffer.get_texture() == mirror_texture);
    assert_eq!(
        monitor_resources.pending_mirror_fb_damage().get_extents(),
        CBox::new(5.0, 6.0, 7.0, 8.0)
    );
    assert!(monitor_resources.blur_fb.get_texture() == blur_texture);
    assert!(!t.monitor.blur_fb_dirty.get());
    assert!(t.monitor.blur_fb_should_render.get());
    assert!(!t.monitor.damage.has_changed());
    let lifecycle = t.lifecycle();
    assert_eq!(lifecycle.inits.get(), 0);
    assert_eq!(lifecycle.fake_begins.get(), 0);
    assert!(t.next_buffer() == t.allocated(1));
}

#[test]
fn render_lifecycle_test_work_buffer_routing_detaches_only_isolated_borrowers_from_actual_pools() {
    let t = RenderLifecycleTest::set_up();
    let monitor_resources = t.monitor.resources().pin();
    monitor_resources.mirror_tex.set(test_texture(true));
    let mirror = monitor_resources.mirror_tex.get();
    let resources = make_shared(SceneResources::new_isolated(
        as_fb(&lifecycle_framebuffer()),
        None,
    ));
    assert!(resources.prepare(
        &Vector2D::new(64.0, 48.0),
        DRM_FORMAT_XRGB8888,
        Default::default()
    ));
    resources.complete_pre_blur();
    resources.set_blur_queued(true);
    let private_texture = resources.blur_texture();
    t.monitor.blur_fb_dirty.set(false);
    t.monitor.blur_fb_should_render.set(true);
    let renderer = t.renderer();
    let ctx = renderer.context();

    for size in [None, Some(Vector2D::new(16.0, 12.0))] {
        let pooled = match size {
            Some(size) => monitor_resources.get_unused_work_buffer_size(&size),
            None => monitor_resources.get_unused_work_buffer(),
        };
        assert!(pooled.valid());
        let original = pooled.downgrade();
        pooled.enable_mirror(mirror.clone());
        drop(pooled);
        for selected in [
            Sp::null(),
            monitor_resources.scene_resources(),
            resources.clone(),
        ] {
            assert!(ctx.begin(selected.clone()));
            ctx.data.borrow_mut().monitor = t.monitor.downgrade();
            let work = renderer.get_work_buffer(ctx, size);
            assert!(work.valid(), "{}", size.is_some());
            assert!(work == original.lock());
            assert_eq!(
                work.framebuffer_base().size.get(),
                size.unwrap_or(t.monitor.transformed_size.get())
            );
            assert!(work.is_allocated());
            if selected == resources {
                assert!(!work.get_mirror_texture().valid());
            } else {
                assert!(work.get_mirror_texture() == mirror);
            }
            assert!(monitor_resources.mirror_tex.get() == mirror);
            assert!(resources.blur_texture() == private_texture);
            assert!(!resources.blur_dirty());
            assert!(resources.blur_queued());
            assert!(!t.monitor.blur_fb_dirty.get());
            assert!(t.monitor.blur_fb_should_render.get());
            drop(work);
            ctx.reset();
        }
    }
    assert!(ctx.begin(resources.clone()));
    ctx.data.borrow_mut().monitor = t.monitor.downgrade();
    assert!(
        !renderer
            .get_work_buffer(ctx, Some(Vector2D::new(0.0, 12.0)))
            .valid()
    );
}

#[test]
fn render_lifecycle_test_isolated_animated_blur_never_damages_monitor_even_in_normal_mode() {
    let t = RenderLifecycleTest::set_up();
    let resources = make_shared(SceneResources::new_isolated(
        as_fb(&lifecycle_framebuffer()),
        None,
    ));
    let renderer = t.renderer();
    let ctx = renderer.context();
    assert!(ctx.begin(resources.clone()));
    ctx.data.borrow_mut().monitor = t.monitor.downgrade();
    ctx.mode.set(RenderMode::Normal);
    assert!(ctx.read_only_effects());
    assert!(!t.monitor.is_mirror());
    t.monitor.damage.set_size(&t.monitor.transformed_size.get());
    t.monitor.damage.rotate();
    t.monitor.blur_fb_dirty.set(false);
    t.monitor.blur_fb_should_render.set(true);
    t.monitor.pending_frame.set(false);
    for precomputed in [false, true] {
        renderer.schedule_frame_for_animated_blur(ctx, &region(1.0, 2.0, 3.0, 4.0), precomputed);
        assert!(!t.monitor.damage.has_changed(), "{precomputed}");
        assert!(
            t.monitor.damage.get_buffer_damage(1).empty(),
            "{precomputed}"
        );
        assert!(!t.monitor.blur_fb_dirty.get(), "{precomputed}");
        assert!(t.monitor.blur_fb_should_render.get(), "{precomputed}");
        assert!(!t.monitor.pending_frame.get(), "{precomputed}");
    }
}

#[test]
fn render_lifecycle_test_monitor_hook_rejects_reentry_and_unwinds_while_allowing_offscreen_capture()
{
    let t = Rc::new(RenderLifecycleTest::set_up());
    G_COMPOSITOR.pin().session_active.set(true);
    t.monitor.scheduled_recalc.set(true);
    t.monitor.pending_frame.set(true);
    t.monitor.damage.set_size(&t.monitor.pixel_size.get());
    t.monitor.damage.damage_box(&CBox::new(1.0, 2.0, 3.0, 4.0));
    let damage = t.monitor.damage.get_buffer_damage(1);
    let buffer: Sp<dyn IBuffer> = upcast!(make_shared(LifecycleBuffer::default()), dyn IBuffer);
    t.monitor
        .output
        .get()
        .output_base()
        .state
        .set_buffer(buffer.clone());

    let callbacks = Rc::new(Cell::new(0));
    let expected_callbacks = Rc::new(Cell::new(0));
    let listener = {
        let (t, callbacks, expected_callbacks, buffer) = (
            t.clone(),
            callbacks.clone(),
            expected_callbacks.clone(),
            buffer.clone(),
        );
        let damage_extents = damage.get_extents();
        bus()
            .events
            .render
            .pre_checks
            .listen(move |monitor: &MonitorSp| {
                callbacks.set(callbacks.get() + 1);
                // Bound recursion if the production guard regresses, before reaching GPU code.
                if callbacks.get() != expected_callbacks.get() {
                    std::panic::panic_any(StopRender);
                }
                let r = G_RENDERER.pin();
                assert!(*monitor == t.monitor);
                assert!(!r.context().active());
                assert!(!monitor.rendering_active.get());
                r.render_monitor(monitor);
                assert_eq!(callbacks.get(), expected_callbacks.get());
                t.expect_clean();
                assert!(monitor.scheduled_recalc.get());
                assert!(monitor.pending_frame.get());
                assert!(!monitor.rendering_active.get());
                assert_eq!(
                    monitor.damage.get_buffer_damage(1).get_extents(),
                    damage_extents
                );
                assert!(monitor.output.get().output_base().state.state().buffer == buffer);
                assert_eq!(t.lifecycle().inits.get(), 0);
                assert_eq!(t.lifecycle().begins.get(), 0);

                // PRE/POST hooks may still capture offscreen between render sessions.
                let fb = lifecycle_framebuffer();
                assert!(fb.alloc(16, 12, DEFAULT_ALLOC_FORMAT));
                let mut capture_damage = region(0.0, 0.0, 16.0, 12.0);
                assert!(r.begin_full_fake_render(monitor, &mut capture_damage, as_fb(&fb)));
                r.abort_render();
                std::panic::panic_any(StopRender);
            })
    };

    for expected in 1..=2 {
        expected_callbacks.set(expected);
        let result = catch_unwind(AssertUnwindSafe(|| {
            G_RENDERER.pin().render_monitor(&t.monitor);
        }));
        let payload = result.expect_err("SStopRender");
        assert!(
            payload.downcast_ref::<StopRender>().is_some(),
            "an assertion failed in the hook"
        );
        assert_eq!(callbacks.get(), expected);
        assert_eq!(t.lifecycle().fake_begins.get(), expected);
        t.expect_clean();
    }
    assert!(t.next_buffer() == t.allocated(1));
    drop(listener);
}

/// A failed begin is cleaned up and a new begin works again, with one
/// parameter pair.
fn cleans_failed_begin_and_can_begin_again(failure: Failure, supplied: bool) {
    let t = RenderLifecycleTest::set_up();
    let r = t.renderer();
    let lifecycle = t.lifecycle();
    lifecycle.failure.set(failure);
    let mut buffer: Sp<dyn ICompositorBuffer> = if supplied {
        upcast!(
            make_shared(LifecycleBuffer::default()),
            dyn ICompositorBuffer
        )
    } else {
        Sp::null()
    };
    let supplied_buffer = buffer.downgrade();
    let mut damage = region(1.0, 2.0, 3.0, 4.0);
    let result = catch_unwind(AssertUnwindSafe(|| {
        r.begin_render(
            &t.monitor,
            &mut damage,
            RenderMode::ToBuffer,
            buffer.clone(),
            Sp::null(),
            false,
            &RenderOptions::default(),
            None,
        )
    }));
    if failure == Failure::BeginThrow {
        assert!(result.is_err());
    } else {
        assert!(!result.expect("no panic"));
    }

    assert_eq!(lifecycle.inits.get(), 1);
    assert_eq!(
        lifecycle.begins.get(),
        if failure == Failure::InitBuffer { 0 } else { 1 }
    );
    assert_eq!(lifecycle.unbinds.get(), 1);
    assert_eq!(damage.get_extents(), CBox::new(1.0, 2.0, 3.0, 4.0));
    t.expect_clean();
    r.abort_render();
    assert_eq!(lifecycle.unbinds.get(), 1);
    // A supplied buffer must not rotate/rollback the swapchain. An acquired
    // buffer must roll back exactly once, including on exception or repeated abort.
    assert!(t.next_buffer() == t.allocated(1));
    if supplied {
        assert!(!supplied_buffer.expired());
        drop(std::mem::take(&mut buffer));
        assert!(supplied_buffer.expired());
        buffer = upcast!(
            make_shared(LifecycleBuffer::default()),
            dyn ICompositorBuffer
        );
    }

    lifecycle.failure.set(Failure::None);
    damage = region(10.0, 11.0, 12.0, 13.0);
    let options = RenderOptions {
        mouse_zoom_factor: 2.5,
        mouse_zoom_use_mouse: false,
        use_nearest_neighbor: true,
        ..RenderOptions::default()
    };
    assert!(r.begin_render(
        &t.monitor,
        &mut damage,
        RenderMode::ToBuffer,
        buffer.clone(),
        Sp::null(),
        false,
        &options,
        None
    ));
    let ctx = r.context();
    assert!(ctx.active());
    if supplied {
        assert!(ctx.current_buffer.get() == buffer);
    } else {
        assert!(ctx.current_buffer.get() == t.allocated(2));
    }
    assert_eq!(ctx.swapchain_acquired.get(), !supplied);
    assert_eq!(ctx.mode.get(), RenderMode::ToBuffer);
    assert_eq!(
        ctx.data.borrow().mouse_zoom_factor,
        options.mouse_zoom_factor
    );
    assert_eq!(
        ctx.data.borrow().mouse_zoom_use_mouse,
        options.mouse_zoom_use_mouse
    );
    assert_eq!(
        ctx.data.borrow().use_nearest_neighbor,
        options.use_nearest_neighbor
    );
    assert_eq!(
        ctx.data.borrow().damage.get_extents(),
        CBox::new(10.0, 11.0, 12.0, 13.0)
    );
    assert_eq!(
        ctx.data.borrow().final_damage.get_extents(),
        CBox::new(10.0, 11.0, 12.0, 13.0)
    );
    assert!(!lifecycle.pass_texture.borrow().expired());
    r.abort_render();
    assert_eq!(lifecycle.unbinds.get(), 2);
    drop((r, lifecycle));
    t.expect_clean();
}

// Parameterized over the begin failures (INIT_BUFFER, BEGIN_FALSE, BEGIN_THROW) and whether the buffer is supplied.
#[test]
fn begin_failures_render_buffer_failure_test_cleans_failed_begin_and_can_begin_again() {
    for failure in [
        Failure::InitBuffer,
        Failure::BeginFalse,
        Failure::BeginThrow,
    ] {
        for supplied in [false, true] {
            cleans_failed_begin_and_can_begin_again(failure, supplied);
        }
    }
}

/// An early failure is cleaned up and a new begin works again, with one
/// parameter.
fn cleans_early_failure_and_can_begin_again(failure: Failure) {
    let t = RenderLifecycleTest::set_up();
    let r = t.renderer();
    let lifecycle = t.lifecycle();
    lifecycle.failure.set(failure);
    let mut damage = region(1.0, 2.0, 3.0, 4.0);
    let mut fb = lifecycle_framebuffer();
    assert!(fb.alloc(32, 24, DEFAULT_ALLOC_FORMAT));
    let result = catch_unwind(AssertUnwindSafe(|| {
        r.begin_full_fake_render(&t.monitor, &mut damage, as_fb(&fb))
    }));
    if failure == Failure::FullFakeThrow {
        assert!(result.is_err());
    } else {
        assert!(!result.expect("no panic"));
    }
    fb = Sp::null();
    let _ = &fb;
    assert_eq!(lifecycle.fake_begins.get(), 1);
    assert_eq!(lifecycle.inits.get(), 0);
    assert_eq!(lifecycle.begins.get(), 0);
    assert_eq!(lifecycle.unbinds.get(), 0);
    t.expect_clean();
    r.abort_render();
    assert!(t.next_buffer() == t.allocated(1));

    lifecycle.failure.set(Failure::None);
    fb = lifecycle_framebuffer();
    assert!(fb.alloc(16, 12, DEFAULT_ALLOC_FORMAT));
    damage = region(5.0, 6.0, 7.0, 8.0);
    assert!(r.begin_full_fake_render(&t.monitor, &mut damage, as_fb(&fb)));
    assert!(r.context().active());
    assert_eq!(r.context().mode.get(), RenderMode::FullFake);
    assert!(r.context().data.borrow().out_fb == as_fb(&fb));
    assert_eq!(
        r.context().data.borrow().damage.get_extents(),
        CBox::new(5.0, 6.0, 7.0, 8.0)
    );
    drop(fb);
    r.abort_render();
    t.expect_clean();
    assert_eq!(lifecycle.fake_begins.get(), 2);
    assert_eq!(lifecycle.inits.get(), 0);
    assert_eq!(lifecycle.unbinds.get(), 0);
}

// Parameterized over the early failures (FULL_FAKE_FALSE, FULL_FAKE_THROW).
#[test]
fn early_failures_full_fake_failure_test_cleans_early_failure_and_can_begin_again() {
    for failure in [Failure::FullFakeFalse, Failure::FullFakeThrow] {
        cleans_early_failure_and_can_begin_again(failure);
    }
}

// Parameterized over the invalid dimensions and offsets {0, 1, 0}, {1, 0, 0} and {1, 1, -1}.
#[test]
fn invalid_dimensions_and_offset_mesa_dmabuf_rejected_test_closes_incoming_prime_fd() {
    for [width, height, offset] in [[0i32, 1, 0], [1, 0, 0], [1, 1, -1]] {
        let t = BufferTest::set_up();
        let wire = wayland_drm::WlDrm::new(&t.params.client, 2, 3);
        let mesa = make_shared_cyclic(|this| MesaDrmResource::new(this, wire));
        assert!(mesa.good());
        let request = [
            3,
            ((12 * 4) << 16) | 3,
            4,
            width as u32,
            height as u32,
            DRM_FORMAT_XRGB8888,
            offset as u32,
            4,
            0,
            0,
            0,
            0,
        ];
        let reader = t.params.send_fd_request(&request);
        expect_closed(&reader);
        assert!(t.renderer().imports.borrow().is_empty());
        drop(mesa);
    }
}

#[test]
fn dmabuf_buffer_test_transferred_planes_survive_params_and_attribute_copies() {
    let t = BufferTest::set_up();
    let mut readers = Vec::new();
    for plane in 0..4 {
        readers.push(t.params.add_plane_default(plane));
    }
    t.params.create_buffer(1, 1, 0);
    let mut buffer = t.created_buffer();
    assert!(buffer.valid());
    assert!(buffer.good());
    assert_eq!(t.renderer().imports.borrow().len(), 1);
    assert_eq!(t.renderer().closed_planes_seen.get(), 0);
    assert!(t.params.has_params());
    t.params.with_params(|params| {
        assert_eq!(params.attrs.borrow().planes, 0);
        for fd in params.attrs.borrow().fds {
            assert_eq!(fd, -1);
        }
    });

    t.params.reset_params();
    {
        let attrs = buffer.dmabuf();
        assert_eq!(attrs.planes, 4);
        for fd in attrs.fds {
            assert!(fd_is_open(fd));
        }
    }
    for reader in &readers {
        expect_open(reader);
    }

    // Keep the wl_buffer alive and let final destruction close its planes.
    PROTO_LINUX_DMA.reset();
    for reader in &readers {
        expect_open(reader);
    }
    buffer = Sp::default();
    drop(buffer);
    for reader in &readers {
        expect_closed(reader);
    }
}

#[test]
fn dmabuf_buffer_test_import_failure_closes_transferred_planes_before_params_destruction() {
    let t = BufferTest::set_up();
    t.renderer().fail_import.set(true);
    let first = t.params.add_plane(0, 1, 0, 4);
    let second = t.params.add_plane(1, 1, 0, 4);
    t.params.create_buffer(1, 1, 0);
    assert!(t.params.has_params());
    assert!(!t.created_buffer().valid());
    let imports = t.renderer().imports.borrow().clone();
    assert_eq!(imports.len(), 2);
    assert_eq!(imports[0].modifier, 1);
    assert_eq!(imports[1].modifier, DRM_FORMAT_MOD_INVALID);
    expect_closed(&first);
    expect_closed(&second);

    // Params still exist, but must not close a reused descriptor after transfer.
    let fd = imports[0].fds[0];
    let reused = rustix::io::fcntl_dupfd_cloexec(&first, fd).expect("F_DUPFD_CLOEXEC");
    assert_eq!(reused.as_raw_fd(), fd);
    t.params.reset_params();
    assert!(fd_is_open(reused.as_raw_fd()));
}

#[test]
fn dmabuf_buffer_test_invalid_texture_closes_transferred_plane() {
    let t = BufferTest::set_up();
    t.renderer().valid_texture.set(false);
    let reader = t.params.add_plane_default(0);
    t.params.create_buffer(1, 1, 0);
    assert!(t.params.has_params());
    assert!(!t.created_buffer().valid());
    assert_eq!(t.renderer().imports.borrow().len(), 1);
    expect_closed(&reader);
}

#[test]
fn dmabuf_buffer_test_resource_destroy_then_destructor_does_not_close_reused_fd() {
    let t = BufferTest::set_up();
    let reader = t.params.add_plane_default(0);
    t.params.create_buffer(1, 1, 0);
    let buffer = t.created_buffer();
    assert!(buffer.valid());
    let attrs = buffer.dmabuf();
    let fd = attrs.fds[0];
    t.params.reset_params();
    expect_open(&reader);

    let resource = buffer
        .compositor_buffer_base()
        .resource
        .pin()
        .get_resource()
        .expect("wl_buffer resource");
    resource.destroy();
    expect_closed(&reader);
    assert_eq!(buffer.dmabuf().planes, 0);
    assert_eq!(buffer.dmabuf().fds[0], -1);

    let reused = rustix::io::fcntl_dupfd_cloexec(&reader, fd).expect("F_DUPFD_CLOEXEC");
    assert_eq!(reused.as_raw_fd(), fd);
    buffer.buffer_base().events.destroy.emit(());
    drop(buffer);
    assert!(fd_is_open(reused.as_raw_fd()));
}

#[test]
fn dmabuf_buffer_test_constructor_unwind_closes_all_moved_fds() {
    let t = BufferTest::set_up();
    t.renderer().throw_on_import.set(true);
    let open_null = || {
        rustix::fs::open(
            "/dev/null",
            rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .expect("open /dev/null")
    };
    let first_fd = open_null();
    let last_fd = open_null();
    let first = first_fd.as_raw_fd();
    let last = last_fd.as_raw_fd();
    let fds = [
        FileDescriptor::from(first_fd),
        FileDescriptor::new(),
        FileDescriptor::new(),
        FileDescriptor::from(last_fd),
    ];
    let attrs = DmabufAttrs {
        size: hyperwm_utils::math::Vector2D::new(1.0, 1.0),
        format: DRM_FORMAT_XRGB8888,
        planes: 1,
        fds: [first, -1, -1, last],
        ..DmabufAttrs::default()
    };

    // A panic prevents DmaBuffer's destructor from running. Its fd members
    // must still close every slot, independent of the borrowed attrs' plane count.
    let client = t.params.client.clone();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        make_shared(DmaBuffer::new(3, &client, &attrs, fds))
    }));
    assert!(result.is_err());
    assert!(!fd_is_open(first));
    assert!(!fd_is_open(last));
    assert_eq!(t.renderer().imports.borrow().len(), 1);
}

// ---------------------------------------------------------------------------
// Further tests (unit dmabuf-syncobj): every error of zwp_linux_buffer_params_v1
// with its codes and texts, the manager's format events by version,
// buffer creation, the main device's PRIME check and the `ready` handler on
// hyperwm-drm-mock. Expected values come from the protocol
// implementation and linux-dmabuf-v1.xml.

mod own {
    use super::*;

    use std::os::fd::{AsFd, AsRawFd};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use hyperwm_backend::backend::session_environment::SessionEnvironment;
    use hyperwm_compositor::config::config_value::{
        ConfigData, ConfigSlot, flush_caches, set_populate_hook,
    };
    use hyperwm_compositor::event::event_bus::bus;
    use hyperwm_compositor::protocols::linux_dmabuf::{DmabufFormatTable, DmabufTranche};
    use hyperwm_drm::fourcc::{
        DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED,
    };
    use hyperwm_drm_mock::{MockBus, MockDrm, MockDrmConfig, MockFixture};
    use hyperwm_test_client::Proxy;
    use hyperwm_test_client::client::linux_dmabuf_v1::{
        CcZwpLinuxBufferParamsV1, CcZwpLinuxDmabufFeedbackV1, CcZwpLinuxDmabufV1,
        ZWP_LINUX_DMABUF_V1_INTERFACE, ZwpLinuxBufferParamsV1Flags,
    };
    use hyperwm_test_client::client::wayland::CcWlRegistry;
    use hyperwm_test_client::harness::{TestClient, dispatch_server};

    /// `zwp_linux_buffer_params_v1.error`.
    const ALREADY_USED: u32 = 0;
    const PLANE_IDX: u32 = 1;
    const INCOMPLETE: u32 = 3;
    const INVALID_FORMAT: u32 = 4;
    const INVALID_DIMENSIONS: u32 = 5;
    const OUT_OF_BOUNDS: u32 = 6;

    /// The renderer formats of these tests.
    fn renderer_formats() -> Vec<DrmFormat> {
        vec![
            DrmFormat {
                drm_format: DRM_FORMAT_XRGB8888,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_ARGB8888,
                modifiers: vec![I915_FORMAT_MOD_X_TILED],
            },
        ]
    }

    /// The compositor with the dmabuf global, a fake renderer and a
    /// format table built from the renderer's formats.
    pub(super) struct GlobalTest {
        pub display: Display,
        pub renderer: Rc<TestRenderer>,
        _serial: std::sync::MutexGuard<'static, ()>,
    }

    impl GlobalTest {
        pub fn set_up() -> GlobalTest {
            GlobalTest::with_environment(None, -1, -1)
        }

        /// `environment`: the backend's session environment; the compositor's
        /// DRM fds.
        pub fn with_environment(
            environment: Option<SessionEnvironment>,
            drm_fd: i32,
            render_fd: i32,
        ) -> GlobalTest {
            let guard = serial();
            reset_bus();
            let display = Display::create().expect("display");
            let comp = Compositor::new(true);
            comp.wl_display.set(Some(display.clone()));
            comp.wl_event_loop.set(Some(display.get_event_loop()));
            comp.drm.borrow_mut().fd = drm_fd;
            comp.drm_render_node.borrow_mut().fd = render_fd;
            comp.backend.set(Backend::create(
                &[BackendImplementationOptions {
                    backend_type: BackendType::Null,
                    ..Default::default()
                }],
                &BackendOptions {
                    session_environment: environment,
                    ..Default::default()
                },
            ));
            G_COMPOSITOR.set(make_unique(comp));

            let slot = ConfigSlot::shared(ConfigData::Bool(false), false);
            set_populate_hook(Some(Rc::new(move |name: &str| {
                (name == "quirks:skip_non_kms_dmabuf_formats").then(|| slot.clone())
            })));
            flush_caches();

            let renderer = Rc::new(TestRenderer {
                valid_texture: Cell::new(true),
                formats: RefCell::new(renderer_formats()),
                ..Default::default()
            });
            G_RENDERER.set(make_unique(Renderer::default()));
            set_dmabuf_importer(Some(renderer.clone()));

            PROTO_LINUX_DMA.set(make_unique_cyclic(|this| {
                LinuxDmaBufV1Protocol::new(
                    this,
                    &linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                    5,
                    "LinuxDMABUF",
                )
            }));

            GlobalTest {
                display,
                renderer,
                _serial: guard,
            }
        }

        /// The format table the `ready` handler would build without a session.
        pub fn install_table(&self) {
            let proto = PROTO_LINUX_DMA.pin();
            proto.format_table.set(make_unique(DmabufFormatTable::new(
                DmabufTranche {
                    device: proto.main_device.get(),
                    formats: renderer_formats(),
                    ..DmabufTranche::default()
                },
                Vec::new(),
            )));
        }

        pub fn connect(&self) -> (TestClient, Sp<CcWlRegistry>, Vec<(u32, String, u32)>) {
            let tc = TestClient::connect(&self.display);
            let (registry, globals) = tc.globals(&self.display);
            (tc, registry, globals)
        }

        pub fn manager(&self, version: u32) -> (TestClient, Sp<CcZwpLinuxDmabufV1>) {
            let (tc, registry, globals) = self.connect();
            let manager = CcZwpLinuxDmabufV1::new(TestClient::bind(
                &registry,
                &globals,
                &ZWP_LINUX_DMABUF_V1_INTERFACE,
                version,
            ));
            (tc, manager)
        }

        pub fn expect_error(&self, tc: &TestClient) -> (u32, u32, String) {
            for _ in 0..100 {
                dispatch_server(&self.display);
                let _ = tc.conn.read_events();
                if let Some(error) = tc.conn.protocol_error() {
                    return error;
                }
            }
            panic!("no protocol error");
        }
    }

    impl Drop for GlobalTest {
        fn drop(&mut self) {
            PROTO_LINUX_DMA.reset();
            set_dmabuf_importer(None);
            G_RENDERER.reset();
            set_populate_hook(None);
            flush_caches();
            G_COMPOSITOR.reset();
            self.display.destroy();
            reset_bus();
        }
    }

    fn pipe_reader_writer() -> (OwnedFd, OwnedFd) {
        rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).expect("pipe")
    }

    /// Adds a plane whose fd is a pipe's write end.
    fn add(
        params: &CcZwpLinuxBufferParamsV1,
        plane: u32,
        offset: u32,
        stride: u32,
        modifier: u64,
    ) -> OwnedFd {
        let (reader, writer) = pipe_reader_writer();
        params.send_add(
            writer.as_fd(),
            plane,
            offset,
            stride,
            (modifier >> 32) as u32,
            modifier as u32,
        );
        reader
    }

    fn new_params(manager: &CcZwpLinuxDmabufV1) -> Sp<CcZwpLinuxBufferParamsV1> {
        CcZwpLinuxBufferParamsV1::new(manager.send_create_params().expect("create_params"))
    }

    fn params_id(params: &CcZwpLinuxBufferParamsV1) -> u32 {
        params.proxy().expect("params proxy").id()
    }

    /// One params error: (code, message) on the params object.
    fn expect_params_error(
        version: u32,
        steps: impl FnOnce(&CcZwpLinuxBufferParamsV1, &mut Vec<OwnedFd>),
        code: u32,
        message: &str,
    ) {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(version);
        let params = new_params(&manager);
        let mut keep = Vec::new();
        steps(&params, &mut keep);
        let (object, got_code, got_message) = t.expect_error(&tc);
        assert_eq!(object, params_id(&params));
        assert_eq!(got_code, code);
        assert_eq!(got_message, message);
    }

    #[test]
    fn add_after_use_is_already_used() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, 0));
                p.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
                keep.push(add(p, 1, 0, 4, 0));
            },
            ALREADY_USED,
            "Already used",
        );
    }

    #[test]
    fn second_create_is_already_used() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, 0));
                p.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
                p.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            ALREADY_USED,
            "Already used",
        );
    }

    #[test]
    fn create_immed_after_use_is_already_used() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, 0));
                let _ =
                    p.send_create_immed(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
                let _ =
                    p.send_create_immed(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            ALREADY_USED,
            "Already used",
        );
    }

    #[test]
    fn plane_index_above_three_is_plane_idx() {
        expect_params_error(
            5,
            |p, keep| keep.push(add(p, 4, 0, 4, 0)),
            PLANE_IDX,
            "plane > 3",
        );
    }

    #[test]
    fn plane_added_twice_is_plane_idx() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 2, 0, 4, 0));
                keep.push(add(p, 2, 0, 4, 0));
            },
            PLANE_IDX,
            "plane used",
        );
    }

    #[test]
    fn different_modifiers_on_version_5_are_invalid_format() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, DRM_FORMAT_MOD_LINEAR));
                keep.push(add(p, 1, 0, 4, I915_FORMAT_MOD_X_TILED));
            },
            INVALID_FORMAT,
            "planes have different modifiers",
        );
    }

    #[test]
    fn different_modifiers_before_version_5_are_accepted() {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(4);
        let params = new_params(&manager);
        let _a = add(&params, 0, 0, 4, DRM_FORMAT_MOD_LINEAR);
        let _b = add(&params, 1, 0, 4, I915_FORMAT_MOD_X_TILED);
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
    }

    #[test]
    fn create_without_planes_is_incomplete() {
        expect_params_error(
            5,
            |p, _| p.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0)),
            INCOMPLETE,
            "No planes added",
        );
    }

    #[test]
    fn create_without_plane_0_is_incomplete() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 1, 0, 4, 0));
                p.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            INCOMPLETE,
            "No plane 0",
        );
    }

    #[test]
    fn gap_in_planes_is_invalid_format() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, 0));
                keep.push(add(p, 2, 0, 4, 0));
                p.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            INVALID_FORMAT,
            "Gap in planes",
        );
    }

    #[test]
    fn zero_width_is_invalid_dimensions() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, 0));
                p.send_create(0, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            INVALID_DIMENSIONS,
            "x/y < 1",
        );
    }

    #[test]
    fn negative_height_is_invalid_dimensions() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, 0));
                let _ =
                    p.send_create_immed(1, -3, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            INVALID_DIMENSIONS,
            "x/y < 1",
        );
    }

    #[test]
    fn offset_plus_stride_times_height_above_u32_is_out_of_bounds() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, u32::MAX, 4, 0));
                p.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            OUT_OF_BOUNDS,
            "size overflow on plane 0: offset 4294967295 + stride 4 * height 1 = 4294967299, overflows UINT32_MAX",
        );
    }

    #[test]
    fn stride_overflow_on_a_later_plane_names_that_plane() {
        expect_params_error(
            5,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, 0));
                keep.push(add(p, 1, 16, 0x8000_0000, 0));
                p.send_create(1, 2, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            OUT_OF_BOUNDS,
            "size overflow on plane 1: offset 16 + stride 2147483648 * height 2 = 4294967312, overflows UINT32_MAX",
        );
    }

    #[test]
    fn size_exactly_u32_max_is_accepted() {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        let _plane = add(&params, 0, u32::MAX - 4, 4, DRM_FORMAT_MOD_LINEAR);
        let failed = Rc::new(Cell::new(false));
        let f = failed.clone();
        params.set_failed(move |_| f.set(true));
        params.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
    }

    #[test]
    fn unsupported_format_on_version_4_is_invalid_format() {
        expect_params_error(
            4,
            |p, keep| {
                keep.push(add(p, 0, 0, 4, DRM_FORMAT_MOD_LINEAR));
                p.send_create(
                    1,
                    1,
                    hyperwm_drm::fourcc::DRM_FORMAT_NV12,
                    ZwpLinuxBufferParamsV1Flags(0),
                );
            },
            INVALID_FORMAT,
            "format + modifier pair is not supported",
        );
    }

    #[test]
    fn unsupported_modifier_on_version_5_is_invalid_format() {
        expect_params_error(
            5,
            |p, keep| {
                // ARGB8888 is offered with X_TILED only.
                keep.push(add(p, 0, 0, 4, DRM_FORMAT_MOD_LINEAR));
                p.send_create(1, 1, DRM_FORMAT_ARGB8888, ZwpLinuxBufferParamsV1Flags(0));
            },
            INVALID_FORMAT,
            "format + modifier pair is not supported",
        );
    }

    #[test]
    fn version_3_create_skips_the_format_check() {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(3);
        let params = new_params(&manager);
        let _plane = add(&params, 0, 0, 4, DRM_FORMAT_MOD_LINEAR);
        let created = Rc::new(Cell::new(false));
        let c = created.clone();
        params.set_created(move |_, _| c.set(true));
        params.send_create(1, 1, DRM_FORMAT_ARGB8888, ZwpLinuxBufferParamsV1Flags(0));
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
        assert!(created.get());
    }

    #[test]
    fn create_immed_skips_the_format_check() {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        let _plane = add(&params, 0, 0, 4, DRM_FORMAT_MOD_LINEAR);
        let proxy = params
            .send_create_immed(1, 1, DRM_FORMAT_ARGB8888, ZwpLinuxBufferParamsV1Flags(0))
            .expect("create_immed");
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
        assert_eq!(t.renderer.imports.borrow().len(), 1);
        assert_eq!(t.renderer.imports.borrow()[0].format, DRM_FORMAT_ARGB8888);
        let resource = tc
            .server_client
            .get_object(proxy.id())
            .expect("server wl_buffer");
        assert!(
            WlBufferResource::from_resource(&resource)
                .buffer
                .get()
                .lock()
                .valid()
        );
    }

    #[test]
    fn modifier_0_in_the_table_accepts_any_modifier() {
        let t = GlobalTest::set_up();
        *t.renderer.formats.borrow_mut() = vec![DrmFormat {
            drm_format: DRM_FORMAT_XRGB8888,
            modifiers: vec![0],
        }];
        let proto = PROTO_LINUX_DMA.pin();
        proto.format_table.set(make_unique(DmabufFormatTable::new(
            DmabufTranche {
                formats: t.renderer.drm_formats(),
                ..DmabufTranche::default()
            },
            Vec::new(),
        )));
        drop(proto);
        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        let _plane = add(&params, 0, 0, 4, I915_FORMAT_MOD_X_TILED);
        params.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
    }

    #[test]
    fn flags_send_failed_without_an_error() {
        for flags in [1u32, 2, 4] {
            let t = GlobalTest::set_up();
            t.install_table();
            let (tc, manager) = t.manager(5);
            let params = new_params(&manager);
            let _plane = add(&params, 0, 0, 4, DRM_FORMAT_MOD_LINEAR);
            let failed = Rc::new(Cell::new(0u32));
            let f = failed.clone();
            params.set_failed(move |_| f.set(f.get() + 1));
            params.send_create(
                1,
                1,
                DRM_FORMAT_XRGB8888,
                ZwpLinuxBufferParamsV1Flags(flags),
            );
            tc.roundtrip(&t.display);
            assert!(tc.conn.protocol_error().is_none());
            assert_eq!(failed.get(), 1);
            assert!(t.renderer.imports.borrow().is_empty());
            drop(params);
            drop(manager);
            drop(tc);
        }
    }

    #[test]
    fn create_sends_created_with_a_working_wl_buffer() {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        let _p0 = add(&params, 0, 0, 64, DRM_FORMAT_MOD_LINEAR);
        let _p1 = add(&params, 1, 4096, 32, DRM_FORMAT_MOD_LINEAR);
        let created: Rc<RefCell<Option<Proxy>>> = Rc::new(RefCell::new(None));
        let c = created.clone();
        params.set_created(move |_, buffer| *c.borrow_mut() = Some(buffer.clone()));
        params.send_create(16, 8, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
        let proxy = created.borrow().clone().expect("created");
        let resource = tc
            .server_client
            .get_object(proxy.id())
            .expect("server wl_buffer");
        let buffer = WlBufferResource::from_resource(&resource)
            .buffer
            .get()
            .lock();
        assert!(buffer.valid() && buffer.good());
        let attrs = buffer.dmabuf();
        assert_eq!(attrs.planes, 2);
        assert_eq!(attrs.format, DRM_FORMAT_XRGB8888);
        assert_eq!(attrs.modifier, DRM_FORMAT_MOD_LINEAR);
        assert_eq!(attrs.size, hyperwm_utils::math::Vector2D::new(16.0, 8.0));
        assert_eq!(&attrs.strides[..2], &[64, 32]);
        assert_eq!(&attrs.offsets[..2], &[0, 4096]);
        let imported = t.renderer.imports.borrow()[0].clone();
        assert_eq!(imported.planes, 2);
        assert_eq!(imported.modifier, DRM_FORMAT_MOD_LINEAR);
        // A server-created wl_buffer (id in the server range).
        assert!(proxy.id() >= 0xff00_0000);
    }

    #[test]
    fn import_failure_sends_failed() {
        let t = GlobalTest::set_up();
        t.install_table();
        t.renderer.fail_import.set(true);
        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        let reader = add(&params, 0, 0, 4, DRM_FORMAT_MOD_LINEAR);
        let failed = Rc::new(Cell::new(0u32));
        let f = failed.clone();
        params.set_failed(move |_| f.set(f.get() + 1));
        params.send_create(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
        assert_eq!(failed.get(), 1);
        // The failed buffer closed its plane at once.
        expect_closed(&reader);
    }

    #[test]
    fn destroying_the_wl_buffer_closes_the_planes() {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        let reader = add(&params, 0, 0, 4, DRM_FORMAT_MOD_LINEAR);
        let proxy = params
            .send_create_immed(1, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0))
            .expect("create_immed");
        let buffer = hyperwm_test_client::client::wayland::CcWlBuffer::new(proxy);
        params.send_destroy();
        tc.roundtrip(&t.display);
        expect_open_blocking(&reader);
        buffer.send_destroy();
        tc.roundtrip(&t.display);
        expect_closed(&reader);
    }

    /// `expect_open` for a blocking pipe: the write end still exists.
    fn expect_open_blocking(reader: &OwnedFd) {
        let flags = rustix::fs::fcntl_getfl(reader).expect("F_GETFL");
        rustix::fs::fcntl_setfl(reader, flags | rustix::fs::OFlags::NONBLOCK).expect("F_SETFL");
        expect_open(reader);
    }

    /// Format events of the manager at `version`: (formats, modifiers).
    fn manager_events(version: u32) -> (Vec<u32>, Vec<(u32, u64)>) {
        let t = GlobalTest::set_up();
        t.install_table();
        let (tc, manager) = t.manager(version);
        let formats = Rc::new(RefCell::new(Vec::new()));
        let modifiers = Rc::new(RefCell::new(Vec::new()));
        let f = formats.clone();
        manager.set_format(move |_, format| f.borrow_mut().push(format));
        let m = modifiers.clone();
        manager.set_modifier(move |_, format, hi, lo| {
            m.borrow_mut()
                .push((format, ((hi as u64) << 32) | lo as u64))
        });
        tc.roundtrip(&t.display);
        let formats = formats.borrow().clone();
        let modifiers = modifiers.borrow().clone();
        (formats, modifiers)
    }

    #[test]
    fn version_1_and_2_announce_formats_only() {
        for version in [1, 2] {
            let (formats, modifiers) = manager_events(version);
            assert_eq!(formats, vec![DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888]);
            assert!(modifiers.is_empty());
        }
    }

    #[test]
    fn version_3_announces_formats_and_modifiers() {
        let (formats, modifiers) = manager_events(3);
        assert_eq!(formats, vec![DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888]);
        assert_eq!(
            modifiers,
            vec![
                (DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR),
                (DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED),
                (DRM_FORMAT_ARGB8888, I915_FORMAT_MOD_X_TILED),
            ]
        );
    }

    #[test]
    fn version_4_and_5_announce_nothing() {
        for version in [4, 5] {
            let (formats, modifiers) = manager_events(version);
            assert!(formats.is_empty());
            assert!(modifiers.is_empty());
        }
    }

    #[test]
    fn default_feedback_sends_table_main_device_and_renderer_tranche() {
        let t = GlobalTest::set_up();
        PROTO_LINUX_DMA.pin().main_device.set(0xE280);
        t.install_table();
        let (tc, manager) = t.manager(5);
        let feedback =
            CcZwpLinuxDmabufFeedbackV1::new(manager.send_get_default_feedback().expect("feedback"));
        let events: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let e = events.clone();
        feedback.set_format_table(move |_, _fd, size| {
            e.borrow_mut().push(format!("format_table {size}"))
        });
        let e = events.clone();
        feedback.set_main_device(move |_, device| {
            e.borrow_mut().push(format!("main_device {device:?}"))
        });
        let e = events.clone();
        feedback.set_tranche_target_device(move |_, device| {
            e.borrow_mut().push(format!("target {device:?}"))
        });
        let e = events.clone();
        feedback
            .set_tranche_flags(move |_, flags| e.borrow_mut().push(format!("flags {}", flags.0)));
        let e = events.clone();
        feedback.set_tranche_formats(move |_, indices| {
            e.borrow_mut().push(format!("formats {indices:?}"))
        });
        let e = events.clone();
        feedback.set_tranche_done(move |_| e.borrow_mut().push("tranche_done".into()));
        let e = events.clone();
        feedback.set_done(move |_| e.borrow_mut().push("done".into()));
        tc.roundtrip(&t.display);

        let device = format!("{:?}", 0xE280u64.to_ne_bytes());
        let indices: Vec<u8> = [0u16, 1, 2].iter().flat_map(|i| i.to_ne_bytes()).collect();
        assert_eq!(
            *events.borrow(),
            vec![
                format!("format_table {}", 3 * 16),
                format!("main_device {device}"),
                format!("target {device}"),
                "flags 0".to_string(),
                format!("formats {indices:?}"),
                "tranche_done".to_string(),
                "done".to_string(),
            ]
        );
    }

    #[test]
    fn surface_feedback_for_a_surface_object() {
        use hyperwm_compositor::protocols::core::compositor::{
            PROTO_COMPOSITOR, WlCompositorProtocol,
        };
        use hyperwm_compositor::protocols::presentation_time::{
            PROTO_PRESENTATION, PresentationProtocol,
        };
        use hyperwm_test_client::client::wayland::{
            CcWlCompositor, CcWlSurface, WL_COMPOSITOR_INTERFACE,
        };

        let t = GlobalTest::set_up();
        t.install_table();
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
            PresentationProtocol::new(
                this,
                &hyperwm_protocols::presentation_time::WP_PRESENTATION_INTERFACE,
                2,
                "Presentation",
            )
        }));
        {
            let (tc, registry, globals) = t.connect();
            let compositor = CcWlCompositor::new(TestClient::bind(
                &registry,
                &globals,
                &WL_COMPOSITOR_INTERFACE,
                6,
            ));
            let manager = CcZwpLinuxDmabufV1::new(TestClient::bind(
                &registry,
                &globals,
                &ZWP_LINUX_DMABUF_V1_INTERFACE,
                5,
            ));
            let surface = CcWlSurface::new(compositor.send_create_surface().expect("surface"));
            let feedback = CcZwpLinuxDmabufFeedbackV1::new(
                manager
                    .send_get_surface_feedback(&surface)
                    .expect("surface feedback"),
            );
            let done = Rc::new(Cell::new(0u32));
            let d = done.clone();
            feedback.set_done(move |_| d.set(d.get() + 1));
            tc.roundtrip(&t.display);
            assert_eq!(done.get(), 1);
            let feedbacks = PROTO_LINUX_DMA.pin().feedbacks.len();
            assert_eq!(feedbacks, 1);
            let surface_id = surface.proxy().expect("surface proxy").id();
            let server_surface =
                hyperwm_compositor::protocols::core::compositor::WlSurfaceResource::from_resource(
                    &tc.server_client
                        .get_object(surface_id)
                        .expect("server surface"),
                );
            let matches = PROTO_LINUX_DMA
                .pin()
                .feedbacks
                .any(|f| f.surface == server_surface);
            assert!(matches);
            feedback.send_destroy();
            tc.roundtrip(&t.display);
            assert_eq!(PROTO_LINUX_DMA.pin().feedbacks.len(), 0);
        }
        PROTO_PRESENTATION.reset();
        PROTO_COMPOSITOR.reset();
    }

    /// A mock DRM device described in a fixture tree under the target dir,
    /// with a session environment whose node opener maps the fixture's node
    /// paths to the mock's files.
    struct MockGpu {
        drm: Arc<MockDrm>,
        fixture: MockFixture,
    }

    impl MockGpu {
        fn new(name: &str) -> MockGpu {
            MockGpu::with_config(name, MockDrmConfig::single_output())
        }

        fn with_config(name: &str, config: MockDrmConfig) -> MockGpu {
            let drm = MockDrm::new(config);
            let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dmabuf-syncobj");
            std::fs::create_dir_all(&base).expect("fixture base");
            let fixture = MockFixture::new(&base, name);
            fixture.add_drm_device(
                &drm,
                MockBus::Pci {
                    vendor: 0x1234,
                    device: 0x5678,
                    slot: "0000:01:00.0".into(),
                },
            );
            MockGpu { drm, fixture }
        }

        fn environment(&self) -> SessionEnvironment {
            let mut environment = SessionEnvironment::system();
            environment.udev = self.fixture.udev();
            environment.drm_roots = self.fixture.drm_roots();
            let drm = self.drm.clone();
            let render = self.fixture.render_node(&self.drm);
            let primary = self.fixture.primary_node(&self.drm);
            environment.open_node = Rc::new(move |path: &Path, _flags: i32| {
                if Some(path) == render.as_deref() {
                    drm.open_render()
                } else if path == primary {
                    drm.open_primary()
                } else {
                    Err(std::io::Error::from_raw_os_error(
                        rustix::io::Errno::NOENT.raw_os_error(),
                    ))
                }
            });
            environment
        }
    }

    #[test]
    fn ready_on_the_render_node_reuses_it() {
        let gpu = MockGpu::new("ready-render");
        let render = gpu.drm.open_render().expect("render node");
        let t = GlobalTest::with_environment(Some(gpu.environment()), -1, render.as_raw_fd());
        bus().events.ready.emit(());

        let proto = PROTO_LINUX_DMA.pin();
        assert_eq!(
            proto.get_main_device(),
            gpu.drm.render_rdev().expect("render rdev")
        );
        assert!(proto.format_table.valid());
        assert_eq!(
            proto.format_table.pin().renderer_tranche.formats,
            renderer_formats()
        );
        assert_eq!(
            proto.format_table.pin().renderer_tranche.device,
            proto.get_main_device()
        );
        assert_eq!(proto.format_table.pin().renderer_tranche.flags, 0);
        assert!(proto.main_device_fd.borrow().is_valid());
        assert_ne!(proto.main_device_fd.borrow().get(), render.as_raw_fd());
        drop(proto);
        let (_tc, _registry, globals) = t.connect();
        assert!(
            globals
                .iter()
                .any(|(_, i, v)| i == "zwp_linux_dmabuf_v1" && *v == 5)
        );
    }

    #[test]
    fn ready_on_the_primary_node_opens_the_render_node() {
        let gpu = MockGpu::new("ready-primary");
        let primary = gpu.drm.open_primary().expect("primary node");
        let t = GlobalTest::with_environment(Some(gpu.environment()), primary.as_raw_fd(), -1);
        bus().events.ready.emit(());

        let proto = PROTO_LINUX_DMA.pin();
        assert_eq!(proto.get_main_device(), gpu.drm.primary_rdev());
        assert!(proto.main_device_fd.borrow().is_valid());
        let main_fd = proto.main_device_fd.borrow().get();
        drop(proto);
        // The opened descriptor is the mock's render node.
        // SAFETY: the protocol owns the descriptor while it lives.
        let rdev =
            hyperwm_drm::drm_fd_rdev(unsafe { std::os::fd::BorrowedFd::borrow_raw(main_fd) })
                .expect("rdev");
        assert_eq!(Some(rdev), gpu.drm.render_rdev());
        drop(t);
    }

    #[test]
    fn ready_without_a_drm_fd_removes_the_global() {
        let t = GlobalTest::set_up();
        bus().events.ready.emit(());
        assert!(!PROTO_LINUX_DMA.pin().format_table.valid());
        let (_tc, _registry, globals) = t.connect();
        assert!(!globals.iter().any(|(_, i, _)| i == "zwp_linux_dmabuf_v1"));
    }

    #[test]
    fn ready_with_an_unknown_device_removes_the_global() {
        // A mock device missing from the fixture tree: the lookup fails.
        let drm = MockDrm::new(MockDrmConfig::single_output());
        let render = drm.open_render().expect("render node");
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dmabuf-syncobj");
        std::fs::create_dir_all(&base).expect("fixture base");
        let empty = MockFixture::new(&base, "ready-unknown");
        let mut environment = SessionEnvironment::system();
        environment.udev = empty.udev();
        environment.drm_roots = empty.drm_roots();
        let t = GlobalTest::with_environment(Some(environment), -1, render.as_raw_fd());
        bus().events.ready.emit(());
        // The table is built before the device lookup.
        assert!(PROTO_LINUX_DMA.pin().format_table.valid());
        assert!(!PROTO_LINUX_DMA.pin().main_device_fd.borrow().is_valid());
        let (_tc, _registry, globals) = t.connect();
        assert!(!globals.iter().any(|(_, i, _)| i == "zwp_linux_dmabuf_v1"));
    }

    #[test]
    fn main_device_rejects_planes_it_cannot_import() {
        // A device without PRIME import refuses every plane.
        let mut config = MockDrmConfig::single_output();
        config.caps.prime_import = false;
        let gpu = MockGpu::with_config("prime-reject", config);
        let render = gpu.drm.open_render().expect("render node");
        let t = GlobalTest::with_environment(Some(gpu.environment()), -1, render.as_raw_fd());
        bus().events.ready.emit(());
        assert!(PROTO_LINUX_DMA.pin().main_device_fd.borrow().is_valid());

        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        let _plane = add(&params, 0, 0, 64, DRM_FORMAT_MOD_LINEAR);
        let failed = Rc::new(Cell::new(0u32));
        let f = failed.clone();
        params.set_failed(move |_| f.set(f.get() + 1));
        params.send_create(16, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
        assert_eq!(failed.get(), 1);
        assert!(t.renderer.imports.borrow().is_empty());
    }

    #[test]
    fn main_device_accepts_planes_it_imports() {
        let gpu = MockGpu::new("prime-accept");
        let render = gpu.drm.open_render().expect("render node");
        let primary = gpu.drm.open_primary().expect("primary node");
        let t = GlobalTest::with_environment(Some(gpu.environment()), -1, render.as_raw_fd());
        bus().events.ready.emit(());

        let dumb = hyperwm_drm::drm_mode_create_dumb_buffer(primary.as_fd(), 16, 1, 32, 0)
            .expect("dumb buffer");
        let prime = hyperwm_drm::drm_prime_handle_to_fd(primary.as_fd(), dumb.handle, 0)
            .expect("prime export");

        let (tc, manager) = t.manager(5);
        let params = new_params(&manager);
        params.send_add(
            prime.as_fd(),
            0,
            0,
            dumb.pitch,
            0,
            DRM_FORMAT_MOD_LINEAR as u32,
        );
        let created = Rc::new(Cell::new(false));
        let c = created.clone();
        params.set_created(move |_, _| c.set(true));
        params.send_create(16, 1, DRM_FORMAT_XRGB8888, ZwpLinuxBufferParamsV1Flags(0));
        tc.roundtrip(&t.display);
        assert!(tc.conn.protocol_error().is_none());
        assert!(created.get());
        assert_eq!(t.renderer.imports.borrow().len(), 1);
    }
}
