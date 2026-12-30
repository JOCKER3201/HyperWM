// HyperWM tests of the GBM allocator behind the run-time libgbm loader.
// `guess_format_from` and the modifier selection are checked against the
// documented rules; the allocator itself is checked on the mock DRM device under
// the test driver policy (libgbm is never opened), and on a real GPU only in
// ignored tests (`HYPERWM_TEST_REAL_GPU=1`).

use std::cell::RefCell;
use std::os::fd::{AsRawFd, IntoRawFd, RawFd};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};

use hyperwm_backend::allocator::gbm::{
    GbmAllocator, ModifierSelection, guess_format_from, select_modifiers,
};
use hyperwm_backend::allocator::gbm_loader::{
    GBM_BO_USE_LINEAR, GBM_BO_USE_RENDERING, GBM_BO_USE_SCANOUT, GbmLibrary,
};
use hyperwm_backend::allocator::{AllocatorBufferParams, AllocatorType, IAllocator, Swapchain};
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::BufferType;
use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB2101010, DRM_FORMAT_BGRA1010102,
    DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_NV12,
    DRM_FORMAT_RGB565, DRM_FORMAT_RGB888, DRM_FORMAT_XBGR2101010, DRM_FORMAT_XRGB8888,
    DRM_FORMAT_XRGB2101010, DRM_FORMAT_YUYV, I915_FORMAT_MOD_X_TILED, I915_FORMAT_MOD_Y_TILED,
};
use hyperwm_drm_mock::{MockDrm, MockDrmConfig};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};
use hyperwm_vulkan::testing::{DriverPolicy, isolate_caches, real_gpu_allowed, set_driver_policy};

type Logs = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;

/// The driver policy is process-wide: tests that depend on it run one at a time.
fn policy(policy: DriverPolicy) -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    set_driver_policy(policy);
    guard
}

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

fn fmt(drm_format: u32, modifiers: &[u64]) -> DrmFormat {
    DrmFormat {
        drm_format,
        modifiers: modifiers.to_vec(),
    }
}

fn formats(list: &[u32]) -> Vec<DrmFormat> {
    list.iter()
        .map(|&f| fmt(f, &[DRM_FORMAT_MOD_LINEAR]))
        .collect()
}

fn params(scanout: bool, cursor: bool, multigpu: bool) -> AllocatorBufferParams {
    AllocatorBufferParams {
        size: Vector2D::new(64.0, 64.0),
        format: DRM_FORMAT_XRGB8888,
        scanout,
        cursor,
        multigpu,
    }
}

fn select(
    formats: &[DrmFormat],
    renderable: &[DrmFormat],
    format: u32,
    p: &AllocatorBufferParams,
    force: bool,
) -> ModifierSelection {
    select_modifiers(formats, renderable, format, p, force, &|_, _| {})
}

// --- guessFormatFrom -------------------------------------------------------

#[test]
fn guess_format_from_empty() {
    assert_eq!(guess_format_from(&[], false, false), DrmFormat::default());
    assert_eq!(
        guess_format_from(&[], false, false).drm_format,
        DRM_FORMAT_INVALID
    );
}

#[test]
fn guess_format_from_prefers_alpha_10bpp_off_scanout() {
    let list = formats(&[
        DRM_FORMAT_XRGB8888,
        DRM_FORMAT_XRGB2101010,
        DRM_FORMAT_ARGB2101010,
    ]);
    assert_eq!(
        guess_format_from(&list, false, false).drm_format,
        DRM_FORMAT_ARGB2101010
    );
}

#[test]
fn guess_format_from_prefers_opaque_10bpp_on_scanout() {
    let list = formats(&[
        DRM_FORMAT_ARGB2101010,
        DRM_FORMAT_ARGB8888,
        DRM_FORMAT_XBGR2101010,
        DRM_FORMAT_XRGB8888,
    ]);
    assert_eq!(
        guess_format_from(&list, false, true).drm_format,
        DRM_FORMAT_XBGR2101010
    );
}

