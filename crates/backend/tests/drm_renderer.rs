// HyperWM tests of the DRM renderer on hyperwm-vulkan (attempt, formats,
// clear_buffer, read_buffer, blit with its GPU, intermediate-buffer and CPU
// paths), the KMS framebuffers of the DRM backend and the multi-GPU path (init,
// secondary renderer state, format building, releasing mGPU resources) end to
// end on Mesa's lavapipe and the mock DRM device (drm-renderer).
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance exists
// (hyperwm_vulkan::testing::use_lavapipe) and runs the cases in order; without
// lavapipe each case prints `skipped: lavapipe not installed` and passes.
// Lavapipe has no VK_EXT_image_drm_format_modifier, so dmabufs are linear
// memfds (as the mock's dumb buffers are). Expected pixels follow the DRM
// fourcc definitions (include/uapi/drm/drm_fourcc.h: XRGB8888 is B, G, R, X
// in memory, ABGR8888 is R, G, B, A) and what the renderer's calls define
// (a clear to opaque black in clear_buffer, a copy of the source in blit,
// RGBA/BGRA reads), never values computed by the code under test.

mod common;

use std::cell::RefCell;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use common::TestEnv;
use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::drm::renderer::{
    DrmRenderer, DrmRendererBufferCpuOnlyAttachment, DrmRendererBufferInputAttachment,
    DrmRendererBufferOutputAttachment, blit_matrix,
};
use hyperwm_backend::backend::drm::{DrmBackend, DrmFb, DrmOutput};
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation,
};
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_DATAPTR, BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::misc::attachment::IAttachment;
use hyperwm_backend::output::output::IOutput;
use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_FORMAT_RGB565, DRM_FORMAT_XBGR8888, DRM_FORMAT_XRGB8888, DRM_MODE_CONNECTOR_DISPLAY_PORT,
    DRM_MODE_CONNECTOR_EDP, I915_FORMAT_MOD_X_TILED,
};
use hyperwm_drm_mock::{MockConnectorConfig, MockDrm, MockDrmConfig, MockPlaneConfig, cvt_rb_mode};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip};

type Logs = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;

const W: u32 = 64;
const H: u32 = 32;

// ---------------------------------------------------------------------------
// Buffers on memfds
// ---------------------------------------------------------------------------

/// A dmabuf buffer on a memfd (the mock's dumb buffers are memfds too, and
/// lavapipe imports memfds as linear dmabufs), mapped for the test and for
/// `begin_data_ptr` when it has `BUFFER_CAPABILITY_DATAPTR`.
struct MemBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
    caps: u32,
    memfd: OwnedFd,
    map: *mut u8,
    len: usize,
}

impl MemBuffer {
    fn new(
        format: u32,
        modifier: u64,
        stride: u32,
        caps: u32,
        fill: impl Fn(u32, u32) -> [u8; 4],
    ) -> Sp<MemBuffer> {
        let len = (stride * H) as usize;
        let memfd = rustix::fs::memfd_create("drm-renderer-test", rustix::fs::MemfdFlags::CLOEXEC)
            .expect("memfd");
        rustix::fs::ftruncate(&memfd, len as u64).expect("size the memfd");
        // SAFETY: a fresh shared mapping of the memfd; nothing else maps this range.
        let map = unsafe {
            rustix::mm::mmap(
                std::ptr::null_mut(),
                len,
                rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
                rustix::mm::MapFlags::SHARED,
                &memfd,
                0,
            )
        }
        .expect("map the memfd") as *mut u8;
        let attrs = DmabufAttrs {
            success: true,
            size: Vector2D::new(W as f64, H as f64),
            format,
            modifier,
            planes: 1,
            offsets: [0; 4],
            strides: [stride, 0, 0, 0],
            fds: [memfd.as_raw_fd(), -1, -1, -1],
        };
        let buffer = MemBuffer {
            base: BufferBase::default(),
            attrs,
            caps,
            memfd,
            map,
            len,
        };
        buffer.base.size.set(Vector2D::new(W as f64, H as f64));
        for y in 0..H {
            for x in 0..W.min(stride / 4) {
                let at = (y * stride + x * 4) as usize;
                buffer.bytes_mut()[at..at + 4].copy_from_slice(&fill(x, y));
            }
        }
        make_shared(buffer)
    }

    fn linear(format: u32, fill: impl Fn(u32, u32) -> [u8; 4]) -> Sp<MemBuffer> {
        MemBuffer::new(
            format,
            DRM_FORMAT_MOD_LINEAR,
            W * 4,
            BUFFER_CAPABILITY_DATAPTR,
            fill,
        )
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping covers `len` bytes for the buffer's lifetime.
        unsafe { std::slice::from_raw_parts(self.map, self.len) }
    }

    #[allow(clippy::mut_from_ref)]
    fn bytes_mut(&self) -> &mut [u8] {
        // SAFETY: as in `bytes`; the tests write only while nothing reads.
        unsafe { std::slice::from_raw_parts_mut(self.map, self.len) }
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = (y * self.attrs.strides[0] + x * 4) as usize;
        self.bytes()[at..at + 4].try_into().unwrap()
    }
}

impl Drop for MemBuffer {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `new`, unmapped once.
        let _ = unsafe { rustix::mm::munmap(self.map as *mut _, self.len) };
        let _ = self.memfd.as_fd();
    }
}

