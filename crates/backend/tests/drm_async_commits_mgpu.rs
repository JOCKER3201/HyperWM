// HyperWM tests: the multi-GPU branch of the asynchronous commit preparation of
// a DRM output: a queued commit on a secondary GPU is blitted into the secondary
// GPU's mGPU swapchain, and needs a synchronous commit when the blit gives no
// explicit fence or the swapchain would have to be reconfigured. Two mock GPUs
// through `TestEnv`; the renderer runs on lavapipe (selected in `main`, before
// any Vulkan instance exists). Expected values follow the documented rules
// (ENOTSUP when a sync is required, the mGPU buffer rolled back, the pattern on
// the secondary GPU's scanout). With `HYPERWM_MGPU_NO_EXPLICIT=1` (read once per
// process, so that case runs in a child process of this binary) neither
// multi-GPU path uses an explicit fence: the synchronous commit gives KMS no
// IN_FENCE_FD and the queued commit needs a synchronous one.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TestEnv;
use hyperwm_backend::backend::drm::DrmOutput;
use hyperwm_backend::backend::{Backend, IBackendImplementation};
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_backend::output::output::{CommitOptions, CommitResult, IOutput, OutputCommitStatus};
use hyperwm_drm::{DRM_FORMAT_XRGB8888, DRM_MODE_CONNECTOR_DISPLAY_PORT, DRM_MODE_CONNECTOR_EDP};
use hyperwm_drm_mock::{
    MockCommitKind, MockConnectorConfig, MockDrm, MockDrmConfig, MockFence, MockPlaneConfig,
    MockPlaneType, cvt_rb_mode,
};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip};

const ENOTSUP: i32 = rustix::io::Errno::NOTSUP.raw_os_error();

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

/// Two GPUs, the second one's output, and its GPU. Fields drop in order:
/// the outputs before the backend that owns their framebuffers.
struct Mgpu {
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _listener: ListenerHandle,
    backend: Sp<Backend>,
    env: TestEnv,
}

impl Mgpu {
    fn start(name: &str) -> Mgpu {
        let env = TestEnv::new(
            name,
            vec![
                small_gpu(0, 128, DRM_MODE_CONNECTOR_EDP),
                small_gpu(1, 129, DRM_MODE_CONNECTOR_DISPLAY_PORT),
            ],
        );
        let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
        assert!(backend.valid());
        let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
        let sink = outputs.clone();
        let listener = backend
            .events
            .new_output
            .listen(move |o| sink.borrow_mut().push(o.clone()));
        assert!(backend.start(), "{:?}", env.logs.borrow());
        Mgpu {
            outputs,
            _listener: listener,
            backend,
            env,
        }
    }

    /// The output of the secondary GPU (its backend has a primary).
    fn secondary(&self) -> Sp<dyn IOutput> {
        let outputs = self.outputs.borrow().clone();
        let found = outputs.into_iter().find(|o| {
            let impl_: Sp<dyn IBackendImplementation> =
                dynamic_pointer_cast::<DrmOutput, _>(o).get_backend();
            impl_.get_primary().valid()
        });
        found.expect("an output on the secondary GPU")
    }

    fn secondary_gpu(&self) -> std::sync::Arc<MockDrm> {
        self.env
            .gpus
            .iter()
            .find(|g| {
                g.snapshot()
                    .connectors
                    .iter()
                    .any(|c| c.name.starts_with("DP"))
            })
            .cloned()
            .unwrap()
    }

