// HyperWM tests of the swapchain on a fake allocator. Expected values: the
// clear, resize-only and full reconfigure paths, `next`'s rotation and age,
// `rollback` and `contains`.

use std::cell::{Cell, RefCell};
use std::os::fd::RawFd;
use std::rc::Rc;

use hyperwm_backend::allocator::{
    AllocatorBufferParams, AllocatorType, IAllocator, Swapchain, SwapchainOptions,
};
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::{
    BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888,
};
use hyperwm_utils::math::{Region, Vector2D};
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

fn fake_impl() -> Sp<dyn IBackendImplementation> {
    let formats = vec![DrmFormat {
        drm_format: DRM_FORMAT_XRGB8888,
        modifiers: vec![DRM_FORMAT_MOD_LINEAR],
    }];
    hyperwm_utils::upcast!(
        make_shared(FakeImpl { formats }),
        dyn IBackendImplementation
    )
}

/// A buffer of the fake allocator: remembers its serial and parameters.
struct FakeBuffer {
    base: BufferBase,
    serial: usize,
    attrs: DmabufAttrs,
}

impl Object for FakeBuffer {
    fn destructor(&self) {
        self.base.events.destroy.emit(());
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(FakeBuffer: dyn IBuffer);

impl IBuffer for FakeBuffer {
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

/// An allocator that hands out `FakeBuffer`s, choosing ARGB8888 for
/// `DRM_FORMAT_INVALID`, and fails once `fail_after` buffers were made.
struct FakeAllocator {
    backend: Wp<Backend>,
    made: Cell<usize>,
    fail_after: Cell<usize>,
    params: RefCell<Vec<AllocatorBufferParams>>,
    swapchains: RefCell<Vec<Sp<Swapchain>>>,
}

impl Object for FakeAllocator {}
hyperwm_utils::impl_castable!(FakeAllocator: dyn IAllocator);

impl IAllocator for FakeAllocator {
    fn acquire(&self, params: &AllocatorBufferParams, swapchain: Sp<Swapchain>) -> Sp<dyn IBuffer> {
        self.params.borrow_mut().push(*params);
        self.swapchains.borrow_mut().push(swapchain);
        if self.made.get() >= self.fail_after.get() {
            return Sp::null();
        }
        self.made.set(self.made.get() + 1);
        let format = if params.format == DRM_FORMAT_INVALID {
            DRM_FORMAT_ARGB8888
        } else {
            params.format
        };
        let attrs = DmabufAttrs {
            success: true,
            size: params.size,
            format,
            modifier: DRM_FORMAT_MOD_LINEAR,
            ..Default::default()
        };
        hyperwm_utils::upcast!(
            make_shared(FakeBuffer {
                base: BufferBase::default(),
                serial: self.made.get(),
                attrs,
            }),
            dyn IBuffer
        )
    }
    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }
    fn drm_fd(&self) -> RawFd {
        -1
    }
    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

struct World {
    backend: Sp<Backend>,
    logs: Logs,
    allocator: Sp<FakeAllocator>,
    swapchain: Sp<Swapchain>,
}

fn world() -> World {
    let (backend, logs) = backend_with_logs();
    let allocator = make_shared(FakeAllocator {
        backend: backend.downgrade(),
        made: Cell::new(0),
        fail_after: Cell::new(usize::MAX),
        params: RefCell::new(Vec::new()),
        swapchains: RefCell::new(Vec::new()),
    });
    let swapchain = Swapchain::create(
        hyperwm_utils::upcast!(allocator.clone(), dyn IAllocator),
        fake_impl(),
    );
    World {
        backend,
        logs,
        allocator,
        swapchain,
    }
}

fn options(length: usize, w: f64, h: f64, format: u32) -> SwapchainOptions {
    SwapchainOptions {
        length,
        size: Vector2D::new(w, h),
        format,
        scanout: true,
        ..Default::default()
    }
}

fn serial(buffer: &Sp<dyn IBuffer>) -> usize {
    hyperwm_utils::memory::dynamic_pointer_cast::<FakeBuffer, _>(buffer).serial
}

fn release(world: World) {
    world.allocator.swapchains.borrow_mut().clear();
    drop(world.swapchain);
    drop(world.allocator);
    drop(world.backend);
}

#[test]
fn swapchain_clear_on_empty_size_or_length() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    assert_eq!(w.allocator.made.get(), 2);

    // size {} clears
    assert!(
        w.swapchain
            .reconfigure(&options(2, 0.0, 0.0, DRM_FORMAT_XRGB8888))
    );
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "Swapchain: Clearing"
    ));
    assert_eq!(w.swapchain.current_options().size, Vector2D::default());
    release(w);
}