impl Object for MemBuffer {
    fn destructor(&self) {
        self.base.events.destroy.emit(());
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(MemBuffer: dyn IBuffer);

impl IBuffer for MemBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        self.caps
    }
    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }
    fn update(&self, _damage: &Region) {}
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        self.attrs.success
    }
    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }
    fn begin_data_ptr(&self, _flags: u32) -> (*mut u8, u32, usize) {
        if self.caps & BUFFER_CAPABILITY_DATAPTR == 0 {
            return (std::ptr::null_mut(), self.attrs.format, 0);
        }
        (self.map, self.attrs.format, self.len)
    }
    fn end_data_ptr(&self) {}
}

/// `buffer` as an `IBuffer`.
fn buf(buffer: &Sp<MemBuffer>) -> Sp<dyn IBuffer> {
    upcast!(buffer.clone(), dyn IBuffer)
}

/// The source pattern as XRGB8888 bytes: B, G, R and an X byte that must not matter.
fn pattern(x: u32, y: u32) -> [u8; 4] {
    [(x * 4) as u8, (y * 8) as u8, (x + y) as u8, 0x5A]
}

/// Asserts that `buffer` holds `pattern` in the channel order of `format`
/// (the X byte of an X format is not compared).
fn assert_holds_pattern(buffer: &MemBuffer, format: u32) {
    for y in 0..H {
        for x in 0..W {
            let [b, g, r, _] = pattern(x, y);
            let got = buffer.pixel(x, y);
            let rgb = match format {
                DRM_FORMAT_XRGB8888 | DRM_FORMAT_ARGB8888 => [got[2], got[1], got[0]],
                DRM_FORMAT_XBGR8888 | DRM_FORMAT_ABGR8888 => [got[0], got[1], got[2]],
                _ => unreachable!(),
            };
            assert_eq!(rgb, [r, g, b], "pixel ({x}, {y}) is {got:?}");
        }
    }
}

// ---------------------------------------------------------------------------
// A renderer on a mock render node
// ---------------------------------------------------------------------------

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

fn count(logs: &Logs, text: &str) -> usize {
    logs.borrow()
        .iter()
        .filter(|(_, m)| m.contains(text))
        .count()
}

struct World {
    renderer: Sp<DrmRenderer>,
    _fd: OwnedFd,
    _gpu: Arc<MockDrm>,
    logs: Logs,
    backend: Sp<Backend>,
}

impl World {
    /// A renderer on the render node of a mock GPU, with `self` set as initMgpu sets it.
    fn new() -> World {
        let (backend, logs) = backend_with_logs();
        let gpu = MockDrm::new(MockDrmConfig::single_output());
        let fd = gpu.open_render().expect("the mock render node");
        let renderer = DrmRenderer::attempt(backend.clone(), fd.as_raw_fd());
        assert!(
            renderer.valid(),
            "a renderer on lavapipe: {:?}",
            logs.borrow()
        );
        renderer.self_.set(renderer.downgrade());
        World {
            renderer,
            _fd: fd,
            _gpu: gpu,
            logs,
            backend,
        }
    }

    fn renderer(&self) -> Sp<DrmRenderer> {
        let renderer = DrmRenderer::attempt(self.backend.clone(), self._fd.as_raw_fd());
        assert!(renderer.valid());
        renderer.self_.set(renderer.downgrade());
        renderer
    }
}

fn attempt_on_mock_render_node() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let r = &world.renderer;
    let formats = r.formats.get();

    // The linear XRGB8888 and ARGB8888 render targets of the mock's dumb buffers can be drawn into.
    for fourcc in [DRM_FORMAT_XRGB8888, DRM_FORMAT_ARGB8888] {
        let linear = formats
            .iter()
            .find(|f| f.drm_format == fourcc && f.modifier == DRM_FORMAT_MOD_LINEAR);
        assert!(
            linear.is_some_and(|f| !f.external),
            "{fourcc:#x} linear is renderable: {formats:?}"
        );
    }
    // Every format also takes implicit modifiers, external only (initDRMFormats).
    let mut fourccs: Vec<u32> = formats.iter().map(|f| f.drm_format).collect();
    fourccs.dedup();
    for fourcc in fourccs {
        assert!(
            formats.iter().any(|f| f.drm_format == fourcc
                && f.modifier == DRM_FORMAT_MOD_INVALID
                && f.external)
        );
    }
    assert!(r.exts.get().image_dma_buf_import);
    assert!(r.context().is_some());
    assert_eq!(count(&world.logs, "CDRMRenderer(drm): Using device"), 1);
    assert_eq!(count(&world.logs, "Creating CDRMRenderer on gpu"), 1);
    assert_eq!(count(&world.logs, "initDRMFormats failed"), 0);
}

