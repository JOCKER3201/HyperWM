// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests for the headless backend. Expected values: the output naming,
// the 1920x1080 at 60 Hz mode, the frame interval of `1000 * 1e9 / refresh_rate_mhz`
// nanoseconds, the absolute timerfd armed at the soonest timer or four
// minutes ahead, the idle event for overdue frames.
//
// Most cases run in-process on a backend created with the headless
// implementation only: no DRM node, seat or session is touched. The cases
// that combine the headless backend with the real `DrmBackend` (the
// `get_render_formats` of the headless backend reuses the DRM backend's
// renderable formats) run on the mock DRM device through `TestEnv` and, for the
// formats the DRM renderer gathers, on Mesa's lavapipe.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance exists
// (hyperwm_vulkan::testing::use_lavapipe) and runs the cases in order; without
// lavapipe the case that needs it prints `skipped: lavapipe not installed` and
// passes.

mod common;

use std::cell::{Cell, RefCell};
use std::os::fd::BorrowedFd;
use std::rc::Rc;
use std::time::Duration;

use common::TestEnv;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::{Swapchain, SwapchainOptions};
use hyperwm_backend::backend::drm::DrmBackend;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, IBackendImplementation, PollFd,
};
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::output::output::{
    IOutput, OUTPUT_STATE_ENABLED, OutputMode, ScheduleFrameReason,
};
use hyperwm_backend::utils::shared::{SteadyTimePoint, borrow_fd, steady_now};
use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB2101010,
    DRM_FORMAT_BGRA8888, DRM_FORMAT_BGRA1010102, DRM_FORMAT_BGRX8888, DRM_FORMAT_BGRX1010102,
    DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_RGBA8888, DRM_FORMAT_RGBA1010102,
    DRM_FORMAT_RGBX8888, DRM_FORMAT_RGBX1010102, DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010,
    DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010, DRM_MODE_CONNECTOR_EDP,
};
use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockPlaneConfig, cvt_rb_mode};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Wp, dynamic_pointer_cast, make_shared, make_shared_cyclic,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_vulkan::testing::{
    DriverPolicy, driver_policy, lavapipe_or_skip, run_cases, set_driver_policy,
};
use rustix::event::{PollFd as RustixPollFd, PollFlags, poll};
use rustix::time::timerfd_gettime;

/// A buffer without storage: the headless backend never touches buffer contents.
struct FakeBuffer {
    base: BufferBase,
}

impl Object for FakeBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(FakeBuffer: dyn IBuffer);

impl IBuffer for FakeBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }

    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }

    fn type_(&self) -> BufferType {
        BufferType::Misc
    }

    fn update(&self, _damage: &Region) {}

    fn is_synchronous(&self) -> bool {
        true
    }

    fn good(&self) -> bool {
        true
    }
}

/// An allocator that hands out storage-less buffers and records the requests.
struct FakeAllocator {
    backend: Wp<Backend>,
    requests: RefCell<Vec<AllocatorBufferParams>>,
}

impl Object for FakeAllocator {}
hyperwm_utils::impl_castable!(FakeAllocator: dyn IAllocator);

impl IAllocator for FakeAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        self.requests.borrow_mut().push(*params);
        let buffer = make_shared(FakeBuffer {
            base: BufferBase::default(),
        });
        buffer.base.size.set(params.size);
        hyperwm_utils::upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> std::os::fd::RawFd {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

type Logs = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;
type Outputs = Rc<RefCell<Vec<Sp<dyn IOutput>>>>;

/// A headless-only backend, the outputs announced through `new_output` and the log.
struct Fixture {
    backend: Sp<Backend>,
    headless: Sp<dyn IBackendImplementation>,
    allocator: Sp<dyn IAllocator>,
    outputs: Outputs,
    logs: Logs,
    _new_output: ListenerHandle,
}

fn fixture() -> Fixture {
    let logs: Logs = Rc::default();
    let log_sink = logs.clone();
    let options = BackendOptions {
        log_function: Some(Rc::new(move |level, msg| {
            log_sink.borrow_mut().push((level, msg))
        })),
        ..BackendOptions::default()
    };

    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Headless,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &options,
    );
    assert!(backend.valid());

    let allocator: Sp<dyn IAllocator> = {
        let allocator = make_shared_cyclic::<FakeAllocator>(|_| FakeAllocator {
            backend: backend.downgrade(),
            requests: RefCell::default(),
        });
        hyperwm_utils::upcast!(allocator, dyn IAllocator)
    };
    backend.primary_allocator.set(allocator.clone());

    let implementations = backend.get_implementations();
    assert_eq!(implementations.len(), 1);
    let headless = implementations[0].clone();

    let outputs: Outputs = Rc::default();
    let sink = outputs.clone();
    let new_output = backend
        .events
        .new_output
        .listen(move |output| sink.borrow_mut().push(output.clone()));

    Fixture {
        backend,
        headless,
        allocator,
        outputs,
        logs,
        _new_output: new_output,
    }
}

