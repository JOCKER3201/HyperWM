// HyperWM: the Vulkan-native dmabuf allocator on Mesa's lavapipe and the mock
// DRM device (backend-allocator). The selection rules are those of the GBM
// allocator; expected values follow them and the DRM uapi.
// `harness = false`: `main` calls hyperwm_vulkan::testing::use_lavapipe()
// before any instance exists and runs the cases in order. Without
// VK_EXT_image_drm_format_modifier (or exportable dmabuf images) lavapipe
// cannot host the allocator: `create` is checked to refuse it, the other
// cases print the skip by name, and tests/allocator_vulkan_real_gpu.rs
// covers them on a real GPU.

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use hyperwm_backend::allocator::vulkan::VulkanAllocator;
use hyperwm_backend::allocator::{
    AllocatorBufferParams, AllocatorType, IAllocator, Swapchain, SwapchainOptions,
};
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::{BufferType, IBuffer};
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_FORMAT_NV12, DRM_FORMAT_XRGB8888, I915_FORMAT_MOD_X_TILED, drm_close_buffer_handle,
    drm_mode_add_fb2_with_modifiers, drm_mode_rm_fb, drm_prime_fd_to_handle,
};
use hyperwm_drm_mock::{MockDrm, MockDrmConfig};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};
use hyperwm_vulkan::{Context, DrmNode, vk};

static LAVAPIPE: AtomicBool = AtomicBool::new(false);

type Logs = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;

/// A null backend whose log lines land in `logs`.
fn backend_with_logs() -> (Sp<Backend>, Logs) {
    let logs: Logs = Rc::default();
    let sink = logs.clone();
    let options = BackendOptions {
        log_function: Some(Rc::new(move |level, msg| {
            sink.borrow_mut().push((level, msg))
        })),
        ..Default::default()
    };
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Null,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &options,
    );
    assert!(backend.valid());
    (backend, logs)
}

fn logged(logs: &Logs, level: BackendLogLevel, text: &str) -> bool {
    logs.borrow()
        .iter()
        .any(|(l, m)| *l == level && m.contains(text))
}

/// A backend implementation that only answers the format queries.
struct FakeImpl {
    formats: Vec<DrmFormat>,
}

impl Object for FakeImpl {}
hyperwm_utils::impl_castable!(FakeImpl: dyn IBackendImplementation);

impl IBackendImplementation for FakeImpl {
    fn type_(&self) -> BackendType {
        BackendType::Null
    }
    fn start(&self) -> bool {
        true
    }
    fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        Vec::new()
    }
    fn drm_fd(&self) -> RawFd {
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
        self.formats.clone()
    }
    fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        self.formats.clone()
    }
    fn create_output(&self, _name: &str) -> bool {
        false
    }
    fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
        Sp::null()
    }
    fn get_renderable_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
        Vec::new()
    }
    fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        Wp::null()
    }
    fn drm_render_node_fd(&self) -> RawFd {
        -1
    }
}

fn fmt(drm_format: u32, modifiers: &[u64]) -> DrmFormat {
    DrmFormat {
        drm_format,
        modifiers: modifiers.to_vec(),
    }
}

struct World {
    gpu: Arc<MockDrm>,
    fd: OwnedFd,
    backend: Sp<Backend>,
    logs: Logs,
    allocator: Sp<VulkanAllocator>,
    /// Swapchain::create keeps only a Wp of its backend implementation: the
    /// fakes live here for as long as the world (and its swapchains) do.
    impls: RefCell<Vec<Sp<dyn IBackendImplementation>>>,
}

impl World {
    fn swapchain(&self, formats: Vec<DrmFormat>) -> Sp<Swapchain> {
        let impl_: Sp<dyn IBackendImplementation> = hyperwm_utils::upcast!(
            make_shared(FakeImpl { formats }),
            dyn IBackendImplementation
        );
        self.impls.borrow_mut().push(impl_.clone());
        Swapchain::create(
            hyperwm_utils::upcast!(self.allocator.clone(), dyn IAllocator),
            impl_,
        )
    }

    fn acquire(&self, formats: Vec<DrmFormat>, params: AllocatorBufferParams) -> Sp<dyn IBuffer> {
        let swapchain = self.swapchain(formats);
        self.allocator.acquire(&params, swapchain)
    }
}

