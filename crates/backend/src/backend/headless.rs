// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `HeadlessOutput` and `HeadlessBackend`; the output's data members are the
// embedded `OutputBase` (docs/CONVENTIONS.md, section 6).
// Timer callbacks are `Rc<dyn Fn()>`; the frame callback is an `IdleFn` shared
// with the backend's idle queue (compared by identity there).
// The timerfd is created and armed through `rustix::time` (`timerfd_create`,
// `timerfd_settime` with `ABSTIME`) instead of the libc calls.
// Errno texts are the `Display` of the `rustix` errno.
// The Wayland branch of `get_render_formats` is kept: a nested compositor
// (backend/wayland.rs) allocates on its parent's Wayland device.
// `set_cursor` is not part of `IBackendImplementation`; it is an inherent method
// here.

//! The headless backend: outputs without a display, frames paced by timers.

use std::os::fd::{BorrowedFd, RawFd};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB2101010,
    DRM_FORMAT_BGRA8888, DRM_FORMAT_BGRA1010102, DRM_FORMAT_BGRX8888, DRM_FORMAT_BGRX1010102,
    DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_RGBA8888, DRM_FORMAT_RGBA1010102,
    DRM_FORMAT_RGBX8888, DRM_FORMAT_RGBX1010102, DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010,
    DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::os::FileDescriptor;
use hyperwm_utils::upcast;
use rustix::io::Errno;
use rustix::time::{
    Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec, timerfd_create,
    timerfd_settime,
};

use crate::allocator::allocator::IAllocator;
use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{
    Backend, BackendLogLevel, BackendType, IBackendImplementation, IdleFn, PollFd, make_idle_fn,
};
use crate::backend::misc::DrmFormat;
use crate::backend_trace;
use crate::buffer::buffer::IBuffer;
use crate::output::output::{
    IOutput, OutputBase, OutputMode, PresentEvent, ScheduleFrameReason, output_base_destructor,
};
use crate::utils::shared::{SteadyTimePoint, borrow_fd, steady_now};

const TIMESPEC_NSEC_PER_SEC: i64 = 1_000_000_000;

/// The headless output.
pub struct HeadlessOutput {
    pub self_: Mut<Wp<HeadlessOutput>>,
    pub(crate) base: OutputBase,

    backend: Wp<HeadlessBackend>,

    framecb: Mut<Sp<IdleFn>>,
    frame_scheduled: Mut<bool>,
    last_frame: Mut<SteadyTimePoint>,
}

impl HeadlessOutput {
    /// Creates the headless output.
    fn new(name: &str, backend: Wp<HeadlessBackend>) -> HeadlessOutput {
        let s = HeadlessOutput {
            self_: Mut::new(Wp::default()),
            base: OutputBase::default(),
            backend,
            framecb: Mut::new(Sp::default()),
            frame_scheduled: Mut::new(false),
            last_frame: Mut::new(Duration::ZERO),
        };

        s.base.name.set(name.to_string());

        s.last_frame.set(steady_now());

        s
    }
}

impl Object for HeadlessOutput {
    /// Releases the resources of the headless output.
    fn destructor(&self) {
        self.base.events.destroy.emit(());
        // the IOutput destructor
        output_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(HeadlessOutput: dyn IOutput);

impl IOutput for HeadlessOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }

    fn commit(&self) -> bool {
        let snapshot = self.base.state.snapshot();
        self.base.events.commit.emit(());
        self.base.state.consume(&snapshot);
        self.base.needs_frame.set(false);
        self.base.events.present.emit(PresentEvent {
            presented: true,
            ..PresentEvent::default()
        });
        true
    }