impl Fixture {
    fn create(&self, name: &str) -> Sp<dyn IOutput> {
        let before = self.outputs.borrow().len();
        assert!(self.headless.create_output(name));
        assert_eq!(
            self.outputs.borrow().len(),
            before + 1,
            "newOutput must be emitted exactly once"
        );
        self.outputs.borrow().last().unwrap().clone()
    }

    fn name_of(output: &Sp<dyn IOutput>) -> String {
        output.output_base().name.get()
    }

    /// Polls every fd of the backend once (what an event loop does) and calls
    /// the `on_signal` of the ready ones.
    fn pump(&self, timeout: Duration) {
        let polls: Vec<Sp<PollFd>> = self.backend.get_poll_fds();
        let borrowed: Vec<BorrowedFd<'_>> = polls
            .iter()
            .map(|p| borrow_fd(p.fd).expect("poll fd must be valid"))
            .collect();
        let mut pollfds: Vec<RustixPollFd<'_>> = borrowed
            .iter()
            .map(|fd| RustixPollFd::new(fd, PollFlags::IN))
            .collect();
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        let timeout = rustix::event::Timespec {
            tv_sec: (ms / 1000) as i64,
            tv_nsec: ((ms % 1000) as i64) * 1_000_000,
        };
        let _ = poll(&mut pollfds, Some(&timeout));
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
    }

    /// Pumps until `cond` holds; false when `limit` passed first.
    fn pump_until(&self, limit: Duration, cond: impl Fn() -> bool) -> bool {
        let deadline = steady_now() + limit;
        while !cond() {
            let now = steady_now();
            if now >= deadline {
                return false;
            }
            self.pump((deadline - now).min(Duration::from_millis(10)));
        }
        true
    }

    /// The headless implementation's timerfd (its only poll fd).
    fn timerfd(&self) -> i32 {
        let fds = self.headless.poll_fds();
        assert_eq!(fds.len(), 1);
        fds[0].fd
    }

    /// Remaining time of the headless timerfd; zero when it is disarmed.
    fn timer_remaining(&self) -> Duration {
        let fd = borrow_fd(self.timerfd()).unwrap();
        let spec = timerfd_gettime(fd).unwrap();
        Duration::new(spec.it_value.tv_sec as u64, spec.it_value.tv_nsec as u32)
    }
}

fn custom_mode(refresh_mhz: u32) -> Sp<OutputMode> {
    make_shared(OutputMode {
        pixel_size: Vector2D::new(800.0, 600.0),
        refresh_rate: refresh_mhz,
        preferred: false,
        mode_info: None,
    })
}

/// Counts the emissions of a unit signal of an output.
type FrameTimes = Rc<RefCell<Vec<SteadyTimePoint>>>;

fn count_frames(output: &Sp<dyn IOutput>) -> (Rc<Cell<u32>>, FrameTimes, ListenerHandle) {
    let count = Rc::new(Cell::new(0));
    let times = Rc::new(RefCell::new(Vec::new()));
    let (c, t) = (count.clone(), times.clone());
    let listener = output.output_base().events.frame.listen(move |_| {
        c.set(c.get() + 1);
        t.borrow_mut().push(steady_now());
    });
    (count, times, listener)
}

fn backend_identity() {
    let f = fixture();
    assert_eq!(f.headless.type_(), BackendType::Headless);
    assert_eq!(f.headless.capabilities(), 0);
    assert_eq!(f.headless.drm_fd(), -1);
    assert_eq!(f.headless.drm_render_node_fd(), -1);
    assert!(f.headless.start());
    assert!(f.headless.dispatch_events());
    f.headless.on_ready();
    assert!(f.headless.get_cursor_formats().is_empty());
    assert!(f.headless.get_primary().is_null());
    assert!(f.headless.get_renderable_formats().is_empty());
}

fn allocators_are_the_primary_allocator() {
    let f = fixture();
    assert!(f.headless.preferred_allocator() == f.allocator);
    let all = f.headless.get_allocators();
    assert_eq!(all.len(), 1);
    assert!(all[0] == f.allocator);
}

fn poll_fds_is_one_timerfd() {
    let f = fixture();
    let fds = f.headless.poll_fds();
    assert_eq!(fds.len(), 1);
    assert!(fds[0].fd >= 0);
    assert!(fds[0].on_signal.is_some());
    // The same descriptor every time.
    assert_eq!(f.headless.poll_fds()[0].fd, fds[0].fd);
    // The backend reports it together with its idle fd.
    let all = f.backend.get_poll_fds();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|p| p.fd == fds[0].fd));
    // Nothing is armed before a frame is scheduled.
    assert_eq!(f.timer_remaining(), Duration::ZERO);
}

fn output_names_count_up() {
    let f = fixture();
    let names: Vec<String> = (0..3).map(|_| Fixture::name_of(&f.create(""))).collect();
    assert_eq!(names, ["HEADLESS-1", "HEADLESS-2", "HEADLESS-3"]);
}

fn explicit_names_are_used_verbatim() {
    let f = fixture();
    assert_eq!(Fixture::name_of(&f.create("virtual-a")), "virtual-a");
    // An explicit name does not consume an auto-name slot.
    assert_eq!(Fixture::name_of(&f.create("")), "HEADLESS-1");
}