fn attempt_refuses_a_non_drm_fd() {
    if !lavapipe_or_skip() {
        return;
    }
    let (backend, logs) = backend_with_logs();
    let memfd = rustix::fs::memfd_create("not-drm", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    assert!(DrmRenderer::attempt(backend.clone(), memfd.as_raw_fd()).is_null());
    assert!(DrmRenderer::attempt(backend, -1).is_null());
    assert_eq!(
        count(
            &logs,
            "CDRMRenderer(drm): Can't create renderer, no matching devices found"
        ),
        2
    );
}

/// An allocator that only reports a DRM fd (attempt(backend, allocator)).
struct FdAllocator {
    fd: i32,
    backend: Sp<Backend>,
}
impl Object for FdAllocator {}
hyperwm_utils::impl_castable!(FdAllocator: dyn IAllocator);
impl IAllocator for FdAllocator {
    fn acquire(
        &self,
        _params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        Sp::null()
    }
    fn get_backend(&self) -> Sp<Backend> {
        self.backend.clone()
    }
    fn drm_fd(&self) -> i32 {
        self.fd
    }
    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

fn attempt_on_an_allocator() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let allocator = upcast!(
        make_shared(FdAllocator {
            fd: world._fd.as_raw_fd(),
            backend: world.backend.clone()
        }),
        dyn IAllocator
    );
    let renderer = DrmRenderer::attempt_allocator(world.backend.clone(), allocator);
    assert!(renderer.valid());
    assert_eq!(renderer.drm_fd.get(), world._fd.as_raw_fd());
    assert_eq!(renderer.formats.get(), world.renderer.formats.get());

    let bad = upcast!(
        make_shared(FdAllocator {
            fd: -1,
            backend: world.backend.clone()
        }),
        dyn IAllocator
    );
    assert!(DrmRenderer::attempt_allocator(world.backend.clone(), bad).is_null());
    assert_eq!(
        count(&world.logs, "CDRMRenderer(gbm): Can't create renderer"),
        1
    );
}

fn clear_buffer_paints_opaque_black() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let buffer = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0xAB; 4]);
    world.renderer.clear_buffer(&*buffer);
    for y in 0..H {
        for x in 0..W {
            // glClearColor(0, 0, 0, 1)
            assert_eq!(buffer.pixel(x, y)[..3], [0, 0, 0], "pixel ({x}, {y})");
        }
    }

    let argb = MemBuffer::linear(DRM_FORMAT_ARGB8888, |_, _| [0xAB; 4]);
    world.renderer.clear_buffer(&*argb);
    assert_eq!(argb.pixel(3, 4), [0, 0, 0, 0xFF]);
    assert_eq!(count(&world.logs, "Vulkan (clear)"), 0);
}

fn blit_copies_the_source() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let to = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0; 4]);

    let result = world.renderer.blit(buf(&from), buf(&to), Sp::null(), -1);
    assert!(result.success);
    world.renderer.wait_for_blit();
    assert_holds_pattern(&to, DRM_FORMAT_XRGB8888);
    if let Some(fd) = &result.sync_fd {
        // The explicit fence signals once the copy is done.
        // SAFETY: the blit result owns the fd for this scope.
        let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
        assert!(hyperwm_vulkan::sync::wait_sync_file(fd, Some(Duration::from_secs(10))).unwrap());
    } else {
        skip("an explicit fence from the blit (lavapipe reports finished work as fd -1)");
    }

    // The renderer's attachments are on both buffers and are reused by the next blit.
    let input = from
        .buffer_base()
        .attachments
        .get::<DrmRendererBufferInputAttachment>();
    let output = to
        .buffer_base()
        .attachments
        .get::<DrmRendererBufferOutputAttachment>();
    assert!(input.valid() && input.tex.is_some() && input.renderer == world.renderer.self_.get());
    assert!(
        output.valid()
            && output.framebuffer.is_some()
            && output.renderer == world.renderer.self_.get()
    );

    to.bytes_mut().fill(0);
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), -1)
            .success
    );
    world.renderer.wait_for_blit();
    assert_holds_pattern(&to, DRM_FORMAT_XRGB8888);
    assert_eq!(
        count(
            &world.logs,
            "Vulkan (blit): No attachment in from, creating a new image"
        ),
        1
    );
    assert_eq!(
        count(
            &world.logs,
            "Vulkan (blit): No attachment in to, creating a new image"
        ),
        1
    );

    // Another renderer does not reuse this renderer's attachments.
    let other = world.renderer();
    assert!(other.blit(buf(&from), buf(&to), Sp::null(), -1).success);
    other.wait_for_blit();
    assert_eq!(
        count(
            &world.logs,
            "Vulkan (blit): No attachment in from, creating a new image"
        ),
        2
    );
    assert!(
        from.buffer_base()
            .attachments
            .get::<DrmRendererBufferInputAttachment>()
            .renderer
            == other.self_.get()
    );
}

fn blit_converts_into_the_destination_format() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let to = MemBuffer::linear(DRM_FORMAT_ABGR8888, |_, _| [0; 4]);
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), -1)
            .success
    );
    world.renderer.wait_for_blit();
    assert_holds_pattern(&to, DRM_FORMAT_ABGR8888);
    // XRGB8888 has no alpha: it samples as opaque.
    assert_eq!(to.pixel(5, 6)[3], 0xFF);
}

fn blit_refuses_null_and_mismatched_buffers() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    assert!(
        !world
            .renderer
            .blit(buf(&from), Sp::null(), Sp::null(), -1)
            .success
    );
    assert!(
        !world
            .renderer
            .blit(Sp::null(), buf(&from), Sp::null(), -1)
            .success
    );
    assert_eq!(
        count(
            &world.logs,
            "Vulkan (blit): null source or destination buffer"
        ),
        2
    );

    let small = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    // A buffer whose dmabuf reports another size.
    let mismatched = MemBuffer::new(
        DRM_FORMAT_XRGB8888,
        DRM_FORMAT_MOD_LINEAR,
        W * 4,
        0,
        pattern,
    );
    let mismatched_attrs = DmabufAttrs {
        size: Vector2D::new(W as f64 / 2.0, H as f64),
        ..mismatched.dmabuf()
    };
    let mismatched = make_shared(Resized {
        inner: mismatched,
        attrs: mismatched_attrs,
        base: BufferBase::default(),
    });
    assert!(
        !world
            .renderer
            .blit(
                buf(&small),
                upcast!(mismatched, dyn IBuffer),
                Sp::null(),
                -1
            )
            .success
    );
    assert_eq!(
        count(&world.logs, "Vulkan (blit): buffer sizes mismatched"),
        1
    );
}

