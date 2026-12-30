// HyperWM tests of the DRM dumb buffer allocator and its buffers on the mock DRM
// device. Expected values follow the kernel uapi (DRM_IOCTL_MODE_CREATE_DUMB:
// 32 bpp, pitch >= width * 4, size >= pitch * height; PRIME export and import).

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::sync::Arc;

use hyperwm_backend::allocator::drm_dumb::DrmDumbAllocator;
use hyperwm_backend::allocator::{
    AllocatorBufferParams, AllocatorType, IAllocator, Swapchain, SwapchainOptions,
};
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::{BUFFER_CAPABILITY_DATAPTR, BufferType};
use hyperwm_drm::{
    DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888, drm_close_buffer_handle, drm_mode_add_fb2,
    drm_mode_rm_fb, drm_prime_fd_to_handle,
};
use hyperwm_drm_mock::{MockDrm, MockDrmConfig};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};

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
struct FakeImpl;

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
        vec![DrmFormat {
            drm_format: DRM_FORMAT_XRGB8888,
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

struct World {
    gpu: Arc<MockDrm>,
    fd: OwnedFd,
    backend: Sp<Backend>,
    logs: Logs,
}

fn world_with(config: MockDrmConfig) -> World {
    let (backend, logs) = backend_with_logs();
    let gpu = MockDrm::new(config);
    let fd = gpu.open_primary().expect("mock primary node");
    World {
        gpu,
        fd,
        backend,
        logs,
    }
}

fn world() -> World {
    world_with(MockDrmConfig::single_output())
}

fn params(w: f64, h: f64) -> AllocatorBufferParams {
    AllocatorBufferParams {
        size: Vector2D::new(w, h),
        format: DRM_FORMAT_XRGB8888,
        scanout: true,
        ..Default::default()
    }
}

fn allocator(w: &World) -> Sp<DrmDumbAllocator> {
    let a = DrmDumbAllocator::create(w.fd.as_raw_fd(), w.backend.downgrade());
    assert!(a.valid());
    a
}

#[test]
fn dumb_allocator_create_on_primary() {
    let w = world();
    let a = allocator(&w);
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "DRM Dumb: created a dumb allocator"
    ));
    assert_eq!(a.type_(), AllocatorType::DrmDumb);
    assert_eq!(a.drm_fd(), w.fd.as_raw_fd());
    assert!(a.get_backend() == w.backend);
    // the base `destroy_buffers` does nothing
    a.destroy_buffers();
}

#[test]
fn dumb_allocator_refuses_render_node() {
    let w = world();
    let render = w.gpu.open_render().expect("mock render node");
    let a = DrmDumbAllocator::create(render.as_raw_fd(), w.backend.downgrade());
    assert!(a.is_null());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "DRM Dumb: Cannot create allocator when drmfd is not the primary node"
    ));
}

#[test]
fn dumb_allocator_refuses_invalid_fd() {
    let w = world();
    let a = DrmDumbAllocator::create(-1, w.backend.downgrade());
    assert!(a.is_null());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "not the primary node"
    ));
}

#[test]
fn dumb_allocator_refuses_without_dumb_buffers() {
    let mut config = MockDrmConfig::single_output();
    config.caps.dumb_buffer = false;
    let w = world_with(config);
    let a = DrmDumbAllocator::create(w.fd.as_raw_fd(), w.backend.downgrade());
    assert!(a.is_null());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "DRM Dumb: hasDumb is false, gpu driver doesn't support dumb buffers!"
    ));
}

#[test]
fn dumb_buffer_attributes() {
    let w = world();
    let a = allocator(&w);
    let buf = a.acquire(&params(64.0, 32.0), Sp::null());
    assert!(buf.valid());
    assert!(buf.good());
    assert_eq!(buf.caps(), BUFFER_CAPABILITY_DATAPTR);
    assert_eq!(buf.type_(), BufferType::Dmabuf);
    assert!(buf.is_synchronous());
    assert_eq!(buf.buffer_base().size.get(), Vector2D::new(64.0, 32.0));

    let attrs = buf.dmabuf();
    assert!(attrs.success);
    assert_eq!(attrs.size, Vector2D::new(64.0, 32.0));
    assert_eq!(attrs.format, DRM_FORMAT_XRGB8888);
    assert_eq!(attrs.planes, 1);
    // 32 bpp: the pitch covers at least width * 4 bytes
    assert!(attrs.strides[0] >= 64 * 4);
    assert!(attrs.fds[0] >= 0);
    // DMABUFAttrs leaves the modifier at its default (0, DRM_FORMAT_MOD_LINEAR)
    assert_eq!(attrs.modifier, DRM_FORMAT_MOD_LINEAR);
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "DRM Dumb: Allocated a new buffer with primeFD"
    ));
}

#[test]
fn dumb_buffer_mapping_is_cleared_to_ff() {
    let w = world();
    let a = allocator(&w);
    let buf = a.acquire(&params(16.0, 8.0), Sp::null());
    let (data, format, len) = buf.begin_data_ptr(0);
    assert!(!data.is_null());
    assert_eq!(format, DRM_FORMAT_XRGB8888);
    let stride = buf.dmabuf().strides[0] as usize;
    assert!(len >= stride * 8);
    // SAFETY: the mapping is `len` bytes long and lives as long as the buffer.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    assert!(bytes.iter().all(|&b| b == 0xFF));
    buf.end_data_ptr();
}