fn params(w: f64, h: f64, format: u32, scanout: bool) -> AllocatorBufferParams {
    AllocatorBufferParams {
        size: Vector2D::new(w, h),
        format,
        scanout,
        ..Default::default()
    }
}

/// The allocator on a mock GPU, or `None` (with the reason printed by name)
/// when lavapipe or one of the extensions it needs is missing.
fn world() -> Option<World> {
    if !LAVAPIPE.load(Ordering::Relaxed) {
        println!("skipped: lavapipe not installed");
        return None;
    }
    let (backend, logs) = backend_with_logs();
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    let fd = gpu.open_primary().expect("mock primary node");
    // a created allocator owns (and closes) its fd: hand it a dup
    let owned = fd.try_clone().expect("dup of the mock node").into_raw_fd();
    let allocator = VulkanAllocator::create(owned, backend.downgrade());
    if allocator.is_null() {
        // SAFETY: `owned` came from `into_raw_fd` above; a refused fd stays with the caller.
        drop(unsafe { OwnedFd::from_raw_fd(owned) });
        // say which extension lavapipe lacks
        let context = Context::for_drm_node(DrmNode::from_fd(fd.as_fd()).expect("mock node"))
            .expect("lavapipe context");
        let extensions = context.extensions();
        assert!(
            logged(
                &logs,
                BackendLogLevel::Error,
                "Cannot create a Vulkan Allocator: the device lacks dmabuf export with DRM format modifiers."
            ),
            "{:?}",
            logs.borrow()
        );
        if !extensions.dmabuf {
            println!("skipped: VK_EXT_external_memory_dma_buf");
            return None;
        }
        if !extensions.drm_format_modifier {
            println!("skipped: VK_EXT_image_drm_format_modifier");
            return None;
        }
        panic!("VulkanAllocator::create failed: {:?}", logs.borrow());
    }
    let usage = hyperwm_backend::allocator::vulkan::RENDER_USAGE;
    for format in [DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888] {
        if !allocator
            .context()
            .supports_dmabuf_image(format, DRM_FORMAT_MOD_LINEAR, usage, 64, 64)
        {
            println!(
                "skipped: dmabuf export (exportable linear images of DRM format 0x{format:08x})"
            );
            return None;
        }
    }
    Some(World {
        gpu,
        fd,
        backend,
        logs,
        allocator,
        impls: RefCell::default(),
    })
}

fn linear_formats() -> Vec<DrmFormat> {
    vec![
        fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_LINEAR]),
        fmt(DRM_FORMAT_ARGB8888, &[DRM_FORMAT_MOD_LINEAR]),
    ]
}

fn create_on_mock_node() {
    let Some(w) = world() else { return };
    assert_eq!(w.allocator.type_(), AllocatorType::Vulkan);
    // the allocator's fd is the dup it was given: another fd of the same node
    assert_ne!(w.allocator.drm_fd(), w.fd.as_raw_fd());
    // SAFETY: the allocator keeps its fd open while it lives.
    let allocator_fd = unsafe { BorrowedFd::borrow_raw(w.allocator.drm_fd()) };
    assert_eq!(
        DrmNode::from_fd(allocator_fd).unwrap(),
        DrmNode::from_fd(w.fd.as_fd()).unwrap()
    );
    assert!(w.allocator.get_backend() == w.backend);
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "Created a Vulkan allocator with drm fd"
    ));
    // the mock node matches no Vulkan device: the shared context is lavapipe's
    assert_eq!(
        w.allocator.context().info().device_type,
        vk::PhysicalDeviceType::CPU
    );
    let again = Context::for_drm_node(DrmNode::from_fd(w.fd.as_fd()).unwrap()).unwrap();
    assert_eq!(
        again.info().device_uuid,
        w.allocator.context().info().device_uuid
    );
}