/// A buffer that reports other dmabuf attributes than its memfd (a size
/// mismatch, a failed dmabuf).
struct Resized {
    inner: Sp<MemBuffer>,
    attrs: DmabufAttrs,
    base: BufferBase,
}
impl Object for Resized {
    fn destructor(&self) {
        self.base.events.destroy.emit(());
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(Resized: dyn IBuffer);
impl IBuffer for Resized {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        self.inner.caps()
    }
    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }
    fn update(&self, _damage: &Region) {}
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        self.attrs.success
    }
    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }
}

fn clear_buffer_skips_a_failed_dmabuf() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let inner = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0xAB; 4]);
    let attrs = DmabufAttrs {
        success: false,
        ..inner.dmabuf()
    };
    let failed = make_shared(Resized {
        inner: inner.clone(),
        attrs,
        base: BufferBase::default(),
    });
    world.renderer.clear_buffer(&*failed);
    assert_eq!(
        count(&world.logs, "Vulkan (clear): cannot clear a non-dmabuf"),
        1
    );
    assert_eq!(inner.pixel(0, 0), [0xAB; 4]);
}

/// A destination the renderer cannot import (a tiled modifier lavapipe lacks) but can map.
fn unimportable(format: u32, stride: u32, caps: u32) -> Sp<MemBuffer> {
    MemBuffer::new(format, I915_FORMAT_MOD_X_TILED, stride, caps, |_, _| [0; 4])
}

fn blit_cpu_fallback_into_rgb() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    // A padded stride: rows are copied with the destination's stride.
    let to = unimportable(DRM_FORMAT_XRGB8888, W * 4 + 64, BUFFER_CAPABILITY_DATAPTR);
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), -1)
            .success
    );
    assert_holds_pattern(&to, DRM_FORMAT_XRGB8888);
    assert_eq!(
        count(&world.logs, "FAIL, format is unsupported by Vulkan"),
        1
    );
    assert_eq!(
        count(
            &world.logs,
            "Vulkan (blit): destination not renderable, using CPU copy"
        ),
        1
    );
    let cpu_only = to
        .buffer_base()
        .attachments
        .get::<DrmRendererBufferCpuOnlyAttachment>();
    assert!(cpu_only.valid() && cpu_only.renderer == world.renderer.self_.get());

    // The next blit goes straight to the CPU copy (no verification, no new marker).
    to.bytes_mut().fill(0);
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), -1)
            .success
    );
    assert_holds_pattern(&to, DRM_FORMAT_XRGB8888);
    assert_eq!(
        count(&world.logs, "FAIL, format is unsupported by Vulkan"),
        1
    );
    assert_eq!(
        count(&world.logs, "destination not renderable, using CPU copy"),
        1
    );
}

fn blit_cpu_fallback_into_bgr() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let to = unimportable(DRM_FORMAT_XBGR8888, W * 4, BUFFER_CAPABILITY_DATAPTR);
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), -1)
            .success
    );
    assert_holds_pattern(&to, DRM_FORMAT_XBGR8888);
    // GL_RGBA reads give opaque alpha for a source without alpha.
    assert_eq!(to.pixel(7, 9)[3], 0xFF);
}

fn blit_cpu_fallback_rejections() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);

    let unmapped = unimportable(DRM_FORMAT_XRGB8888, W * 4, 0);
    assert!(
        !world
            .renderer
            .blit(buf(&from), buf(&unmapped), Sp::null(), -1)
            .success
    );
    assert_eq!(
        count(
            &world.logs,
            "Vulkan (blit): destination cannot be imported and has no CPU mapping"
        ),
        1
    );

    let rgb565 = MemBuffer::new(
        DRM_FORMAT_RGB565,
        I915_FORMAT_MOD_X_TILED,
        W * 4,
        BUFFER_CAPABILITY_DATAPTR,
        |_, _| [0; 4],
    );
    assert!(
        !world
            .renderer
            .blit(buf(&from), buf(&rgb565), Sp::null(), -1)
            .success
    );
    assert_eq!(count(&world.logs, "not supported for CPU fallback"), 1);

    // A stride below a row of the source.
    let narrow = unimportable(DRM_FORMAT_XRGB8888, W * 2, BUFFER_CAPABILITY_DATAPTR);
    assert!(
        !world
            .renderer
            .blit(buf(&from), buf(&narrow), Sp::null(), -1)
            .success
    );
    assert_eq!(
        count(
            &world.logs,
            "Vulkan (blit): buffer sizes invalid for CPU fallback"
        ),
        1
    );
}

fn blit_through_an_intermediate_buffer() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let primary = world.renderer();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let to = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0; 4]);

    // A source this renderer reads through the primary renderer: an input
    // attachment without image and with an intermediate buffer.
    let attachment = make_shared(DrmRendererBufferInputAttachment::new(
        world.renderer.self_.get(),
        None,
        vec![0; (W * H * 4) as usize],
    ));
    from.buffer_base()
        .attachments
        .add(upcast!(attachment.clone(), dyn IAttachment));

    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), primary.clone(), -1)
            .success
    );
    world.renderer.wait_for_blit();
    assert_holds_pattern(&to, DRM_FORMAT_XRGB8888);
    // The intermediate buffer holds the source as GL_RGBA bytes (R, G, B, A).
    let intermediate = attachment.intermediate_buf.get();
    let [b, g, r, _] = pattern(10, 3);
    let at = ((3 * W + 10) * 4) as usize;
    assert_eq!(intermediate[at..at + 4], [r, g, b, 0xFF]);
    // The primary renderer read it through its own output attachment.
    assert!(
        from.buffer_base()
            .attachments
            .get::<DrmRendererBufferOutputAttachment>()
            .renderer
            == primary.self_.get()
    );
    assert_eq!(
        count(&world.logs, "No attachment in from, creating a new image"),
        0
    );

    // The CPU path copies the intermediate buffer itself.
    let cpu = unimportable(DRM_FORMAT_XRGB8888, W * 4, BUFFER_CAPABILITY_DATAPTR);
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&cpu), primary, -1)
            .success
    );
    assert_holds_pattern(&cpu, DRM_FORMAT_XRGB8888);
}