#[test]
fn guess_format_from_scanout_is_opaque_8bpp() {
    let list = formats(&[DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB8888]);
    assert_eq!(
        guess_format_from(&list, false, true).drm_format,
        DRM_FORMAT_XRGB8888
    );
}

#[test]
fn guess_format_from_offscreen_is_alpha_8bpp() {
    let list = formats(&[DRM_FORMAT_XRGB8888, DRM_FORMAT_ABGR8888]);
    assert_eq!(
        guess_format_from(&list, false, false).drm_format,
        DRM_FORMAT_ABGR8888
    );
}

#[test]
fn guess_format_from_cursor_skips_10bpp_and_keeps_alpha() {
    let list = formats(&[
        DRM_FORMAT_XRGB2101010,
        DRM_FORMAT_XRGB8888,
        DRM_FORMAT_ARGB8888,
    ]);
    assert_eq!(
        guess_format_from(&list, true, true).drm_format,
        DRM_FORMAT_ARGB8888
    );
}

#[test]
fn guess_format_from_name_with_30() {
    let list = formats(&[
        DRM_FORMAT_NV12,
        DRM_FORMAT_RGB565,
        DRM_FORMAT_BGRA1010102,
        DRM_FORMAT_RGB888,
    ]);
    // "BA30" comes before any "..24" name
    assert_eq!(
        guess_format_from(&list, false, true).drm_format,
        DRM_FORMAT_BGRA1010102
    );
}

#[test]
fn guess_format_from_name_with_24() {
    let list = formats(&[DRM_FORMAT_NV12, DRM_FORMAT_RGB565, DRM_FORMAT_RGB888]);
    assert_eq!(
        guess_format_from(&list, true, true).drm_format,
        DRM_FORMAT_RGB888
    );
}

#[test]
fn guess_format_from_first_otherwise() {
    let list = formats(&[DRM_FORMAT_YUYV, DRM_FORMAT_NV12]);
    assert_eq!(
        guess_format_from(&list, false, false).drm_format,
        DRM_FORMAT_YUYV
    );
}

// --- modifier selection (GbmBuffer constructor) ----------------------------

#[test]
fn select_modifiers_unknown_format() {
    let list = vec![fmt(DRM_FORMAT_ARGB8888, &[DRM_FORMAT_MOD_LINEAR])];
    let s = select(
        &list,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(true, false, false),
        true,
    );
    assert!(!s.found_format);
    assert!(s.explicit_modifiers.is_empty());
}

#[test]
fn select_modifiers_skips_invalid() {
    let list = vec![fmt(
        DRM_FORMAT_XRGB8888,
        &[
            DRM_FORMAT_MOD_INVALID,
            DRM_FORMAT_MOD_LINEAR,
            I915_FORMAT_MOD_X_TILED,
        ],
    )];
    let s = select(
        &list,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(true, false, false),
        true,
    );
    assert!(s.found_format);
    assert_eq!(
        s.explicit_modifiers,
        vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED]
    );
}

#[test]
fn select_modifiers_only_invalid_is_implicit() {
    let list = vec![fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_INVALID])];
    let s = select(
        &list,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(true, false, false),
        true,
    );
    assert!(s.found_format);
    assert!(s.explicit_modifiers.is_empty());
}

#[test]
fn select_modifiers_clips_to_renderable_for_scanout() {
    let list = vec![fmt(
        DRM_FORMAT_XRGB8888,
        &[
            DRM_FORMAT_MOD_LINEAR,
            I915_FORMAT_MOD_X_TILED,
            I915_FORMAT_MOD_Y_TILED,
        ],
    )];
    let renderable = vec![fmt(
        DRM_FORMAT_XRGB8888,
        &[I915_FORMAT_MOD_Y_TILED, DRM_FORMAT_MOD_LINEAR],
    )];
    let s = select(
        &list,
        &renderable,
        DRM_FORMAT_XRGB8888,
        &params(true, false, false),
        true,
    );
    assert_eq!(
        s.explicit_modifiers,
        vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_Y_TILED]
    );
}

