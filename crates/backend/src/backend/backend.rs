// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `IBackendImplementation` is a trait; the backend is `Backend`, held in `Sp` and
// built by `Backend::create`.
// Idle events are `Sp<IdleFn>` (compared by identity in `remove_idle_event`).
// `BackendOptions::session_environment` (HyperWM) injects udev roots, the seat
// and node opening for tests; `None` is the real system.
// `BackendOptions::wayland_connect` (HyperWM) opens the nested Wayland backend's
// host connection (tests point it at an in-process host); `None` connects the
// way libwayland does.
// `reopen_drm_node` opens nodes through `SessionEnvironment::open_node`; error
// texts come from `std::io::Error`.
// `start` creates the GBM allocator and falls back to the Vulkan-native
// allocator when libgbm is missing (`create_native_allocator`, docs/MAP.md,
// section 3); `HYPERWM_ALLOCATOR=vulkan` tries the Vulkan-native allocator
// first, and `BackendOptions::primary_allocator_factory` (tests) replaces both.

//! Backend orchestration: creates the requested backend implementations,
//! starts them, collects their poll fds and dispatches idle events.

use std::os::fd::{IntoRawFd, RawFd};
use std::path::Path;
use std::rc::Rc;

use hyperwm_drm::{
    DRM_NODE_PRIMARY, drm_auth_magic, drm_get_device_name_from_fd2, drm_get_magic,
    drm_get_node_type_from_fd, drm_get_render_device_name_from_fd, drm_is_master,
    drm_mode_create_lease,
};

use hyperwm_utils::cli::LoggerConnection;
use hyperwm_utils::memory::{Castable, Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::os::FileDescriptor;
use hyperwm_utils::signal::SignalT;
use hyperwm_utils::upcast;

use crate::allocator::allocator::IAllocator;
use crate::allocator::gbm::GbmAllocator;
use crate::allocator::vulkan::VulkanAllocator;
use crate::backend::drm::DrmBackend;
use crate::backend::headless::HeadlessBackend;
use crate::backend::logger::Logger;
use crate::backend::misc::DrmFormat;
use crate::backend::null::NullBackend;
use crate::backend::session::Session;
use crate::backend::session_environment::SessionEnvironment;
use crate::backend::wayland::WaylandBackend;
use crate::input::{IKeyboard, IPointer, ISwitch, ITablet, ITabletPad, ITabletTool, ITouch};
use crate::output::output::IOutput;
use crate::utils::shared::borrow_fd;

const TIMESPEC_NSEC_PER_SEC: i64 = 1_000_000_000;

fn timespec_add_ns(p_timespec: &mut rustix::time::Timespec, delta: i64) {
    let delta_ns_low = (delta % TIMESPEC_NSEC_PER_SEC) as i32;
    let delta_s_high = (delta / TIMESPEC_NSEC_PER_SEC) as i32;

    p_timespec.tv_sec += delta_s_high as rustix::time::Secs;

    p_timespec.tv_nsec += delta_ns_low as rustix::time::Nsecs;
    if p_timespec.tv_nsec >= TIMESPEC_NSEC_PER_SEC as rustix::time::Nsecs {
        p_timespec.tv_nsec -= TIMESPEC_NSEC_PER_SEC as rustix::time::Nsecs;
        p_timespec.tv_sec += 1;
    }
}

fn backend_type_to_name(type_: BackendType) -> &'static str {
    match type_ {
        BackendType::Drm => "drm",
        BackendType::Headless => "headless",
        BackendType::Wayland => "wayland",
        _ => "invalid",
    }
}

// the message comes from `std::io::Error` without its " (os error N)" suffix.
fn strerror(e: rustix::io::Errno) -> String {
    strerror_io(&std::io::Error::from_raw_os_error(e.raw_os_error()))
}