fn duplicate_explicit_name_is_refused() {
    let f = fixture();
    f.create("DUP");
    assert!(!f.headless.create_output("DUP"));
    assert_eq!(
        f.outputs.borrow().len(),
        1,
        "a refused output is not announced"
    );
    let logs = f.logs.borrow();
    assert!(
        logs.iter()
            .any(|(level, msg)| *level == BackendLogLevel::Error
                && msg == "headless: refusing to create output DUP, name already in use"),
        "{logs:?}"
    );
}

fn auto_name_skips_explicitly_claimed_names() {
    // Never hand out a duplicate HEADLESS-N.
    let f = fixture();
    f.create("HEADLESS-1");
    f.create("HEADLESS-2");
    assert_eq!(Fixture::name_of(&f.create("")), "HEADLESS-3");
    // The counter moved past the claimed slots: the next automatic name continues.
    assert_eq!(Fixture::name_of(&f.create("")), "HEADLESS-4");
}

fn auto_name_slot_is_not_reused_after_destroy() {
    let f = fixture();
    let first = f.create("");
    assert_eq!(Fixture::name_of(&first), "HEADLESS-1");
    assert!(first.destroy());
    assert_eq!(Fixture::name_of(&f.create("")), "HEADLESS-2");
}

fn explicit_name_is_free_again_after_destroy() {
    let f = fixture();
    let out = f.create("again");
    assert!(out.destroy());
    assert_eq!(Fixture::name_of(&f.create("again")), "again");
}

fn new_output_defaults() {
    let f = fixture();
    let out = f.create("");
    let base = out.output_base();

    // One 1920x1080 mode at 60 Hz, preferred (`create_output`).
    let modes = base.modes.snapshot();
    assert_eq!(modes.len(), 1);
    assert_eq!(modes[0].pixel_size, Vector2D::new(1920.0, 1080.0));
    assert_eq!(modes[0].refresh_rate, 60000);
    assert!(modes[0].preferred);
    assert!(modes[0].mode_info.is_none());
    assert!(out.preferred_mode() == modes[0]);

    // The swapchain is created on the primary allocator and the headless backend.
    assert!(base.swapchain.valid());
    assert!(base.swapchain.pin().get_allocator() == f.allocator);

    // Nothing but the name is set.
    assert!(!base.needs_frame.get());
    assert!(!base.enabled.get());
    assert!(!base.non_desktop.get());
    assert!(base.description.get().is_empty());
    assert!(base.make.get().is_empty());
    assert!(base.model.get().is_empty());
    assert!(base.serial.get().is_empty());

    // The output reports the headless implementation as its backend.
    assert!(out.get_backend() == f.headless);

    assert!(!out.pending_page_flip());
    assert!(!out.pending_idle_frame());
    assert!(out.test());
}

fn output_capabilities_are_the_base_defaults() {
    let f = fixture();
    let out = f.create("");
    assert!(!out.set_cursor(Sp::null(), &Vector2D::new(0.0, 0.0)));
    assert!(!out.has_cursor_plane());
    assert_eq!(out.get_gamma_size(), 0);
    assert_eq!(out.get_de_gamma_size(), 0);
    assert_eq!(out.commit_capabilities(), 0);
    assert!(out.next_vblank().is_none());
}

fn render_formats_fall_back_to_the_builtin_table() {
    let f = fixture();
    let out = f.create("");

    let invalid_modifier = 0u64; // `DRM_FORMAT_INVALID` is used as the modifier of the 8-bit formats
    let eight = [
        DRM_FORMAT_XRGB8888,
        DRM_FORMAT_XBGR8888,
        DRM_FORMAT_RGBX8888,
        DRM_FORMAT_BGRX8888,
        DRM_FORMAT_ARGB8888,
        DRM_FORMAT_ABGR8888,
        DRM_FORMAT_RGBA8888,
        DRM_FORMAT_BGRA8888,
    ];
    let ten = [
        DRM_FORMAT_XRGB2101010,
        DRM_FORMAT_XBGR2101010,
        DRM_FORMAT_RGBX1010102,
        DRM_FORMAT_BGRX1010102,
        DRM_FORMAT_ARGB2101010,
        DRM_FORMAT_ABGR2101010,
        DRM_FORMAT_RGBA1010102,
        DRM_FORMAT_BGRA1010102,
    ];

    for formats in [f.headless.get_render_formats(), out.get_render_formats()] {
        assert_eq!(formats.len(), 16);
        for (i, fmt) in eight.iter().enumerate() {
            assert_eq!(formats[i].drm_format, *fmt, "entry {i}");
            assert_eq!(formats[i].modifiers, [invalid_modifier], "entry {i}");
        }
        for (i, fmt) in ten.iter().enumerate() {
            assert_eq!(formats[8 + i].drm_format, *fmt, "entry {}", 8 + i);
            assert_eq!(
                formats[8 + i].modifiers,
                [DRM_FORMAT_MOD_LINEAR],
                "entry {}",
                8 + i
            );
        }
    }
}