/// A created allocator owns its DRM fd and closes it when it is destroyed
/// (`GbmAllocator::destructor`): the mock reaps the open file once its last fd is gone.
fn drop_closes_the_drm_fd() {
    let Some(w) = world() else { return };
    let files = |gpu: &MockDrm| gpu.snapshot().files.len();
    let before = files(&w.gpu);
    let own = w
        .gpu
        .open_primary()
        .expect("second mock open file")
        .into_raw_fd();
    assert_eq!(files(&w.gpu), before + 1);
    let allocator = VulkanAllocator::create(own, w.backend.downgrade());
    assert!(allocator.valid(), "{:?}", w.logs.borrow());
    assert_eq!(allocator.drm_fd(), own);
    assert_eq!(files(&w.gpu), before + 1, "the allocator keeps its fd open");
    drop(allocator);
    assert_eq!(files(&w.gpu), before, "the allocator closed its fd");
}

fn refuses_non_drm_fds() {
    if !LAVAPIPE.load(Ordering::Relaxed) {
        println!("skipped: lavapipe not installed");
        return;
    }
    let (backend, logs) = backend_with_logs();
    assert!(VulkanAllocator::create(-1, backend.downgrade()).is_null());
    assert!(logged(
        &logs,
        BackendLogLevel::Error,
        "Cannot create a Vulkan Allocator: invalid drm fd -1"
    ));

    let (read, _write) = rustix::pipe::pipe().unwrap();
    assert!(VulkanAllocator::create(read.as_raw_fd(), backend.downgrade()).is_null());
    assert!(logged(&logs, BackendLogLevel::Error, "is not a DRM node"));
}

fn format_choice() {
    let Some(w) = world() else { return };
    // off-scanout: ARGB8888 (the GBM allocator guessFormatFrom)
    let offscreen = w.acquire(
        linear_formats(),
        params(64.0, 32.0, DRM_FORMAT_INVALID, false),
    );
    assert!(offscreen.valid(), "{:?}", w.logs.borrow());
    assert_eq!(offscreen.dmabuf().format, DRM_FORMAT_ARGB8888);
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "Vulkan: Automatically selected format AR24"
    ));
    // scanout: opaque XRGB8888
    let scanout = w.acquire(
        linear_formats(),
        params(64.0, 32.0, DRM_FORMAT_INVALID, true),
    );
    assert!(scanout.valid(), "{:?}", w.logs.borrow());
    assert_eq!(scanout.dmabuf().format, DRM_FORMAT_XRGB8888);
}

fn explicit_linear_buffer() {
    let Some(w) = world() else { return };
    let buf = w.acquire(
        linear_formats(),
        params(64.0, 32.0, DRM_FORMAT_XRGB8888, true),
    );
    assert!(buf.valid(), "{:?}", w.logs.borrow());
    assert!(buf.good());
    assert_eq!(buf.type_(), BufferType::Dmabuf);
    assert_eq!(buf.caps(), 0);
    assert!(!buf.is_synchronous());
    assert_eq!(buf.buffer_base().size.get(), Vector2D::new(64.0, 32.0));
    let attrs = buf.dmabuf();
    assert!(attrs.success);
    assert_eq!(attrs.size, Vector2D::new(64.0, 32.0));
    assert_eq!(attrs.format, DRM_FORMAT_XRGB8888);
    assert_eq!(attrs.modifier, DRM_FORMAT_MOD_LINEAR);
    assert_eq!(attrs.planes, 1);
    assert!(attrs.fds[0] >= 0);
    assert!(attrs.strides[0] >= 64 * 4);
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "Vulkan: Allocated a new buffer with size"
    ));
}

fn implicit_allocation() {
    let Some(w) = world() else { return };
    // only DRM_FORMAT_MOD_INVALID: a modifier-less allocation
    let buf = w.acquire(
        vec![fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_INVALID])],
        params(32.0, 32.0, DRM_FORMAT_XRGB8888, true),
    );
    assert!(buf.valid(), "{:?}", w.logs.borrow());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Warning,
        "Vulkan: Using modifier-less allocation"
    ));
    let vb = hyperwm_utils::memory::dynamic_pointer_cast::<
        hyperwm_backend::allocator::vulkan::VulkanBuffer,
        _,
    >(&buf);
    if vb.image_modifier() == Some(DRM_FORMAT_MOD_LINEAR) {
        // GBM reports implicit buffers as DRM_FORMAT_MOD_INVALID
        assert_eq!(buf.dmabuf().modifier, DRM_FORMAT_MOD_INVALID);
    } else {
        assert_eq!(Some(buf.dmabuf().modifier), vb.image_modifier());
    }
    assert!(vb.with_image(|image| image.is_some()));
}