fn strerror_io(e: &std::io::Error) -> String {
    let msg = e.to_string();
    match msg.rfind(" (os error ") {
        Some(pos) => msg[..pos].to_string(),
        None => msg,
    }
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackendType {
    #[default]
    Wayland = 0,
    Drm,
    Headless,
    Null,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackendGpuDriver {
    #[default]
    Unknown = 0,
    /// i915, xe
    Intel,
    /// amdgpu, radeon
    Amd,
    /// proprietary nvidia-drm
    Nvidia,
    /// open source nouveau
    Nouveau,
    /// DisplayLink virtual driver
    Evdi,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackendRequestMode {
    /// Require the provided backend, will error out if it's not available.
    Mandatory = 0,
    /// Start the backend if it's available
    #[default]
    IfAvailable,
    /// If any IF_AVAILABLE backend fails, use this one
    Fallback,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BackendLogLevel {
    Trace = 0,
    #[default]
    Debug,
    Warning,
    Error,
    Critical,
}

/// `BackendImplementationOptions` (defaults: Wayland, if available).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackendImplementationOptions {
    pub backend_type: BackendType,
    pub backend_request_mode: BackendRequestMode,
}

pub type LogFunction = Rc<dyn Fn(BackendLogLevel, String)>;

/// HyperWM: creates the primary allocator for a DRM fd (see
/// `BackendOptions::primary_allocator_factory`).
pub type PrimaryAllocatorFactory = Rc<dyn Fn(RawFd, Wp<Backend>) -> Sp<dyn IAllocator>>;

/// HyperWM: the environment variable that picks the allocator tried first for the DRM
/// node's buffers (`create_native_allocator`).
pub const ALLOCATOR_ENV: &str = "HYPERWM_ALLOCATOR";

/// HyperWM: which allocator is tried first; the other one is the fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocatorPreference {
    /// The driver's libgbm (the default).
    Gbm,
    /// The Vulkan-native allocator.
    Vulkan,
}

/// HyperWM: the preference `HYPERWM_ALLOCATOR` names: `vulkan` (any case) for the
/// Vulkan-native allocator, anything else or nothing for GBM.
pub fn allocator_preference(value: Option<&std::ffi::OsStr>) -> AllocatorPreference {
    match value.and_then(|v| v.to_str()) {
        Some(v) if v.trim().eq_ignore_ascii_case("vulkan") => AllocatorPreference::Vulkan,
        _ => AllocatorPreference::Gbm,
    }
}

/// HyperWM: the allocator for the buffers of the DRM node `fd` (the primary allocator, and the
/// multi-GPU one): GBM first, and the Vulkan-native allocator when libgbm is
/// missing, or the other way round with `HYPERWM_ALLOCATOR=vulkan` (docs/MAP.md, section 3).
/// GBM comes first because on NVIDIA's driver the display does not show what is drawn into
/// scanout buffers allocated through Vulkan: a 3840x2160 output kept showing the memory's
/// earlier contents, while reads through the GPU saw the frame.
pub(crate) fn create_native_allocator(fd: RawFd, backend: Wp<Backend>) -> Sp<dyn IAllocator> {
    // neither constructor closes the fd when it fails, so the fallback gets the same one
    let create = |kind: AllocatorPreference| -> Sp<dyn IAllocator> {
        match kind {
            AllocatorPreference::Gbm => {
                upcast!(GbmAllocator::create(fd, backend.clone()), dyn IAllocator)
            }
            AllocatorPreference::Vulkan => {
                upcast!(VulkanAllocator::create(fd, backend.clone()), dyn IAllocator)
            }
        }
    };
    let name = |kind: AllocatorPreference| match kind {
        AllocatorPreference::Gbm => "GBM",
        AllocatorPreference::Vulkan => "Vulkan",
    };

    let preferred = allocator_preference(std::env::var_os(ALLOCATOR_ENV).as_deref());
    let fallback = match preferred {
        AllocatorPreference::Gbm => AllocatorPreference::Vulkan,
        AllocatorPreference::Vulkan => AllocatorPreference::Gbm,
    };

    let allocator = create(preferred);
    if allocator.valid() {
        return allocator;
    }

    if let Some(b) = backend.try_pin() {
        b.log(
            BackendLogLevel::Debug,
            &format!(
                "{} allocator unavailable, falling back to {}",
                name(preferred),
                name(fallback)
            ),
        );
    }
    create(fallback)
}

/// HyperWM: opens the connected socket of the host compositor for the
/// nested Wayland backend (see `BackendOptions::wayland_connect`).
pub type WaylandConnectFn = Rc<dyn Fn() -> std::io::Result<std::os::fd::OwnedFd>>;

/// The backend options.
#[derive(Clone, Default)]
pub struct BackendOptions {
    pub log_function: Option<LogFunction>,
    pub log_connection: Sp<Mut<LoggerConnection>>,
    /// HyperWM: where the session finds devices, the seat and device nodes;
    /// `None` uses the real system (`SessionEnvironment::system()`).
    pub session_environment: Option<SessionEnvironment>,
    /// HyperWM, for tests: creates the primary allocator in `start` instead
    /// of the Vulkan allocator with its GBM fallback (tests on the mock DRM
    /// device pass the dumb allocator).
    pub primary_allocator_factory: Option<PrimaryAllocatorFactory>,
    /// HyperWM: how the nested Wayland backend reaches its host compositor;
    /// `None` connects as `wl_display_connect(NULL)` does (`$WAYLAND_SOCKET`,
    /// else `$WAYLAND_DISPLAY` or `wayland-0` in `$XDG_RUNTIME_DIR`). Tests
    /// hand in a socket of an in-process host.
    pub wayland_connect: Option<WaylandConnectFn>,
}

/// `PollFD`: call `on_signal` when `fd` is readable.
pub struct PollFd {
    pub fd: RawFd,
    pub on_signal: Option<Rc<dyn Fn()>>,
}

impl Object for PollFd {}
hyperwm_utils::impl_castable!(PollFd);

/// A shared idle callback: it may be
/// empty, shared and compared by identity.
pub type IdleFn = Mut<Option<Rc<dyn Fn()>>>;

pub fn make_idle_fn(f: impl Fn() + 'static) -> Sp<IdleFn> {
    hyperwm_utils::memory::make_shared(Mut::new(Some(Rc::new(f) as Rc<dyn Fn()>)))
}

/// The backend capability flag for pointer support.
pub const BACKEND_CAPABILITY_POINTER: u32 = 1 << 0;

/// The backend implementation interface.
pub trait IBackendImplementation: Castable {
    fn type_(&self) -> BackendType;
    fn start(&self) -> bool;
    fn poll_fds(&self) -> Vec<Sp<PollFd>>;
    fn drm_fd(&self) -> RawFd;
    fn dispatch_events(&self) -> bool;
    /// `BACKEND_CAPABILITY_*` bits.
    fn capabilities(&self) -> u32;
    fn on_ready(&self);
    fn get_render_formats(&self) -> Vec<DrmFormat>;
    fn get_cursor_formats(&self) -> Vec<DrmFormat>;
    /// `""` means auto
    fn create_output(&self, name: &str) -> bool;
    fn preferred_allocator(&self) -> Sp<dyn IAllocator>;

    /// empty = use get_render_formats
    fn get_renderable_formats(&self) -> Vec<DrmFormat> {
        i_backend_implementation_get_renderable_formats_base(self)
    }

    fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>>;
    fn get_primary(&self) -> Wp<dyn IBackendImplementation>;
    fn drm_render_node_fd(&self) -> RawFd;

    fn gpu_driver(&self) -> BackendGpuDriver {
        i_backend_implementation_gpu_driver_base(self)
    }
}

pub fn i_backend_implementation_get_renderable_formats_base(
    _this: &(impl IBackendImplementation + ?Sized),
) -> Vec<DrmFormat> {
    Vec::new()
}

pub fn i_backend_implementation_gpu_driver_base(
    _this: &(impl IBackendImplementation + ?Sized),
) -> BackendGpuDriver {
    BackendGpuDriver::Unknown
}

/// The events of the backend.
#[derive(Default)]
pub struct BackendEvents {
    pub new_output: SignalT<Sp<dyn IOutput>>,
    pub new_pointer: SignalT<Sp<dyn IPointer>>,
    pub new_keyboard: SignalT<Sp<dyn IKeyboard>>,
    pub new_touch: SignalT<Sp<dyn ITouch>>,
    pub new_switch: SignalT<Sp<dyn ISwitch>>,
    pub new_tablet: SignalT<Sp<dyn ITablet>>,
    pub new_tablet_tool: SignalT<Sp<dyn ITabletTool>>,
    pub new_tablet_pad: SignalT<Sp<dyn ITabletPad>>,
    pub poll_fds_changed: SignalT<()>,
}

/// The idle of the backend.
pub struct BackendIdle {
    /// The timerfd that fires idle events.
    pub fd: FileDescriptor,
    pub pending: Vec<Sp<IdleFn>>,
}

/// The backend.
pub struct Backend {
    pub events: BackendEvents,
    pub primary_allocator: Mut<Sp<dyn IAllocator>>,
    pub ready: Mut<bool>,
    pub session: Mut<Sp<Session>>,

    pub(crate) implementation_options: Mut<Vec<BackendImplementationOptions>>,
    pub(crate) implementations: Mut<Vec<Sp<dyn IBackendImplementation>>>,
    pub(crate) options: Mut<BackendOptions>,
    pub(crate) self_: Mut<Wp<Backend>>,
    pub(crate) session_fds: Mut<Vec<Sp<PollFd>>>,
    pub(crate) logger: Mut<Sp<Logger>>,
    pub(crate) idle: Mut<BackendIdle>,
}

impl Object for Backend {
    fn destructor(&self) {
        if self.idle.borrow().fd.is_valid() {
            let old = std::mem::take(&mut self.idle.borrow_mut().fd);
            drop(old);
        }

        // Tear down implementations before the logger is destroyed,
        // as backends may log during teardown (e.g. DrmConnector::disconnect).
        let old = self.implementations.take();
        drop(old);
    }
}
hyperwm_utils::impl_castable!(Backend);

impl Backend {
    /// Creates the backend.
    fn new() -> Backend {
        Backend {
            events: BackendEvents::default(),
            primary_allocator: Mut::new(Sp::default()),
            ready: Mut::new(false),
            session: Mut::new(Sp::default()),
            implementation_options: Mut::new(Vec::new()),
            implementations: Mut::new(Vec::new()),
            options: Mut::new(BackendOptions::default()),
            self_: Mut::new(Wp::default()),
            session_fds: Mut::new(Vec::new()),
            logger: Mut::new(Sp::default()),
            idle: Mut::new(BackendIdle {
                fd: FileDescriptor::new(),
                pending: Vec::new(),
            }),
        }
    }

    /// Creates a backend with the provided options. May return a single or a multi-backend.
    pub fn create(
        backends: &[BackendImplementationOptions],
        options: &BackendOptions,
    ) -> Sp<Backend> {
        let backend = make_shared(Backend::new());

        backend.options.set(options.clone());
        backend.logger.set(make_shared(Logger::default()));
        backend.implementation_options.set(backends.to_vec());
        backend.self_.set(backend.downgrade());

        backend
            .logger
            .pin()
            .logger_connection
            .set(options.log_connection.clone());
        backend
            .logger
            .pin()
            .log_fn
            .set(options.log_function.clone());
        backend.logger.pin().update_levels();

        if backends.is_empty() {
            return Sp::null();
        }

        backend.log(BackendLogLevel::Debug, "Creating the backend!");

        for b in backends {
            if b.backend_type == BackendType::Wayland {
                let ref_ = make_shared(WaylandBackend::new(backend.clone()));
                backend
                    .implementations
                    .push(upcast!(ref_.clone(), dyn IBackendImplementation));
                ref_.self_.set(ref_.downgrade());
            } else if b.backend_type == BackendType::Drm {
                let ref_ = DrmBackend::attempt(backend.clone());
                if ref_.is_empty() {
                    backend.log(BackendLogLevel::Error, "DRM Backend failed");
                    continue;
                }

                for r in &ref_ {
                    backend
                        .implementations
                        .push(upcast!(r.clone(), dyn IBackendImplementation));
                }
            } else if b.backend_type == BackendType::Headless {
                let ref_ = make_shared(HeadlessBackend::new(backend.clone()));
                backend
                    .implementations
                    .push(upcast!(ref_.clone(), dyn IBackendImplementation));
                ref_.self_.set(ref_.downgrade());
            } else if b.backend_type == BackendType::Null {
                let ref_ = make_shared(NullBackend::new(backend.clone()));
                backend
                    .implementations
                    .push(upcast!(ref_.clone(), dyn IBackendImplementation));
                ref_.self_.set(ref_.downgrade());
            }
            // The backend type is a closed Rust enum, so there is no "Unknown backend id" branch.
        }

        // create a timerfd for idle events
        // a failed timerfd_create leaves the fd invalid (-1).
        if let Ok(fd) = rustix::time::timerfd_create(
            rustix::time::TimerfdClockId::Monotonic,
            rustix::time::TimerfdFlags::CLOEXEC,
        ) {
            backend.idle.borrow_mut().fd = FileDescriptor::from(fd);
        }

        backend
    }

    /// Starts the backend. Initializes all the stuff, and returns true on success, false on fail.
    pub fn start(&self) -> bool {
        self.log(BackendLogLevel::Debug, "Starting the backend!");

        let mut started = 0;

        let options_for_type = |type_: BackendType| -> BackendImplementationOptions {
            let o = self
                .implementation_options
                .find(|o| o.backend_type == type_);
            o.unwrap_or_default()
        };

        let mut i = 0;
        while i < self.implementations.len() {
            let impl_ = self.implementations.at(i);
            let ok = impl_.start();

            if !ok {
                self.log(
                    BackendLogLevel::Error,
                    &format!(
                        "Requested backend ({}) could not start, enabling fallbacks",
                        backend_type_to_name(impl_.type_())
                    ),
                );
                if options_for_type(impl_.type_()).backend_request_mode
                    == BackendRequestMode::Mandatory
                {
                    self.log(
                        BackendLogLevel::Critical,
                        &format!("Requested backend ({}) could not start and it's mandatory, cannot continue!", backend_type_to_name(impl_.type_())),
                    );
                    let old = self.implementations.take();
                    drop(old);
                    return false;
                }
            } else {
                started += 1;
            }
            i += 1;
        }

        if self.implementations.is_empty() || started <= 0 {
            self.log(
                BackendLogLevel::Critical,
                "No backend could be opened. Make sure there was a correct backend passed to Backend, and that your environment supports at least one of them.",
            );
            return false;
        }

        // erase failed impls
        // the predicate calls out (pollFDs, log), so the failed implementations are collected first and erased by identity.
        let mut failed_impls = Vec::new();
        for i in self.implementations.snapshot() {
            let failed = i.poll_fds().is_empty() && i.type_() != BackendType::Null;
            if failed {
                self.log(
                    BackendLogLevel::Error,
                    &format!(
                        "Implementation {} failed, erasing.",
                        backend_type_to_name(i.type_())
                    ),
                );
                failed_impls.push(i);
            }
        }
        self.implementations
            .erase_if(|i| failed_impls.iter().any(|f| f == i));
        drop(failed_impls);

        // TODO: obviously change this when (if) we add different allocators.
        for b in self.implementations.snapshot() {
            if b.drm_fd() >= 0 {
                let fd = self.reopen_drm_node(b.drm_fd(), true);
                if fd < 0 {
                    // this is critical, we cannot create an allocator properly
                    self.log(
                        BackendLogLevel::Critical,
                        "Failed to create an allocator (reopenDRMNode failed)",
                    );
                    return false;
                }
                // the GBM allocator is created here; HyperWM falls back to the Vulkan-native allocator when libgbm is missing (`create_native_allocator`); tests inject the allocator through `primary_allocator_factory`.
                let factory = self.options.borrow().primary_allocator_factory.clone();
                let allocator = if let Some(factory) = factory {
                    factory(fd, self.self_.get())
                } else {
                    create_native_allocator(fd, self.self_.get())
                };
                self.primary_allocator.set(allocator);
                break;
            }
        }

        if !self.primary_allocator.valid()
            && (self.implementations.is_empty()
                || self.implementations.at(0).type_() != BackendType::Null)
        {
            self.log(
                BackendLogLevel::Critical,
                "Cannot open backend: no allocator available",
            );
            return false;
        }

        self.ready.set(true);
        for b in self.implementations.snapshot() {
            b.on_ready();
        }

        let session = self.session.get();
        if session.valid() {
            session.on_ready();
        }

        let session_fds = if session.valid() {
            session.poll_fds()
        } else {
            Vec::new()
        };
        self.session_fds.set(session_fds);

        true
    }

    pub fn log(&self, level: BackendLogLevel, msg: &str) {
        let logger = self.logger.get();
        if logger.valid() {
            logger.log(level, msg);
        }
    }

    /// Gets all the fds you have to poll. When any single one fires, call its on_signal.
    pub fn get_poll_fds(&self) -> Vec<Sp<PollFd>> {
        let mut result = Vec::new();
        for i in self.implementations.snapshot() {
            let pollfds = i.poll_fds();
            for p in pollfds {
                self.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "backend: poll fd {} for implementation {}",
                        p.fd,
                        backend_type_to_name(i.type_())
                    ),
                );
                result.push(p);
            }
        }

        for sfd in self.session_fds.snapshot() {
            self.log(
                BackendLogLevel::Debug,
                &format!("backend: poll fd {} for session", sfd.fd),
            );
            result.push(sfd);
        }

        let idle_fd = self.idle.borrow().fd.get();
        self.log(
            BackendLogLevel::Debug,
            &format!("backend: poll fd {} for idle", idle_fd),
        );
        let this = self.self_.get();
        result.push(make_shared(PollFd {
            fd: idle_fd,
            on_signal: Some(Rc::new(move || this.pin().dispatch_idle())),
        }));

        result
    }

    /// The primary DRM fd.
    pub fn drm_fd(&self) -> RawFd {
        for i in self.implementations.snapshot() {
            let fd = i.drm_fd();
            if fd < 0 {
                continue;
            }

            return fd;
        }
        -1
    }

    /// The primary DRM render node fd.
    pub fn drm_render_node_fd(&self) -> RawFd {
        for i in self.implementations.snapshot() {
            let fd = i.drm_render_node_fd();
            if fd < 0 {
                continue;
            }

            return fd;
        }
        -1
    }

    /// Checks if the backend has a session - iow if it's a DRM backend.
    pub fn has_session(&self) -> bool {
        self.session.valid()
    }

    /// The render formats the primary backend supports.
    pub fn get_primary_render_formats(&self) -> Vec<DrmFormat> {
        for b in self.implementations.snapshot() {
            if b.type_() != BackendType::Drm && b.type_() != BackendType::Wayland {
                continue;
            }

            return b.get_render_formats();
        }

        if let Some(b) = self.implementations.snapshot().into_iter().next() {
            return b.get_render_formats();
        }

        Vec::new()
    }

    /// The backend implementations available.
    pub fn get_implementations(&self) -> Vec<Sp<dyn IBackendImplementation>> {
        self.implementations.get()
    }

    /// Pushes an idle event to the queue.
    pub fn add_idle_event(&self, f: Sp<IdleFn>) {
        self.idle.borrow_mut().pending.push(f);

        self.update_idle_timer();
    }

    pub(crate) fn update_idle_timer(&self) {
        let add_ns: u64 = if self.idle.borrow().pending.is_empty() {
            TIMESPEC_NSEC_PER_SEC as u64 * 240 /* 240s, 4 mins */
        } else {
            0
        };

        let mut now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        timespec_add_ns(&mut now, add_ns as i64);

        let ts = rustix::time::Itimerspec {
            it_interval: rustix::time::Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: now,
        };

        let result = match borrow_fd(self.idle.borrow().fd.get()) {
            Some(fd) => {
                rustix::time::timerfd_settime(fd, rustix::time::TimerfdTimerFlags::ABSTIME, &ts)
                    .map(|_| ())
            }
            None => Err(rustix::io::Errno::BADF),
        };
        if let Err(e) = result {
            self.log(
                BackendLogLevel::Error,
                &format!("backend: failed to arm timerfd: {}", strerror(e)),
            );
        }
    }

    /// Removes an idle event from the queue.
    pub fn remove_idle_event(&self, pfn: Sp<IdleFn>) {
        // `std::erase` on the pending list; removed callbacks drop after the borrow ends.
        let pending = std::mem::take(&mut self.idle.borrow_mut().pending);
        let (removed, kept): (Vec<_>, Vec<_>) = pending.into_iter().partition(|p| *p == pfn);
        self.idle.borrow_mut().pending = kept;
        drop(removed);
    }

    pub(crate) fn dispatch_idle(&self) {
        let idle_fd = self.idle.borrow().fd.get();
        if !FileDescriptor::is_readable_fd(idle_fd) {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "dispatch_idle: dispatched an non readable idle event on fd : {}",
                    idle_fd
                ),
            );
        } else if let Some(fd) = borrow_fd(idle_fd) {
            let mut expirations = [0u8; 8];
            let _ = rustix::io::read(fd, &mut expirations);
        }

        let cpy = std::mem::take(&mut self.idle.borrow_mut().pending);

        for i in &cpy {
            if i.valid() {
                if let Some(f) = i.get() {
                    f();
                }
            }
        }
        drop(cpy);

        self.update_idle_timer();
    }

    /// Called when a new DRM card is hotplugged.
    pub fn on_new_gpu(&self, path: String) {
        let primary = self
            .implementations
            .snapshot()
            .into_iter()
            .find(|value| value.type_() == BackendType::Drm);
        let primary_drm = match primary {
            Some(primary) => dynamic_pointer_cast::<DrmBackend, _>(&primary).self_.lock(),
            None => Sp::null(),
        };

        let ref_ = DrmBackend::from_gpu(path.clone(), self.self_.lock(), primary_drm);
        if !ref_.valid() {
            self.log(
                BackendLogLevel::Error,
                &format!("DRM Backend failed for device {}", path),
            );
            return;
        }
        if !DrmBackend::start(&ref_) {
            self.log(
                BackendLogLevel::Error,
                &format!("Couldn't start DRM Backend for device {}", path),
            );
            return;
        }

        self.implementations
            .push(upcast!(ref_.clone(), dyn IBackendImplementation));
        self.events.poll_fds_changed.emit(());

        DrmBackend::on_ready(&ref_); // Renderer created here
        ref_.recheck_outputs(); // Now we can recheck outputs
    }

    /// `reopen_drm_node`: a new fd on the same device (an empty lease, or a
    /// newly opened render or primary node authenticated when master). The
    /// node is opened through the session environment's `open_node`.
    // Yoinked from wlroots, render/allocator/allocator.c
    // Ref-counting reasons, see https://gitlab.freedesktop.org/mesa/drm/-/merge_requests/110
    pub fn reopen_drm_node(&self, drm_fd: RawFd, allow_render_node: bool) -> RawFd {
        let Some(drm) = borrow_fd(drm_fd) else {
            // an invalid fd would be passed on to libdrm, which fails every call below with EBADF.
            self.log(
                BackendLogLevel::Error,
                "reopen_drm_node: drmGetDeviceNameFromFd2 failed",
            );
            return -1;
        };

        if drm_is_master(drm) {
            // Only recent kernels support empty leases
            match drm_mode_create_lease(drm, &[], rustix::fs::OFlags::CLOEXEC.bits()) {
                Ok((lease_fd, _lessee_id)) => {
                    return lease_fd.into_raw_fd();
                }
                Err(e) => {
                    let errno = e.raw_os_error();
                    if errno != Some(rustix::io::Errno::INVAL.raw_os_error())
                        && errno != Some(rustix::io::Errno::OPNOTSUPP.raw_os_error())
                    {
                        self.log(
                            BackendLogLevel::Error,
                            "reopen_drm_node: drmModeCreateLease failed",
                        );
                        return -1;
                    }
                }
            }
            self.log(
                BackendLogLevel::Debug,
                "reopen_drm_node: drmModeCreateLease failed, falling back to open",
            );
        }

        let mut name: Option<String> = None;
        if allow_render_node {
            name = drm_get_render_device_name_from_fd(drm).ok();
        }

        if name.is_none() {
            // primary node or no name
            name = drm_get_device_name_from_fd2(drm).ok();

            if name.is_none() {
                self.log(
                    BackendLogLevel::Error,
                    "reopen_drm_node: drmGetDeviceNameFromFd2 failed",
                );
                return -1;
            }
        }
        let name = name.unwrap_or_default();

        self.log(
            BackendLogLevel::Debug,
            &format!("reopen_drm_node: opening node {}", name),
        );

        let open_node = self.session_environment().open_node;
        let flags = (rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC).bits() as i32;
        let new_fd = match open_node(Path::new(&name), flags) {
            Ok(fd) => fd,
            Err(_) => {
                self.log(
                    BackendLogLevel::Error,
                    &format!("reopen_drm_node: failed to open node {}", name),
                );
                return -1;
            }
        };

        // We need to authenticate if we are using a DRM primary node and are the master
        if drm_is_master(drm) && drm_get_node_type_from_fd(&new_fd).ok() == Some(DRM_NODE_PRIMARY) {
            let magic = match drm_get_magic(&new_fd) {
                Ok(magic) => magic,
                Err(e) => {
                    self.log(
                        BackendLogLevel::Error,
                        &format!("reopen_drm_node: drmGetMagic failed: {}", strerror_io(&e)),
                    );
                    drop(new_fd);
                    return -1;
                }
            };

            if let Err(e) = drm_auth_magic(drm, magic) {
                self.log(
                    BackendLogLevel::Error,
                    &format!("reopen_drm_node: drmAuthMagic failed: {}", strerror_io(&e)),
                );
                drop(new_fd);
                return -1;
            }
        }

        new_fd.into_raw_fd()
    }

    /// The session environment from the options (the real system when unset).
    pub fn session_environment(&self) -> SessionEnvironment {
        let environment = self.options.borrow().session_environment.clone();
        environment.unwrap_or_else(SessionEnvironment::system)
    }
}