fn set_cursor_is_not_supported() {
    let f = fixture();
    let headless = hyperwm_utils::memory::dynamic_pointer_cast::<
        hyperwm_backend::backend::headless::HeadlessBackend,
        _,
    >(&f.headless);
    assert!(headless.valid());
    assert!(!headless.set_cursor(Sp::null(), &Vector2D::new(1.0, 2.0)));
}

fn commit_emits_commit_then_present_and_consumes_the_state() {
    let f = fixture();
    let out = f.create("");
    let base = out.output_base();

    let order: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let committed_during_commit = Rc::new(Cell::new(0u32));
    let presented = Rc::new(RefCell::new(Vec::new()));

    let (o, state, seen) = (
        order.clone(),
        base.state.clone(),
        committed_during_commit.clone(),
    );
    let _commit = base.events.commit.listen(move |_| {
        o.borrow_mut().push("commit");
        seen.set(state.state().committed);
    });
    let (o, p) = (order.clone(), presented.clone());
    let _present = base.events.present.listen(move |ev| {
        o.borrow_mut().push("present");
        p.borrow_mut().push(*ev);
    });

    base.state.set_enabled(true);
    assert_ne!(base.state.state().committed & OUTPUT_STATE_ENABLED, 0);
    base.needs_frame.set(true);

    assert!(out.commit());

    assert_eq!(*order.borrow(), ["commit", "present"]);
    // The commit signal sees the pending state; consuming happens afterwards.
    assert_ne!(committed_during_commit.get() & OUTPUT_STATE_ENABLED, 0);
    assert_eq!(base.state.state().committed & OUTPUT_STATE_ENABLED, 0);
    assert!(
        base.state.state().enabled,
        "consume keeps the values and clears the committed bits"
    );
    assert!(!base.needs_frame.get());

    let presented = presented.borrow();
    assert_eq!(presented.len(), 1);
    assert!(presented[0].presented);
    assert!(presented[0].when.is_none());
    assert_eq!(presented[0].seq, 0);
    assert_eq!(presented[0].refresh, 0);
    assert_eq!(presented[0].flags, 0);
    assert_eq!(presented[0].commit_id, 0);
}

fn test_does_not_touch_the_state() {
    let f = fixture();
    let out = f.create("");
    out.output_base().state.set_enabled(true);
    assert!(out.test());
    assert_ne!(
        out.output_base().state.state().committed & OUTPUT_STATE_ENABLED,
        0
    );
}

fn schedule_frame_waits_for_the_frame_interval() {
    let f = fixture();
    let t0 = steady_now();
    let out = f.create("");
    out.output_base().state.set_custom_mode(custom_mode(10000)); // 10 Hz: a 100 ms interval
    let (frames, times, _l) = count_frames(&out);

    out.schedule_frame(ScheduleFrameReason::Damage);
    assert!(out.output_base().needs_frame.get());
    assert!(out.pending_idle_frame());
    // A timer is armed in the near future, not the four minute default.
    let remaining = f.timer_remaining();
    assert!(
        remaining > Duration::ZERO && remaining <= Duration::from_millis(100),
        "{remaining:?}"
    );

    // A second request while one is pending changes nothing.
    out.schedule_frame(ScheduleFrameReason::CursorMove);
    assert!(out.pending_idle_frame());

    assert!(f.pump_until(Duration::from_secs(2), || frames.get() > 0));
    let t_frame = times.borrow()[0];
    // The frame comes no earlier than lastFrame + interval, and lastFrame is at least `t0`.
    assert!(
        t_frame >= t0 + Duration::from_millis(100),
        "frame came after {:?}",
        t_frame - t0
    );
    assert!(t_frame < t0 + Duration::from_millis(100) + Duration::from_millis(700));

    assert!(!out.pending_idle_frame());
    // `needs_frame` stays set until a commit.
    assert!(out.output_base().needs_frame.get());

    // The duplicate request did not produce a second frame.
    f.pump(Duration::from_millis(150));
    assert_eq!(frames.get(), 1);

    // After the timers ran, the timerfd rests on its four minute default.
    let remaining = f.timer_remaining();
    assert!(
        remaining > Duration::from_secs(230) && remaining <= Duration::from_secs(240),
        "{remaining:?}"
    );
}

fn frames_stay_on_the_interval_grid() {
    let f = fixture();
    let t0 = steady_now();
    let out = f.create("");
    out.output_base().state.set_custom_mode(custom_mode(10000));
    let (frames, times, _l) = count_frames(&out);

    out.schedule_frame(ScheduleFrameReason::Unknown);
    assert!(f.pump_until(Duration::from_secs(2), || frames.get() == 1));
    // The timer path stores the planned time as `last_frame`, so the next frame
    // is planned one interval after that grid point, not after the dispatch time.
    out.schedule_frame(ScheduleFrameReason::Unknown);
    assert!(out.pending_idle_frame());
    assert!(f.pump_until(Duration::from_secs(2), || frames.get() == 2));

    let times = times.borrow();
    assert!(times[0] >= t0 + Duration::from_millis(100));
    assert!(
        times[1] >= t0 + Duration::from_millis(200),
        "second frame after {:?}",
        times[1] - t0
    );
}