    fn test(&self) -> bool {
        true
    }

    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        upcast!(self.backend.lock(), dyn IBackendImplementation)
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        self.backend.pin().get_render_formats()
    }

    fn schedule_frame(&self, reason: ScheduleFrameReason) {
        backend_trace!(self.backend.pin().backend.pin().log(
            BackendLogLevel::Trace,
            &format!(
                "HeadlessOutput::schedule_frame: reason {}, needsFrame {}, frameScheduled {}",
                reason as u32,
                self.base.needs_frame.get(),
                self.frame_scheduled.get()
            ),
        ););

        self.base.needs_frame.set(true);

        if !self.framecb.valid() {
            let this = self.self_.get();
            self.framecb.set(make_idle_fn(move || {
                let Some(this) = this.try_pin() else {
                    return;
                };

                this.frame_scheduled.set(false);
                // not sure about removing this since framecb might be called outside of scheduleFrames no?!
                this.last_frame.set(steady_now());
                this.base.events.frame.emit(());
            }));
        }

        if self.frame_scheduled.get() {
            return;
        }

        self.frame_scheduled.set(true);

        // schedule next frame when it should occur with a timer
        let mut refresh_ratem_hz: i64 = 60000;
        let current_state = self.base.state.state();

        if current_state.mode.valid() {
            refresh_ratem_hz = current_state.mode.pin().refresh_rate as i64;
        } else if current_state.custom_mode.valid() {
            refresh_ratem_hz = current_state.custom_mode.refresh_rate as i64;
        }

        let frame_interval =
            Duration::from_nanos((1000 * TIMESPEC_NSEC_PER_SEC / refresh_ratem_hz) as u64);
        let next_frame_time = self.last_frame.get() + frame_interval;

        if steady_now() >= next_frame_time {
            self.backend
                .pin()
                .backend
                .pin()
                .add_idle_event(self.framecb.get());
            return;
        }

        let this = self.self_.get();
        self.backend.pin().add_timer(
            next_frame_time,
            Rc::new(move || {
                let Some(this) = this.try_pin() else {
                    return;
                };

                let framecb = this.framecb.get();
                if framecb.valid() {
                    if let Some(f) = framecb.get() {
                        f();
                    }
                }

                this.last_frame.set(next_frame_time);
            }),
        );
    }

    fn destroy(&self) -> bool {
        self.base.events.destroy.emit(());
        let this = self.self_.lock();
        self.backend.pin().outputs.erase_if(|o| *o == this);
        true
    }

    fn pending_page_flip(&self) -> bool {
        false
    }

    fn pending_idle_frame(&self) -> bool {
        self.frame_scheduled.get()
    }
}

/// The timer of the headless backend.
#[derive(Clone)]
struct Timer {
    when: SteadyTimePoint,
    what: Option<Rc<dyn Fn()>>,
}

impl Timer {
    /// Whether the timer has expired.
    fn expired(&self) -> bool {
        steady_now() > self.when
    }
}

/// The timers of the headless backend.
struct Timers {
    timerfd: FileDescriptor,
    timers: Mut<Vec<Timer>>,
}

/// The headless backend.
pub struct HeadlessBackend {
    pub self_: Mut<Wp<HeadlessBackend>>,

    pub(crate) backend: Wp<Backend>,
    pub(crate) outputs: Mut<Vec<Sp<HeadlessOutput>>>,

    output_id_counter: Mut<usize>,

    timers: Timers,
}

impl Object for HeadlessBackend {}

