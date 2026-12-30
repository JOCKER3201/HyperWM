// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test: the embedded shell's frame requests (docs/PICTURE.md section
// 4.8). A request the shell makes during its render (`RenderOutcome::
// needs_frame`, or `Host::schedule_frame` called from inside `Shell::render`)
// asks for the output's next frame; the frame that is running clears the
// backend's needs-frame flag when it commits, so the request has to survive
// that commit for the shell to be called again.
//
// The frames run for real: hyperwm-backend's headless backend (its frame
// timer and idle events polled here as the compositor's event loop polls
// them), the monitor frame scheduler, `render_monitor_full` with the
// renderer on lavapipe and swapchain buffers that are exportable lavapipe
// images, synchronous headless commits. A test shell draws no scene and
// commits no elements, so nothing but its own requests damages or schedules
// the output; it counts the calls of its render. The cases:
//
// - a shell that returns `needs_frame` for N frames is called N + 1 times,
//   once per frame (consecutive sequences, one committed frame each, at the
//   output's refresh rate), then frames stop;
// - the same with `Host::schedule_frame` called from inside the render;
// - `Host::schedule_frame` of a shell without a scene gives one frame and
//   no loop;
// - a request the shell makes from an event delivered just before its
//   render (here the discarded presentation of a frame that was begun but
//   never ended, `begin_output_frame` called directly) is answered by that
//   render, not by an extra frame;
// - a shell asking for frames of one output is not called for another;
// - a kiosk output (nothing of the shell drawn there) is never rendered for
//   the shell and does not loop while the shell keeps asking for frames of
//   the desktop output, which is rendered once per frame.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe (or without
// dmabuf export) every case prints `skipped:` and passes. Every case runs on
// a thread of its own, since the compositor's globals are thread-local.
// Nothing but CARGO_TARGET_TMPDIR is written.

mod kiosk_support;

use std::cell::{Cell, RefCell};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::{Backend, PollFd};
use hyperwm_backend::buffer::buffer::{
    BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::utils::shared::borrow_fd;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::embed::registration::{start_shell, stop_shell};
use hyperwm_compositor::embed::render::{begin_output_frame, end_output_frame, shell_wants_frame};
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_drm::fourcc::{DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR};
use hyperwm_embed::render::{FrameContext, RenderOutcome};
use hyperwm_embed::{
    Event, Host, HostError, OutputId, Registration, RestartPolicy, Shell, ShellFactory, Snapshot,
};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared, make_shared_cyclic, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, skip, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions, vk};
use kiosk_support::*;
use rustix::event::{PollFd as RustixPollFd, PollFlags, poll};

/// The frames a shell asks for in the request cases.
const ASKED_FRAMES: u32 = 12;

/// How long a case waits for frames that should come (lavapipe under load is
/// slow), and how long it watches for frames that should not.
const WAIT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(500);

// ---------------------------------------------------------------------------
// Buffers (as tests/render_core_scene.rs)
// ---------------------------------------------------------------------------

/// A swapchain buffer: an exportable lavapipe image as a dmabuf.
struct TestDmabufBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
    _dmabuf: hyperwm_vulkan::Dmabuf,
    _image: hyperwm_vulkan::image::Image,
}

impl Object for TestDmabufBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(TestDmabufBuffer: dyn IBuffer);

