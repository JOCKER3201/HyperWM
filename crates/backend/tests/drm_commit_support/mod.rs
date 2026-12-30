// HyperWM test helper (drm-commits): a started DRM
// backend on the mock DRM device (through `TestEnv`), outputs brought up the
// way a compositor does it (mode, format, swapchain buffer, commit), event
// recorders and the dispatch steps of an event loop, shared by the commit
// test targets (drm_commits.rs, drm_async_commits.rs).

// Every test target compiles this module and uses a different part of it.
#![allow(dead_code)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::backend::Backend;
use hyperwm_backend::backend::drm::{DrmBackend, DrmConnector, DrmOutput};
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_backend::output::output::{CommitResult, IOutput, OutputMode, PresentEvent};
use hyperwm_drm::DRM_FORMAT_XRGB8888;
use hyperwm_drm_mock::{MockCommitRecord, MockDrm, MockDrmConfig};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;

use crate::common::{TestEnv, fd_readable};

/// A started DRM-only backend and every output it announced.
/// Fields drop in declaration order: the outputs before the backend that owns
/// their framebuffers (a compositor destroys its outputs first), the
/// environment last.
pub struct World {
    pub outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    pub new_output: ListenerHandle,
    pub backend: Sp<Backend>,
    pub env: TestEnv,
}

impl World {
    /// Starts a DRM-only backend (the dumb allocator as the primary
    /// allocator) on one mock GPU per config.
    pub fn start(name: &str, configs: Vec<MockDrmConfig>) -> World {
        let env = TestEnv::new(name, configs);
        let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
        assert!(backend.valid(), "{:?}", env.logs.borrow());
        let outputs = Rc::new(RefCell::new(Vec::new()));
        let o = outputs.clone();
        let new_output = backend
            .events
            .new_output
            .listen(move |out: &Sp<dyn IOutput>| o.borrow_mut().push(out.clone()));
        assert!(backend.start(), "{:?}", env.logs.borrow());
        World {
            env,
            backend,
            outputs,
            new_output,
        }
    }

    pub fn gpu(&self) -> std::sync::Arc<MockDrm> {
        self.env.gpus[0].clone()
    }

    /// The DRM backend of GPU 0.
    pub fn drm(&self) -> Sp<DrmBackend> {
        let drm = self
            .backend
            .get_implementations()
            .iter()
            .map(dynamic_pointer_cast::<DrmBackend, _>)
            .find(|d| d.valid());
        drm.expect("a DRM backend")
    }

    pub fn output(&self, index: usize) -> Sp<dyn IOutput> {
        self.outputs.borrow()[index].clone()
    }

    pub fn drm_output(&self, index: usize) -> Sp<DrmOutput> {
        let out = dynamic_pointer_cast::<DrmOutput, _>(&self.output(index));
        assert!(out.valid());
        out
    }

    pub fn connector(&self, index: usize) -> Sp<DrmConnector> {
        self.drm_output(index).connector()
    }

    /// Dispatches the backend's idle events once (the timerfd that carries
    /// `add_idle_event` callbacks), when they are due.
    pub fn dispatch_idle(&self) {
        let fds = self.backend.get_poll_fds();
        let idle = fds.last().expect("the idle fd").clone();
        if fd_readable(idle.fd)
            && let Some(on_signal) = idle.on_signal.clone()
        {
            on_signal();
        }
    }

    /// Dispatches every readable poll fd once, without completing flips.
    pub fn dispatch(&self) {
        for pfd in self.backend.get_poll_fds() {
            if fd_readable(pfd.fd)
                && let Some(on_signal) = pfd.on_signal.clone()
            {
                on_signal();
            }
        }
    }

    /// Delivers pending page flips and dispatches the poll fds once.
    pub fn complete_frames(&self) {
        self.env.complete_frames(&self.backend);
    }