fn blit_allocates_an_intermediate_buffer() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let primary = world.renderer();
    // A source neither renderer can import (a tiled modifier lavapipe lacks).
    let from = MemBuffer::new(
        DRM_FORMAT_XRGB8888,
        I915_FORMAT_MOD_X_TILED,
        W * 4,
        0,
        pattern,
    );
    let to = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0x77; 4]);

    let result = world
        .renderer
        .blit(buf(&from), buf(&to), primary.clone(), -1);
    assert!(result.success);
    world.renderer.wait_for_blit();
    assert_eq!(
        count(
            &world.logs,
            "Failed to create image from source buffer directly, allocating intermediate buffer"
        ),
        1
    );
    let attachment = from
        .buffer_base()
        .attachments
        .get::<DrmRendererBufferInputAttachment>();
    assert_eq!(
        attachment.intermediate_buf.borrow().len(),
        (W * H * 4) as usize
    );
    // The primary renderer could not read it either; the zeroed buffer is drawn.
    assert!(count(&world.logs, "Vulkan (readBuffer): createEGLImage failed") >= 1);
    assert_eq!(to.pixel(1, 1)[..3], [0, 0, 0]);
}

fn blit_without_a_source_image_draws_black() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::new(
        DRM_FORMAT_XRGB8888,
        I915_FORMAT_MOD_X_TILED,
        W * 4,
        0,
        pattern,
    );
    let to = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0x77; 4]);
    // No primary renderer: GL samples the missing texture as (0, 0, 0, 1).
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), -1)
            .success
    );
    world.renderer.wait_for_blit();
    assert_eq!(
        count(&world.logs, "Vulkan (glTex): createEGLImage failed"),
        1
    );
    assert_eq!(to.pixel(2, 2)[..3], [0, 0, 0]);
}

fn read_buffer_in_both_gl_formats() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_ARGB8888, |x, y| {
        let [b, g, r, _] = pattern(x, y);
        [b, g, r, 0x80]
    });
    let stride = W * 4 + 32;
    let mut out = vec![0u8; (stride * H) as usize];

    // GL_BGRA_EXT of an ARGB8888 buffer: the bytes as they are.
    assert!(
        world
            .renderer
            .read_buffer(buf(&from), &mut out, DRM_FORMAT_ARGB8888, stride)
    );
    let [b, g, r, _] = pattern(9, 5);
    let at = (5 * stride + 9 * 4) as usize;
    assert_eq!(out[at..at + 4], [b, g, r, 0x80]);

    // GL_RGBA, tightly packed.
    let mut packed = vec![0u8; (W * H * 4) as usize];
    assert!(
        world
            .renderer
            .read_buffer(buf(&from), &mut packed, DRM_FORMAT_ABGR8888, 0)
    );
    let at = ((5 * W + 9) * 4) as usize;
    assert_eq!(packed[at..at + 4], [r, g, b, 0x80]);

    // Too small an output fails.
    let mut short = vec![0u8; 16];
    assert!(
        !world
            .renderer
            .read_buffer(buf(&from), &mut short, DRM_FORMAT_ABGR8888, 0)
    );
}

fn blit_waits_for_explicit_fences() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let to = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0; 4]);

    // A readable fd is a signalled fence: no wait.
    let (rx, tx) = rustix::pipe::pipe().unwrap();
    rustix::io::write(&tx, b"x").unwrap();
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), rx.as_raw_fd())
            .success
    );
    world.renderer.wait_for_blit();
    assert_holds_pattern(&to, DRM_FORMAT_XRGB8888);

    // An fd that is not readable yet is waited for before the copy (waitOnSync): it becomes
    // readable (signals) a little later, from another thread.
    let (rx2, tx2) = rustix::pipe::pipe().unwrap();
    to.bytes_mut().fill(0);
    let signaller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        rustix::io::write(&tx2, b"x").unwrap();
        tx2
    });
    assert!(
        world
            .renderer
            .blit(buf(&from), buf(&to), Sp::null(), rx2.as_raw_fd())
            .success
    );
    world.renderer.wait_for_blit();
    drop(signaller.join().unwrap());
    assert_holds_pattern(&to, DRM_FORMAT_XRGB8888);
}

fn attachments_outlive_their_renderer() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = World::new();
    let renderer = world.renderer();
    let from = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let to = MemBuffer::linear(DRM_FORMAT_XRGB8888, |_, _| [0; 4]);
    assert!(renderer.blit(buf(&from), buf(&to), Sp::null(), -1).success);
    drop(renderer);
    // The attachments see an expired renderer and only drop their Vulkan objects.
    assert!(
        from.buffer_base()
            .attachments
            .get::<DrmRendererBufferInputAttachment>()
            .renderer
            .expired()
    );
    drop(from);
    drop(to);
}

fn blit_matrix_maps_the_unit_square_onto_clip_space() {
    // the DRM backend's projection: FLIPPED_180 on the box and on the projection cancel out, so (u, v) lands on
    // (2u - 1, 2v - 1): row-major [2, 0, -1; 0, 2, -1; 0, 0, 1], uploaded transposed (column-major).
    assert_eq!(
        blit_matrix(W as f64, H as f64),
        [2.0, 0.0, 0.0, 0.0, 2.0, 0.0, -1.0, -1.0, 1.0]
    );
    assert_eq!(
        blit_matrix(1920.0, 1080.0),
        [2.0, 0.0, 0.0, 0.0, 2.0, 0.0, -1.0, -1.0, 1.0]
    );
}