impl IBuffer for TestDmabufBuffer {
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

/// An allocator of linear, exportable lavapipe images.
struct TestDmabufAllocator {
    backend: Wp<Backend>,
    ctx: Context,
}

impl Object for TestDmabufAllocator {}
hyperwm_utils::impl_castable!(TestDmabufAllocator: dyn IAllocator);

impl IAllocator for TestDmabufAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let format = if params.format == DRM_FORMAT_INVALID {
            DRM_FORMAT_ARGB8888
        } else {
            params.format
        };
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::SAMPLED;
        let (w, h) = (params.size.x as u32, params.size.y as u32);
        let Ok(image) = hyperwm_vulkan::image::Image::new_exportable(
            &self.ctx,
            w,
            h,
            format,
            &[DRM_FORMAT_MOD_LINEAR],
            usage,
        ) else {
            return Sp::null();
        };
        let Ok(dmabuf) = image.export_dmabuf() else {
            return Sp::null();
        };
        let mut attrs = DmabufAttrs {
            success: true,
            size: params.size,
            format: dmabuf.fourcc,
            modifier: dmabuf.modifier,
            planes: dmabuf.planes.len() as i32,
            ..Default::default()
        };
        for (i, p) in dmabuf.planes.iter().enumerate() {
            attrs.fds[i] = p.fd.as_raw_fd();
            attrs.offsets[i] = p.offset;
            attrs.strides[i] = p.stride;
        }
        let buffer = make_shared(TestDmabufBuffer {
            base: BufferBase::default(),
            attrs,
            _dmabuf: dmabuf,
            _image: image,
        });
        buffer.base.size.set(params.size);
        upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> i32 {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// The lavapipe context of the case's thread.
fn context() -> Option<Context> {
    if !lavapipe_or_skip() {
        return None;
    }
    let ctx = Context::new(&ContextOptions {
        application_name: "hyperwm-compositor embed_frames".into(),
        allow_software: true,
        ..Default::default()
    })
    .expect("a lavapipe context");
    if !ctx.extensions().dmabuf {
        skip("VK_EXT_external_memory_dma_buf");
        return None;
    }
    Some(ctx)
}

/// The renderer on lavapipe as the compositor creates it at startup
/// (`G_VULKAN`, then `G_RENDERER`).
struct RendererGuard;

impl RendererGuard {
    fn new(ctx: &Context) -> RendererGuard {
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: hyperwm_utils::memory::Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // These frames draw no asset.
        G_RENDERER.pin().assets_initialised.set(true);
        RendererGuard
    }
}

impl Drop for RendererGuard {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
    }
}

/// The in-process compositor with the renderer on lavapipe and real buffers
/// in the outputs' swapchains; its headless outputs' frames run when the
/// case pumps the backend.
struct Env {
    renderer: Option<RendererGuard>,
    world: World,
}

impl Env {
    /// The world without a monitor: no animations, no blur, no shadows, no
    /// wallpaper, colour management off.
    fn new(tag: &str) -> Option<Env> {
        let ctx = context()?;
        let world = World::with_options(
            &format!("embed-frames-{tag}"),
            &[
                ("render:cm_enabled", ConfigData::Bool(false)),
                ("decoration:blur:enabled", ConfigData::Bool(false)),
                ("decoration:shadow:enabled", ConfigData::Bool(false)),
                ("general:border_size", ConfigData::Int(0)),
                ("animations:enabled", ConfigData::Bool(false)),
                ("misc:disable_default_wallpaper", ConfigData::Bool(true)),
            ],
        );
        let ctx2 = ctx.clone();
        let backend = world.backend.downgrade();
        let primary = make_shared_cyclic::<TestDmabufAllocator>(move |_| TestDmabufAllocator {
            backend,
            ctx: ctx2,
        });
        world
            .backend
            .primary_allocator
            .set(upcast!(primary, dyn IAllocator));
        let renderer = RendererGuard::new(&ctx);
        Some(Env {
            renderer: Some(renderer),
            world,
        })
    }

    /// A headless monitor of 320 x 200 at scale 1 with `rule`'s other fields.
    fn monitor(&self, name: &str, rule: MonitorRule) -> MonitorSp {
        self.world.add_rule(MonitorRule {
            name: name.into(),
            resolution: v(320.0, 200.0),
            scale: 1.0,
            ..rule
        });
        let monitor = self.world.monitor(name);
        // A new monitor zooms in over its first frames; these frames are
        // about the shell's requests only.
        monitor.zoom_anim_frame_counter.set(5);
        monitor.zoom_anim_progress.pin().set_value_and_warp(1.0);
        monitor
    }