impl HeadlessBackend {
    /// Creates the headless backend.
    pub fn new(backend: Sp<Backend>) -> HeadlessBackend {
        HeadlessBackend {
            self_: Mut::new(Wp::default()),
            backend: backend.downgrade(),
            outputs: Mut::new(Vec::new()),
            output_id_counter: Mut::new(0),
            timers: Timers {
                // a failed `timerfd_create` leaves an invalid descriptor (-1).
                timerfd: timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC)
                    .map(FileDescriptor::from)
                    .unwrap_or_default(),
                timers: Mut::new(Vec::new()),
            },
        }
    }

    /// `set_cursor`: not supported.
    pub fn set_cursor(&self, _buffer: Sp<dyn IBuffer>, _hotspot: &Vector2D) -> bool {
        false
    }

    /// The timerfd as a borrowed descriptor; `EBADF` when `timerfd_create` failed (as the calls on `-1`).
    fn timerfd(&self) -> Result<BorrowedFd<'_>, Errno> {
        borrow_fd(self.timers.timerfd.get()).ok_or(Errno::BADF)
    }

    fn dispatch_timers(&self) {
        if self.timers.timerfd.is_valid() && self.timers.timerfd.is_readable() {
            let mut expirations = [0u8; 8];
            if let Err(err) = self
                .timerfd()
                .and_then(|fd| rustix::io::read(fd, &mut expirations))
            {
                self.backend.pin().log(
                    BackendLogLevel::Error,
                    &format!("headless: failed to read timerfd: {}", err),
                );
                return;
            }
        }

        // The timers that did not expire stay, in order; the expired ones fire, in order.
        let mut pending = Vec::new();
        let mut to_fire = Vec::new();
        for t in self.timers.timers.take() {
            if t.expired() {
                to_fire.push(t);
            } else {
                pending.push(t);
            }
        }
        self.timers.timers.set(pending);

        for timer in to_fire {
            if let Some(what) = &timer.what {
                what();
            }
        }

        self.update_timer_fd();
    }

    fn update_timer_fd(&self) {
        let mut soonest_timer = steady_now() + Duration::from_secs(4 * 60);

        for t in self.timers.timers.snapshot() {
            if t.when < soonest_timer {
                soonest_timer = t.when;
            }
        }

        let ts = Itimerspec {
            it_interval: Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: Timespec {
                tv_sec: soonest_timer.as_secs() as i64,
                tv_nsec: soonest_timer.subsec_nanos() as _,
            },
        };

        if let Err(err) = self
            .timerfd()
            .and_then(|fd| timerfd_settime(fd, TimerfdTimerFlags::ABSTIME, &ts))
        {
            self.backend.pin().log(
                BackendLogLevel::Error,
                &format!("headless: failed to arm timerfd: {}", err),
            );
        }
    }

    fn add_timer(&self, when: SteadyTimePoint, what: Rc<dyn Fn()>) {
        self.timers.timers.push(Timer {
            when,
            what: Some(what),
        });
        self.update_timer_fd();
    }
}

hyperwm_utils::impl_castable!(HeadlessBackend: dyn IBackendImplementation);

impl IBackendImplementation for HeadlessBackend {
    fn type_(&self) -> BackendType {
        BackendType::Headless
    }

    fn start(&self) -> bool {
        true
    }

    fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        let this = self.self_.get();
        vec![make_shared(PollFd {
            fd: self.timers.timerfd.get(),
            on_signal: Some(Rc::new(move || this.pin().dispatch_timers())),
        })]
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
        for imp in self.backend.pin().get_implementations() {
            if imp.type_() != BackendType::Drm || imp.get_renderable_formats().is_empty() {
                continue;
            }
            return imp.get_renderable_formats();
        }

        // A nested compositor allocates on its parent Wayland device. Reuse
        // the advertised modifiers instead of assuming implicit/linear support.
        for imp in self.backend.pin().get_implementations() {
            if imp.type_() != BackendType::Wayland {
                continue;
            }
            let formats = imp.get_render_formats();
            if !formats.is_empty() {
                return formats;
            }
        }

        // formats probably supported by EGL
        // `DRM_FORMAT_INVALID` (0) is the modifier of the 8-bit formats; the value is kept.
        let invalid = DRM_FORMAT_INVALID as u64;
        vec![
            DrmFormat {
                drm_format: DRM_FORMAT_XRGB8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_XBGR8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_RGBX8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_BGRX8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_ARGB8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_ABGR8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_RGBA8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_BGRA8888,
                modifiers: vec![invalid],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_XRGB2101010,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_XBGR2101010,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_RGBX1010102,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_BGRX1010102,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_ARGB2101010,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_ABGR2101010,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_RGBA1010102,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_BGRA1010102,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
        ]
    }

    fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        Vec::new() // No cursor support
    }

    fn create_output(&self, name: &str) -> bool {
        let mut output_name = name.to_string();
        if output_name.is_empty() {
            // skip past any auto-name slots already claimed by an explicit createOutput,
            // so we never hand out a duplicate HEADLESS-N (see #185).
            loop {
                let id = self.output_id_counter.get() + 1;
                self.output_id_counter.set(id);
                output_name = format!("HEADLESS-{}", id);
                if !self.outputs.any(|o| *o.base.name.borrow() == output_name) {
                    break;
                }
            }
        } else if self.outputs.any(|o| *o.base.name.borrow() == output_name) {
            self.backend.pin().log(
                BackendLogLevel::Error,
                &format!(
                    "headless: refusing to create output {}, name already in use",
                    output_name
                ),
            );
            return false;
        }

        let output = make_shared(HeadlessOutput::new(&output_name, self.self_.get()));
        self.outputs.push(output.clone());
        output.base.modes.push(make_shared(OutputMode {
            pixel_size: Vector2D::new(1920.0, 1080.0),
            refresh_rate: 60000,
            preferred: true,
            mode_info: None,
        }));
        output.base.swapchain.set(Swapchain::create(
            self.backend.pin().primary_allocator.get(),
            upcast!(self.self_.lock(), dyn IBackendImplementation),
        ));
        output.self_.set(output.downgrade());
        self.backend
            .pin()
            .events
            .new_output
            .emit(upcast!(output, dyn IOutput));

        true
    }

    fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
        self.backend.pin().primary_allocator.get()
    }

    fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
        vec![self.backend.pin().primary_allocator.get()]
    }

    fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        Wp::default()
    }

    fn drm_render_node_fd(&self) -> RawFd {
        -1
    }
}