// ---------------------------------------------------------------------------
// KMS framebuffers and multi-GPU on the DRM backend
// ---------------------------------------------------------------------------

/// A GPU with one 640x480 output, small enough for lavapipe.
fn small_gpu(primary_minor: u32, render_minor: u32, connector_type: u32) -> MockDrmConfig {
    MockDrmConfig {
        primary_minor,
        render_minor: Some(render_minor),
        crtcs: 1,
        planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
        connectors: vec![MockConnectorConfig::connected(
            connector_type,
            vec![cvt_rb_mode(640, 480, 60)],
            (300, 200),
        )],
        ..MockDrmConfig::default()
    }
}

struct Started {
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _listener: ListenerHandle,
    backend: Sp<Backend>,
}

fn start(env: &TestEnv) -> Started {
    let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
    assert!(backend.valid());
    let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
    let sink = outputs.clone();
    let listener = backend
        .events
        .new_output
        .listen(move |o| sink.borrow_mut().push(o.clone()));
    assert!(backend.start(), "the DRM backend starts on the mock");
    Started {
        outputs,
        _listener: listener,
        backend,
    }
}

fn drm_backends(backend: &Sp<Backend>) -> Vec<Sp<DrmBackend>> {
    backend
        .get_implementations()
        .into_iter()
        .filter(|i| i.type_() == BackendType::Drm)
        .map(|i| dynamic_pointer_cast::<DrmBackend, _>(&i))
        .collect()
}

fn fb_import_reuse_and_drop() {
    if !lavapipe_or_skip() {
        return;
    }
    let env = TestEnv::new(
        "drm-renderer-fb",
        vec![small_gpu(0, 128, DRM_MODE_CONNECTOR_EDP)],
    );
    let started = start(&env);
    let drm = drm_backends(&started.backend).remove(0);

    let buffer = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let mut is_new = false;
    let fb = DrmFb::create(buf(&buffer), drm.downgrade(), Some(&mut is_new));
    assert!(fb.valid() && is_new);
    let id = fb.id.get();
    assert_ne!(id, 0);
    assert!(!fb.dead.get());
    // The GEM handles were closed after ADDFB2 (closeHandles).
    assert_eq!(fb.bo_handles.get(), [0; 4]);

    let state = env.gpus[0].snapshot();
    let kms = state
        .framebuffers
        .iter()
        .find(|f| f.id == id)
        .expect("the framebuffer exists in KMS");
    assert_eq!(
        (kms.width, kms.height, kms.format, kms.modifier),
        (W, H, DRM_FORMAT_XRGB8888, DRM_FORMAT_MOD_LINEAR)
    );
    assert_eq!(kms.pitches[0], W * 4);
    assert_eq!(
        env.gpus[0].read_fb(id).expect("the framebuffer's bytes")[..4],
        pattern(0, 0)
    );
    assert!(
        state
            .buffers
            .iter()
            .all(|b| b.handles.is_empty() || !b.imported),
        "imported GEM handles are closed: {:?}",
        state.buffers
    );

    // Reuse through the buffer's attachment.
    let again = DrmFb::create(buf(&buffer), drm.downgrade(), Some(&mut is_new));
    assert!(again == fb && !is_new);

    // reimport: dropped from KMS and imported again under a new id.
    fb.reimport();
    let new_id = fb.id.get();
    assert_ne!(new_id, 0);
    let ids: Vec<u32> = env.gpus[0]
        .snapshot()
        .framebuffers
        .iter()
        .map(|f| f.id)
        .collect();
    assert!(ids.contains(&new_id) && !ids.contains(&id), "{ids:?}");

    // The buffer goes: the framebuffer is dropped from KMS and dead.
    drop(again);
    drop(buffer);
    assert!(fb.dead.get());
    assert_eq!(fb.id.get(), 0);
    assert!(
        env.gpus[0]
            .snapshot()
            .framebuffers
            .iter()
            .all(|f| f.id != new_id)
    );
    drop(fb);
    assert!(!env.logged("drm: Failed to close a buffer"));
}

fn fb_marks_unimportable_buffers() {
    if !lavapipe_or_skip() {
        return;
    }
    let mut config = small_gpu(0, 128, DRM_MODE_CONNECTOR_EDP);
    config.caps.addfb2_modifiers = false;
    let env = TestEnv::new("drm-renderer-fb-unimportable", vec![config]);
    let started = start(&env);
    let drm = drm_backends(&started.backend).remove(0);

    // Without ADDFB2 modifiers, linear and implicit buffers import with plain ADDFB2.
    let linear = MemBuffer::linear(DRM_FORMAT_XRGB8888, pattern);
    let fb = DrmFb::create(buf(&linear), drm.downgrade(), None);
    assert!(fb.valid());
    let kms = env.gpus[0]
        .snapshot()
        .framebuffers
        .into_iter()
        .find(|f| f.id == fb.id.get())
        .unwrap();
    assert_eq!(
        kms.modifier, DRM_FORMAT_MOD_INVALID,
        "ADDFB2 without DRM_MODE_FB_MODIFIERS"
    );

    // An explicit modifier cannot be imported: the buffer is marked and refused from then on.
    let tiled = MemBuffer::new(
        DRM_FORMAT_XRGB8888,
        I915_FORMAT_MOD_X_TILED,
        W * 4,
        0,
        pattern,
    );
    assert!(DrmFb::create(buf(&tiled), drm.downgrade(), None).is_null());
    assert!(
        env.logged("drm: drmModeAddFB2WithModifiers unsupported and buffer has explicit modifiers")
    );
    assert!(env.logged("drm: Failed to submit a buffer to KMS"));
    assert!(
        tiled
            .buffer_base()
            .attachments
            .has::<hyperwm_backend::backend::drm::DrmBufferUnimportable>()
    );
    assert!(DrmFb::create(buf(&tiled), drm.downgrade(), None).is_null());
    assert!(env.logged("drm: Buffer submitted is unimportable"));

    // A buffer without dmabuf.
    let attrs = DmabufAttrs {
        success: false,
        ..linear.dmabuf()
    };
    let failed = make_shared(Resized {
        inner: linear.clone(),
        attrs,
        base: BufferBase::default(),
    });
    assert!(DrmFb::create(upcast!(failed, dyn IBuffer), drm.downgrade(), None).is_null());
    assert!(env.logged("drm: Buffer submitted has no dmabuf or a drm handle"));
    drop(fb);
}