#[cfg(test)]
mod tests {
    //! `Backend::start` with injected implementations (the list is private).
    //! Expected values follow the backend core's documented behavior; the DRM fd of the fake
    //! implementation is served by an in-process device through
    //! hyperwm-drm's hook, never by a real DRM node.

    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::os::fd::{AsRawFd, BorrowedFd, IntoRawFd, OwnedFd};
    use std::sync::{Arc, Mutex, Weak};

    use hyperwm_drm::{
        DRM_IOCTL_AUTH_MAGIC, DRM_IOCTL_MODE_CREATE_LEASE, DrmDeviceHook, DrmHookRegistration,
        DrmModeCreateLease, DrmRoots, drm_hook_register,
    };
    use rustix::io::Errno;
    use rustix::ioctl::Opcode;

    use super::*;
    use crate::allocator::allocator::{AllocatorBufferParams, AllocatorType};
    use crate::allocator::swapchain::Swapchain;
    use crate::buffer::buffer::IBuffer;

    type LogRecord = Rc<RefCell<Vec<(BackendLogLevel, String)>>>;

    struct FakeImpl {
        type_: BackendType,
        starts: bool,
        poll_fd: Option<RawFd>,
        drm_fd: RawFd,
        ready_log: LogRecord,
    }

    impl Object for FakeImpl {}
    hyperwm_utils::impl_castable!(FakeImpl: dyn IBackendImplementation);