    /// Polls the backend's fds (its frame timer and idle events) for up to
    /// `timeout`, runs the callbacks of the ready ones, then the compositor's
    /// pending work and event loop.
    fn pump(&self, timeout: Duration) {
        let polls: Vec<Sp<PollFd>> = self.world.backend.get_poll_fds();
        let borrowed: Vec<BorrowedFd<'_>> = polls
            .iter()
            .map(|p| borrow_fd(p.fd).expect("poll fd"))
            .collect();
        let mut pollfds: Vec<RustixPollFd<'_>> = borrowed
            .iter()
            .map(|fd| RustixPollFd::new(fd, PollFlags::IN))
            .collect();
        let ms = timeout.as_millis() as i64;
        let ts = rustix::event::Timespec {
            tv_sec: ms / 1000,
            tv_nsec: (ms % 1000) * 1_000_000,
        };
        let _ = poll(&mut pollfds, Some(&ts));
        let ready: Vec<bool> = pollfds
            .iter()
            .map(|p| p.revents().contains(PollFlags::IN))
            .collect();
        drop(pollfds);
        for (p, ready) in polls.iter().zip(ready) {
            if ready && let Some(cb) = p.on_signal.clone() {
                cb();
            }
        }
        self.world.dispatch();
    }

    /// Pumps until `cond` holds or `limit` passed; whether it holds.
    fn pump_until(&self, limit: Duration, cond: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !cond() {
            if start.elapsed() > limit {
                return false;
            }
            self.pump(Duration::from_millis(5));
        }
        true
    }

    /// Pumps for `span`.
    fn pump_for(&self, span: Duration) {
        let start = Instant::now();
        while start.elapsed() < span {
            self.pump(Duration::from_millis(5));
        }
    }

    /// Pumps until `count` stays the same for `QUIET` (the frames of a new
    /// monitor and of the shell's registration are over), at most `WAIT`.
    fn settle(&self, count: impl Fn() -> usize) {
        let start = Instant::now();
        let mut last = count();
        let mut stable_since = Instant::now();
        while stable_since.elapsed() < QUIET {
            assert!(
                start.elapsed() < WAIT,
                "the frames never settled (count {})",
                count()
            );
            self.pump(Duration::from_millis(5));
            let now = count();
            if now != last {
                last = now;
                stable_since = Instant::now();
            }
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        stop_shell();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        self.renderer.take();
    }
}

/// The output id of `monitor` (`OutputId` carries the monitor id).
fn output_of(monitor: &MonitorSp) -> OutputId {
    OutputId(monitor.id.get())
}

/// Counts the frames committed to `monitor`'s output.
struct CommitCounter {
    count: Rc<Cell<usize>>,
    _listener: ListenerHandle,
}

impl CommitCounter {
    fn new(monitor: &MonitorSp) -> CommitCounter {
        let count = Rc::new(Cell::new(0));
        let c = count.clone();
        let listener = monitor
            .output
            .get()
            .output_base()
            .events
            .commit
            .listen(move |_| c.set(c.get() + 1));
        CommitCounter {
            count,
            _listener: listener,
        }
    }

    fn get(&self) -> usize {
        self.count.get()
    }
}

/// The time one frame of `monitor` takes.
fn frame_interval(monitor: &MonitorSp) -> Duration {
    let hz = monitor.refresh_rate.get();
    let hz = if hz > 1.0 { hz } else { 60.0 };
    Duration::from_secs_f64(1.0 / f64::from(hz))
}

// ---------------------------------------------------------------------------
// The test shell
// ---------------------------------------------------------------------------

/// How the test shell asks for its next frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    /// `RenderOutcome::needs_frame`.
    NeedsFrame,
    /// `Host::schedule_frame` called from inside `Shell::render`.
    ScheduleFrame,
}

/// What the test shell saw and what it asks for, shared with the case.
struct Probe {
    /// Every call of `Shell::render`: the output, the frame's sequence and
    /// when it came.
    renders: RefCell<Vec<(OutputId, u64, Instant)>>,
    /// The frames still to ask for (each render that asks takes one).
    remaining: Cell<u32>,
    ask: Cell<Ask>,
    host: RefCell<Option<Rc<dyn Host>>>,
    /// The output whose next discarded presentation the shell answers with
    /// `Host::schedule_frame` (once).
    schedule_on_discard: Cell<Option<OutputId>>,
    /// The discarded presentations the shell got: the output and sequence.
    discarded: RefCell<Vec<(OutputId, u64)>>,
}

impl Probe {
    fn new() -> Rc<Probe> {
        Rc::new(Probe {
            renders: RefCell::new(Vec::new()),
            remaining: Cell::new(0),
            ask: Cell::new(Ask::NeedsFrame),
            host: RefCell::new(None),
            schedule_on_discard: Cell::new(None),
            discarded: RefCell::new(Vec::new()),
        })
    }