fn unsupported_modifier_falls_back_to_implicit() {
    let Some(w) = world() else { return };
    let buf = w.acquire(
        vec![fmt(DRM_FORMAT_XRGB8888, &[I915_FORMAT_MOD_X_TILED])],
        params(32.0, 32.0, DRM_FORMAT_XRGB8888, true),
    );
    assert!(buf.valid(), "{:?}", w.logs.borrow());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "Vulkan: Allocating with modifiers failed, falling back to implicit"
    ));
    assert_ne!(buf.dmabuf().modifier, I915_FORMAT_MOD_X_TILED);
}

fn unknown_format_is_refused() {
    let Some(w) = world() else { return };
    let buf = w.acquire(linear_formats(), params(32.0, 32.0, DRM_FORMAT_NV12, true));
    assert!(buf.is_null());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "Vulkan: Failed to allocate a Vulkan buffer: format NV12 isn't supported by primary backend"
    ));
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "Couldn't allocate a Vulkan buffer with size"
    ));

    // no formats at all: no format found
    let none = w.acquire(Vec::new(), params(32.0, 32.0, DRM_FORMAT_INVALID, true));
    assert!(none.is_null());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "Vulkan: Failed to allocate a Vulkan buffer: no format found"
    ));
}

fn invalid_size_is_refused() {
    let Some(w) = world() else { return };
    assert!(
        w.acquire(
            linear_formats(),
            params(0.0, 32.0, DRM_FORMAT_XRGB8888, true)
        )
        .is_null()
    );
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "Couldn't allocate a Vulkan buffer with invalid size"
    ));
}

fn multigpu_is_linear() {
    let Some(w) = world() else { return };
    let mut p = params(32.0, 32.0, DRM_FORMAT_XRGB8888, true);
    p.multigpu = true;
    let buf = w.acquire(
        vec![fmt(
            DRM_FORMAT_XRGB8888,
            &[I915_FORMAT_MOD_X_TILED, DRM_FORMAT_MOD_LINEAR],
        )],
        p,
    );
    assert!(buf.valid(), "{:?}", w.logs.borrow());
    assert_eq!(buf.dmabuf().modifier, DRM_FORMAT_MOD_LINEAR);
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "GBM: Buffer is marked as multigpu, forcing linear"
    ));
}

fn cursor_buffer() {
    let Some(w) = world() else { return };
    let mut p = params(64.0, 64.0, DRM_FORMAT_INVALID, true);
    p.cursor = true;
    let buf = w.acquire(linear_formats(), p);
    assert!(buf.valid(), "{:?}", w.logs.borrow());
    // cursors keep alpha (the GBM allocator guessFormatFrom)
    assert_eq!(buf.dmabuf().format, DRM_FORMAT_ARGB8888);
}