#[test]
#[should_panic]
fn swapchain_next_after_clear_by_size_panics() {
    // the swapchain: after a clear by size the options keep length 2 but the
    // buffers are gone; `buffers.at()` throws (std::out_of_range).
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 0.0, 0.0, DRM_FORMAT_XRGB8888))
    );
    let _ = w.swapchain.next(None);
}

#[test]
fn swapchain_clear_on_zero_length() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(3, 32.0, 32.0, DRM_FORMAT_XRGB8888))
    );
    assert!(
        w.swapchain
            .reconfigure(&options(0, 32.0, 32.0, DRM_FORMAT_XRGB8888))
    );
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "Swapchain: Clearing"
    ));
    assert_eq!(w.swapchain.current_options().length, 0);
    assert!(w.swapchain.next(None).is_null());
    release(w);
}

#[test]
fn swapchain_full_reconfigure_picks_the_buffer_format() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(3, 128.0, 64.0, DRM_FORMAT_INVALID))
    );
    assert_eq!(w.allocator.made.get(), 3);
    // the options take the format of the first buffer's dmabuf
    assert_eq!(w.swapchain.current_options().format, DRM_FORMAT_ARGB8888);
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "Swapchain: Reconfigured a swapchain to"
    ));
    assert!(logged(&w.logs, BackendLogLevel::Debug, "AR24"));

    // the params passed to the allocator and the swapchain itself
    let params = w.allocator.params.borrow().clone();
    assert_eq!(params.len(), 3);
    for p in params {
        assert_eq!(p.size, Vector2D::new(128.0, 64.0));
        assert_eq!(p.format, DRM_FORMAT_INVALID);
        assert!(p.scanout);
        assert!(!p.cursor && !p.multigpu);
    }
    assert!(
        w.allocator
            .swapchains
            .borrow()
            .iter()
            .all(|s| *s == w.swapchain)
    );
    release(w);
}

#[test]
fn swapchain_same_options_do_nothing() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    // DRM_FORMAT_INVALID matches any current format
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_INVALID))
    );
    assert_eq!(w.allocator.made.get(), 2);
    assert_eq!(w.swapchain.current_options().format, DRM_FORMAT_XRGB8888);
    release(w);
}