fn overdue_frame_goes_through_the_idle_queue() {
    let f = fixture();
    let out = f.create("");
    out.output_base().state.set_custom_mode(custom_mode(20000)); // 50 ms
    let (frames, _times, _l) = count_frames(&out);

    std::thread::sleep(Duration::from_millis(120)); // past lastFrame + interval
    out.schedule_frame(ScheduleFrameReason::Damage);
    assert!(out.pending_idle_frame());
    // No timer was used: the headless timerfd stays disarmed.
    assert_eq!(f.timer_remaining(), Duration::ZERO);
    assert_eq!(
        frames.get(),
        0,
        "the frame is delivered from the event loop, not inline"
    );

    assert!(f.pump_until(Duration::from_secs(1), || frames.get() == 1));
    assert!(!out.pending_idle_frame());
    assert_eq!(f.timer_remaining(), Duration::ZERO);

    // The idle dispatch refreshed lastFrame: the next request is not overdue.
    out.schedule_frame(ScheduleFrameReason::Damage);
    assert!(f.timer_remaining() > Duration::ZERO);
    assert!(f.pump_until(Duration::from_secs(1), || frames.get() == 2));
}

fn default_refresh_rate_is_60_hz_without_a_mode() {
    let f = fixture();
    let t0 = steady_now();
    let out = f.create("");
    let (frames, times, _l) = count_frames(&out);

    // No mode set: 60000 mHz, an interval of 16.666666 ms.
    out.schedule_frame(ScheduleFrameReason::Unknown);
    assert!(f.pump_until(Duration::from_secs(1), || frames.get() == 1));
    assert!(times.borrow()[0] >= t0 + Duration::from_nanos(16_666_666));
}

fn the_current_mode_sets_the_pace() {
    let f = fixture();
    let t0 = steady_now();
    let out = f.create("");
    let base = out.output_base();
    // `mode` is a weak pointer into the output's mode list: keep the 10 Hz mode there.
    let slow = custom_mode(10000);
    base.modes.push(slow.clone());
    base.state.set_mode(slow);
    assert!(base.state.state().mode.valid());
    assert!(!base.state.state().custom_mode.valid());

    let (frames, times, _l) = count_frames(&out);
    out.schedule_frame(ScheduleFrameReason::Unknown);
    assert!(f.pump_until(Duration::from_secs(2), || frames.get() == 1));
    assert!(times.borrow()[0] >= t0 + Duration::from_millis(100));
}

fn timers_fire_in_deadline_order() {
    let f = fixture();
    let a = f.create("slow");
    let b = f.create("fast");
    a.output_base().state.set_custom_mode(custom_mode(10000)); // 100 ms
    b.output_base().state.set_custom_mode(custom_mode(20000)); // 50 ms

    let order: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let o = order.clone();
    let _la = a
        .output_base()
        .events
        .frame
        .listen(move |_| o.borrow_mut().push("slow"));
    let o = order.clone();
    let _lb = b
        .output_base()
        .events
        .frame
        .listen(move |_| o.borrow_mut().push("fast"));

    a.schedule_frame(ScheduleFrameReason::Unknown);
    b.schedule_frame(ScheduleFrameReason::Unknown);
    // The timerfd is armed for the soonest of the two.
    let remaining = f.timer_remaining();
    assert!(
        remaining > Duration::ZERO && remaining <= Duration::from_millis(50),
        "{remaining:?}"
    );

    assert!(f.pump_until(Duration::from_secs(2), || order.borrow().len() == 2));
    assert_eq!(*order.borrow(), ["fast", "slow"]);
    // Between the two the timerfd was re-armed for the remaining timer; now it rests.
    f.pump(Duration::from_millis(20));
    let remaining = f.timer_remaining();
    assert!(remaining > Duration::from_secs(230), "{remaining:?}");
}

fn destroy_emits_and_removes_the_output() {
    let f = fixture();
    let out = f.create("gone");
    let base = out.output_base();

    let destroyed = Rc::new(Cell::new(0u32));
    let d = destroyed.clone();
    let _l = base.events.destroy.listen(move |_| d.set(d.get() + 1));

    let weak: Wp<dyn IOutput> = out.downgrade();
    assert!(out.destroy());
    assert_eq!(destroyed.get(), 1);
    // The backend let go of it; only the test's references keep it alive.
    f.outputs.borrow_mut().clear();
    assert!(weak.valid());
    drop(out);
    // `HeadlessOutput::destructor` and `the IOutput destructor` both emit `destroy` (the listener is
    // owned by the test and still registered while the output goes away).
    assert!(weak.expired());
    assert_eq!(destroyed.get(), 3);
}

fn destroy_only_removes_that_output() {
    let f = fixture();
    let a = f.create("a");
    let b = f.create("b");
    assert!(a.destroy());
    assert!(!f.headless.create_output("b"), "b is still registered");
    assert!(f.headless.create_output("a"), "a was released");
    drop(b);
}