    /// The renders of `output` so far.
    fn renders_of(&self, output: OutputId) -> Vec<(u64, Instant)> {
        self.renders
            .borrow()
            .iter()
            .filter(|(o, _, _)| *o == output)
            .map(|(_, seq, at)| (*seq, *at))
            .collect()
    }

    fn count_of(&self, output: OutputId) -> usize {
        self.renders_of(output).len()
    }

    /// `Host::schedule_frame` as the shell calls it.
    fn schedule_frame(&self, output: OutputId) -> Result<(), HostError> {
        let host = self.host.borrow().clone().expect("the shell is registered");
        host.schedule_frame(output)
    }
}

/// A shell that draws no scene element and asks for frames as its probe
/// says.
struct ProbeShell {
    probe: Rc<Probe>,
    scene: bool,
}

impl Shell for ProbeShell {
    fn registration(&self) -> Registration {
        let mut r = Registration::new("frame-probe-shell");
        r.features.scene = self.scene;
        r
    }

    fn registered(&mut self, host: Rc<dyn Host>, _snapshot: Snapshot) {
        *self.probe.host.borrow_mut() = Some(host);
    }

    fn event(&mut self, event: &Event) {
        let Event::Presented(p) = event else {
            return;
        };
        if !p.discarded {
            return;
        }
        self.probe
            .discarded
            .borrow_mut()
            .push((p.output, p.sequence));
        if self.probe.schedule_on_discard.get() == Some(p.output) {
            self.probe.schedule_on_discard.set(None);
            self.probe
                .schedule_frame(p.output)
                .expect("Host::schedule_frame from an event");
        }
    }