/// Tests that need a fake implementation inside the backend's list; the
/// integration tests in `tests/headless.rs` cover everything reachable through
/// the public API.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::backend::backend::{
        BackendImplementationOptions, BackendOptions, BackendRequestMode,
    };

    /// An implementation of any type with chosen formats, standing in for the
    /// DRM and Wayland backends.
    pub(crate) struct FakeImplementation {
        pub(crate) type_: BackendType,
        pub(crate) render: Vec<DrmFormat>,
        pub(crate) renderable: Vec<DrmFormat>,
    }

    impl Object for FakeImplementation {}
    hyperwm_utils::impl_castable!(FakeImplementation: dyn IBackendImplementation);

    impl IBackendImplementation for FakeImplementation {
        fn type_(&self) -> BackendType {
            self.type_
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
            self.render.clone()
        }
        fn get_cursor_formats(&self) -> Vec<DrmFormat> {
            Vec::new()
        }
        fn create_output(&self, _name: &str) -> bool {
            false
        }
        fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
            Sp::null()
        }
        fn get_renderable_formats(&self) -> Vec<DrmFormat> {
            self.renderable.clone()
        }
        fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
            Vec::new()
        }
        fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
            Wp::default()
        }
        fn drm_render_node_fd(&self) -> RawFd {
            -1
        }
    }

    /// A backend of `type_` with the fake implementations appended after it.
    pub(crate) fn backend_with(
        type_: BackendType,
        fakes: Vec<FakeImplementation>,
    ) -> (Sp<Backend>, Sp<dyn IBackendImplementation>) {
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: type_,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            &BackendOptions::default(),
        );
        let own = backend.get_implementations()[0].clone();
        for fake in fakes {
            backend
                .implementations
                .push(upcast!(make_shared(fake), dyn IBackendImplementation));
        }
        (backend, own)
    }

    pub(crate) fn fmt(drm_format: u32, modifiers: &[u64]) -> DrmFormat {
        DrmFormat {
            drm_format,
            modifiers: modifiers.to_vec(),
        }
    }

    fn fake(
        type_: BackendType,
        render: Vec<DrmFormat>,
        renderable: Vec<DrmFormat>,
    ) -> FakeImplementation {
        FakeImplementation {
            type_,
            render,
            renderable,
        }
    }

    fn builtin_table_len(formats: &[DrmFormat]) -> bool {
        formats.len() == 16 && formats[0].drm_format == DRM_FORMAT_XRGB8888
    }

    #[test]
    fn drm_renderable_formats_are_reused() {
        let wanted = vec![fmt(
            DRM_FORMAT_XRGB8888,
            &[DRM_FORMAT_MOD_LINEAR, 0x0100_0000_0000_0002],
        )];
        let (_backend, headless) = backend_with(
            BackendType::Headless,
            vec![fake(
                BackendType::Drm,
                vec![fmt(DRM_FORMAT_ARGB8888, &[1])],
                wanted.clone(),
            )],
        );
        assert_eq!(headless.get_render_formats(), wanted);
    }

    #[test]
    fn drm_without_renderable_formats_is_skipped() {
        let (_backend, headless) = backend_with(
            BackendType::Headless,
            vec![fake(
                BackendType::Drm,
                vec![fmt(DRM_FORMAT_ARGB8888, &[1])],
                Vec::new(),
            )],
        );
        // `get_render_formats` of the DRM backend is not consulted, only `get_renderable_formats`.
        assert!(builtin_table_len(&headless.get_render_formats()));
    }

    #[test]
    fn first_drm_with_renderable_formats_wins() {
        let first = vec![fmt(DRM_FORMAT_ABGR8888, &[5])];
        let second = vec![fmt(DRM_FORMAT_BGRA8888, &[6])];
        let (_backend, headless) = backend_with(
            BackendType::Headless,
            vec![
                fake(BackendType::Drm, Vec::new(), Vec::new()),
                fake(BackendType::Drm, Vec::new(), first.clone()),
                fake(BackendType::Drm, Vec::new(), second),
            ],
        );
        assert_eq!(headless.get_render_formats(), first);
    }

    #[test]
    fn wayland_render_formats_are_used_without_drm() {
        let nested = vec![fmt(DRM_FORMAT_XBGR8888, &[DRM_FORMAT_MOD_LINEAR])];
        let (_backend, headless) = backend_with(
            BackendType::Headless,
            vec![fake(BackendType::Wayland, nested.clone(), Vec::new())],
        );
        assert_eq!(headless.get_render_formats(), nested);
    }

    #[test]
    fn wayland_without_formats_falls_back_to_the_table() {
        let (_backend, headless) = backend_with(
            BackendType::Headless,
            vec![fake(BackendType::Wayland, Vec::new(), Vec::new())],
        );
        assert!(builtin_table_len(&headless.get_render_formats()));
    }

    #[test]
    fn drm_wins_over_wayland_in_any_order() {
        let drm = vec![fmt(DRM_FORMAT_ABGR8888, &[9])];
        let nested = vec![fmt(DRM_FORMAT_XBGR8888, &[3])];
        let (_backend, headless) = backend_with(
            BackendType::Headless,
            vec![
                fake(BackendType::Wayland, nested, Vec::new()),
                fake(BackendType::Drm, Vec::new(), drm.clone()),
            ],
        );
        assert_eq!(headless.get_render_formats(), drm);
    }

    #[test]
    fn other_backends_are_not_consulted() {
        // A null (or headless) neighbour's formats are never borrowed.
        let (_backend, headless) = backend_with(
            BackendType::Headless,
            vec![fake(
                BackendType::Null,
                vec![fmt(DRM_FORMAT_ARGB8888, &[4])],
                vec![fmt(DRM_FORMAT_ARGB8888, &[4])],
            )],
        );
        assert!(builtin_table_len(&headless.get_render_formats()));
    }

    #[test]
    fn output_formats_follow_the_backend() {
        let (backend, headless) = backend_with(BackendType::Headless, Vec::new());
        assert!(headless.create_output(""));
        let wanted = vec![fmt(DRM_FORMAT_XRGB8888, &[7])];
        backend.implementations.push(upcast!(
            make_shared(fake(BackendType::Drm, Vec::new(), wanted.clone())),
            dyn IBackendImplementation
        ));
        // The output asks its backend every time.
        let headless = hyperwm_utils::memory::dynamic_pointer_cast::<HeadlessBackend, _>(&headless);
        let output = headless.outputs.at(0);
        assert_eq!(output.get_render_formats(), wanted);
    }
}