#[test]
fn select_modifiers_drops_format_missing_from_renderable() {
    let list = vec![fmt(
        DRM_FORMAT_XRGB8888,
        &[DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED],
    )];
    let renderable = vec![fmt(DRM_FORMAT_ARGB8888, &[DRM_FORMAT_MOD_LINEAR])];
    let s = select(
        &list,
        &renderable,
        DRM_FORMAT_XRGB8888,
        &params(true, false, false),
        true,
    );
    // the modifier loop is left with a `break`: the format stays found, no modifier is kept
    assert!(s.found_format);
    assert!(s.explicit_modifiers.is_empty());
}

#[test]
fn select_modifiers_no_clipping_for_cursor_offscreen_or_multigpu() {
    let list = vec![fmt(
        DRM_FORMAT_XRGB8888,
        &[DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED],
    )];
    let renderable = vec![fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_LINEAR])];
    let cursor = select(
        &list,
        &renderable,
        DRM_FORMAT_XRGB8888,
        &params(true, true, false),
        true,
    );
    assert!(cursor.cursor);
    assert_eq!(
        cursor.explicit_modifiers,
        vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED]
    );
    let offscreen = select(
        &list,
        &renderable,
        DRM_FORMAT_XRGB8888,
        &params(false, false, false),
        true,
    );
    assert_eq!(
        offscreen.explicit_modifiers,
        vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED]
    );
    let mgpu = select(
        &list,
        &renderable,
        DRM_FORMAT_XRGB8888,
        &params(true, false, true),
        false,
    );
    assert!(mgpu.multigpu);
    assert_eq!(
        mgpu.old_mods,
        vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED]
    );
}

#[test]
fn select_modifiers_cursor_and_multigpu_need_scanout() {
    let list = vec![fmt(DRM_FORMAT_XRGB8888, &[I915_FORMAT_MOD_X_TILED])];
    let s = select(
        &list,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(false, true, true),
        true,
    );
    assert!(!s.cursor);
    assert!(!s.multigpu);
    assert_eq!(s.explicit_modifiers, vec![I915_FORMAT_MOD_X_TILED]);
}

#[test]
fn select_modifiers_multigpu_forces_linear() {
    let list = vec![fmt(
        DRM_FORMAT_XRGB8888,
        &[I915_FORMAT_MOD_X_TILED, I915_FORMAT_MOD_Y_TILED],
    )];
    let logs: RefCell<Vec<(BackendLogLevel, String)>> = RefCell::default();
    let s = select_modifiers(
        &list,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(true, false, true),
        true,
        &|l, m| logs.borrow_mut().push((l, m.to_string())),
    );
    assert_eq!(s.explicit_modifiers, vec![DRM_FORMAT_MOD_LINEAR]);
    assert_eq!(
        s.old_mods,
        vec![I915_FORMAT_MOD_X_TILED, I915_FORMAT_MOD_Y_TILED]
    );
    assert!(
        logs.borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Debug
                && m == "GBM: Buffer is marked as multigpu, forcing linear")
    );
}

#[test]
fn select_modifiers_multigpu_best_effort_linear() {
    // Without HYPERWM_FORCE_LINEAR_BLIT, the GBM allocator compares each format's fourcc with
    // DRM_FORMAT_MOD_LINEAR (0): only a format entry 0 switches to linear.
    let list = vec![fmt(DRM_FORMAT_XRGB8888, &[I915_FORMAT_MOD_X_TILED])];
    let s = select(
        &list,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(true, false, true),
        false,
    );
    assert_eq!(s.explicit_modifiers, vec![I915_FORMAT_MOD_X_TILED]);

    let mut with_zero = list.clone();
    with_zero.push(fmt(0, &[]));
    let s = select(
        &with_zero,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(true, false, true),
        false,
    );
    assert_eq!(s.explicit_modifiers, vec![DRM_FORMAT_MOD_LINEAR]);
}