#[test]
fn dumb_buffer_prime_fd_imports_as_framebuffer() {
    let w = world();
    let a = allocator(&w);
    let buf = a.acquire(&params(8.0, 4.0), Sp::null());
    let attrs = buf.dmabuf();

    // write a pattern through the CPU mapping
    let (data, _, len) = buf.begin_data_ptr(0);
    // SAFETY: as above.
    let bytes = unsafe { std::slice::from_raw_parts_mut(data, len) };
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = (i % 251) as u8;
    }
    buf.end_data_ptr();

    // the prime fd imports back into the device and scans out the same memory
    // SAFETY: the buffer keeps the prime fd open.
    let prime = unsafe { std::os::fd::BorrowedFd::borrow_raw(attrs.fds[0]) };
    let handle = drm_prime_fd_to_handle(w.fd.as_fd(), prime).expect("PRIME import");
    let fb = drm_mode_add_fb2(
        w.fd.as_fd(),
        8,
        4,
        DRM_FORMAT_XRGB8888,
        &[handle, 0, 0, 0],
        &[attrs.strides[0], 0, 0, 0],
        &[0; 4],
        0,
    )
    .expect("ADDFB2");
    let pixels = w.gpu.read_fb(fb).expect("framebuffer contents");
    let expected: Vec<u8> = (0..attrs.strides[0] as usize * 4)
        .map(|i| (i % 251) as u8)
        .collect();
    assert_eq!(&pixels[..expected.len()], &expected[..]);
    drm_mode_rm_fb(w.fd.as_fd(), fb).unwrap();
    drm_close_buffer_handle(w.fd.as_fd(), handle).unwrap();
}

#[test]
fn dumb_buffer_drop_emits_destroy() {
    let w = world();
    let a = allocator(&w);
    let buf = a.acquire(&params(8.0, 8.0), Sp::null());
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

#[test]
fn dumb_buffer_creation_failure() {
    let w = world();
    let a = allocator(&w);
    // DRM_IOCTL_MODE_CREATE_DUMB rejects a zero size (EINVAL)
    let buf = a.acquire(&params(0.0, 0.0), Sp::null());
    assert!(buf.is_null());
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "failed to create a drm_dumb buffer: "
    ));
}

#[test]
fn dumb_allocator_feeds_a_swapchain() {
    let w = world();
    let a = allocator(&w);
    let impl_: Sp<dyn IBackendImplementation> =
        hyperwm_utils::upcast!(make_shared(FakeImpl), dyn IBackendImplementation);
    let swapchain = Swapchain::create(hyperwm_utils::upcast!(a.clone(), dyn IAllocator), impl_);
    assert!(swapchain.reconfigure(&SwapchainOptions {
        length: 2,
        size: Vector2D::new(32.0, 32.0),
        format: DRM_FORMAT_XRGB8888,
        scanout: true,
        ..Default::default()
    }));
    let a0 = swapchain.next(None);
    let a1 = swapchain.next(None);
    assert!(a0.good() && a1.good());
    assert!(a0 != a1);
    assert_eq!(a0.dmabuf().format, DRM_FORMAT_XRGB8888);
}

/// `Swapchain` destroys its buffers before its allocator (C++ member
/// destruction order), so a swapchain that holds the last strong reference to
/// a dumb allocator drops cleanly: each `DrmDumbBuffer::destructor` still reaches the
/// allocator and destroys its dumb handle (DRM_IOCTL_MODE_DESTROY_DUMB).
#[test]
fn dumb_swapchain_drops_the_last_allocator_ref() {
    let w = world();
    let a = allocator(&w);
    let weak = a.downgrade();
    let impl_: Sp<dyn IBackendImplementation> =
        hyperwm_utils::upcast!(make_shared(FakeImpl), dyn IBackendImplementation);
    let swapchain = Swapchain::create(hyperwm_utils::upcast!(a, dyn IAllocator), impl_.clone());
    // the swapchain now holds the only strong reference to the allocator
    drop(a);
    assert!(swapchain.reconfigure(&SwapchainOptions {
        length: 2,
        size: Vector2D::new(16.0, 16.0),
        format: DRM_FORMAT_XRGB8888,
        scanout: true,
        ..Default::default()
    }));
    let b0 = swapchain.next(None);
    let b1 = swapchain.next(None);
    assert!(b0.good() && b1.good());
    let destroyed = Rc::new(Cell::new(0));
    let listeners: Vec<_> = [&b0, &b1]
        .iter()
        .map(|b| {
            let d = destroyed.clone();
            b.buffer_base()
                .events
                .destroy
                .listen(move |_| d.set(d.get() + 1))
        })
        .collect();
    drop((b0, b1));
    assert!(!weak.expired(), "the swapchain still holds the allocator");
    assert!(
        w.gpu
            .snapshot()
            .buffers
            .iter()
            .any(|b| b.dumb.is_some() && !b.handles.is_empty())
    );

    drop(swapchain);
    assert_eq!(destroyed.get(), 2);
    assert!(weak.expired());
    assert!(
        w.gpu
            .snapshot()
            .buffers
            .iter()
            .all(|b| b.dumb.is_none() || b.handles.is_empty())
    );
    drop(listeners);
}