fn exported_buffer_imports_into_the_mock() {
    let Some(w) = world() else { return };
    let buf = w.acquire(
        linear_formats(),
        params(16.0, 8.0, DRM_FORMAT_XRGB8888, true),
    );
    assert!(buf.valid(), "{:?}", w.logs.borrow());
    let attrs = buf.dmabuf();

    // write a pattern through the CPU view of the linear buffer
    let (data, format, len) = buf.begin_data_ptr(0);
    assert_eq!(format, DRM_FORMAT_XRGB8888);
    let wrote = !data.is_null();
    if wrote {
        assert!(len >= attrs.strides[0] as usize * 8);
        // SAFETY: the mapping is `len` bytes long until end_data_ptr.
        let bytes = unsafe { std::slice::from_raw_parts_mut(data, len) };
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i % 253) as u8;
        }
        // a second begin keeps the mapping and logs
        let (again, _, _) = buf.begin_data_ptr(0);
        assert_eq!(again, data);
        assert!(logged(
            &w.logs,
            BackendLogLevel::Error,
            "beginDataPtr is called a second time"
        ));
        buf.end_data_ptr();
    } else {
        println!("note: lavapipe's dmabuf cannot be mapped; pixels not compared");
    }

    // SAFETY: the buffer keeps its plane fds open.
    let plane = unsafe { BorrowedFd::borrow_raw(attrs.fds[0]) };
    let handle =
        drm_prime_fd_to_handle(w.fd.as_fd(), plane).expect("PRIME import of the exported dmabuf");
    let fb = drm_mode_add_fb2_with_modifiers(
        w.fd.as_fd(),
        16,
        8,
        attrs.format,
        &[handle, 0, 0, 0],
        &[attrs.strides[0], 0, 0, 0],
        &[attrs.offsets[0], 0, 0, 0],
        Some(&[attrs.modifier, 0, 0, 0]),
        hyperwm_drm::DRM_MODE_FB_MODIFIERS,
    )
    .expect("ADDFB2 with the exported dmabuf");
    if wrote {
        if let Some(pixels) = w.gpu.read_fb(fb) {
            let row = attrs.strides[0] as usize;
            let expected: Vec<u8> = (0..row).map(|i| (i % 253) as u8).collect();
            assert_eq!(&pixels[..row], &expected[..]);
        } else {
            println!("note: the mock cannot read this dmabuf back; pixels not compared");
        }
    }
    drm_mode_rm_fb(w.fd.as_fd(), fb).unwrap();
    drm_close_buffer_handle(w.fd.as_fd(), handle).unwrap();
}

fn feeds_a_swapchain() {
    let Some(w) = world() else { return };
    let swapchain = w.swapchain(linear_formats());
    assert!(swapchain.reconfigure(&SwapchainOptions {
        length: 3,
        size: Vector2D::new(48.0, 48.0),
        format: DRM_FORMAT_INVALID,
        scanout: true,
        ..Default::default()
    }));
    assert_eq!(swapchain.current_options().format, DRM_FORMAT_XRGB8888);
    let bufs: Vec<_> = (0..3).map(|_| swapchain.next(None)).collect();
    let mut fds: Vec<RawFd> = bufs.iter().map(|b| b.dmabuf().fds[0]).collect();
    fds.sort();
    fds.dedup();
    assert_eq!(fds.len(), 3);
    w.allocator.destroy_buffers();
    assert!(bufs.iter().all(|b| b.good()));
}

fn drop_emits_destroy() {
    let Some(w) = world() else { return };
    let buf = w.acquire(
        linear_formats(),
        params(8.0, 8.0, DRM_FORMAT_XRGB8888, false),
    );
    assert!(buf.valid(), "{:?}", w.logs.borrow());
    let destroyed = Rc::new(Cell::new(false));
    let d = destroyed.clone();
    let _listener = buf
        .buffer_base()
        .events
        .destroy
        .listen(move |_| d.set(true));
    drop(buf);
    assert!(destroyed.get());
}

fn main() {
    // SAFETY: first statement of main, before any other thread exists.
    let lavapipe = unsafe { hyperwm_vulkan::testing::use_lavapipe() };
    LAVAPIPE.store(lavapipe, Ordering::Relaxed);

    hyperwm_vulkan::testing::run_cases(&[
        ("create_on_mock_node", &create_on_mock_node),
        ("drop_closes_the_drm_fd", &drop_closes_the_drm_fd),
        ("refuses_non_drm_fds", &refuses_non_drm_fds),
        ("format_choice", &format_choice),
        ("explicit_linear_buffer", &explicit_linear_buffer),
        ("implicit_allocation", &implicit_allocation),
        (
            "unsupported_modifier_falls_back_to_implicit",
            &unsupported_modifier_falls_back_to_implicit,
        ),
        ("unknown_format_is_refused", &unknown_format_is_refused),
        ("invalid_size_is_refused", &invalid_size_is_refused),
        ("multigpu_is_linear", &multigpu_is_linear),
        ("cursor_buffer", &cursor_buffer),
        (
            "exported_buffer_imports_into_the_mock",
            &exported_buffer_imports_into_the_mock,
        ),
        ("feeds_a_swapchain", &feeds_a_swapchain),
        ("drop_emits_destroy", &drop_emits_destroy),
    ]);
}