fn fb_with_modifiers_records_them() {
    if !lavapipe_or_skip() {
        return;
    }
    let env = TestEnv::new(
        "drm-renderer-fb-modifiers",
        vec![small_gpu(0, 128, DRM_MODE_CONNECTOR_EDP)],
    );
    let started = start(&env);
    let drm = drm_backends(&started.backend).remove(0);

    // drmModeAddFB2WithModifiers with the buffer's modifier on every plane.
    let tiled = MemBuffer::new(
        DRM_FORMAT_XRGB8888,
        I915_FORMAT_MOD_X_TILED,
        W * 4,
        0,
        pattern,
    );
    let fb = DrmFb::create(buf(&tiled), drm.downgrade(), None);
    assert!(fb.valid());
    let kms = env.gpus[0]
        .snapshot()
        .framebuffers
        .into_iter()
        .find(|f| f.id == fb.id.get())
        .unwrap();
    assert_eq!(kms.modifier, I915_FORMAT_MOD_X_TILED);
    assert_ne!(kms.flags & hyperwm_drm::DRM_MODE_FB_MODIFIERS, 0);
    drop(fb);
    drop(tiled);
}

fn enable(output: &Sp<dyn IOutput>) {
    let base = output.output_base();
    let mode = base
        .modes
        .borrow()
        .iter()
        .find(|m| m.preferred)
        .cloned()
        .expect("a preferred mode");
    base.state.set_enabled(true);
    base.state.set_mode(mode.clone());
    base.state.set_format(DRM_FORMAT_XRGB8888);
    let swapchain = base.swapchain.get();
    let mut options = swapchain.current_options();
    options.length = 2;
    options.size = mode.pixel_size;
    options.format = DRM_FORMAT_XRGB8888;
    assert!(swapchain.reconfigure(&options));
}

/// Fills the next swapchain buffer of `output` with `pattern` and queues it.
fn queue_pattern(output: &Sp<dyn IOutput>, shift: u8) -> Sp<dyn IBuffer> {
    let base = output.output_base();
    let buffer = base.swapchain.get().next(None);
    let attrs = buffer.dmabuf();
    let (ptr, _, len) = buffer.begin_data_ptr(0);
    assert!(!ptr.is_null(), "the dumb buffer is mapped");
    // SAFETY: begin_data_ptr maps `len` bytes until end_data_ptr.
    let bytes = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
    for y in 0..attrs.size.y as u32 {
        for x in 0..attrs.size.x as u32 {
            let at = (y * attrs.strides[0] + x * 4) as usize;
            let [b, g, r, a] = pattern(x, y);
            bytes[at..at + 4].copy_from_slice(&[b.wrapping_add(shift), g, r, a]);
        }
    }
    buffer.end_data_ptr();
    base.state.set_buffer(buffer.clone());
    buffer
}

/// The bytes the primary plane of `gpu` scans out.
fn scanout(gpu: &MockDrm) -> (Vec<u8>, u32) {
    let state = gpu.snapshot();
    let plane = state
        .planes
        .iter()
        .find(|p| p.type_ == hyperwm_drm_mock::MockPlaneType::Primary)
        .unwrap();
    let fb = state
        .framebuffers
        .iter()
        .find(|f| f.id == plane.fb_id)
        .expect("the primary plane scans out a framebuffer");
    (gpu.read_fb(fb.id).unwrap(), fb.pitches[0])
}