    /// Dispatches until `f` holds (or two seconds pass); the commit thread
    /// works asynchronously.
    pub fn dispatch_until(&self, mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..400 {
            self.dispatch();
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// Whether any message logged so far contains `text`.
    pub fn logged(&self, text: &str) -> bool {
        self.env.logged(text)
    }

    /// The commits the mock received since the last `clear_commits`.
    pub fn commits(&self) -> Vec<MockCommitRecord> {
        self.gpu().commits()
    }
}

/// The preferred mode of an output.
pub fn preferred_mode(output: &Sp<dyn IOutput>) -> Sp<OutputMode> {
    let modes = output.output_base().modes.get();
    modes
        .iter()
        .find(|m| m.preferred)
        .cloned()
        .unwrap_or_else(|| modes[0].clone())
}

/// Reconfigures the output's swapchain for `mode` (two scanout buffers in
/// `format`) and returns its next buffer.
pub fn swapchain_buffer(
    output: &Sp<dyn IOutput>,
    mode: &Sp<OutputMode>,
    format: u32,
) -> Sp<dyn IBuffer> {
    let swapchain = output.output_base().swapchain.get();
    assert!(
        swapchain.valid(),
        "the output has a swapchain after onReady"
    );
    let mut options = swapchain.current_options();
    options.length = 2;
    options.size = mode.pixel_size;
    options.format = format;
    options.scanout = true;
    assert!(swapchain.reconfigure(&options));
    let buffer = swapchain.next(None);
    assert!(buffer.valid());
    buffer
}

/// Stages what a compositor sets for the first frame: preferred mode,
/// XRGB8888, enabled and a swapchain buffer. Returns the buffer.
pub fn stage_modeset(output: &Sp<dyn IOutput>) -> Sp<dyn IBuffer> {
    let mode = preferred_mode(output);
    let state = output.output_base().state.clone();
    state.set_mode(mode.clone());
    state.set_format(DRM_FORMAT_XRGB8888);
    state.set_enabled(true);
    let buffer = swapchain_buffer(output, &mode, DRM_FORMAT_XRGB8888);
    state.set_buffer(buffer.clone());
    buffer
}

/// Stages the next frame: a new swapchain buffer.
pub fn stage_frame(output: &Sp<dyn IOutput>) -> Sp<dyn IBuffer> {
    let buffer = output.output_base().swapchain.pin().next(None);
    assert!(buffer.valid());
    output.output_base().state.set_buffer(buffer.clone());
    buffer
}

/// Modesets the output with its preferred mode and completes the flip.
pub fn bring_up(world: &World, index: usize) -> Sp<dyn IBuffer> {
    let output = world.output(index);
    let buffer = stage_modeset(&output);
    assert!(output.commit(), "{:?}", world.env.logs.borrow());
    world.complete_frames();
    buffer
}

/// Records an output's present, commit, frame and commit-result events.
pub struct Events {
    pub presents: Rc<RefCell<Vec<PresentEvent>>>,
    pub commits: Rc<RefCell<usize>>,
    pub frames: Rc<RefCell<usize>>,
    pub results: Rc<RefCell<Vec<CommitResult>>>,
    _listeners: Vec<ListenerHandle>,
}

impl Events {
    pub fn record(output: &Sp<dyn IOutput>) -> Events {
        let presents = Rc::new(RefCell::new(Vec::new()));
        let commits = Rc::new(RefCell::new(0usize));
        let frames = Rc::new(RefCell::new(0usize));
        let results = Rc::new(RefCell::new(Vec::new()));
        let events = &output.output_base().events;
        let p = presents.clone();
        let c = commits.clone();
        let f = frames.clone();
        let r = results.clone();
        let listeners = vec![
            events
                .present
                .listen(move |e: &PresentEvent| p.borrow_mut().push(*e)),
            events.commit.listen(move |_| *c.borrow_mut() += 1),
            events.frame.listen(move |_| *f.borrow_mut() += 1),
            events
                .commit_result
                .listen(move |e: &CommitResult| r.borrow_mut().push(*e)),
        ];
        Events {
            presents,
            commits,
            frames,
            results,
            _listeners: listeners,
        }
    }
}

/// The last commit of the mock that `pred` accepts.
pub fn last_commit(
    commits: &[MockCommitRecord],
    pred: impl Fn(&MockCommitRecord) -> bool,
) -> MockCommitRecord {
    commits
        .iter()
        .rev()
        .find(|c| pred(c))
        .cloned()
        .expect("a matching commit")
}