    fn render(&mut self, frame: &FrameContext) -> RenderOutcome {
        self.probe
            .renders
            .borrow_mut()
            .push((frame.output, frame.sequence, Instant::now()));
        let mut outcome = RenderOutcome::default();
        let remaining = self.probe.remaining.get();
        if remaining > 0 {
            self.probe.remaining.set(remaining - 1);
            match self.probe.ask.get() {
                Ask::NeedsFrame => outcome.needs_frame = true,
                Ask::ScheduleFrame => self
                    .probe
                    .schedule_frame(frame.output)
                    .expect("Host::schedule_frame during the render"),
            }
        }
        outcome
    }
}

/// Embeds a probe shell (with or without a scene).
fn embed(probe: &Rc<Probe>, scene: bool) {
    let slot = Rc::new(RefCell::new(Some(ProbeShell {
        probe: probe.clone(),
        scene,
    })));
    let factory: ShellFactory =
        Rc::new(move || Box::new(slot.borrow_mut().take().expect("one shell")) as Box<dyn Shell>);
    start_shell(factory, RestartPolicy::default());
    assert!(probe.host.borrow().is_some(), "the shell registered");
}

// ---------------------------------------------------------------------------
// The cases
// ---------------------------------------------------------------------------

/// A shell that asks for `ASKED_FRAMES` frames, `ask` being how, after its
/// first request from outside a frame: called once per frame until it stops
/// asking, then never again.
fn requests_keep_the_shell_called(tag: &str, ask: Ask) {
    let Some(env) = Env::new(tag) else {
        return;
    };
    let monitor = env.monitor("HEADLESS-1", MonitorRule::default());
    let output = output_of(&monitor);
    let probe = Probe::new();
    embed(&probe, true);
    let commits = CommitCounter::new(&monitor);
    env.settle(|| probe.count_of(output) + commits.get());
    assert!(
        !shell_wants_frame(&monitor),
        "no request is left after settling"
    );

    let before = probe.count_of(output);
    let commits_before = commits.get();
    probe.ask.set(ask);
    probe.remaining.set(ASKED_FRAMES);
    probe
        .schedule_frame(output)
        .expect("Host::schedule_frame from outside a frame");

    // The first request gives a frame; each render that asks gives the
    // next; the render that no longer asks is the last.
    let expected = before + ASKED_FRAMES as usize + 1;
    let reached = env.pump_until(WAIT, || probe.count_of(output) >= expected);
    assert!(
        reached,
        "the shell is called once per frame while it asks ({ask:?}): {} of {} renders \
         (a lost request stalls after the first)",
        probe.count_of(output) - before,
        ASKED_FRAMES + 1
    );

    // Frames stop with the requests.
    env.pump_for(QUIET);
    let renders = probe.renders_of(output);
    assert_eq!(
        renders.len(),
        expected,
        "no render after the shell stopped asking"
    );
    assert!(!shell_wants_frame(&monitor), "no request is left");
    assert!(
        !monitor.output.get().output_base().needs_frame.get(),
        "the output needs no frame"
    );

    // Once per frame: consecutive sequences, one committed frame for each
    // render that asked (the last render has nothing to commit), and the
    // output's frame rate, not a busy loop.
    let asked = &renders[before..];
    for pair in asked.windows(2) {
        assert_eq!(pair[1].0, pair[0].0 + 1, "consecutive frame sequences");
    }
    assert_eq!(
        commits.get() - commits_before,
        ASKED_FRAMES as usize,
        "one committed frame per render that asked"
    );
    let span = asked.last().unwrap().1 - asked.first().unwrap().1;
    let minimum = frame_interval(&monitor) * ASKED_FRAMES / 2;
    assert!(
        span >= minimum,
        "{} renders took {span:?}, less than half of {} frame intervals ({minimum:?} at least)",
        ASKED_FRAMES + 1,
        ASKED_FRAMES
    );
}

fn needs_frame_keeps_the_shell_called_once_per_frame() {
    requests_keep_the_shell_called("needs-frame", Ask::NeedsFrame);
}

fn schedule_frame_during_render_keeps_the_shell_called_once_per_frame() {
    requests_keep_the_shell_called("schedule-frame", Ask::ScheduleFrame);
}

/// `Host::schedule_frame` of a shell without a scene: the request is
/// answered by the next frame (the shell is not called, it draws nothing)
/// and nothing loops.
fn a_shell_without_a_scene_does_not_loop() {
    let Some(env) = Env::new("no-scene") else {
        return;
    };
    let monitor = env.monitor("HEADLESS-1", MonitorRule::default());
    let output = output_of(&monitor);
    let probe = Probe::new();
    embed(&probe, false);
    let commits = CommitCounter::new(&monitor);
    env.settle(|| commits.get());

    let commits_before = commits.get();
    probe
        .schedule_frame(output)
        .expect("Host::schedule_frame of an output");
    assert!(shell_wants_frame(&monitor), "the request is kept");
    assert!(
        env.pump_until(WAIT, || !shell_wants_frame(&monitor)),
        "the next frame answers the request"
    );
    env.pump_for(QUIET);
    assert!(!shell_wants_frame(&monitor), "no request is left");
    assert_eq!(
        probe.count_of(output),
        0,
        "a shell without a scene is not called"
    );
    assert!(
        commits.get() - commits_before <= 1,
        "one frame at most, not a loop ({} frames)",
        commits.get() - commits_before
    );
}

/// A request the shell makes from an event delivered right before its
/// render is answered by that render, not by an extra frame. The events
/// `begin_output_frame` delivers before it calls the shell are released
/// images, notifications and the discarded presentation of a frame that
/// was called for but never ended; the last is the one a test can make on
/// purpose: `begin_output_frame` called twice without `end_output_frame`
/// (as tests/embed_render.rs drives it), the shell asking for a frame from
/// the discarded presentation that the second call delivers.
fn a_request_from_an_event_before_the_render_is_answered_by_it() {
    let Some(env) = Env::new("event-request") else {
        return;
    };
    let monitor = env.monitor("HEADLESS-1", MonitorRule::default());
    let output = output_of(&monitor);
    let probe = Probe::new();
    embed(&probe, true);
    env.settle(|| probe.count_of(output));
    assert!(!shell_wants_frame(&monitor), "no request after settling");

    let renderer = G_RENDERER.pin();
    let ctx = &renderer.context;
    let before = probe.count_of(output);
    let discarded_before = probe.discarded.borrow().len();
    begin_output_frame(ctx, &monitor);
    assert_eq!(
        probe.count_of(output),
        before + 1,
        "the first frame's render"
    );
    let stale = probe.renders_of(output).last().unwrap().0;

    probe.schedule_on_discard.set(Some(output));
    begin_output_frame(ctx, &monitor);
    assert_eq!(
        probe.discarded.borrow()[discarded_before..],
        [(output, stale)],
        "the frame that never ended is reported discarded before the next render"
    );
    assert_eq!(
        probe.schedule_on_discard.get(),
        None,
        "the shell asked for a frame from that event"
    );
    assert_eq!(
        probe.count_of(output),
        before + 2,
        "the second frame's render"
    );
    assert!(
        !shell_wants_frame(&monitor),
        "the render after the event answered its request (it would cost an extra frame)"
    );
    end_output_frame(ctx, &monitor);
    drop(renderer);
    env.settle(|| probe.count_of(output));
    assert!(!shell_wants_frame(&monitor), "no request is left");
}

/// Two desktop outputs: a shell that asks for frames of one of them only
/// (both ways) is called for that one and never for the other.
fn frames_go_only_to_the_output_asked_for() {
    let Some(env) = Env::new("two-outputs") else {
        return;
    };
    let first = env.monitor("HEADLESS-1", MonitorRule::default());
    let second = env.monitor("HEADLESS-2", MonitorRule::default());
    let (first_id, second_id) = (output_of(&first), output_of(&second));
    let probe = Probe::new();
    embed(&probe, true);
    let second_commits = CommitCounter::new(&second);
    env.settle(|| probe.renders.borrow().len() + second_commits.get());

    for ask in [Ask::NeedsFrame, Ask::ScheduleFrame] {
        let first_before = probe.count_of(first_id);
        let second_before = probe.count_of(second_id);
        let commits_before = second_commits.get();
        probe.ask.set(ask);
        probe.remaining.set(ASKED_FRAMES);
        probe
            .schedule_frame(first_id)
            .expect("Host::schedule_frame of the first output");
        let expected = first_before + ASKED_FRAMES as usize + 1;
        assert!(
            env.pump_until(WAIT, || probe.count_of(first_id) >= expected),
            "the first output is rendered while the shell asks ({ask:?}): {} of {} renders",
            probe.count_of(first_id) - first_before,
            ASKED_FRAMES + 1
        );
        env.settle(|| probe.renders.borrow().len() + second_commits.get());
        assert_eq!(
            probe.count_of(first_id),
            expected,
            "no render of the first output after the shell stopped asking ({ask:?})"
        );
        assert_eq!(
            probe.count_of(second_id),
            second_before,
            "never called for the output it did not ask for ({ask:?})"
        );
        assert_eq!(
            second_commits.get(),
            commits_before,
            "no frame of the output the shell did not ask for ({ask:?})"
        );
        assert!(!shell_wants_frame(&first), "no request is left");
        assert!(
            !shell_wants_frame(&second),
            "no request of the other output"
        );
    }
}

/// A kiosk output next to the desktop output: the shell, asking for frames
/// all the time, is called once per frame of the desktop output and never
/// for the kiosk output, whose frames do not loop; `Host::schedule_frame`
/// of the kiosk output is refused.
fn a_kiosk_output_does_not_loop() {
    let Some(env) = Env::new("kiosk") else {
        return;
    };
    let desktop = env.monitor("HEADLESS-1", MonitorRule::default());
    let kiosk = env.monitor("HEADLESS-2", kiosk_rule("HEADLESS-2"));
    let (desktop_id, kiosk_id) = (output_of(&desktop), output_of(&kiosk));
    let probe = Probe::new();
    embed(&probe, true);
    let desktop_commits = CommitCounter::new(&desktop);
    let kiosk_commits = CommitCounter::new(&kiosk);
    env.settle(|| probe.renders.borrow().len() + desktop_commits.get() + kiosk_commits.get());
    assert_eq!(
        probe.count_of(kiosk_id),
        0,
        "never called for the kiosk output"
    );

    assert!(
        matches!(
            probe.schedule_frame(kiosk_id),
            Err(HostError::NoSuchOutput(id)) if id == kiosk_id
        ),
        "Host::schedule_frame of a kiosk output is refused"
    );
    assert!(!shell_wants_frame(&kiosk), "no request of the kiosk output");

    // The shell asks for every frame from now on.
    let kiosk_before = kiosk_commits.get();
    let desktop_before = probe.count_of(desktop_id);
    probe.ask.set(Ask::NeedsFrame);
    probe.remaining.set(u32::MAX);
    probe
        .schedule_frame(desktop_id)
        .expect("Host::schedule_frame of the desktop output");
    let window = Duration::from_millis(600);
    let start = Instant::now();
    env.pump_for(window);
    let elapsed = start.elapsed();

    let desktop_renders = probe.count_of(desktop_id) - desktop_before;
    let frames = (elapsed.as_secs_f64() / frame_interval(&desktop).as_secs_f64()).ceil() as usize;
    assert!(
        desktop_renders >= 3,
        "the desktop output keeps being rendered while the shell asks ({desktop_renders} renders)"
    );
    assert!(
        desktop_renders <= frames + 2,
        "once per frame, not a busy loop: {desktop_renders} renders in {elapsed:?} ({frames} \
         frame intervals)"
    );
    assert_eq!(
        probe.count_of(kiosk_id),
        0,
        "never called for the kiosk output"
    );
    assert!(!shell_wants_frame(&kiosk), "no request of the kiosk output");
    assert!(
        kiosk_commits.get() - kiosk_before <= 1,
        "the kiosk output does not loop ({} frames)",
        kiosk_commits.get() - kiosk_before
    );

    // The shell stops asking: the desktop output's frames stop too.
    probe.remaining.set(0);
    env.pump_for(Duration::from_millis(100));
    let stopped = probe.count_of(desktop_id);
    env.pump_for(QUIET);
    assert_eq!(
        probe.count_of(desktop_id),
        stopped,
        "no render after the shell stopped asking"
    );
    assert!(!shell_wants_frame(&desktop), "no request is left");
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

/// A case wrapped to run on a thread of its own.
type Case = Box<dyn Fn()>;

/// Runs `case` on a thread of its own (the compositor's globals are
/// thread-local).
fn on_thread(case: fn()) -> impl Fn() {
    move || {
        let result = std::thread::Builder::new()
            .name("case".into())
            .spawn(case)
            .expect("a thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}

fn main() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        // SAFETY: first statement of main, no other thread exists yet.
        unsafe {
            use_lavapipe();
        }
    });
    let cases: Vec<(&str, fn())> = vec![
        (
            "needs_frame_keeps_the_shell_called_once_per_frame",
            needs_frame_keeps_the_shell_called_once_per_frame,
        ),
        (
            "schedule_frame_during_render_keeps_the_shell_called_once_per_frame",
            schedule_frame_during_render_keeps_the_shell_called_once_per_frame,
        ),
        (
            "a_shell_without_a_scene_does_not_loop",
            a_shell_without_a_scene_does_not_loop,
        ),
        (
            "a_request_from_an_event_before_the_render_is_answered_by_it",
            a_request_from_an_event_before_the_render_is_answered_by_it,
        ),
        (
            "frames_go_only_to_the_output_asked_for",
            frames_go_only_to_the_output_asked_for,
        ),
        ("a_kiosk_output_does_not_loop", a_kiosk_output_does_not_loop),
    ];
    let wrapped: Vec<(&str, Case)> = cases
        .into_iter()
        .map(|(name, case)| (name, Box::new(on_thread(case)) as Case))
        .collect();
    let refs: Vec<(&str, &dyn Fn())> = wrapped
        .iter()
        .map(|(name, case)| (*name, case.as_ref()))
        .collect();
    run_cases(&refs);
}