fn mgpu_blit_end_to_end() {
    if !lavapipe_or_skip() {
        return;
    }
    let env = TestEnv::new(
        "drm-renderer-mgpu",
        vec![
            small_gpu(0, 128, DRM_MODE_CONNECTOR_EDP),
            small_gpu(1, 129, DRM_MODE_CONNECTOR_DISPLAY_PORT),
        ],
    );
    let started = start(&env);
    let backends = drm_backends(&started.backend);
    assert_eq!(backends.len(), 2);
    let outputs = started.outputs.borrow().clone();
    assert_eq!(outputs.len(), 2);

    // The output of the secondary GPU (its backend has a primary).
    let secondary = outputs
        .iter()
        .find(|o| {
            let impl_: Sp<dyn IBackendImplementation> = drm_output(o).get_backend();
            impl_.get_primary().valid()
        })
        .cloned()
        .expect("an output on the secondary GPU");
    let secondary_gpu = env
        .gpus
        .iter()
        .find(|g| {
            g.snapshot()
                .connectors
                .iter()
                .any(|c| c.name.starts_with("DP"))
        })
        .cloned()
        .unwrap();

    // The primary GPU gathered the renderer's formats; buildGlFormats keeps renderable and implicit modifiers.
    let primary_backend = backends.iter().find(|b| !b.get_primary().valid()).unwrap();
    let renderable = primary_backend.get_renderable_formats();
    let xrgb = renderable
        .iter()
        .find(|f| f.drm_format == DRM_FORMAT_XRGB8888)
        .expect("XRGB8888 is renderable");
    assert!(
        xrgb.modifiers.contains(&DRM_FORMAT_MOD_LINEAR)
            && xrgb.modifiers.contains(&DRM_FORMAT_MOD_INVALID)
    );

    // The secondary output's buffers come from the primary GPU; a commit blits them into the secondary GPU's buffers.
    enable(&secondary);
    let primary_buffer = queue_pattern(&secondary, 0);
    assert!(secondary.commit(), "the multi-GPU modeset succeeds");
    env.complete_frames(&started.backend);
    assert!(env.logged("drm: Initializing secondary renderer on"));

    let (bytes, pitch) = scanout(&secondary_gpu);
    for (x, y) in [(0u32, 0u32), (17, 3), (639, 479), (320, 240)] {
        let at = (y * pitch + x * 4) as usize;
        let [b, g, r, _] = pattern(x, y);
        assert_eq!(bytes[at..at + 3], [b, g, r], "scanout pixel ({x}, {y})");
    }
    // The scanned-out framebuffer is not the primary GPU's buffer itself.
    let primary_fb = primary_buffer
        .buffer_base()
        .attachments
        .get::<hyperwm_backend::backend::drm::DrmBufferAttachment>();
    assert!(
        !primary_fb.valid() || {
            let state = secondary_gpu.snapshot();
            let plane = state
                .planes
                .iter()
                .find(|p| p.type_ == hyperwm_drm_mock::MockPlaneType::Primary)
                .unwrap()
                .fb_id;
            primary_fb.fb.id.get() != plane
        }
    );

    // A page flip with new contents is blitted again.
    queue_pattern(&secondary, 1);
    assert!(secondary.commit());
    env.complete_frames(&started.backend);
    let (bytes, pitch) = scanout(&secondary_gpu);
    let at = (5 * pitch + 6 * 4) as usize;
    assert_eq!(bytes[at], pattern(6, 5)[0].wrapping_add(1));

    // Disabling the last output of the secondary GPU releases its renderer and swapchains.
    secondary.output_base().state.set_enabled(false);
    assert!(secondary.commit());
    env.complete_frames(&started.backend);
    queue_frame_after_disable(&env, &started, &secondary);
    assert!(
        env.logged("drm: Deinitializing secondary renderer on"),
        "{:?}",
        env.logs.borrow()
    );
}

/// updateSecondaryRendererState runs at the next commit after the disable.
fn queue_frame_after_disable(env: &TestEnv, started: &Started, output: &Sp<dyn IOutput>) {
    if env.logged("drm: Deinitializing secondary renderer on") {
        return;
    }
    output.output_base().state.set_enabled(false);
    let _ = output.commit();
    env.complete_frames(&started.backend);
}

fn drm_output(output: &Sp<dyn IOutput>) -> Sp<DrmOutput> {
    dynamic_pointer_cast::<DrmOutput, _>(output)
}

fn main() {
    // SAFETY: first statement of main, before any other thread exists.
    let _lavapipe = unsafe { hyperwm_vulkan::testing::use_lavapipe() };

    run_cases(&[
        (
            "blit_matrix_maps_the_unit_square_onto_clip_space",
            &blit_matrix_maps_the_unit_square_onto_clip_space,
        ),
        ("attempt_on_mock_render_node", &attempt_on_mock_render_node),
        (
            "attempt_refuses_a_non_drm_fd",
            &attempt_refuses_a_non_drm_fd,
        ),
        ("attempt_on_an_allocator", &attempt_on_an_allocator),
        (
            "clear_buffer_paints_opaque_black",
            &clear_buffer_paints_opaque_black,
        ),
        (
            "clear_buffer_skips_a_failed_dmabuf",
            &clear_buffer_skips_a_failed_dmabuf,
        ),
        ("blit_copies_the_source", &blit_copies_the_source),
        (
            "blit_converts_into_the_destination_format",
            &blit_converts_into_the_destination_format,
        ),
        (
            "blit_refuses_null_and_mismatched_buffers",
            &blit_refuses_null_and_mismatched_buffers,
        ),
        ("blit_cpu_fallback_into_rgb", &blit_cpu_fallback_into_rgb),
        ("blit_cpu_fallback_into_bgr", &blit_cpu_fallback_into_bgr),
        (
            "blit_cpu_fallback_rejections",
            &blit_cpu_fallback_rejections,
        ),
        (
            "blit_through_an_intermediate_buffer",
            &blit_through_an_intermediate_buffer,
        ),
        (
            "blit_allocates_an_intermediate_buffer",
            &blit_allocates_an_intermediate_buffer,
        ),
        (
            "blit_without_a_source_image_draws_black",
            &blit_without_a_source_image_draws_black,
        ),
        (
            "read_buffer_in_both_gl_formats",
            &read_buffer_in_both_gl_formats,
        ),
        (
            "blit_waits_for_explicit_fences",
            &blit_waits_for_explicit_fences,
        ),
        (
            "attachments_outlive_their_renderer",
            &attachments_outlive_their_renderer,
        ),
        ("fb_import_reuse_and_drop", &fb_import_reuse_and_drop),
        (
            "fb_marks_unimportable_buffers",
            &fb_marks_unimportable_buffers,
        ),
        (
            "fb_with_modifiers_records_them",
            &fb_with_modifiers_records_them,
        ),
        ("mgpu_blit_end_to_end", &mgpu_blit_end_to_end),
    ]);
}