    impl IBackendImplementation for FakeImpl {
        fn type_(&self) -> BackendType {
            self.type_
        }
        fn start(&self) -> bool {
            self.starts
        }
        fn poll_fds(&self) -> Vec<Sp<PollFd>> {
            self.poll_fd
                .map(|fd| {
                    make_shared(PollFd {
                        fd,
                        on_signal: None,
                    })
                })
                .into_iter()
                .collect()
        }
        fn drm_fd(&self) -> RawFd {
            self.drm_fd
        }
        fn dispatch_events(&self) -> bool {
            true
        }
        fn capabilities(&self) -> u32 {
            0
        }
        fn on_ready(&self) {
            self.ready_log.borrow_mut().push((
                BackendLogLevel::Debug,
                format!("ready {}", backend_type_to_name(self.type_)),
            ));
        }
        fn get_render_formats(&self) -> Vec<DrmFormat> {
            Vec::new()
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

    struct FakeAllocator {
        fd: RawFd,
    }

    impl Object for FakeAllocator {}
    hyperwm_utils::impl_castable!(FakeAllocator: dyn IAllocator);

    impl IAllocator for FakeAllocator {
        fn acquire(
            &self,
            _params: &AllocatorBufferParams,
            _swapchain: Sp<Swapchain>,
        ) -> Sp<dyn IBuffer> {
            Sp::null()
        }
        fn get_backend(&self) -> Sp<Backend> {
            Sp::null()
        }
        fn drm_fd(&self) -> RawFd {
            self.fd
        }
        fn type_(&self) -> AllocatorType {
            AllocatorType::DrmDumb
        }
    }

    /// A device whose first opener is master and grants empty leases.
    #[derive(Default)]
    struct LeaseDevice {
        self_: Mutex<Weak<LeaseDevice>>,
        keep: Mutex<Vec<(OwnedFd, DrmHookRegistration)>>,
        leases: Mutex<u32>,
    }

    impl LeaseDevice {
        fn create() -> Arc<LeaseDevice> {
            let d = Arc::new(LeaseDevice::default());
            *d.self_.lock().unwrap() = Arc::downgrade(&d);
            d
        }

        fn open(&self) -> OwnedFd {
            let (client, server) = rustix::net::socketpair(
                rustix::net::AddressFamily::UNIX,
                rustix::net::SocketType::STREAM,
                rustix::net::SocketFlags::CLOEXEC,
                None,
            )
            .unwrap();
            let hook: Arc<dyn DrmDeviceHook> = self.self_.lock().unwrap().upgrade().unwrap();
            let registration = drm_hook_register(&client, &hook).unwrap();
            self.keep.lock().unwrap().push((server, registration));
            client
        }
    }

    impl DrmDeviceHook for LeaseDevice {
        unsafe fn ioctl(
            &self,
            _fd: BorrowedFd<'_>,
            request: Opcode,
            arg: *mut c_void,
        ) -> Result<(), Errno> {
            if request == DRM_IOCTL_AUTH_MAGIC {
                // master, but 0 is no client's magic
                return Err(Errno::INVAL);
            }
            if request == DRM_IOCTL_MODE_CREATE_LEASE {
                // SAFETY: the argument of DRM_IOCTL_MODE_CREATE_LEASE is a `DrmModeCreateLease`.
                let create = unsafe { &mut *(arg as *mut DrmModeCreateLease) };
                *self.leases.lock().unwrap() += 1;
                create.lessee_id = 1;
                create.fd = self.open().into_raw_fd() as u32;
                return Ok(());
            }
            Err(Errno::NOTTY)
        }
        fn rdev(&self, _fd: BorrowedFd<'_>) -> u64 {
            rustix::fs::makedev(226, 0) as u64
        }
        fn roots(&self) -> DrmRoots {
            DrmRoots {
                sysfs: "nonexistent-sysfs".into(),
                dev_dri: "nonexistent-dri".into(),
            }
        }
        fn mmap_target(
            &self,
            _fd: BorrowedFd<'_>,
            _offset: u64,
            _len: usize,
        ) -> Result<(OwnedFd, u64), Errno> {
            Err(Errno::NODEV)
        }
        fn is_open(&self, _fd: BorrowedFd<'_>) -> bool {
            true
        }
    }

    fn backend_with(
        options_list: &[BackendImplementationOptions],
        impls: Vec<FakeImpl>,
        factory: Option<PrimaryAllocatorFactory>,
    ) -> (Sp<Backend>, LogRecord) {
        let logs: LogRecord = Rc::default();
        let l = logs.clone();
        let options = BackendOptions {
            log_function: Some(Rc::new(move |level, msg| l.borrow_mut().push((level, msg)))),
            primary_allocator_factory: factory,
            ..Default::default()
        };
        // Null only, so that `create` builds nothing that the test does not control
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Null,
                ..Default::default()
            }],
            &options,
        );
        backend.implementation_options.set(options_list.to_vec());
        backend.implementations.set(
            impls
                .into_iter()
                .map(|i| upcast!(make_shared(i), dyn IBackendImplementation))
                .collect(),
        );
        logs.borrow_mut().clear();
        (backend, logs)
    }

    fn fake(
        type_: BackendType,
        starts: bool,
        poll_fd: Option<RawFd>,
        drm_fd: RawFd,
        logs: &LogRecord,
    ) -> FakeImpl {
        FakeImpl {
            type_,
            starts,
            poll_fd,
            drm_fd,
            ready_log: logs.clone(),
        }
    }

    fn opt(
        backend_type: BackendType,
        backend_request_mode: BackendRequestMode,
    ) -> BackendImplementationOptions {
        BackendImplementationOptions {
            backend_type,
            backend_request_mode,
        }
    }

    fn has(logs: &LogRecord, level: BackendLogLevel, msg: &str) -> bool {
        logs.borrow().iter().any(|(l, m)| *l == level && m == msg)
    }

    #[test]
    fn failed_mandatory_implementation_clears_everything() {
        let shared: LogRecord = Rc::default();
        let (backend, logs) = backend_with(
            &[
                opt(BackendType::Headless, BackendRequestMode::IfAvailable),
                opt(BackendType::Drm, BackendRequestMode::Mandatory),
            ],
            vec![
                fake(BackendType::Headless, true, Some(0), -1, &shared),
                fake(BackendType::Drm, false, None, -1, &shared),
            ],
            None,
        );
        assert!(!backend.start());
        assert!(has(
            &logs,
            BackendLogLevel::Error,
            "Requested backend (drm) could not start, enabling fallbacks"
        ));
        assert!(has(
            &logs,
            BackendLogLevel::Critical,
            "Requested backend (drm) could not start and it's mandatory, cannot continue!"
        ));
        assert!(backend.get_implementations().is_empty());
        assert!(shared.borrow().is_empty());
    }

    #[test]
    fn mode_comes_from_the_first_option_of_the_type() {
        // optionsForType returns the first option with the type
        let shared: LogRecord = Rc::default();
        let (backend, logs) = backend_with(
            &[
                opt(BackendType::Drm, BackendRequestMode::IfAvailable),
                opt(BackendType::Drm, BackendRequestMode::Mandatory),
            ],
            vec![
                fake(BackendType::Drm, false, None, -1, &shared),
                fake(BackendType::Null, true, None, -1, &shared),
            ],
            None,
        );
        assert!(backend.start());
        assert!(!has(
            &logs,
            BackendLogLevel::Critical,
            "Requested backend (drm) could not start and it's mandatory, cannot continue!"
        ));
    }

    #[test]
    fn missing_options_default_to_if_available() {
        let shared: LogRecord = Rc::default();
        let (backend, _logs) = backend_with(
            &[],
            vec![
                fake(BackendType::Drm, false, None, -1, &shared),
                fake(BackendType::Null, true, None, -1, &shared),
            ],
            None,
        );
        assert!(backend.start());
    }

    #[test]
    fn implementations_without_poll_fds_are_erased() {
        let shared: LogRecord = Rc::default();
        let (backend, logs) = backend_with(
            &[],
            vec![
                fake(BackendType::Null, true, None, -1, &shared),
                fake(BackendType::Drm, false, None, -1, &shared),
                // failed to start but has a poll fd: kept, since only the poll fds are checked
                fake(BackendType::Headless, false, Some(0), -1, &shared),
            ],
            None,
        );
        assert!(backend.start());
        assert!(has(
            &logs,
            BackendLogLevel::Error,
            "Implementation drm failed, erasing."
        ));
        let types: Vec<BackendType> = backend
            .get_implementations()
            .iter()
            .map(|i| i.type_())
            .collect();
        assert_eq!(types, vec![BackendType::Null, BackendType::Headless]);
        // onReady in order, on what is left
        assert_eq!(
            shared
                .borrow()
                .iter()
                .map(|(_, m)| m.clone())
                .collect::<Vec<_>>(),
            vec!["ready invalid".to_string(), "ready headless".to_string()]
        );
        assert!(backend.ready.get());
        assert!(backend.session_fds.get().is_empty());
    }

    #[test]
    fn nothing_started() {
        let shared: LogRecord = Rc::default();
        let (backend, logs) = backend_with(
            &[],
            vec![fake(BackendType::Headless, false, Some(0), -1, &shared)],
            None,
        );
        assert!(!backend.start());
        assert!(
            logs.borrow()
                .iter()
                .any(|(l, m)| *l == BackendLogLevel::Critical
                    && m.starts_with("No backend could be opened."))
        );
    }

    #[test]
    fn primary_allocator_comes_from_the_factory_on_a_reopened_node() {
        let device = LeaseDevice::create();
        let master = device.open();
        let shared: LogRecord = Rc::default();
        let calls = Rc::new(Cell::new(0));
        let reopened = Rc::new(Cell::new(-1));
        let (c, r) = (calls.clone(), reopened.clone());
        let factory: PrimaryAllocatorFactory = Rc::new(move |fd, backend| {
            c.set(c.get() + 1);
            r.set(fd);
            assert!(backend.valid());
            upcast!(make_shared(FakeAllocator { fd }), dyn IAllocator)
        });
        let (backend, _logs) = backend_with(
            &[],
            vec![
                fake(BackendType::Headless, true, Some(0), -1, &shared),
                fake(
                    BackendType::Drm,
                    true,
                    Some(master.as_raw_fd()),
                    master.as_raw_fd(),
                    &shared,
                ),
                fake(
                    BackendType::Drm,
                    true,
                    Some(master.as_raw_fd()),
                    master.as_raw_fd(),
                    &shared,
                ),
            ],
            Some(factory),
        );
        assert!(backend.start());
        // one allocator, for the first implementation with a DRM fd, on an empty lease
        assert_eq!(calls.get(), 1);
        assert_eq!(*device.leases.lock().unwrap(), 1);
        assert!(reopened.get() >= 0 && reopened.get() != master.as_raw_fd());
        assert_eq!(backend.primary_allocator.pin().drm_fd(), reopened.get());
        assert_eq!(backend.drm_fd(), master.as_raw_fd());
        // SAFETY: the allocator was handed the lease fd and this test closes it.
        drop(unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(reopened.get()) });
    }

    #[test]
    fn failed_reopen_is_critical() {
        let (read_end, _write_end) = rustix::pipe::pipe().unwrap();
        let shared: LogRecord = Rc::default();
        let factory: PrimaryAllocatorFactory =
            Rc::new(|_fd, _backend| panic!("no allocator without a reopened node"));
        let (backend, logs) = backend_with(
            &[],
            vec![fake(
                BackendType::Drm,
                true,
                Some(0),
                read_end.as_raw_fd(),
                &shared,
            )],
            Some(factory),
        );
        assert!(!backend.start());
        assert!(has(
            &logs,
            BackendLogLevel::Critical,
            "Failed to create an allocator (reopenDRMNode failed)"
        ));
        assert!(!backend.ready.get());
    }

    #[test]
    fn null_factory_result_without_null_first_is_fatal() {
        let device = LeaseDevice::create();
        let master = device.open();
        let shared: LogRecord = Rc::default();
        let factory: PrimaryAllocatorFactory = Rc::new(|fd, _backend| {
            // SAFETY: the factory owns the reopened fd; it closes it and returns no allocator.
            drop(unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) });
            Sp::null()
        });
        let (backend, logs) = backend_with(
            &[],
            vec![fake(
                BackendType::Drm,
                true,
                Some(0),
                master.as_raw_fd(),
                &shared,
            )],
            Some(factory),
        );
        assert!(!backend.start());
        assert!(has(
            &logs,
            BackendLogLevel::Critical,
            "Cannot open backend: no allocator available"
        ));
    }

    #[test]
    fn destructor_drops_implementations() {
        let shared: LogRecord = Rc::default();
        let (backend, _logs) = backend_with(
            &[],
            vec![fake(BackendType::Null, true, None, -1, &shared)],
            None,
        );
        let implementation = backend.get_implementations()[0].downgrade();
        assert!(backend.idle.borrow().fd.is_valid());
        drop(backend);
        assert!(!implementation.valid());
    }

    #[test]
    fn timespec_add_ns_carries_nanoseconds() {
        let mut ts = rustix::time::Timespec {
            tv_sec: 1,
            tv_nsec: 999_999_999,
        };
        timespec_add_ns(&mut ts, 2);
        assert_eq!((ts.tv_sec, ts.tv_nsec), (2, 1));
        timespec_add_ns(&mut ts, 3 * TIMESPEC_NSEC_PER_SEC + 5);
        assert_eq!((ts.tv_sec, ts.tv_nsec), (5, 6));
        timespec_add_ns(&mut ts, 240 * TIMESPEC_NSEC_PER_SEC);
        assert_eq!((ts.tv_sec, ts.tv_nsec), (245, 6));
    }

    #[test]
    fn backend_type_names() {
        assert_eq!(backend_type_to_name(BackendType::Drm), "drm");
        assert_eq!(backend_type_to_name(BackendType::Headless), "headless");
        assert_eq!(backend_type_to_name(BackendType::Wayland), "wayland");
        assert_eq!(backend_type_to_name(BackendType::Null), "invalid");
    }
}