#[test]
fn swapchain_resize_only_keeps_buffers() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let first = [w.swapchain.next(None), w.swapchain.next(None)];

    assert!(
        w.swapchain
            .reconfigure(&options(4, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    assert_eq!(w.allocator.made.get(), 4);
    assert!(first.iter().all(|b| w.swapchain.contains(b.clone())));
    assert!(logged(
        &w.logs,
        BackendLogLevel::Debug,
        "Swapchain: Resized a"
    ));
    assert!(logged(&w.logs, BackendLogLevel::Debug, "to length 4"));
    assert_eq!(w.swapchain.current_options().length, 4);

    // shrinking pops from the back: serials 1 and 2 stay
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    assert_eq!(w.allocator.made.get(), 4);
    let mut serials: Vec<usize> = (0..2).map(|_| serial(&w.swapchain.next(None))).collect();
    serials.sort();
    assert_eq!(serials, vec![1, 2]);
    drop(first);
    release(w);
}

#[test]
fn swapchain_resize_uses_the_previous_options() {
    // the swapchain `resize` acquires with `options` before they are replaced.
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(1, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let mut grown = options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888);
    grown.cursor = true;
    assert!(w.swapchain.reconfigure(&grown));
    let params = w.allocator.params.borrow().clone();
    assert_eq!(params.len(), 2);
    assert!(!params[1].cursor);
    assert!(w.swapchain.current_options().cursor);
    release(w);
}

#[test]
fn swapchain_size_change_reallocates_everything() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let old = w.swapchain.next(None);
    assert!(
        w.swapchain
            .reconfigure(&options(2, 32.0, 32.0, DRM_FORMAT_XRGB8888))
    );
    assert_eq!(w.allocator.made.get(), 4);
    assert!(!w.swapchain.contains(old.clone()));
    // a format change too
    assert!(
        w.swapchain
            .reconfigure(&options(2, 32.0, 32.0, DRM_FORMAT_ARGB8888))
    );
    assert_eq!(w.allocator.made.get(), 6);
    assert_eq!(w.swapchain.current_options().format, DRM_FORMAT_ARGB8888);
    drop(old);
    release(w);
}

#[test]
fn swapchain_failed_full_reconfigure_keeps_state() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let kept = w.swapchain.next(None);
    w.allocator.fail_after.set(3);
    assert!(
        !w.swapchain
            .reconfigure(&options(2, 16.0, 16.0, DRM_FORMAT_XRGB8888))
    );
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "Swapchain: Failed acquiring a buffer"
    ));
    assert!(w.swapchain.contains(kept.clone()));
    assert_eq!(
        w.swapchain.current_options().size,
        Vector2D::new(64.0, 64.0)
    );
    drop(kept);
    release(w);
}