#[test]
fn select_modifiers_collects_duplicate_entries() {
    let list = vec![
        fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_LINEAR]),
        fmt(DRM_FORMAT_XRGB8888, &[I915_FORMAT_MOD_X_TILED]),
    ];
    let s = select(
        &list,
        &[],
        DRM_FORMAT_XRGB8888,
        &params(true, false, false),
        true,
    );
    assert_eq!(
        s.explicit_modifiers,
        vec![DRM_FORMAT_MOD_LINEAR, I915_FORMAT_MOD_X_TILED]
    );
}

#[test]
fn gbm_flag_values() {
    // Mesa gbm.h
    assert_eq!(GBM_BO_USE_SCANOUT, 1);
    assert_eq!(GBM_BO_USE_RENDERING, 4);
    assert_eq!(GBM_BO_USE_LINEAR, 16);
}

// --- the allocator under the test driver policy ----------------------------

#[test]
fn gbm_library_not_opened_under_test_policy() {
    let _guard = policy(DriverPolicy::Forbidden);
    assert!(GbmLibrary::get().is_none());
    set_driver_policy(DriverPolicy::LavapipeOnly);
    assert!(GbmLibrary::get().is_none());
    set_driver_policy(DriverPolicy::Forbidden);
}

#[test]
fn gbm_library_missing_file() {
    // SAFETY: the library does not exist, so nothing is loaded.
    assert!(unsafe { GbmLibrary::open("libhyperwm-test-no-such-gbm.so.1") }.is_none());
}

#[test]
fn gbm_allocator_unavailable_without_libgbm() {
    let _guard = policy(DriverPolicy::Forbidden);
    let (backend, logs) = backend_with_logs();
    let gpu = MockDrm::new(MockDrmConfig::single_output());
    let fd = gpu.open_primary().unwrap();
    let a = GbmAllocator::create(fd.as_raw_fd(), backend.downgrade());
    assert!(a.is_null());
    assert!(logged(
        &logs,
        BackendLogLevel::Error,
        "Cannot create a GBM Allocator: libgbm.so.1 is not available."
    ));
}

#[test]
fn gbm_allocator_needs_prime_export() {
    let _guard = policy(DriverPolicy::Forbidden);
    let (backend, logs) = backend_with_logs();
    let mut config = MockDrmConfig::single_output();
    config.caps.prime_export = false;
    let gpu = MockDrm::new(config);
    let fd = gpu.open_primary().unwrap();
    assert!(GbmAllocator::create(fd.as_raw_fd(), backend.downgrade()).is_null());
    assert!(logged(
        &logs,
        BackendLogLevel::Error,
        "Cannot create a GBM Allocator: PRIME export is not supported by the gpu."
    ));

    assert!(GbmAllocator::create(-1, backend.downgrade()).is_null());
}

// --- real GPU ---------------------------------------------------------------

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

/// Points every cache libgbm and the hardware driver behind it may write (and
/// hyperwm's pipeline cache below `$XDG_CACHE_HOME`) into the target
/// directory: the first statement of each real-GPU test, before any libgbm
/// or Vulkan code runs under [`DriverPolicy::System`].
fn isolate_real_gpu_caches() {
    // SAFETY: called first in each real-GPU test; isolate_caches changes the environment only in its first call and
    // makes the other caller wait. The other tests of this target that may run at the same time (with
    // --include-ignored) read the environment only through std, which serializes with set_var, and open neither
    // libgbm nor a Vulkan driver, so no C code reads it meanwhile (the dynamic loader reads its search path variables
    // at program start, not in gbm_library_missing_file's dlopen).
    unsafe {
        isolate_caches(
            &std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("allocator-gbm-real-gpu-cache"),
        )
    };
}

/// The first render node of the machine (only for the real-GPU tests).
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

