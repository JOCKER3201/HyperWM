// HyperWM tests (drm-commits): the fenced branch of the multi-GPU path of the
// asynchronous commit preparation on a real GPU. A queued commit on a secondary
// GPU is blitted into the secondary GPU's mGPU swapchain; the blit returns an
// explicit fence (a sync_file), the backend duplicates it into the mGPU fence
// and hands it to KMS as the plane's IN_FENCE_FD, and the commit goes out on the
// commit thread instead of asking for a synchronous one.
// Lavapipe reports finished work as fd -1, so drm_async_commits_mgpu.rs can
// only show the synchronous fallback; this test covers the rest.
//
// No real DRM node is opened. Both GPUs are mock DRM devices; the secondary
// one carries the primary and render minors of the machine's first render
// node (read with `stat`, never opened), so that the Vulkan device of its
// renderer and of its mGPU allocator is the real GPU, found through
// VK_EXT_physical_device_drm (`Context::for_drm_node`). The primary mock GPU
// gets minors no real node uses: its renderer falls back to the CPU device
// (lavapipe), which reads the primary GPU's memfd-backed dumb buffers for the
// intermediate copy that the renderer's blit makes when the secondary GPU
// cannot import the source.
//
// Ignored, and returns early unless HYPERWM_TEST_REAL_GPU=1.

mod common;

use std::cell::RefCell;
use std::os::fd::BorrowedFd;
use std::path::Path;
use std::rc::Rc;

use common::TestEnv;
use hyperwm_backend::allocator::allocator::IAllocator;
use hyperwm_backend::allocator::drm_dumb::DrmDumbAllocator;
use hyperwm_backend::allocator::vulkan::VulkanAllocator;
use hyperwm_backend::backend::drm::DrmOutput;
use hyperwm_backend::backend::{Backend, IBackendImplementation};
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_backend::output::output::{
    CommitOptions, CommitResult, IOutput, OutputCommitStatus, PresentEvent,
};
use hyperwm_drm::{DRM_FORMAT_XRGB8888, DRM_MODE_CONNECTOR_DISPLAY_PORT, DRM_MODE_CONNECTOR_EDP};
use hyperwm_drm_mock::{
    MockConnectorConfig, MockDrm, MockDrmConfig, MockPlaneConfig, MockPlaneType, cvt_rb_mode,
};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_vulkan::testing::{
    DriverPolicy, isolate_caches, lavapipe_icd, real_gpu_allowed, set_driver_policy,
};

/// `DRM_MAJOR` (include/uapi/drm/drm.h: the DRM character device major).
const DRM_MAJOR: u32 = 226;

/// The minors of a DRM node type (drm_drv.c's minor ranges, as libdrm's
/// `drmGetMinorType` reads them): primary nodes 0..64, render nodes 128..192.
const PRIMARY_MINORS: std::ops::Range<u32> = 0..64;
const RENDER_MINORS: std::ops::Range<u32> = 128..192;

/// The DRM minor of a device node, from `stat` (the node is not opened).
fn drm_minor_of(path: &Path) -> Option<u32> {
    let st = rustix::fs::stat(path).ok()?;
    let rdev = st.st_rdev as u64;
    (rustix::fs::major(rdev) == DRM_MAJOR).then(|| rustix::fs::minor(rdev))
}

/// Every DRM minor that has a node in /dev/dri.
fn used_minors() -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/dev/dri") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| drm_minor_of(&e.path()))
        .collect()
}

/// The real GPU: `(primary minor, render minor)` of the first render node
/// (by name). The primary node is the `card*` entry of the render node's
/// device (sysfs, read only); `None` when it cannot be found, and the render
/// minor alone selects the Vulkan device.
fn real_gpu_minors() -> Option<(Option<u32>, u32)> {
    let mut renders: Vec<_> = std::fs::read_dir("/dev/dri")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("renderD"))
        })
        .collect();
    renders.sort();
    let render = drm_minor_of(renders.first()?)?;
    let primary = std::fs::read_dir(format!("/sys/dev/char/{DRM_MAJOR}:{render}/device/drm"))
        .ok()
        .and_then(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| name.starts_with("card"))
                .find_map(|name| drm_minor_of(&Path::new("/dev/dri").join(name)))
        });
    Some((primary, render))
}