#[test]
fn swapchain_failed_resize_keeps_options() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    w.allocator.fail_after.set(3);
    assert!(
        !w.swapchain
            .reconfigure(&options(5, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    assert!(logged(
        &w.logs,
        BackendLogLevel::Error,
        "Swapchain: Failed acquiring a buffer"
    ));
    assert_eq!(w.swapchain.current_options().length, 2);
    release(w);
}

#[test]
fn swapchain_next_rotates_and_reports_age() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(3, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let mut age = -1;
    // lastAcquired starts at 0, so the first buffer handed out is index 1.
    // HyperWM: a buffer handed out for the first time reports age 0 (unknown
    // contents); afterwards every buffer reports the length.
    let handed: Vec<(i32, usize)> = (0..5)
        .map(|_| {
            let b = w.swapchain.next(Some(&mut age));
            (age, serial(&b))
        })
        .collect();
    assert_eq!(handed, vec![(0, 2), (0, 3), (0, 1), (3, 2), (3, 3)]);
    release(w);
}

#[test]
fn swapchain_new_buffers_report_age_zero_once() {
    let w = world();
    let mut age = -1;
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    // indices 1, 0, 1: both buffers are new once
    let ages: Vec<i32> = (0..3)
        .map(|_| {
            let _ = w.swapchain.next(Some(&mut age));
            age
        })
        .collect();
    assert_eq!(ages, vec![0, 0, 2]);

    // A rolled-back buffer comes back with the length (its contents are known).
    w.swapchain.rollback();
    let _ = w.swapchain.next(Some(&mut age));
    assert_eq!(age, 2);

    // Growing only adds index 2, which is new; indices 0 and 1 keep their contents.
    assert!(
        w.swapchain
            .reconfigure(&options(3, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let ages: Vec<i32> = (0..3)
        .map(|_| {
            let _ = w.swapchain.next(Some(&mut age));
            age
        })
        .collect();
    assert_eq!(ages, vec![0, 3, 3]);

    // A new size reallocates every buffer: all of them are new again.
    assert!(
        w.swapchain
            .reconfigure(&options(3, 128.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let ages: Vec<i32> = (0..4)
        .map(|_| {
            let _ = w.swapchain.next(Some(&mut age));
            age
        })
        .collect();
    assert_eq!(ages, vec![0, 0, 0, 3]);

    // A cleared swapchain reallocates as well.
    assert!(
        w.swapchain
            .reconfigure(&options(0, 0.0, 0.0, DRM_FORMAT_XRGB8888))
    );
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let _ = w.swapchain.next(Some(&mut age));
    assert_eq!(age, 0);
    release(w);
}

#[test]
fn swapchain_buffer_taken_without_age_stays_new() {
    let w = world();
    let mut age = -1;
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );

    // ensureBufferPresent: attach the next buffer for a modeset, then roll back.
    let attached = serial(&w.swapchain.next(None));
    w.swapchain.rollback();

    // The renderer gets the same buffer, which nothing has drawn into yet.
    let drawn = w.swapchain.next(Some(&mut age));
    assert_eq!(serial(&drawn), attached);
    assert_eq!(age, 0, "a buffer only attached for a modeset is still new");

    // The other buffer is new as well; then both have been drawn into.
    let ages: Vec<i32> = (0..3)
        .map(|_| {
            let _ = w.swapchain.next(Some(&mut age));
            age
        })
        .collect();
    assert_eq!(ages, vec![0, 2, 2]);
    release(w);
}

#[test]
fn swapchain_rollback() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(3, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let a = serial(&w.swapchain.next(None)); // index 1
    w.swapchain.rollback(); // index 0
    assert_eq!(serial(&w.swapchain.next(None)), a);

    // rolling back from 0 wraps to length - 1
    w.swapchain.rollback(); // index 0
    w.swapchain.rollback(); // -1 -> 2
    assert_eq!(serial(&w.swapchain.next(None)), 1); // (2 + 1) % 3 = 0
    release(w);
}

#[test]
fn swapchain_contains() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let own = w.swapchain.next(None);
    assert!(w.swapchain.contains(own.clone()));
    let foreign = w
        .allocator
        .acquire(&AllocatorBufferParams::default(), Sp::null());
    assert!(!w.swapchain.contains(foreign.clone()));
    assert!(!w.swapchain.contains(Sp::null()));
    drop((own, foreign));
    release(w);
}

#[test]
fn swapchain_without_allocator() {
    let swapchain = Swapchain::create(Sp::null(), fake_impl());
    assert!(!swapchain.reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888)));
    assert!(swapchain.next(None).is_null());
    assert!(swapchain.get_allocator().is_null());
}

#[test]
fn swapchain_get_allocator_and_options() {
    let w = world();
    let allocator: Sp<dyn IAllocator> = hyperwm_utils::upcast!(w.allocator.clone(), dyn IAllocator);
    assert!(w.swapchain.get_allocator() == allocator);
    let opts = options(2, 10.0, 20.0, DRM_FORMAT_XRGB8888);
    assert!(w.swapchain.reconfigure(&opts));
    let current = w.swapchain.current_options();
    assert_eq!(current.length, 2);
    assert_eq!(current.size, Vector2D::new(10.0, 20.0));
    assert!(current.scanout);
    drop(allocator);
    release(w);
}

#[test]
fn swapchain_drops_buffers_with_it() {
    let w = world();
    assert!(
        w.swapchain
            .reconfigure(&options(2, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    let destroyed = Rc::new(Cell::new(0));
    let b = w.swapchain.next(None);
    let d = destroyed.clone();
    let _listener = b
        .buffer_base()
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    drop(b);
    assert!(
        w.swapchain
            .reconfigure(&options(0, 64.0, 64.0, DRM_FORMAT_XRGB8888))
    );
    assert_eq!(destroyed.get(), 1);
    release(w);
}
