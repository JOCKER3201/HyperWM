// HyperWM: the DRM renderer on hyperwm-vulkan on a real GPU (drm-renderer).
// What lavapipe cannot show runs here: imports of buffers with vendor DRM format
// modifiers, the explicit fence a blit exports (lavapipe reports finished work as
// fd -1) and a blit that waits for a real sync_file. Every test is ignored and
// also returns early unless HYPERWM_TEST_REAL_GPU=1. Expected pixels follow the
// DRM fourcc definitions (include/uapi/drm/drm_fourcc.h) and a copy of the
// source, as the renderer's blit defines it.

use std::cell::RefCell;
use std::os::fd::{AsRawFd, BorrowedFd, IntoRawFd, RawFd};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::allocator::vulkan::{RENDER_USAGE, VulkanAllocator};
use hyperwm_backend::allocator::{AllocatorBufferParams, IAllocator, Swapchain, SwapchainOptions};
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::backend::drm::renderer::DrmRenderer;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_drm::{DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};
use hyperwm_vulkan::testing::{isolate_caches, real_gpu_allowed};

type Logs = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;

const W: u32 = 256;
const H: u32 = 128;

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

/// A backend implementation that only answers the format queries of the swapchain.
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

fn pattern(x: u32, y: u32) -> [u8; 4] {
    [(x * 4) as u8, (y * 8) as u8, (x + y) as u8, 0xFF]
}

#[test]
#[ignore = "real GPU: blits between buffers with vendor DRM format modifiers, explicit fences from real sync_files"]
fn renderer_real_gpu_blits_tiled_buffers_with_explicit_sync() {
    if !real_gpu_allowed() {
        return;
    }
    // DrmRenderer::attempt and VulkanAllocator::create reach Context::for_drm_node under DriverPolicy::System, which
    // writes hyperwm's pipeline cache below $XDG_CACHE_HOME; the hardware driver keeps its shader cache in the home
    // directory too. Both go into the target directory, set before any Vulkan code runs.
    // SAFETY: this is the only test of this target and no thread of it exists yet; libtest's main thread only waits
    // for the result and reads no environment variable meanwhile.
    unsafe {
        isolate_caches(&Path::new(env!("CARGO_TARGET_TMPDIR")).join("drm-renderer-real-gpu-cache"))
    };
    let Some(node) = open_real_render_node() else {
        eprintln!("skipped: no render node");
        return;
    };
    let (backend, logs) = backend_with_logs();

    let renderer = DrmRenderer::attempt(backend.clone(), node.as_raw_fd());
    assert!(renderer.valid(), "{:?}", logs.borrow());
    renderer.self_.set(renderer.downgrade());
    let formats = renderer.formats.get();
    assert!(
        formats
            .iter()
            .any(|f| f.drm_format == DRM_FORMAT_XRGB8888 && !f.external)
    );

    // a created allocator owns (and closes) its fd: hand it a dup
    let allocator = VulkanAllocator::create(
        node.try_clone()
            .expect("dup of the render node")
            .into_raw_fd(),
        backend.downgrade(),
    );
    assert!(allocator.valid(), "{:?}", logs.borrow());
    let modifiers: Vec<u64> = allocator
        .context()
        .format_modifiers(DRM_FORMAT_XRGB8888, RENDER_USAGE)
        .iter()
        .map(|m| m.modifier)
        .collect();
    let impl_: Sp<dyn IBackendImplementation> = hyperwm_utils::upcast!(
        make_shared(FakeImpl {
            formats: vec![DrmFormat {
                drm_format: DRM_FORMAT_XRGB8888,
                modifiers: modifiers.clone()
            }]
        }),
        dyn IBackendImplementation
    );
    let swapchain = Swapchain::create(
        hyperwm_utils::upcast!(allocator.clone(), dyn IAllocator),
        impl_,
    );
    assert!(swapchain.reconfigure(&SwapchainOptions {
        length: 2,
        size: Vector2D::new(W as f64, H as f64),
        format: DRM_FORMAT_XRGB8888,
        scanout: true,
        ..Default::default()
    }));

    // A linear source the CPU fills, a destination with the device's preferred (usually tiled) modifier.
    let source = allocator.acquire(
        &AllocatorBufferParams {
            size: Vector2D::new(W as f64, H as f64),
            format: DRM_FORMAT_XRGB8888,
            scanout: true,
            cursor: false,
            multigpu: true,
        },
        swapchain.clone(),
    );
    assert!(source.valid() && source.dmabuf().modifier == DRM_FORMAT_MOD_LINEAR);
    let (data, _, len) = source.begin_data_ptr(0);
    assert!(!data.is_null());
    // SAFETY: begin_data_ptr maps `len` bytes until end_data_ptr.
    let bytes = unsafe { std::slice::from_raw_parts_mut(data, len) };
    let stride = source.dmabuf().strides[0];
    for y in 0..H {
        for x in 0..W {
            let at = (y * stride + x * 4) as usize;
            bytes[at..at + 4].copy_from_slice(&pattern(x, y));
        }
    }
    source.end_data_ptr();
    let destination: Sp<dyn IBuffer> = swapchain.next(None);
    eprintln!("destination modifier {:#x}", destination.dmabuf().modifier);

    let first = renderer.blit(source.clone(), destination.clone(), Sp::null(), -1);
    assert!(first.success, "{:?}", logs.borrow());
    let fence = first
        .sync_fd
        .expect("a hardware driver exports the blit's explicit fence");
    // SAFETY: the blit result owns the fd for this scope.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fence.get()) };
    assert!(hyperwm_vulkan::sync::wait_sync_file(borrowed, Some(Duration::from_secs(10))).unwrap());

    // A second blit that waits for the first one's fence (waitOnSync with a real sync_file).
    let second = renderer.blit(source.clone(), destination.clone(), Sp::null(), fence.get());
    assert!(second.success, "{:?}", logs.borrow());
    renderer.wait_for_blit();

    // Read back as GL_RGBA: R, G, B, A.
    let mut out = vec![0u8; (W * H * 4) as usize];
    assert!(
        renderer.read_buffer(destination.clone(), &mut out, DRM_FORMAT_ABGR8888, 0),
        "{:?}",
        logs.borrow()
    );
    for (x, y) in [(0, 0), (17, 9), (W - 1, H - 1)] {
        let [b, g, r, _] = pattern(x, y);
        let at = ((y * W + x) * 4) as usize;
        assert_eq!(out[at..at + 3], [r, g, b], "pixel ({x}, {y})");
    }
}