fn a_pending_frame_of_a_destroyed_output_is_dropped() {
    let f = fixture();
    let out = f.create("short-lived");
    out.output_base().state.set_custom_mode(custom_mode(20000)); // 50 ms
    out.schedule_frame(ScheduleFrameReason::Unknown);
    let weak = out.downgrade();
    let frames = Rc::new(Cell::new(0u32));
    let fr = frames.clone();
    let _l = out
        .output_base()
        .events
        .frame
        .listen(move |_| fr.set(fr.get() + 1));

    assert!(out.destroy());
    f.outputs.borrow_mut().clear();
    drop(out);
    assert!(weak.expired());

    // The armed timer still fires; its callback finds the output gone and returns.
    f.pump(Duration::from_millis(150));
    f.pump(Duration::from_millis(10));
    assert_eq!(frames.get(), 0);
    assert!(f.timer_remaining() > Duration::from_secs(230));
}

fn a_pending_idle_frame_of_a_dropped_output_is_dropped() {
    let f = fixture();
    let out = f.create("idle");
    std::thread::sleep(Duration::from_millis(40)); // overdue at 60 Hz
    out.schedule_frame(ScheduleFrameReason::Unknown);
    assert!(out.pending_idle_frame());
    let weak = out.downgrade();

    assert!(out.destroy());
    f.outputs.borrow_mut().clear();
    drop(out);
    assert!(weak.expired());
    f.pump(Duration::from_millis(50)); // the idle callback must not touch the dead output
}

fn dropping_the_backend_releases_its_outputs() {
    let f = fixture();
    let out = f.create("x");
    let weak = out.downgrade();
    let backend_weak = f.backend.downgrade();
    drop(out);
    f.outputs.borrow_mut().clear();
    // The headless backend still owns it.
    assert!(weak.valid());
    let Fixture {
        backend,
        headless,
        outputs,
        allocator,
        _new_output,
        logs,
    } = f;
    drop((headless, outputs, allocator, _new_output, logs));
    drop(backend);
    assert!(backend_weak.expired());
    assert!(weak.expired());
}

fn state_can_be_changed_between_frames() {
    // The snapshot taken by commit covers the pending state at that moment.
    let f = fixture();
    let out = f.create("");
    let base = out.output_base();
    base.state.set_adaptive_sync(true);
    let snapshots = Rc::new(Cell::new(0u32));
    let (s, state) = (snapshots.clone(), base.state.clone());
    let _l = base
        .events
        .commit
        .listen(move |_| s.set(state.state().committed));
    assert!(out.commit());
    assert_ne!(snapshots.get(), 0);
    assert_eq!(base.state.state().committed, 0);
    assert!(out.commit(), "a commit without pending state succeeds too");
}

fn a_render_loop_runs_on_the_backend() {
    // What a compositor does on a headless output: wait for `frame`, take the
    // next swapchain buffer, commit it, and ask for the next frame when it was presented.
    let f = fixture();
    let out = f.create("loop");
    let base = out.output_base();
    base.state.set_custom_mode(custom_mode(50000)); // 20 ms frames

    assert!(base.swapchain.pin().reconfigure(&SwapchainOptions {
        length: 2,
        size: Vector2D::new(1920.0, 1080.0),
        format: DRM_FORMAT_XRGB8888,
        scanout: true,
        cursor: false,
        multigpu: false,
        scanout_output: Wp::default(),
    }));
    // The swapchain asked the primary allocator for two buffers of the requested kind.
    let fake = hyperwm_utils::memory::dynamic_pointer_cast::<FakeAllocator, _>(&f.allocator);
    assert_eq!(fake.requests.borrow().len(), 2);
    assert_eq!(fake.requests.borrow()[0].format, DRM_FORMAT_XRGB8888);
    assert_eq!(
        fake.requests.borrow()[0].size,
        Vector2D::new(1920.0, 1080.0)
    );
    assert!(fake.requests.borrow()[0].scanout);

    let presented = Rc::new(Cell::new(0u32));
    let seen: Rc<RefCell<Vec<Sp<dyn IBuffer>>>> = Rc::default();

    let weak = out.downgrade();
    let seen_frame = seen.clone();
    let _frame = base.events.frame.listen(move |_| {
        let out = weak.lock();
        let base = out.output_base();
        let buffer = base.swapchain.pin().next(None);
        assert!(buffer.valid());
        assert!(base.swapchain.pin().contains(buffer.clone()));
        base.state.set_buffer(buffer.clone());
        seen_frame.borrow_mut().push(buffer);
        assert!(out.commit());
    });
    let (weak, count_present) = (out.downgrade(), presented.clone());
    let _present = base.events.present.listen(move |ev| {
        assert!(ev.presented);
        count_present.set(count_present.get() + 1);
        if count_present.get() < 4 {
            weak.lock().schedule_frame(ScheduleFrameReason::Animation);
        }
    });

    out.schedule_frame(ScheduleFrameReason::NewMonitor);
    assert!(f.pump_until(Duration::from_secs(3), || presented.get() == 4));

    let seen = seen.borrow();
    assert_eq!(seen.len(), 4);
    // Two buffers, rotated.
    assert!(seen[0] != seen[1]);
    assert!(seen[0] == seen[2]);
    assert!(seen[1] == seen[3]);
    // The committed buffer is consumed after each commit; the values stay.
    assert_eq!(base.state.state().committed, 0);
    assert!(base.state.state().buffer == seen[3]);
}

