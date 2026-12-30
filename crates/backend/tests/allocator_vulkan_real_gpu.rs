// HyperWM: the Vulkan-native dmabuf allocator on a real GPU
// (backend-allocator). Lavapipe cannot export dmabufs with DRM
// format modifiers on every system, so the allocation paths that
// tests/allocator_vulkan.rs skips there run here. Every test is ignored and
// also returns early unless HYPERWM_TEST_REAL_GPU=1. Expected values follow the
// selection rules of the GBM allocator.

use std::cell::RefCell;
use std::os::fd::{IntoRawFd, RawFd};
use std::rc::Rc;

use hyperwm_backend::allocator::vulkan::VulkanAllocator;
use hyperwm_backend::allocator::{
    AllocatorBufferParams, AllocatorType, IAllocator, Swapchain, SwapchainOptions,
};
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888,
    drm_prime_fd_to_handle,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};
use hyperwm_vulkan::testing::{isolate_caches, real_gpu_allowed};

type Logs = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;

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

fn open_real_render_node() -> Option<std::fs::File> {
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("renderD"))
        })
        .collect();
    nodes.sort();
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(nodes.first()?)
        .ok()
}

fn swapchain(allocator: &Sp<VulkanAllocator>, formats: Vec<DrmFormat>) -> Sp<Swapchain> {
    let impl_: Sp<dyn IBackendImplementation> = hyperwm_utils::upcast!(
        make_shared(FakeImpl { formats }),
        dyn IBackendImplementation
    );
    Swapchain::create(
        hyperwm_utils::upcast!(allocator.clone(), dyn IAllocator),
        impl_,
    )
}

#[test]
#[ignore = "real GPU: Vulkan dmabuf export with DRM format modifiers"]
fn vulkan_real_gpu_allocates_exports_and_imports() {
    // VulkanAllocator::create calls Context::for_drm_node under DriverPolicy::System, which writes hyperwm's pipeline
    // cache below $XDG_CACHE_HOME, and the hardware driver keeps its own shader cache: both go into the target
    // directory, set before any Vulkan code runs.
    // SAFETY: first statement of the only test of this target; no other thread reads or writes the environment.
    unsafe {
        isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
                .join("allocator-vulkan-real-gpu-cache"),
        )
    };
    if !real_gpu_allowed() {
        return;
    }
    let Some(node) = open_real_render_node() else {
        eprintln!("skipped: no render node");
        return;
    };
    let (backend, logs) = backend_with_logs();
    // a created allocator owns (and closes) its fd: hand it a dup
    let allocator = VulkanAllocator::create(
        node.try_clone()
            .expect("dup of the render node")
            .into_raw_fd(),
        backend.downgrade(),
    );
    assert!(allocator.valid(), "{:?}", logs.borrow());
    assert_eq!(allocator.type_(), AllocatorType::Vulkan);
    assert!(allocator.context().info().render_node.is_some());

    // every modifier the device renders XRGB8888 with
    let modifiers: Vec<u64> = allocator
        .context()
        .format_modifiers(
            DRM_FORMAT_XRGB8888,
            hyperwm_backend::allocator::vulkan::RENDER_USAGE,
        )
        .iter()
        .map(|m| m.modifier)
        .collect();
    assert!(!modifiers.is_empty());
    let formats = vec![
        DrmFormat {
            drm_format: DRM_FORMAT_XRGB8888,
            modifiers: modifiers.clone(),
        },
        DrmFormat {
            drm_format: DRM_FORMAT_ARGB8888,
            modifiers: vec![DRM_FORMAT_MOD_LINEAR],
        },
    ];

    let sc = swapchain(&allocator, formats.clone());
    assert!(sc.reconfigure(&SwapchainOptions {
        length: 2,
        size: Vector2D::new(256.0, 128.0),
        format: DRM_FORMAT_INVALID,
        scanout: true,
        ..Default::default()
    }));
    let buf = sc.next(None);
    let attrs = buf.dmabuf();
    assert!(attrs.success);
    assert_eq!(attrs.format, DRM_FORMAT_XRGB8888);
    assert!(modifiers.contains(&attrs.modifier));
    assert!(attrs.planes >= 1);
    for i in 0..attrs.planes as usize {
        assert!(attrs.fds[i] >= 0);
        // the exported planes import back into the GPU
        // SAFETY: the buffer keeps its plane fds open.
        let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(attrs.fds[i]) };
        drm_prime_fd_to_handle(&node, fd).expect("PRIME import on the render node");
    }

    // multi-GPU buffers are linear
    let mgpu = allocator.acquire(
        &AllocatorBufferParams {
            size: Vector2D::new(64.0, 64.0),
            format: DRM_FORMAT_XRGB8888,
            scanout: true,
            cursor: false,
            multigpu: true,
        },
        sc.clone(),
    );
    assert!(mgpu.valid(), "{:?}", logs.borrow());
    assert_eq!(mgpu.dmabuf().modifier, DRM_FORMAT_MOD_LINEAR);
    let (data, _, len) = mgpu.begin_data_ptr(0);
    if !data.is_null() {
        assert!(len >= 64 * 4 * 64);
    }
    mgpu.end_data_ptr();

    // cursors keep alpha
    let cursor = allocator.acquire(
        &AllocatorBufferParams {
            size: Vector2D::new(64.0, 64.0),
            format: DRM_FORMAT_INVALID,
            scanout: true,
            cursor: true,
            multigpu: false,
        },
        sc,
    );
    assert!(cursor.valid(), "{:?}", logs.borrow());
    assert_eq!(cursor.dmabuf().format, DRM_FORMAT_ARGB8888);
}