/// The highest minor of `range` that no real node and nothing in `taken` uses.
fn unused_minor(range: std::ops::Range<u32>, used: &[u32], taken: &[u32]) -> u32 {
    range
        .rev()
        .find(|m| !used.contains(m) && !taken.contains(m))
        .expect("a free DRM minor")
}

fn gpu(primary_minor: u32, render_minor: u32, connector_type: u32) -> MockDrmConfig {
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

fn pattern(x: u32, y: u32, shift: u8) -> [u8; 4] {
    [(x as u8).wrapping_add(shift), y as u8, (x ^ y) as u8, 0xff]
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

/// Fills the next swapchain buffer (a dumb buffer of the primary GPU) with a pattern and queues it.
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
            bytes[at..at + 4].copy_from_slice(&pattern(x, y, shift));
        }
    }
    buffer.end_data_ptr();
    base.state.set_buffer(buffer.clone());
    buffer
}

/// What the secondary output reported, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reported {
    Result(u64, OutputCommitStatus),
    Present { commit_id: u64, presented: bool },
}

#[test]
#[ignore = "real GPU: queued multi-GPU commit with an explicit blit fence"]
fn queued_mgpu_commit_with_an_explicit_blit_fence() {
    if !real_gpu_allowed() {
        return;
    }
    let Some((real_primary, real_render)) = real_gpu_minors() else {
        eprintln!("skipped: no render node in /dev/dri");
        return;
    };
    if lavapipe_icd().is_none() {
        eprintln!(
            "skipped: the primary mock GPU's renderer needs lavapipe, which is not installed"
        );
        return;
    }
    // Keep every cache (hyperwm's pipeline cache under DriverPolicy::System, the drivers' shader caches) out of the
    // real home: the cache variables point into the target directory before any Vulkan code runs.
    // SAFETY: this is the only test of this target and no thread of it exists yet; libtest's main thread only
    // waits for the result and reads no environment variable meanwhile.
    unsafe {
        isolate_caches(
            &Path::new(env!("CARGO_TARGET_TMPDIR")).join("drm-async-mgpu-real-gpu-cache"),
        )
    };

    let used = used_minors();
    let secondary_primary =
        real_primary.unwrap_or_else(|| unused_minor(PRIMARY_MINORS, &used, &[]));
    let primary_primary = unused_minor(PRIMARY_MINORS, &used, &[secondary_primary]);
    let primary_render = unused_minor(RENDER_MINORS, &used, &[real_render]);

    // the primary GPU has the built-in panel (scanGPUs puts it first)
    let env = TestEnv::new(
        "drm-async-mgpu-real-gpu",
        vec![
            gpu(primary_primary, primary_render, DRM_MODE_CONNECTOR_EDP),
            gpu(
                secondary_primary,
                real_render,
                DRM_MODE_CONNECTOR_DISPLAY_PORT,
            ),
        ],
    );
    // TestEnv forbids drivers in libtest targets; this test wants the system's.
    set_driver_policy(DriverPolicy::System);

    // dumb buffers on the primary GPU, a Vulkan allocator (the real GPU) for the secondary GPU's mGPU swapchain
    let mut options = env.backend_options(true);
    options.primary_allocator_factory = Some(Rc::new(move |fd, backend| {
        // SAFETY: the backend owns the fd for the duration of the call.
        let rdev = hyperwm_drm::drm_fd_rdev(unsafe { BorrowedFd::borrow_raw(fd) }).unwrap_or(0);
        let minor = rustix::fs::minor(rdev);
        if minor == real_render || minor == secondary_primary {
            hyperwm_utils::upcast!(VulkanAllocator::create(fd, backend), dyn IAllocator)
        } else {
            hyperwm_utils::upcast!(DrmDumbAllocator::create(fd, backend), dyn IAllocator)
        }
    }));

    let backend = Backend::create(&TestEnv::drm_only(), &options);
    assert!(backend.valid());
    let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
    let sink = outputs.clone();
    let _new_output = backend
        .events
        .new_output
        .listen(move |o| sink.borrow_mut().push(o.clone()));
    assert!(backend.start(), "{:?}", env.logs.borrow());

    let secondary = outputs
        .borrow()
        .iter()
        .find(|o| {
            let impl_: Sp<dyn IBackendImplementation> =
                dynamic_pointer_cast::<DrmOutput, _>(*o).get_backend();
            impl_.get_primary().valid()
        })
        .cloned()
        .expect("an output on the secondary GPU");
    let gpu: std::sync::Arc<MockDrm> = env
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
    let primary_plane = gpu
        .snapshot()
        .planes
        .iter()
        .find(|p| p.type_ == MockPlaneType::Primary)
        .map(|p| p.id)
        .expect("a primary plane");

    let reported: Rc<RefCell<Vec<Reported>>> = Rc::default();
    let sink = reported.clone();
    let _results = secondary
        .output_base()
        .events
        .commit_result
        .listen(move |r: &CommitResult| sink.borrow_mut().push(Reported::Result(r.id, r.status)));
    let sink = reported.clone();
    let _presents: ListenerHandle =
        secondary
            .output_base()
            .events
            .present
            .listen(move |p: &PresentEvent| {
                sink.borrow_mut().push(Reported::Present {
                    commit_id: p.commit_id,
                    presented: p.presented,
                })
            });

    // the first frame is a synchronous modeset, blitted by the real GPU
    enable(&secondary);
    queue_pattern(&secondary, 0);
    assert!(secondary.commit(), "{:?}", env.logs.borrow());
    for _ in 0..400 {
        env.complete_frames(&backend);
        if gpu
            .snapshot()
            .planes
            .iter()
            .any(|p| p.id == primary_plane && p.fb_id != 0)
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    reported.borrow_mut().clear();
    gpu.clear_commits();

    // the queued commit: blit with an explicit fence, duplicated into mgpuFence, committed on the commit thread
    queue_pattern(&secondary, 9);
    let submission = secondary.commit_async(&CommitOptions::default());
    assert_eq!(
        submission.error,
        0,
        "the blit exported an explicit fence: {:?}",
        env.logs.borrow()
    );
    assert_ne!(submission.id, 0, "{:?}", env.logs.borrow());
    assert!(
        !env.logged("Failed to duplicate asynchronous mGPU fence"),
        "{:?}",
        env.logs.borrow()
    );

    let presented = |reported: &[Reported]| {
        reported.iter().any(
            |r| matches!(r, Reported::Present { commit_id, .. } if *commit_id == submission.id),
        )
    };
    for _ in 0..2000 {
        env.complete_frames(&backend);
        if presented(&reported.borrow()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let reported = reported.borrow().clone();
    let submitted = reported
        .iter()
        .position(|r| *r == Reported::Result(submission.id, OutputCommitStatus::Submitted));
    let present = reported.iter().position(
        |r| matches!(r, Reported::Present { commit_id, .. } if *commit_id == submission.id),
    );
    assert!(
        submitted.is_some(),
        "the queued commit was submitted: {reported:?} {:?}",
        env.logs.borrow()
    );
    assert!(
        present.is_some(),
        "the queued commit was presented: {reported:?} {:?}",
        env.logs.borrow()
    );
    assert!(
        submitted < present,
        "SUBMITTED comes before the presentation: {reported:?}"
    );
    assert!(
        matches!(
            reported[present.unwrap()],
            Reported::Present {
                presented: true,
                ..
            }
        ),
        "{reported:?}"
    );

    // the commit carried the duplicated blit fence as the primary plane's IN_FENCE_FD
    let commit = gpu
        .commits()
        .into_iter()
        .rev()
        .find(|c| {
            c.succeeded()
                && !c.is_test_only()
                && c.value(primary_plane, "FB_ID").is_some_and(|fb| fb != 0)
        })
        .expect("the queued commit reached the secondary GPU");
    assert!(
        commit
            .value(primary_plane, "IN_FENCE_FD")
            .is_some_and(|fd| fd as i32 >= 0),
        "the mGPU fence went to KMS: {commit:?}"
    );
    let plane = gpu
        .snapshot()
        .planes
        .into_iter()
        .find(|p| p.id == primary_plane)
        .unwrap();
    assert!(
        plane.in_fence.is_some(),
        "the scanned-out frame waited for the blit fence"
    );
}