// ---------------------------------------------------------------------------
// Headless next to the real DRM backend (mock DRM device)
// ---------------------------------------------------------------------------

/// A GPU with one 640x480 output, small enough for lavapipe.
fn drm_gpu() -> MockDrmConfig {
    MockDrmConfig {
        primary_minor: 0,
        render_minor: Some(128),
        crtcs: 1,
        planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
        connectors: vec![MockConnectorConfig::connected(
            DRM_MODE_CONNECTOR_EDP,
            vec![cvt_rb_mode(640, 480, 60)],
            (300, 200),
        )],
        ..MockDrmConfig::default()
    }
}

/// A started backend with the headless and the DRM implementation, in the
/// order given. The fields drop in this order: the outputs go before the
/// backend, as a compositor releases them.
struct WithDrm {
    outputs: Outputs,
    _new_output: ListenerHandle,
    headless: Sp<dyn IBackendImplementation>,
    drm: Sp<DrmBackend>,
    backend: Sp<Backend>,
}

fn start_with_drm(env: &TestEnv, headless_first: bool) -> WithDrm {
    let headless = BackendImplementationOptions {
        backend_type: BackendType::Headless,
        backend_request_mode: BackendRequestMode::Mandatory,
    };
    let drm = BackendImplementationOptions {
        backend_type: BackendType::Drm,
        backend_request_mode: BackendRequestMode::Mandatory,
    };
    let requested = if headless_first {
        [headless, drm]
    } else {
        [drm, headless]
    };
    let backend = Backend::create(&requested, &env.backend_options(true));
    assert!(backend.valid(), "{:?}", env.logs.borrow());

    let outputs: Outputs = Rc::default();
    let sink = outputs.clone();
    let new_output = backend
        .events
        .new_output
        .listen(move |output| sink.borrow_mut().push(output.clone()));
    assert!(backend.start(), "{:?}", env.logs.borrow());

    let implementations = backend.get_implementations();
    assert_eq!(implementations.len(), 2);
    assert_eq!(
        implementations[usize::from(!headless_first)].type_(),
        BackendType::Headless,
        "`Backend::create` keeps the requested order"
    );
    let headless = implementations
        .iter()
        .find(|i| i.type_() == BackendType::Headless)
        .cloned()
        .expect("a headless implementation");
    let drm = implementations
        .iter()
        .find(|i| i.type_() == BackendType::Drm)
        .map(dynamic_pointer_cast::<DrmBackend, _>)
        .expect("a DRM implementation");
    WithDrm {
        outputs,
        _new_output: new_output,
        headless,
        drm,
        backend,
    }
}

/// Runs `body` with the Vulkan drivers forbidden (a system without Vulkan:
/// the DRM backend gathers no renderer formats) and restores the policy.
fn without_vulkan(body: impl FnOnce()) {
    struct Restore(DriverPolicy);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_driver_policy(self.0);
        }
    }
    let _restore = Restore(driver_policy());
    set_driver_policy(DriverPolicy::Forbidden);
    body();
}

/// `HeadlessBackend::get_render_formats` returns the renderable formats of the
/// first DRM implementation that has some, whatever the order of the
/// implementations (the loop over the backend's implementations
/// skips those that are not DRM or have no renderable formats).
fn headless_reuses_the_drm_renderable_formats() {
    if !lavapipe_or_skip() {
        return;
    }
    for headless_first in [true, false] {
        let env = TestEnv::new("headless-drm-formats", vec![drm_gpu()]);
        let started = start_with_drm(&env, headless_first);

        // The DRM backend's renderer gathered the formats (`DrmBackend::on_ready`): on lavapipe every
        // renderable format has the linear modifier and the implicit one (`DRM_FORMAT_MOD_INVALID`).
        let renderable = started.drm.get_renderable_formats();
        assert!(
            !renderable.is_empty(),
            "the DRM renderer gathered formats: {:?}",
            env.logs.borrow()
        );
        let xrgb = renderable
            .iter()
            .find(|f| f.drm_format == DRM_FORMAT_XRGB8888)
            .expect("XRGB8888 is renderable");
        assert!(
            xrgb.modifiers.contains(&DRM_FORMAT_MOD_LINEAR)
                && xrgb.modifiers.contains(&DRM_FORMAT_MOD_INVALID)
        );
        assert_eq!(
            started.headless.get_renderable_formats(),
            Vec::new(),
            "the headless backend renders nothing of its own"
        );

        // The headless implementation reports exactly those formats, not its built-in table: that table's
        // 8-bit formats never list the implicit modifier.
        let formats = started.headless.get_render_formats();
        assert_eq!(formats, renderable);
        assert_eq!(formats, started.drm.get_renderable_formats());
        assert_ne!(formats.len(), 16);
        assert!(
            formats
                .iter()
                .any(|f| f.modifiers.contains(&DRM_FORMAT_MOD_INVALID))
        );

        // An output of the headless backend asks its backend (`HeadlessOutput::get_render_formats`), so
        // it sees the DRM formats too, and so does the backend's primary-format query.
        assert!(started.headless.create_output(""));
        let created: Vec<Sp<dyn IOutput>> = started
            .outputs
            .borrow()
            .iter()
            .filter(|o| o.output_base().name.get().starts_with("HEADLESS-"))
            .cloned()
            .collect();
        assert_eq!(
            created.len(),
            1,
            "one headless output next to the connector outputs"
        );
        assert_eq!(created[0].get_render_formats(), renderable);
        assert_eq!(
            started.backend.get_primary_render_formats(),
            started.drm.get_render_formats()
        );
    }
}