#[test]
#[ignore = "real GPU: libgbm on the first render node"]
fn gbm_real_gpu_allocates_and_maps() {
    isolate_real_gpu_caches();
    if !real_gpu_allowed() {
        return;
    }
    let _guard = policy(DriverPolicy::System);
    let Some(node) = open_real_render_node() else {
        eprintln!("skipped: no render node");
        return;
    };
    assert!(
        GbmLibrary::get().is_some(),
        "libgbm.so.1 is installed on a GPU test machine"
    );
    let (backend, logs) = backend_with_logs();
    // the allocator owns (and closes) its fd
    let a = GbmAllocator::create(node.into_raw_fd(), backend.downgrade());
    assert!(a.valid(), "{:?}", logs.borrow());
    assert_eq!(a.type_(), AllocatorType::Gbm);
    assert!(!a.gbm_device_backend_name().is_empty());
    assert!(a.drm_name().starts_with("/dev/dri/"));

    let impl_: Sp<dyn IBackendImplementation> = hyperwm_utils::upcast!(
        make_shared(FakeImpl {
            formats: vec![
                fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_LINEAR]),
                fmt(DRM_FORMAT_ARGB8888, &[DRM_FORMAT_MOD_LINEAR])
            ],
        }),
        dyn IBackendImplementation
    );
    let swapchain = Swapchain::create(hyperwm_utils::upcast!(a.clone(), dyn IAllocator), impl_);
    let buf = a.acquire(
        &AllocatorBufferParams {
            size: Vector2D::new(256.0, 128.0),
            format: DRM_FORMAT_INVALID,
            scanout: false,
            cursor: false,
            multigpu: false,
        },
        swapchain.clone(),
    );
    assert!(buf.valid(), "{:?}", logs.borrow());
    let attrs = buf.dmabuf();
    assert!(attrs.success);
    // off-scanout guesses ARGB8888 (no 10 bpp format offered)
    assert_eq!(attrs.format, DRM_FORMAT_ARGB8888);
    assert_eq!(attrs.modifier, DRM_FORMAT_MOD_LINEAR);
    assert!(attrs.planes >= 1);
    assert!(attrs.fds[0] >= 0);
    assert!(attrs.strides[0] >= 256 * 4);
    assert_eq!(buf.type_(), BufferType::Dmabuf);
    assert_eq!(buf.caps(), 0);
    assert!(!buf.is_synchronous());

    let (data, format, len) =
        buf.begin_data_ptr(hyperwm_backend::allocator::gbm_loader::GBM_BO_TRANSFER_READ_WRITE);
    assert!(!data.is_null());
    assert_eq!(format, DRM_FORMAT_ARGB8888);
    assert!(len >= 256 * 4 * 128);
    buf.end_data_ptr();
    a.destroy_buffers();
    drop(buf);

    // an invalid size is refused before reaching libgbm
    assert!(
        a.acquire(&AllocatorBufferParams::default(), swapchain)
            .is_null()
    );
    assert!(logged(
        &logs,
        BackendLogLevel::Error,
        "Couldn't allocate a gbm buffer with invalid size"
    ));
}

#[test]
#[ignore = "real GPU: libgbm multi-GPU linear and cursor allocation"]
fn gbm_real_gpu_multigpu_is_linear() {
    isolate_real_gpu_caches();
    if !real_gpu_allowed() {
        return;
    }
    let _guard = policy(DriverPolicy::System);
    let Some(node) = open_real_render_node() else {
        eprintln!("skipped: no render node");
        return;
    };
    let (backend, logs) = backend_with_logs();
    let a = GbmAllocator::create(node.into_raw_fd(), backend.downgrade());
    assert!(a.valid(), "{:?}", logs.borrow());
    let impl_: Sp<dyn IBackendImplementation> = hyperwm_utils::upcast!(
        make_shared(FakeImpl {
            formats: vec![fmt(
                DRM_FORMAT_XRGB8888,
                &[DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_INVALID]
            )],
        }),
        dyn IBackendImplementation
    );
    let swapchain = Swapchain::create(hyperwm_utils::upcast!(a.clone(), dyn IAllocator), impl_);
    let buf = a.acquire(&params(true, false, true), swapchain.clone());
    assert!(buf.valid(), "{:?}", logs.borrow());
    assert_eq!(buf.dmabuf().modifier, DRM_FORMAT_MOD_LINEAR);
    let cursor = a.acquire(&params(true, true, false), swapchain);
    assert!(cursor.valid(), "{:?}", logs.borrow());
}