    fn complete_frames(&self) {
        self.env.complete_frames(&self.backend);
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

/// The pixel the secondary GPU's primary plane scans out at (x, y), as BGRA bytes.
fn scanout_pixel(gpu: &MockDrm, x: u32, y: u32) -> [u8; 3] {
    let state = gpu.snapshot();
    let plane = state
        .planes
        .iter()
        .find(|p| p.type_ == MockPlaneType::Primary)
        .unwrap();
    let fb = state
        .framebuffers
        .iter()
        .find(|f| f.id == plane.fb_id)
        .expect("a scanned-out framebuffer");
    let bytes = gpu.read_fb(fb.id).unwrap();
    let at = (y * fb.pitches[0] + x * 4) as usize;
    [bytes[at], bytes[at + 1], bytes[at + 2]]
}

fn record_results(output: &Sp<dyn IOutput>) -> (Rc<RefCell<Vec<CommitResult>>>, ListenerHandle) {
    let results: Rc<RefCell<Vec<CommitResult>>> = Rc::default();
    let sink = results.clone();
    let listener = output
        .output_base()
        .events
        .commit_result
        .listen(move |r: &CommitResult| sink.borrow_mut().push(*r));
    (results, listener)
}

fn queued_mgpu_commit_blits_or_needs_a_synchronous_commit() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = Mgpu::start("drm-async-mgpu-blit");
    let secondary = world.secondary();
    let gpu = world.secondary_gpu();
    let (results, _listener) = record_results(&secondary);

    // the first frame is a synchronous modeset, blitted into the secondary GPU's buffer
    enable(&secondary);
    queue_pattern(&secondary, 0);
    assert!(secondary.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();
    let [b, g, r] = scanout_pixel(&gpu, 7, 3);
    assert_eq!([b, g, r], pattern(7, 3, 0)[..3]);
    let commits_before = gpu.commits().len();

    queue_pattern(&secondary, 9);
    let submission = secondary.commit_async(&CommitOptions::default());
    if submission.error == ENOTSUP {
        // the blit gave no explicit fence (lavapipe finishes the copy at once and exports none):
        // requiresSync, nothing reached the secondary GPU and the pending state stays
        assert_eq!(submission.id, 0);
        assert_eq!(gpu.commits().len(), commits_before);
        // the fenced branch runs on a real GPU in drm_async_commits_real_gpu.rs
        skip(
            "explicit blit fence (lavapipe exports no sync_file): the queued mGPU commit asked for a synchronous one",
        );
        assert!(
            secondary.commit(),
            "the synchronous commit takes the frame: {:?}",
            world.env.logs.borrow()
        );
    } else {
        assert_ne!(submission.id, 0, "{:?}", world.env.logs.borrow());
        let mut waited = 0;
        while results.borrow().is_empty() && waited < 400 {
            world.complete_frames();
            std::thread::sleep(std::time::Duration::from_millis(5));
            waited += 1;
        }
        assert_eq!(
            results.borrow().last().map(|r| (r.id, r.status)),
            Some((submission.id, OutputCommitStatus::Submitted))
        );
    }
    world.complete_frames();
    let [b, g, r] = scanout_pixel(&gpu, 7, 3);
    assert_eq!(
        [b, g, r],
        pattern(7, 3, 9)[..3],
        "the new frame was blitted and scanned out"
    );
}

fn queued_mgpu_commit_needing_a_reconfigured_swapchain_is_refused() {
    if !lavapipe_or_skip() {
        return;
    }
    let world = Mgpu::start("drm-async-mgpu-options");
    let secondary = world.secondary();
    let gpu = world.secondary_gpu();
    enable(&secondary);
    queue_pattern(&secondary, 0);
    assert!(secondary.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();

    // the consumer's swapchain changed length: the mGPU swapchain would need a reconfigure
    let swapchain = secondary.output_base().swapchain.get();
    let mut options = swapchain.current_options();
    options.length = 3;
    assert!(swapchain.reconfigure(&options));
    queue_pattern(&secondary, 4);
    let commits_before = gpu.commits().len();
    let submission = secondary.commit_async(&CommitOptions::default());
    assert_eq!((submission.id, submission.error), (0, ENOTSUP));
    assert_eq!(gpu.commits().len(), commits_before);

    // the synchronous path reconfigures and scans the frame out
    assert!(secondary.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();
    assert_eq!(scanout_pixel(&gpu, 2, 5), pattern(2, 5, 4)[..3]);
}

/// Set in the child process of `mgpu_commits_with_no_explicit_use_no_explicit_fence`: run its body and exit.
const NO_EXPLICIT_CHILD: &str = "HYPERWM_TEST_MGPU_NO_EXPLICIT_CHILD";

/// The child process body: both multi-GPU commit paths with `HYPERWM_MGPU_NO_EXPLICIT=1` in this process's environment.
fn mgpu_commits_with_no_explicit_child() {
    assert_eq!(
        std::env::var_os("HYPERWM_MGPU_NO_EXPLICIT").as_deref(),
        Some(std::ffi::OsStr::new("1"))
    );
    if !lavapipe_or_skip() {
        return;
    }
    let world = Mgpu::start("drm-async-mgpu-no-explicit");
    let secondary = world.secondary();
    let gpu = world.secondary_gpu();
    assert!(
        secondary.output_base().supports_explicit.get(),
        "the mock supports syncobj timelines"
    );
    let primary_plane = gpu
        .snapshot()
        .planes
        .iter()
        .find(|p| p.type_ == MockPlaneType::Primary)
        .unwrap()
        .id;

    // the synchronous commit carries a client fence (signalled, so the blit does not wait on it): with
    // NO_EXPLICIT the blit's fence is discarded and KMS gets no IN_FENCE_FD (implicit sync)
    enable(&secondary);
    queue_pattern(&secondary, 0);
    let client_fence = MockFence::new();
    client_fence.signal();
    let sync_file = client_fence.sync_file().unwrap();
    secondary
        .output_base()
        .state
        .set_explicit_in_fence(std::os::fd::AsRawFd::as_raw_fd(&sync_file));
    gpu.clear_commits();
    assert!(secondary.commit(), "{:?}", world.env.logs.borrow());
    let commits = gpu.commits();
    let commit = commits
        .iter()
        .rev()
        .find(|c| c.kind == MockCommitKind::Atomic)
        .expect("an atomic commit on the secondary GPU");
    assert_eq!(
        commit.value(primary_plane, "IN_FENCE_FD"),
        None,
        "{commit:?}"
    );
    world.complete_frames();
    assert_eq!(scanout_pixel(&gpu, 7, 3), pattern(7, 3, 0)[..3]);

    // the queued commit: requiresSync, nothing reaches the secondary GPU
    queue_pattern(&secondary, 9);
    let commits_before = gpu.commits().len();
    let submission = secondary.commit_async(&CommitOptions::default());
    assert_eq!((submission.id, submission.error), (0, ENOTSUP));
    assert_eq!(gpu.commits().len(), commits_before);

    // the synchronous commit takes the frame, again without an IN_FENCE_FD
    assert!(secondary.commit(), "{:?}", world.env.logs.borrow());
    let commits = gpu.commits();
    let commit = commits
        .iter()
        .rev()
        .find(|c| c.kind == MockCommitKind::Atomic)
        .unwrap();
    assert_eq!(
        commit.value(primary_plane, "IN_FENCE_FD"),
        None,
        "{commit:?}"
    );
    world.complete_frames();
    assert_eq!(scanout_pixel(&gpu, 7, 3), pattern(7, 3, 9)[..3]);
}

fn mgpu_commits_with_no_explicit_use_no_explicit_fence() {
    if !lavapipe_or_skip() {
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .env(NO_EXPLICIT_CHILD, "1")
        .env("HYPERWM_MGPU_NO_EXPLICIT", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    print!("{stdout}");
    assert!(
        output.status.success(),
        "the child failed: {stdout}{stderr}"
    );
    assert!(
        stdout.contains("no_explicit child: ok"),
        "the child ran the multi-GPU commits: {stdout}{stderr}"
    );
}

fn main() {
    // SAFETY: first statement of main, before any other thread exists.
    let _lavapipe = unsafe { hyperwm_vulkan::testing::use_lavapipe() };

    if std::env::var_os(NO_EXPLICIT_CHILD).is_some() {
        mgpu_commits_with_no_explicit_child();
        println!("no_explicit child: ok");
        return;
    }

    run_cases(&[
        (
            "queued_mgpu_commit_blits_or_needs_a_synchronous_commit",
            &queued_mgpu_commit_blits_or_needs_a_synchronous_commit,
        ),
        (
            "queued_mgpu_commit_needing_a_reconfigured_swapchain_is_refused",
            &queued_mgpu_commit_needing_a_reconfigured_swapchain_is_refused,
        ),
        (
            "mgpu_commits_with_no_explicit_use_no_explicit_fence",
            &mgpu_commits_with_no_explicit_use_no_explicit_fence,
        ),
    ]);
}