/// With no renderable DRM formats (no Vulkan driver, so no renderer) the
/// headless backend continues past the DRM implementation to its built-in
/// table of formats that EGL probably supports.
fn headless_falls_back_without_drm_renderable_formats() {
    without_vulkan(|| {
        let env = TestEnv::new("headless-drm-no-formats", vec![drm_gpu()]);
        let started = start_with_drm(&env, true);
        assert!(
            started.drm.get_renderable_formats().is_empty(),
            "no renderer without a Vulkan driver"
        );

        let formats = started.headless.get_render_formats();
        assert_eq!(formats.len(), 16);
        assert_eq!(formats[0].drm_format, DRM_FORMAT_XRGB8888);
        assert_eq!(formats[0].modifiers, [0u64]);
        assert_eq!(formats[8].drm_format, DRM_FORMAT_XRGB2101010);
        assert_eq!(formats[8].modifiers, [DRM_FORMAT_MOD_LINEAR]);
        // `Backend::get_primary_render_formats` is the DRM backend's own list (the plane formats), not this one.
        assert_ne!(started.backend.get_primary_render_formats(), formats);
    });
}

fn main() {
    // SAFETY: first statement of main, before any other thread exists.
    let _lavapipe = unsafe { hyperwm_vulkan::testing::use_lavapipe() };

    run_cases(&[
        ("backend_identity", &backend_identity),
        (
            "allocators_are_the_primary_allocator",
            &allocators_are_the_primary_allocator,
        ),
        ("poll_fds_is_one_timerfd", &poll_fds_is_one_timerfd),
        ("output_names_count_up", &output_names_count_up),
        (
            "explicit_names_are_used_verbatim",
            &explicit_names_are_used_verbatim,
        ),
        (
            "duplicate_explicit_name_is_refused",
            &duplicate_explicit_name_is_refused,
        ),
        (
            "auto_name_skips_explicitly_claimed_names",
            &auto_name_skips_explicitly_claimed_names,
        ),
        (
            "auto_name_slot_is_not_reused_after_destroy",
            &auto_name_slot_is_not_reused_after_destroy,
        ),
        (
            "explicit_name_is_free_again_after_destroy",
            &explicit_name_is_free_again_after_destroy,
        ),
        ("new_output_defaults", &new_output_defaults),
        (
            "output_capabilities_are_the_base_defaults",
            &output_capabilities_are_the_base_defaults,
        ),
        (
            "render_formats_fall_back_to_the_builtin_table",
            &render_formats_fall_back_to_the_builtin_table,
        ),
        ("set_cursor_is_not_supported", &set_cursor_is_not_supported),
        (
            "commit_emits_commit_then_present_and_consumes_the_state",
            &commit_emits_commit_then_present_and_consumes_the_state,
        ),
        (
            "test_does_not_touch_the_state",
            &test_does_not_touch_the_state,
        ),
        (
            "schedule_frame_waits_for_the_frame_interval",
            &schedule_frame_waits_for_the_frame_interval,
        ),
        (
            "frames_stay_on_the_interval_grid",
            &frames_stay_on_the_interval_grid,
        ),
        (
            "overdue_frame_goes_through_the_idle_queue",
            &overdue_frame_goes_through_the_idle_queue,
        ),
        (
            "default_refresh_rate_is_60_hz_without_a_mode",
            &default_refresh_rate_is_60_hz_without_a_mode,
        ),
        (
            "the_current_mode_sets_the_pace",
            &the_current_mode_sets_the_pace,
        ),
        (
            "timers_fire_in_deadline_order",
            &timers_fire_in_deadline_order,
        ),
        (
            "destroy_emits_and_removes_the_output",
            &destroy_emits_and_removes_the_output,
        ),
        (
            "destroy_only_removes_that_output",
            &destroy_only_removes_that_output,
        ),
        (
            "a_pending_frame_of_a_destroyed_output_is_dropped",
            &a_pending_frame_of_a_destroyed_output_is_dropped,
        ),
        (
            "a_pending_idle_frame_of_a_dropped_output_is_dropped",
            &a_pending_idle_frame_of_a_dropped_output_is_dropped,
        ),
        (
            "dropping_the_backend_releases_its_outputs",
            &dropping_the_backend_releases_its_outputs,
        ),
        (
            "state_can_be_changed_between_frames",
            &state_can_be_changed_between_frames,
        ),
        (
            "a_render_loop_runs_on_the_backend",
            &a_render_loop_runs_on_the_backend,
        ),
        (
            "headless_reuses_the_drm_renderable_formats",
            &headless_reuses_the_drm_renderable_formats,
        ),
        (
            "headless_falls_back_without_drm_renderable_formats",
            &headless_falls_back_without_drm_renderable_formats,
        ),
    ]);
}
