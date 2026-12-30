// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: compositor-init.
//
// Notes:
// - The display and the event loop are `Option<Display>`/`Option<EventLoop>` handles (empty before `init_server`); `display()` and `event_loop()` return them and panic when unset.
// - The rlimit is rustix's `Rlimit`; `bump_nofile`/`restore_nofile` use rustix's getrlimit/setrlimit.
// - `set_malloc_threshold` is a no-op (mallopt is glibc-only; docs/CONVENTIONS.md, section 14).
// - hyper-shell embeds the compositor: `embedded_shell` holds the shell factory `main` received (none for the standalone `hyperwm`); `start_compositor` starts the shell once the compositor is up and `cleanup` stops it.
// - A failing constructor is `try_new` returning `Err` (reported by `main`); `new` panics with the same message.
// - The backend listeners reach the compositor through `G_COMPOSITOR` (the only compositor), fetched when the listener runs.
// - The compositor is built without systemd integration (no systemctl calls, no systemd-only paths; docs/CONVENTIONS.md, section 14); the sd_notify messages go through helpers::sd_daemon, which is a plain datagram to $NOTIFY_SOCKET.
// - `backend_request` replaces the default backend list of `init_server` when set: the embedder or a test picks the headless, null or DRM backend and its options.
// - Without a `backend_request`, `HYPERWM_HEADLESS_ONLY` (`HEADLESS_ONLY_ENV`) or `request_headless_only` (`hyperwm --headless`, and `main` for an inherited variable, which it then removes so the programs the compositor starts do not inherit it) makes `init_server` create the headless backend alone with hyperwm-backend's headless allocator as the primary allocator (docs/MAP.md, section 3).

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_backend::allocator::allocator::IAllocator;
use hyperwm_backend::allocator::headless::HeadlessAllocator;
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::output::output::IOutput;
use hyperwm_utils::cli::LoggerConnection;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::string::numeric::str_to_number;
use hyperwm_utils::string::string::is_number2;
use hyperwm_utils::string::var_list2::VarList2;
use hyperwm_wayland_server::{Client, Display, EventLoop, EventSource, Global};

use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::types::Integer;
use hyperwm_utils::i18n::i18n_engine::TranslationVarMap;

use crate::helpers::cm::color_management::PImageDescription;
use crate::helpers::env::env;
use crate::log;
use crate::managers::event_loop::event_loop_manager::{EventLoopManager, G_EVENT_LOOP_MANAGER};
use crate::managers::protocol_manager::{G_PROTOCOL_MANAGER, ProtocolManager};

/// The stages in which the managers are created at startup.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ManagersInitStage {
    #[default]
    Priority = 0,
    BasicInit,
    Late,
}

/// The DRM device the compositor runs on: its file descriptor and timeline syncobj support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrmInfo {
    pub fd: i32,
    pub syncobj_support: bool,
}

impl Default for DrmInfo {
    fn default() -> Self {
        DrmInfo {
            fd: -1,
            syncobj_support: false,
        }
    }
}

/// The listeners the compositor keeps on its managers.
#[derive(Default)]
pub struct CompositorListeners {
    pub lock: ListenerHandle,
    pub unlock: ListenerHandle,
}

/// Creates the primary allocator of a backend before it starts (HyperWM, for
/// backends without a DRM device; see [`BackendRequest`]).
pub type PreStartAllocator = Rc<dyn Fn(Wp<Backend>) -> Sp<dyn IAllocator>>;

/// The environment variable that makes `init_server` use the headless
/// backend alone (no seat session, no DRM device, no nested Wayland backend),
/// with the headless allocator as the primary allocator. Enabled when set, not
/// empty and not `0`. `main` turns it into [`request_headless_only`] and removes
/// it from the environment. A [`BackendRequest`] takes precedence.
pub const HEADLESS_ONLY_ENV: &str = "HYPERWM_HEADLESS_ONLY";

/// The process-wide headless-only switch of [`request_headless_only`].
static HEADLESS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Makes `init_server` use the headless backend alone, as [`HEADLESS_ONLY_ENV`]
/// does, without putting anything into the environment (the `hyperwm` option
/// `--headless`).
pub fn request_headless_only() {
    HEADLESS_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the headless backend alone was asked for: [`request_headless_only`]
/// or [`HEADLESS_ONLY_ENV`].
pub fn headless_only_requested() -> bool {
    HEADLESS_ONLY.load(std::sync::atomic::Ordering::Relaxed) || env::env_enabled(HEADLESS_ONLY_ENV)
}

/// The backends `init_server` creates, in place of the default list (headless
/// mandatory, DRM if available, the nested Wayland backend as the fallback).
#[derive(Clone, Default)]
pub struct BackendRequest {
    /// The implementations, in order.
    pub implementations: Vec<BackendImplementationOptions>,
    /// The backend options; a null `log_connection` gets the compositor's
    /// `backend` logger connection.
    pub options: BackendOptions,
    /// Sets `primary_allocator` between `Backend::create` and
    /// `Backend::start`: the backend creates the allocator only for a DRM
    /// device and refuses to start a headless backend without one.
    pub primary_allocator: Option<PreStartAllocator>,
}

/// The compositor: the Wayland display and event loop, the backend, the
/// instance directory and the process-wide startup and shutdown sequence.
pub struct Compositor {
    pub wl_display: Mut<Option<Display>>,
    pub wl_event_loop: Mut<Option<EventLoop>>,
    pub drm: Mut<DrmInfo>,
    pub drm_render_node: Mut<DrmInfo>,

    pub initialized: Mut<bool>,
    pub safe_mode: Mut<bool>,
    pub start_locked: Mut<bool>,
    pub backend: Mut<Sp<Backend>>,

    pub runtime_root: Mut<String>,

    pub wl_display_socket: Mut<String>,
    pub instance_signature: Mut<String>,
    pub instance_path: Mut<String>,

    pub start_locked_command: Mut<String>,

    pub session_active: Mut<bool>,
    pub dpms_state_on: Mut<bool>,
    pub is_shutting_down: Mut<bool>,
    pub final_requests: Mut<bool>,
    pub desktop_env_set: Mut<bool>,
    pub wants_xwayland: Mut<bool>,
    pub only_config_verification: Mut<bool>,
    pub sd_session_target: Mut<bool>,

    pub explicit_config_path: Mut<String>,

    /// The shell factory of an embedding binary (`hyper-shell`).
    pub embedded_shell: Mut<Option<hyperwm_embed::ShellFactory>>,
    /// The backends to create (`None`: the default list).
    pub backend_request: Mut<Option<BackendRequest>>,

    pub(crate) pid: Mut<u64>,
    pub(crate) crit_sig_source: Mut<Option<EventSource>>,
    pub(crate) original_nofile: Mut<Option<rustix::process::Rlimit>>,
    pub(crate) watchdog_write_fd: Mut<FileDescriptor>,
    /// The session lock manager's lock and unlock listeners (set in
    /// `init_server`).
    pub(crate) listeners: Mut<CompositorListeners>,
}

impl Object for Compositor {
    fn destructor(&self) {
        if !self.is_shutting_down.get() && !self.only_config_verification.get() {
            self.cleanup();
        }
    }
}
hyperwm_utils::impl_castable!(Compositor);

/// Handles the crit signal.
fn handle_crit_signal(signo: i32) -> i32 {
    log!(Debug, "HyperWM received signal {}", signo);

    if signo == libc::SIGTERM || signo == libc::SIGINT || signo == libc::SIGKILL {
        G_COMPOSITOR.pin().stop_compositor();
    }

    0
}

/// The SIGALRM handler of the crash signal handler: kill the program if
/// the crash-reporter is caught in a deadlock.
extern "C" fn handle_crash_reporter_timeout(_: libc::c_int) {
    let msg = b"\nCrashReporter exceeded timeout, forcefully exiting\n";
    // SAFETY: write(2) and abort(3) are async-signal-safe.
    unsafe {
        let _ = libc::write(2, msg.as_ptr().cast(), msg.len());
        libc::abort();
    }
}

/// Handles the unrecoverable signal.
extern "C" fn handle_unrecoverable_signal(sig: libc::c_int) {
    // SAFETY: signal(2) and alarm(2) are async-signal-safe.
    unsafe {
        // remove our handlers
        libc::signal(libc::SIGABRT, libc::SIG_DFL);
        libc::signal(libc::SIGSEGV, libc::SIG_DFL);

        // Kill the program if the crash-reporter is caught in a deadlock.
        libc::signal(
            libc::SIGALRM,
            handle_crash_reporter_timeout as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
        libc::alarm(15);
    }

    crate::debug::crash::crash_reporter::create_and_save_crash(sig);

    std::process::abort();
}

/// The SIGUSR1 handler. Rust cannot unwind out of a signal handler, so the handler only keeps SIGUSR1 from terminating the process.
extern "C" fn handle_user_signal(_sig: libc::c_int) {}

/// Installs `handler` for `sig` (`signal(sig, handler)`).
fn set_signal_handler(sig: libc::c_int, handler: extern "C" fn(libc::c_int)) {
    // SAFETY: the handlers only call async-signal-safe functions (or abort).
    unsafe {
        libc::signal(sig, handler as libc::sighandler_t);
    }
}

/// `signal(sig, SIG_DFL)` / `signal(sig, SIG_IGN)`.
fn set_signal_disposition(sig: libc::c_int, disposition: libc::sighandler_t) {
    // SAFETY: restoring a default disposition.
    unsafe {
        libc::signal(sig, disposition);
    }
}

/// `setenv(name, value, 1)`.
pub(crate) fn set_env(name: &str, value: &str) {
    // SAFETY: the environment is mutated from the main thread during startup
    // and shutdown only.
    unsafe { std::env::set_var(name, value) }
}

/// `unsetenv(name)`.
pub(crate) fn unset_env(name: &str) {
    // SAFETY: see `set_env`.
    unsafe { std::env::remove_var(name) }
}

// The compositor's session glue narrows to HyperDE's role
// (docs/ARCHITECTURE.md section 6): in a HyperDE session (HyperDE gives its
// compositor `HYPERDE_SOCKET`), HyperDE sets the bus's activation environment
// from the environment HyperWM reports, without systemd, so the compositor
// does not run dbus-update-activation-environment itself.
/// Whether HyperDE runs the session and keeps the bus's activation
/// environment.
pub(crate) fn session_manages_activation_environment() -> bool {
    std::env::var_os("HYPERDE_SOCKET").is_some_and(|v| !v.is_empty())
}

thread_local! {
    static PENDING_OUTPUTS: RefCell<Vec<Sp<dyn IOutput>>> = const { RefCell::new(Vec::new()) };
}

/// The display's global filter: which globals a client may see (public so
/// that tests install it as the display's filter).
pub fn filter_globals(client: &Client, global: &Global) -> bool {
    // The wl_output of a kiosk output is for its own clients only, and those clients are sandboxed as security-context clients are (docs/KIOSK.md sections 3 and 4)
    if !crate::kiosk::kiosk_manager::client_sees_global(client, global) {
        return false;
    }

    let kiosk_client = crate::kiosk::kiosk_manager::kiosk_output_of_client(client).is_some();
    if !is_client_sandboxed(client) && !kiosk_client {
        return true;
    }

    // A kiosk program may have layer surfaces, on its kiosk output (docs/KIOSK.md section 3); no other client of a sandbox does
    if kiosk_client
        && crate::protocols::layer_shell::PROTO_LAYER_SHELL
            .try_pin()
            .and_then(|p| crate::protocols::wayland_protocol::IWaylandProtocol::get_global(&*p))
            .as_ref()
            == Some(global)
    {
        return true;
    }

    !G_PROTOCOL_MANAGER.valid() || !G_PROTOCOL_MANAGER.pin().is_global_privileged(global)
}

/// Returns whether it is client sandboxed.
fn is_client_sandboxed(client: &Client) -> bool {
    crate::protocols::security_context::PROTO_SECURITY_CONTEXT
        .pin()
        .is_client_sandboxed(client)
}

/// A random integer in `[0, max]`, drawn from std's randomly seeded SipHash
/// (seeded from the OS); only the range of the distribution is observable.
fn random_up_to(max: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher};

    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
    );
    let z = hasher.finish();
    if max == u64::MAX { z } else { z % (max + 1) }
}

impl Compositor {
    /// Sets the watchdog fd.
    pub fn set_watchdog_fd(&self, fd: i32) -> bool {
        // SAFETY: main hands over the watchdog descriptor start-hyperwm passed (or an invalid one).
        self.watchdog_write_fd
            .set(unsafe { FileDescriptor::from_raw(fd) });
        let flags = self.watchdog_write_fd.borrow().get_flags();
        self.watchdog_write_fd
            .borrow_mut()
            .set_flags(flags | libc::FD_CLOEXEC);
        let fd = self.watchdog_write_fd.borrow();
        fd.is_valid() && !fd.is_closed()
    }

    /// Writes the watchdog fd.
    pub fn write_watchdog_fd(&self, msg: String) -> bool {
        if !self.watchdog_write_fd.borrow().is_valid() {
            return false;
        }
        let mut str_ = msg;
        str_.push('\n');
        let raw = self.watchdog_write_fd.borrow().get();
        // SAFETY: writing a byte buffer to a descriptor we hold.
        let w = unsafe { libc::write(raw, str_.as_ptr().cast(), str_.len()) };
        w >= 0
    }

    pub fn bump_nofile(&self) {
        let original = rustix::process::getrlimit(rustix::process::Resource::Nofile);
        log!(
            Debug,
            "Old rlimit: soft -> {}, hard -> {}",
            rlim_str(original.current),
            rlim_str(original.maximum)
        );
        // rustix's getrlimit cannot fail (it aborts on the impossible error), so there is no "Failed to get NOFILE rlimits" branch.
        self.original_nofile.set(Some(original));

        let mut new_limit = original;

        new_limit.current = new_limit.maximum;

        if rustix::process::setrlimit(rustix::process::Resource::Nofile, new_limit).is_err() {
            log!(Err, "Failed bumping NOFILE limits higher");
            // Nothing to restore later.
            self.original_nofile.set(None);
            return;
        }

        let new_limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
        log!(
            Debug,
            "New rlimit: soft -> {}, hard -> {}",
            rlim_str(new_limit.current),
            rlim_str(new_limit.maximum)
        );
    }

    /// Restores the nofile.
    pub fn restore_nofile(&self) {
        // Nothing to restore when the limit was not bumped.
        let Some(original) = self.original_nofile.get() else {
            return;
        };
        if original.maximum == Some(0) {
            return;
        }

        if rustix::process::setrlimit(rustix::process::Resource::Nofile, original).is_err() {
            log!(Err, "Failed restoring NOFILE limits");
        }
    }

    pub fn supports_drm_syncobj_timeline(&self) -> bool {
        self.drm.borrow().syncobj_support || self.drm_render_node.borrow().syncobj_support
    }

    /// Sets the malloc threshold.
    fn set_malloc_threshold(&self) {
        // mallopt(M_TRIM_THRESHOLD, 6 * PAGESIZE) is glibc-only; no-op (docs/CONVENTIONS.md, section 14).
    }

    /// Creates the compositor (`only_config` creates a bare instance for
    /// configuration verification). Panics where [`Compositor::try_new`]
    /// returns an error.
    pub fn new(only_config: bool) -> Compositor {
        match Compositor::try_new(only_config) {
            Ok(c) => c,
            Err(e) => panic!("{e}"),
        }
    }

    /// Creates the compositor (`only_config` creates a bare instance for
    /// configuration verification), returning a startup failure as `Err`.
    pub fn try_new(only_config: bool) -> Result<Compositor, String> {
        let s = Compositor {
            wl_display: Mut::new(None),
            wl_event_loop: Mut::new(None),
            drm: Mut::new(DrmInfo::default()),
            drm_render_node: Mut::new(DrmInfo::default()),
            initialized: Mut::new(false),
            safe_mode: Mut::new(false),
            start_locked: Mut::new(false),
            backend: Mut::new(Sp::null()),
            runtime_root: Mut::new(String::new()),
            wl_display_socket: Mut::new(String::new()),
            instance_signature: Mut::new(String::new()),
            instance_path: Mut::new(String::new()),
            start_locked_command: Mut::new(String::new()),
            session_active: Mut::new(true),
            dpms_state_on: Mut::new(true),
            is_shutting_down: Mut::new(false),
            final_requests: Mut::new(false),
            desktop_env_set: Mut::new(false),
            wants_xwayland: Mut::new(true),
            only_config_verification: Mut::new(only_config),
            sd_session_target: Mut::new(false),
            explicit_config_path: Mut::new(String::new()),
            embedded_shell: Mut::new(None),
            backend_request: Mut::new(None),
            pid: Mut::new(u64::from(
                rustix::process::getpid().as_raw_nonzero().get() as u32
            )),
            crit_sig_source: Mut::new(None),
            original_nofile: Mut::new(None),
            watchdog_write_fd: Mut::new(FileDescriptor::new()),
            listeners: Mut::new(CompositorListeners::default()),
        };

        if only_config {
            return Ok(s);
        }

        s.set_malloc_threshold();

        let xdg_runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok();
        s.runtime_root.set(format!(
            "{}/hyperwm",
            xdg_runtime_dir.as_deref().unwrap_or("")
        ));

        if s.runtime_root.borrow().starts_with("/hyperwm") {
            println!("Bailing out, $XDG_RUNTIME_DIR is invalid");
            return Err("Compositor() failed".to_string());
        }

        if !s.runtime_root.borrow().starts_with("/run/user") {
            println!("[!!WARNING!!] XDG_RUNTIME_DIR looks non-standard. Proceeding anyways...");
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        s.instance_signature.set(format!(
            "{}_{}_{}",
            crate::version::GIT_COMMIT_HASH,
            now,
            random_up_to(i32::MAX as u64)
        ));

        set_env("HYPERWM_INSTANCE_SIGNATURE", &s.instance_signature.get());

        let root = s.runtime_root.get();
        let root_path = std::path::Path::new(&root);
        if !root_path.exists() {
            let _ = rustix::fs::mkdir(root_path, rustix::fs::Mode::RWXU);
        } else if !root_path.is_dir() {
            println!("Bailing out, {root} is not a directory");
            return Err("Compositor() failed".to_string());
        }

        s.instance_path
            .set(format!("{}/{}", root, s.instance_signature.get()));

        let instance_path = s.instance_path.get();
        if std::path::Path::new(&instance_path).exists() {
            println!("Bailing out, {instance_path} exists??");
            return Err("Compositor() failed".to_string());
        }

        if rustix::fs::mkdir(instance_path.as_str(), rustix::fs::Mode::RWXU).is_err() {
            println!("Bailing out, couldn't create {instance_path}");
            return Err("Compositor() failed".to_string());
        }

        crate::debug::log::logger::logger().init_is(&instance_path);

        s.bump_nofile();

        Ok(s)
    }

    /// The wl display, which must be set.
    pub fn display(&self) -> Display {
        self.wl_display
            .get()
            .expect("the compositor has no Wayland display")
    }

    /// The wl event loop, which must be set.
    pub fn event_loop(&self) -> EventLoop {
        self.wl_event_loop
            .get()
            .expect("the compositor has no Wayland event loop")
    }

    /// Inits the server.
    pub fn init_server(&self, socket_name: String, socket_fd: i32) {
        if self.only_config_verification.get() {
            crate::keybinds::manager::ensure_mgr();
            crate::animation::animation_manager::mgr();
            crate::config::config_manager::init_config_manager();
            crate::config::config_manager::mgr()
                .expect("the config manager is not set")
                .init();

            println!(
                "\n\n======== Config parsing result:\n\n{}",
                crate::config::config_manager::mgr()
                    .expect("the config manager is not set")
                    .verify()
            );
            return;
        }

        let display = match Display::create() {
            Ok(d) => d,
            Err(e) => panic!("wl_display_create failed: {e}"),
        };
        self.wl_display.set(Some(display.clone()));

        display.set_global_filter(Some(Rc::new(filter_globals)));

        let event_loop = display.get_event_loop();
        self.wl_event_loop.set(Some(event_loop.clone()));

        // register crit signal handler
        self.crit_sig_source.set(
            event_loop
                .add_signal(libc::SIGTERM, handle_crit_signal)
                .ok(),
        );

        if !env::env_enabled("HYPERWM_NO_CRASHREPORTER") {
            set_signal_handler(libc::SIGSEGV, handle_unrecoverable_signal);
            set_signal_handler(libc::SIGABRT, handle_unrecoverable_signal);
            // Rust panics are reported by the crash reporter's panic hook, installed with the signal handlers.
            crate::debug::crash::crash_reporter::install_panic_hook();
        }
        set_signal_handler(libc::SIGUSR1, handle_user_signal);

        self.init_managers(ManagersInitStage::Priority);

        crate::debug::log::logger::logger().init_callbacks();

        // set the buffer size to 1MB to avoid disconnects due to an app hanging for a short while
        display.set_default_max_buffer_size(1024 * 1024);

        let request = self.backend_request.get();
        let mut options = request
            .as_ref()
            .map(|r| r.options.clone())
            .unwrap_or_default();
        if options.log_connection.is_null() {
            let logger = crate::debug::log::logger::logger();
            let mut conn = LoggerConnection::new(logger.utils_logger());
            conn.set_log_level(crate::debug::log::logger::levels::Debug);
            conn.set_name("backend");
            options.log_connection = make_shared(Mut::new(conn));
        }

        // headless only: no seat session, no DRM device and no nested Wayland
        // backend; a backend request (an embedder or a test) takes precedence
        let headless_only = request.is_none() && headless_only_requested();
        if headless_only {
            log!(
                Debug,
                "{}: using the headless backend only",
                HEADLESS_ONLY_ENV
            );
        }

        let implementations = match &request {
            Some(r) => r.implementations.clone(),
            None if headless_only => vec![BackendImplementationOptions {
                backend_type: BackendType::Headless,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            None => vec![
                BackendImplementationOptions {
                    backend_type: BackendType::Headless,
                    backend_request_mode: BackendRequestMode::Mandatory,
                },
                BackendImplementationOptions {
                    backend_type: BackendType::Drm,
                    backend_request_mode: BackendRequestMode::IfAvailable,
                },
                BackendImplementationOptions {
                    backend_type: BackendType::Wayland,
                    backend_request_mode: BackendRequestMode::Fallback,
                },
            ],
        };

        self.backend
            .set(Backend::create(&implementations, &options));

        if !self.backend.valid() {
            log!(
                Crit,
                "The backend was null! This usually means the backend could not find a GPU or encountered some issues. Make sure you're running either on a tty or on a Wayland session, NOT an X11 one."
            );
            panic!("Backend::create() failed!");
        }

        if let Some(allocator) = request.as_ref().and_then(|r| r.primary_allocator.clone()) {
            let backend = self.backend.get();
            backend
                .primary_allocator
                .set(allocator(backend.downgrade()));
        }

        // headless only: the backend creates its primary allocator only for a
        // DRM device, so the headless outputs get the headless allocator
        // (Vulkan images without a DRM node); without it the backend refuses
        // to start below
        if headless_only && !self.backend.pin().primary_allocator.valid() {
            let backend = self.backend.get();
            let allocator = HeadlessAllocator::create(backend.downgrade());
            if allocator.valid() {
                backend
                    .primary_allocator
                    .set(hyperwm_utils::upcast!(allocator, dyn IAllocator));
            } else {
                log!(
                    Crit,
                    "{}: no Vulkan device can allocate buffers for headless outputs",
                    HEADLESS_ONLY_ENV
                );
            }
        }

        self.init_all_signals();

        if !self.backend.pin().start() {
            log!(
                Crit,
                "The backend couldn't start! This usually means the backend could not find a GPU or encountered some issues. Make sure you're running either on a tty or on a Wayland session, NOT an X11 one."
            );
            panic!("Backend::create() failed!");
        }

        self.initialized.set(true);

        log!(
            Debug,
            "Instance Signature: {}",
            self.instance_signature.get()
        );
        log!(Debug, "Runtime directory: {}", self.instance_path.get());
        log!(Debug, "HyperWM PID: {}", self.pid.get());
        log!(Debug, "===== SYSTEM INFO: =====");
        log!(Debug, "{}", crate::helpers::system_info::get_system_info());
        log!(Debug, "========================");
        log!(Debug, "\n\n"); // pad

        self.drm.borrow_mut().fd = self.backend.pin().drm_fd();
        log!(Debug, "Running on DRMFD: {}", self.drm.borrow().fd);

        self.drm_render_node.borrow_mut().fd = self.backend.pin().drm_render_node_fd();
        log!(
            Debug,
            "Using RENDERNODEFD: {}",
            self.drm_render_node.borrow().fd
        );

        let sync_obj_support = |fd: i32| -> bool {
            if fd < 0 {
                return false;
            }

            // SAFETY: the backend owns the descriptor for its lifetime.
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
            matches!(
                hyperwm_drm::drm_get_cap(fd, hyperwm_drm::DRM_CAP_SYNCOBJ_TIMELINE),
                Ok(cap) if cap != 0
            )
        };

        let drm_fd = self.drm.borrow().fd;
        self.drm.borrow_mut().syncobj_support = sync_obj_support(drm_fd);
        log!(
            Debug,
            "DRM DisplayNode syncobj timeline support: {}",
            if self.drm.borrow().syncobj_support {
                "yes"
            } else {
                "no"
            }
        );

        let render_fd = self.drm_render_node.borrow().fd;
        self.drm_render_node.borrow_mut().syncobj_support = sync_obj_support(render_fd);
        log!(
            Debug,
            "DRM RenderNode syncobj timeline support: {}",
            if self.drm_render_node.borrow().syncobj_support {
                "yes"
            } else {
                "no"
            }
        );

        if !self.drm.borrow().syncobj_support && !self.drm_render_node.borrow().syncobj_support {
            log!(Debug, "DRM no syncobj support, disabling explicit sync");
        }

        if !socket_name.is_empty() && socket_fd != -1 {
            // SAFETY: main.rs checked that the descriptor is open; the display takes it over.
            let owned =
                unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(socket_fd) };
            // SAFETY: fcntl on the descriptor handed over by the parent.
            unsafe {
                libc::fcntl(socket_fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            let retval = display.add_socket_fd(owned);
            match retval {
                Ok(()) => {
                    self.wl_display_socket.set(socket_name.clone());
                    log!(
                        Debug,
                        "wl_display_add_socket_fd for {} succeeded with {}",
                        socket_name,
                        0
                    );
                }
                Err(_) => log!(
                    Warn,
                    "wl_display_add_socket_fd for {} returned {}: skipping",
                    socket_name,
                    -1
                ),
            }
        } else {
            // get socket, avoid using 0
            for candidate in 1..=32 {
                let candidatestr = format!("wayland-{candidate}");
                let retval = display.add_socket(Some(&candidatestr));
                if retval.is_ok() {
                    self.wl_display_socket.set(candidatestr.clone());
                    log!(
                        Debug,
                        "wl_display_add_socket for {} succeeded with {}",
                        candidatestr,
                        0
                    );
                    break;
                } else {
                    log!(
                        Warn,
                        "wl_display_add_socket for {} returned {}: skipping candidate {}",
                        candidatestr,
                        -1,
                        candidate
                    );
                }
            }
        }

        if self.wl_display_socket.borrow().is_empty() {
            log!(
                Warn,
                "All candidates failed, trying wl_display_add_socket_auto"
            );
            if let Ok(socketstr) = display.add_socket_auto() {
                self.wl_display_socket.set(socketstr);
            }
        }

        if self.wl_display_socket.borrow().is_empty() {
            log!(Crit, "The Wayland display socket is NULL!");
            panic!(
                "The Wayland display socket was null! (wl_display_add_socket and wl_display_add_socket_auto failed)"
            );
        }

        set_env("WAYLAND_DISPLAY", &self.wl_display_socket.get());
        if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
            set_env("XDG_CURRENT_DESKTOP", "HyperWM");
            self.desktop_env_set.set(true);
        }

        self.init_managers(ManagersInitStage::BasicInit);

        self.init_managers(ManagersInitStage::Late);

        {
            use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;

            thread_local! {
                /// How many times the lock listener ran.
                static LOCK_COUNT: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
            }

            let lock_listener = G_SESSION_LOCK_MANAGER.pin().events.lock.listen(|_| {
                let Some(this) = G_COMPOSITOR.try_pin() else {
                    return;
                };
                // The count avoids triggering the condition on the initial forced lock
                if this.start_locked.get() && LOCK_COUNT.with(|c| c.get()) >= 1 {
                    // Lock manager has taken over
                    this.start_locked.set(false);
                    this.start_locked_command.borrow_mut().clear();
                }
                LOCK_COUNT.with(|c| c.set(c.get() + 1));
                this.write_watchdog_fd("lock".to_string());
            });
            self.listeners.borrow_mut().lock = lock_listener;

            let unlock_listener = G_SESSION_LOCK_MANAGER.pin().events.unlock.listen(|_| {
                let Some(this) = G_COMPOSITOR.try_pin() else {
                    return;
                };
                this.start_locked.set(false);
                this.write_watchdog_fd("unlock".to_string());
            });
            self.listeners.borrow_mut().unlock = unlock_listener;
        }

        if self.start_locked.get() {
            crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER
                .pin()
                .force_lock();

            if !self.start_locked_command.borrow().is_empty() {
                crate::config::supplementary::executor::executor::executor()
                    .pin()
                    .spawn(&self.start_locked_command.get());
            }
        }

        let pending = PENDING_OUTPUTS.with(|p| std::mem::take(&mut *p.borrow_mut()));
        for o in &pending {
            crate::state::monitor_state::monitor_state().add_output(o.clone());
        }
        drop(pending);
    }

    /// Inits the all signals.
    fn init_all_signals(&self) {
        let backend = self.backend.get();

        backend.events.new_output.listen_static(|output| {
            log!(
                Debug,
                "New backend output with name {}",
                output.output_base().name.get()
            );
            let initialized = G_COMPOSITOR.try_pin().is_some_and(|c| c.initialized.get());
            if initialized {
                crate::state::monitor_state::monitor_state().add_output(output.clone());
            } else {
                PENDING_OUTPUTS.with(|p| p.borrow_mut().push(output.clone()));
            }
        });

        backend.events.new_pointer.listen_static(|dev| {
            log!(Debug, "New backend pointer with name {}", dev.get_name());
            let im = crate::managers::input::input_manager::G_INPUT_MANAGER.pin();
            im.new_backend_mouse(dev.clone());
            im.update_capabilities();
        });

        backend.events.new_keyboard.listen_static(|dev| {
            log!(Debug, "New backend keyboard with name {}", dev.get_name());
            let im = crate::managers::input::input_manager::G_INPUT_MANAGER.pin();
            im.new_backend_keyboard(dev.clone());
            im.update_capabilities();
        });

        backend.events.new_touch.listen_static(|dev| {
            log!(Debug, "New backend touch with name {}", dev.get_name());
            let im = crate::managers::input::input_manager::G_INPUT_MANAGER.pin();
            im.new_touch_device(dev.clone());
            im.update_capabilities();
        });

        backend.events.new_switch.listen_static(|dev| {
            log!(Debug, "New backend switch with name {}", dev.get_name());
            crate::managers::input::input_manager::G_INPUT_MANAGER
                .pin()
                .new_switch(dev.clone());
        });

        backend.events.new_tablet.listen_static(|dev| {
            log!(Debug, "New backend tablet with name {}", dev.get_name());
            crate::managers::input::input_manager::G_INPUT_MANAGER
                .pin()
                .new_tablet(dev.clone());
        });

        backend.events.new_tablet_pad.listen_static(|dev| {
            log!(Debug, "New backend tablet pad with name {}", dev.get_name());
            crate::managers::input::input_manager::G_INPUT_MANAGER
                .pin()
                .new_tablet_pad(dev.clone());
        });

        if backend.has_session() {
            backend
                .session
                .pin()
                .events
                .change_active
                .listen_static(|_| {
                    let Some(this) = G_COMPOSITOR.try_pin() else {
                        return;
                    };
                    if this.backend.pin().session.pin().active.get() {
                        log!(Debug, "Session got activated!");

                        this.session_active.set(true);

                        // Reset animation tick state to avoid stale timer issues after suspend/wake
                        if let Some(mgr) = crate::animation::animation_manager::mgr().try_pin() {
                            mgr.reset_tick_state();
                        }

                        for m in crate::state::monitor_state_tracker::IMonitorStateTracker::monitors(
                            &*crate::state::monitor_state::monitor_state(),
                        ) {
                            m.active_monitor_rule.set(Default::default()); // rules were lost
                        }

                        crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr()
                            .pin()
                            .schedule_reload();
                        crate::pointer::cursor::cursor_manager::mgr()
                            .pin()
                            .sync_gsettings();
                    } else {
                        log!(Debug, "Session got deactivated!");

                        this.session_active.set(false);
                    }
                });
        }
    }

    /// Removes the all signals.
    fn remove_all_signals(&self) {}

    fn clean_environment(&self) {
        // in compositor constructor
        unset_env("WAYLAND_DISPLAY");
        // in `start_compositor`
        unset_env("HYPERWM_INSTANCE_SIGNATURE");

        // in main
        unset_env("HYPERWM_CMD");
        unset_env("XDG_BACKEND");
        if self.desktop_env_set.get() {
            unset_env("XDG_CURRENT_DESKTOP");
        }

        if self.backend.pin().has_session()
            && !env::env_enabled("HYPERWM_NO_SD_VARS")
            && std::env::var_os("MANAGERPID").is_none()
            && !session_manages_activation_environment()
        {
            let cmd = "dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP HYPERWM_INSTANCE_SIGNATURE QT_QPA_PLATFORMTHEME PATH XDG_DATA_DIRS";
            crate::config::supplementary::executor::executor::executor()
                .pin()
                .spawn(cmd);
        }
    }

    /// Stops the compositor.
    pub fn stop_compositor(&self) {
        log!(Debug, "HyperWM is stopping!");

        // this stops the wayland loop, wl_display_run
        self.display().terminate();
        self.is_shutting_down.set(true);
    }

    /// `cleanup`.
    pub fn cleanup(&self) {
        let Some(display) = self.wl_display.get() else {
            return;
        };

        self.write_watchdog_fd("end".to_string());

        set_signal_disposition(libc::SIGABRT, libc::SIG_DFL);
        set_signal_disposition(libc::SIGSEGV, libc::SIG_DFL);

        self.remove_lock_file();

        self.is_shutting_down.set(true);

        if crate::helpers::sd_daemon::sd_booted() > 0 && !env::env_enabled("HYPERWM_NO_SD_NOTIFY") {
            // SAFETY: the environment is not unset (unset_environment = 0).
            unsafe { crate::helpers::sd_daemon::sd_notify(false, "STOPPING=1") };
        }

        self.clean_environment();

        if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
            renderer.context().pass.clear();
        }

        // Stop the embedded shell while the compositor is still in a normal
        // working state (docs/ARCHITECTURE.md, section 2).
        // The factory's last reference is the embed manager's, which stop_shell drops as shell code.
        let factory = self.embedded_shell.take();
        if crate::embed::isolation::run_isolated(move || drop(factory)).is_none() {
            log!(Err, "cleanup: dropping the shell factory panicked");
        }
        crate::embed::registration::stop_shell();

        // The programs on kiosk outputs stop and their sockets close with the compositor (docs/KIOSK.md section 4).
        crate::kiosk::kiosk_manager::G_KIOSK_MANAGER.reset();

        crate::state::workspace::state::state().clear();
        crate::desktop::state::window_state::window_state().clear();
        crate::desktop::state::layer_state::layer_state().clear();
        crate::desktop::state::fading_out_state::fading_out_state().clear();
        crate::desktop::state::other_view_state::other_view_state().clear();

        // Guarded, so that a cleanup after a startup that aborted before the device existed does not dereference it.
        if let Some(vulkan) = crate::render::vulkan::G_VULKAN.try_pin() {
            use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
            for m in crate::state::monitor_state::monitor_state().monitors() {
                vulkan.destroy_monitor_resources(m.downgrade());
            }
        }

        crate::xwayland::xwayland::G_XWAYLAND.reset();

        display.destroy_clients();

        crate::state::monitor_state::monitor_state().finish();
        crate::state::fallback_state::reset_fallback_state();
        crate::state::monitor_state::reset_monitor_state();

        self.remove_all_signals();

        // Home and the background state, before the overview (docs/HOME.md, docs/BACKGROUND.md).
        crate::home::home_manager::G_HOME_MANAGER.reset();
        crate::home::hidden_state::clear();
        crate::home::background::reset();
        crate::home::launch::reset();
        // The overview, before the managers it reads (docs/OVERVIEW.md section 12.4.7).
        crate::overview::manager::G_OVERVIEW_MANAGER.reset();
        // The managers that took over HyperDE's session script.
        crate::managers::per_monitor_workspaces::G_PER_MONITOR_WORKSPACES.reset();
        crate::managers::rotation_manager::G_ROTATION_MANAGER.reset();
        crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER.reset();
        crate::managers::power_button_manager::G_POWER_BUTTON_MANAGER.reset();
        // The gesture recognition, before the input manager (docs/DESKTOP.md section 4.13).
        crate::managers::input::gesture_recognition::G_GESTURE_RECOGNITION.reset();
        crate::managers::input::trackpad::gestures::close_gesture::clear_close_timers();
        if let Some(swipe) =
            crate::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe()
                .try_pin()
        {
            swipe.abandon();
        }
        crate::managers::input::input_manager::G_INPUT_MANAGER.reset();
        crate::managers::permissions::dynamic_permission_manager::G_DYNAMIC_PERMISSION_MANAGER
            .reset();
        crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER.reset();
        crate::pointer::cursor::cursor_manager::mgr().reset();
        // Drop the embedded shell's manager (the shell was stopped above).
        crate::embed::registration::G_EMBED_MANAGER.reset();
        crate::notification::notification_overlay::overlay().reset();
        crate::debug::overlay::overlay().reset();
        crate::ipc::s2::s2::sock().reset();
        crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER.reset();
        // The screenshare manager goes right before the renderer it needs.
        crate::managers::screenshare::screenshare_manager::G_SCREENSHARE_MANAGER.reset();
        crate::render::renderer::G_RENDERER.reset();
        G_PROTOCOL_MANAGER.reset();
        crate::render::vulkan::G_VULKAN.reset();
        // The shader modules are compiled at build time and embedded (render::shader_loader), so there is no loader object to destroy.
        crate::keybinds::manager::mgr().reset();
        // The hotkey manager is reset with the keybind manager it consults.
        crate::hotkeys::manager::reset_mgr();
        crate::config::config_manager::set_mgr(hyperwm_utils::memory::Up::null());
        crate::layout::layout_manager::G_LAYOUT_MANAGER.reset();
        crate::error_overlay::overlay::overlay().reset();
        crate::managers::xwayland_manager::G_XWAYLAND_MANAGER.reset();
        crate::pointer::pointer_manager::mgr().reset();
        crate::managers::seat_manager::G_SEAT_MANAGER.reset();
        crate::ipc::s1::s1::sock().reset();
        G_EVENT_LOOP_MANAGER.reset();
        crate::managers::anr_manager::G_ANR_MANAGER.reset();
        // The configuration files' watcher belongs to the config manager (reset above).
        crate::render::async_resource_gatherer::G_ASYNC_RESOURCE_GATHERER.reset();

        if self.backend.valid() {
            self.backend.reset();
        }

        if let Some(source) = self.crit_sig_source.take() {
            source.remove();
        }

        // this frees all wayland resources, including sockets
        display.destroy();
    }

    /// Inits the managers.
    fn init_managers(&self, stage: ManagersInitStage) {
        match stage {
            ManagersInitStage::Priority => {
                log!(Debug, "Creating the EventLoopManager!");
                let display = self.display();
                let event_loop = self.event_loop();
                G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
                    EventLoopManager::new(this, &display, &event_loop)
                }));

                log!(Debug, "Creating the KeybindManager!");
                // The keybind manager is created once per process; its dispatchers
                // are the built-ins of the dispatcher registry, registered on
                // the first start of this thread's compositor.
                {
                    use crate::config::dispatchers::registry::{DispatcherOrigin, registry};
                    let registry = registry();
                    let registered = registry
                        .names()
                        .iter()
                        .any(|name| registry.origin(name) == Some(DispatcherOrigin::Builtin));
                    if !registered {
                        crate::config::dispatchers::builtins::register_builtins(&registry);
                    }
                }
                crate::keybinds::manager::ensure_mgr();

                log!(Debug, "Creating the AnimationManager!");
                crate::animation::animation_manager::mgr();

                log!(Debug, "Creating the DynamicPermissionManager!");
                crate::managers::permissions::dynamic_permission_manager::G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(
                    crate::managers::permissions::dynamic_permission_manager::DynamicPermissionManager::new(),
                ));

                log!(Debug, "Creating the MonitorState!");
                crate::state::monitor_state::monitor_state();

                log!(Debug, "Creating the WorkspaceState!");
                crate::state::workspace::state::state();

                log!(Debug, "Creating the ConfigManager!");
                if !crate::config::config_manager::init_config_manager() {
                    std::process::exit(1);
                }

                log!(Debug, "Creating the Error Overlay!");
                crate::error_overlay::overlay::overlay();

                log!(Debug, "Creating the LayoutManager!");
                crate::layout::layout_manager::G_LAYOUT_MANAGER.set(make_unique(
                    crate::layout::layout_manager::LayoutManager::new(),
                ));

                log!(Debug, "Creating the TokenManager!");
                crate::managers::token_manager::G_TOKEN_MANAGER.set(make_unique(
                    crate::managers::token_manager::TokenManager::default(),
                ));

                // The event socket is created here, at startup.
                crate::ipc::s2::s2::sock().set(crate::ipc::s2::s2::Socket2::create());

                // create executor
                crate::config::supplementary::executor::executor::executor();

                crate::config::config_manager::mgr()
                    .expect("the config manager is not set")
                    .init();

                log!(Debug, "Creating the PointerManager!");
                crate::pointer::pointer_manager::mgr().set(
                    hyperwm_utils::memory::make_unique_cyclic(
                        crate::pointer::pointer_manager::PointerManager::new,
                    ),
                );

                log!(Debug, "Creating the AsyncResourceGatherer!");
                crate::render::async_resource_gatherer::G_ASYNC_RESOURCE_GATHERER.set(make_unique(
                    crate::render::async_resource_gatherer::AsyncResourceGatherer::new(),
                ));
            }
            ManagersInitStage::BasicInit => {
                log!(Debug, "Creating the VulkanImpl!");
                // `VulkanImpl::new` returns the message when the device cannot be set up, and startup aborts with it.
                match crate::render::vulkan::VulkanImpl::new() {
                    Ok(vulkan) => crate::render::vulkan::G_VULKAN.set(make_unique(vulkan)),
                    Err(message) => crate::rassert!(false, "{}", message),
                }

                log!(Debug, "Creating the Renderer!");
                crate::render::renderer::G_RENDERER.set(make_unique(
                    crate::render::renderer::Renderer::new(hyperwm_utils::upcast!(
                        make_unique(crate::render::vk_renderer::VkRenderer::new()),
                        dyn crate::render::renderer::IRendererImpl
                    )),
                ));

                // The screenshare manager needs the renderer and is created right after it.
                log!(Debug, "Starting ScreenshareManager");
                crate::managers::screenshare::screenshare_manager::G_SCREENSHARE_MANAGER.set(
                    make_unique(
                        crate::managers::screenshare::screenshare_manager::ScreenshareManager::new(
                        ),
                    ),
                );

                log!(Debug, "Creating the ProtocolManager!");
                G_PROTOCOL_MANAGER.set(make_unique(ProtocolManager::new()));

                log!(Debug, "Creating the SeatManager!");
                crate::managers::seat_manager::G_SEAT_MANAGER.set(make_unique(
                    crate::managers::seat_manager::SeatManager::new(),
                ));

                log!(Debug, "Creating the SessionLockManager!");
                crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER
                    .set(crate::managers::session_lock_manager::SessionLockManager::create());

                // init focus state els
                crate::desktop::history::window_history_tracker::window_tracker();
                crate::desktop::history::workspace_history_tracker::workspace_tracker();

                // init states
                crate::desktop::state::window_state::window_state();
                crate::desktop::state::layer_state::layer_state();
                crate::desktop::state::fading_out_state::fading_out_state();
                crate::desktop::state::other_view_state::other_view_state();
                crate::desktop::state::view_state::view_state();
                crate::state::fallback_state::fallback_state();
            }
            ManagersInitStage::Late => {
                log!(Debug, "Creating Socket1");
                crate::ipc::s1::s1::sock().set(crate::ipc::s1::s1::Socket1::create());

                // The kiosk outputs (docs/KIOSK.md), before the first output appears.
                log!(Debug, "Creating the KioskManager!");
                crate::kiosk::kiosk_manager::G_KIOSK_MANAGER
                    .set(crate::kiosk::kiosk_manager::KioskManager::create());

                log!(Debug, "Creating the InputManager!");
                crate::managers::input::input_manager::G_INPUT_MANAGER
                    .set(crate::managers::input::input_manager::InputManager::create());
                // Hypertk-gestures' recognisers and router (docs/DESKTOP.md section 4.6), created right after the input manager.
                crate::managers::input::gesture_recognition::G_GESTURE_RECOGNITION.set(
                    make_unique(
                        crate::managers::input::gesture_recognition::GestureRecognition::new(),
                    ),
                );
                // What HyperDE's session script did (docs/DESKTOP.md section 4.10), created after the gesture recognition.
                crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER
                    .set(crate::managers::tablet_mode_manager::TabletModeManager::create());
                crate::managers::rotation_manager::G_ROTATION_MANAGER
                    .set(crate::managers::rotation_manager::RotationManager::create());
                crate::managers::power_button_manager::G_POWER_BUTTON_MANAGER
                    .set(crate::managers::power_button_manager::PowerButtonManager::create());
                crate::managers::per_monitor_workspaces::G_PER_MONITOR_WORKSPACES
                    .set(crate::managers::per_monitor_workspaces::PerMonitorWorkspaces::create());
                // The window overview (docs/OVERVIEW.md section 12.4.7), after HyperWM's managers.
                log!(Debug, "Creating the OverviewManager!");
                crate::overview::manager::G_OVERVIEW_MANAGER
                    .set(crate::overview::manager::OverviewManager::create());
                // Home and the background state (docs/HOME.md, docs/BACKGROUND.md), after the overview it follows.
                log!(Debug, "Creating the HomeManager!");
                crate::home::home_manager::G_HOME_MANAGER
                    .set(crate::home::home_manager::HomeManager::create());

                log!(Debug, "Creating the XWaylandManager!");
                crate::managers::xwayland_manager::G_XWAYLAND_MANAGER.set(
                    hyperwm_utils::memory::make_unique(
                        crate::managers::xwayland_manager::XWaylandManager::new(),
                    ),
                );

                log!(Debug, "Creating the Debug Overlay!");
                crate::debug::overlay::overlay();

                log!(Debug, "Creating the NotificationOverlay!");
                crate::notification::notification_overlay::overlay();

                log!(Debug, "Creating the DecorationPositioner!");
                crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER.set(
                    crate::render::decorations::decoration_positioner::DecorationPositioner::create(
                    ),
                );

                log!(Debug, "Creating the CursorManager!");
                crate::pointer::cursor::cursor_manager::mgr().set(
                    hyperwm_utils::memory::make_unique_cyclic(
                        crate::pointer::cursor::cursor_manager::CursorManager::new,
                    ),
                );

                log!(Debug, "Creating the ANRManager!");
                crate::managers::anr_manager::G_ANR_MANAGER
                    .set(crate::managers::anr_manager::AnrManager::create());

                log!(Debug, "Starting XWayland");
                crate::xwayland::xwayland::G_XWAYLAND.set(hyperwm_utils::memory::make_unique(
                    crate::xwayland::xwayland::XWayland::new(self.wants_xwayland.get()),
                ));
            }
        }
    }

    /// Creates the lock file.
    fn create_lock_file(&self) {
        let path = format!("{}/hyperwm.lock", self.instance_path.get());

        let _ = std::fs::write(
            &path,
            format!("{}\n{}\n", self.pid.get(), self.wl_display_socket.get()),
        );
    }

    /// Removes the lock file.
    fn remove_lock_file(&self) {
        let path = format!("{}/hyperwm.lock", self.instance_path.get());

        if std::path::Path::new(&path).exists() {
            let _ = std::fs::remove_file(&path);
        }
    }

    /// Starts the compositor.
    pub fn start_compositor(&self) {
        set_signal_disposition(libc::SIGPIPE, libc::SIG_IGN);

        if
        /* Session-less HyperWM usually means a nest, don't update the env in that case */
        self.backend.pin().has_session()
            /* Activation environment management is not disabled */
            && !env::env_enabled("HYPERWM_NO_SD_VARS")
            /* Being executed under systemd */
            && std::env::var_os("MANAGERPID").is_none()
            && !session_manages_activation_environment()
        {
            let cmd = "dbus-update-activation-environment --systemd WAYLAND_DISPLAY XDG_CURRENT_DESKTOP HYPERWM_INSTANCE_SIGNATURE QT_QPA_PLATFORMTHEME PATH XDG_DATA_DIRS";
            crate::config::supplementary::executor::executor::executor()
                .pin()
                .spawn(cmd);
        }

        log!(
            Debug,
            "Running on WAYLAND_DISPLAY: {}",
            self.wl_display_socket.get()
        );

        crate::render::renderer::G_RENDERER
            .pin()
            .set_cursor_from_name("left_ptr");

        if crate::helpers::sd_daemon::sd_booted() > 0 {
            // tell systemd that we are ready so it can start other bond, following, related units
            if !env::env_enabled("HYPERWM_NO_SD_NOTIFY") {
                // SAFETY: the environment is not unset (unset_environment = 0).
                unsafe { crate::helpers::sd_daemon::sd_notify(false, "READY=1") };
            }
        } else {
            log!(
                Debug,
                "systemd integration is baked in but system itself is not booted à la systemd!"
            );
        }

        self.create_lock_file();

        crate::event::event_bus::bus().events.ready.emit(());

        // The embedded shell (hyper-shell) registers once the compositor is up, with a snapshot of its state.
        if let Some(factory) = self.embedded_shell.get() {
            crate::embed::registration::start_shell(
                factory,
                hyperwm_embed::RestartPolicy::default(),
            );
        }

        if self.watchdog_write_fd.borrow().is_valid() {
            if !self.write_watchdog_fd("init".to_string()) {
                log!(
                    Err,
                    "start_compositor: failed to write to watchdog_write_fd {}: {}",
                    self.watchdog_write_fd.borrow().get(),
                    std::io::Error::last_os_error()
                );
            }
        }

        // This blocks until we are done.
        log!(Debug, "HyperWM is ready, running the event loop!");
        G_EVENT_LOOP_MANAGER.pin().enter_loop();
    }

    /// Parses a window vector argument relative to `relative_to` and returns the resulting position or size.
    pub fn parse_window_vector_args_relative(
        &self,
        args: &str,
        relative_to: &Vector2D,
    ) -> Vector2D {
        if !args.contains(' ') && !args.contains('\t') {
            return *relative_to;
        }

        let pmonitor = crate::desktop::state::focus_state::focus_state().monitor();

        let mut x_is_percent = false;
        let mut y_is_percent = false;
        let mut is_exact = false;

        let var_list = VarList2::new_str(args, 0, 's', true, true);
        let mut x = var_list.get(0).to_string();
        let mut y = var_list.get(1).to_string();

        if x == "exact" {
            x = var_list.get(1).to_string();
            y = var_list.get(2).to_string();
            is_exact = true;
        }

        if x.contains('%') {
            x_is_percent = true;
            x.pop();
        }

        if y.contains('%') {
            y_is_percent = true;
            y.pop();
        }

        if !is_number2(&x, false) || !is_number2(&y, false) {
            log!(Err, "parse_window_vector_args_relative: args not numbers");
            return *relative_to;
        }

        let parse_f = |s: &str| f64::from(str_to_number::<f32>(s).expect("str_to_number::<f32>"));
        let parse_i = |s: &str| str_to_number::<i64>(s).expect("str_to_number::<i64>");

        let (xv, yv): (i32, i32) = if is_exact {
            (
                if x_is_percent {
                    (parse_f(&x) * 0.01 * pmonitor.size.get().x) as i32
                } else {
                    parse_i(&x) as i32
                },
                if y_is_percent {
                    (parse_f(&y) * 0.01 * pmonitor.size.get().y) as i32
                } else {
                    parse_i(&y) as i32
                },
            )
        } else {
            (
                if x_is_percent {
                    ((parse_f(&x) * 0.01 * relative_to.x) + relative_to.x) as i32
                } else {
                    (parse_i(&x) as f64 + relative_to.x) as i32
                },
                if y_is_percent {
                    ((parse_f(&y) * 0.01 * relative_to.y) + relative_to.y) as i32
                } else {
                    (parse_i(&y) as f64 + relative_to.y) as i32
                },
            )
        };

        Vector2D::new(f64::from(xv), f64::from(yv))
    }

    pub fn perform_user_checks(&self) {
        use crate::i18n::engine::{I18nKeys, i18n_engine};
        use crate::notification::notification_overlay::overlay;
        use crate::shared_defs::Icons;
        use hyperwm_config::helpers::color::ColorRgba;

        let pnocheckxdg = ConfigValue::<Integer>::new("misc:disable_xdg_env_checks");
        let pnodialogcheck = ConfigValue::<Integer>::new("misc:disable_dialog_check");
        let pnowatchdog = ConfigValue::<Integer>::new("misc:disable_watchdog_warning");

        if pnocheckxdg.get() == 0 {
            let current_desktop_env = std::env::var("XDG_CURRENT_DESKTOP").ok();
            if !matches!(current_desktop_env.as_deref(), Some("HyperWM" | "HyperDE")) {
                let vars: TranslationVarMap = [(
                    "value".to_string(),
                    current_desktop_env.unwrap_or_else(|| "unset".to_string()),
                )]
                .into_iter()
                .collect();
                overlay().pin().add_notification(
                    &i18n_engine().localize(I18nKeys::NotifExternalXdgDesktop, &vars),
                    &ColorRgba::default(),
                    15000.0,
                    Icons::Warning,
                    13.0,
                );
            }
        }

        if pnodialogcheck.get() == 0 {
            if !crate::helpers::fs::fs_utils::executable_exists_in_path("hyperwm-dialog") {
                overlay().pin().add_notification(
                    &i18n_engine()
                        .localize(I18nKeys::NotifNoDialogHelper, &TranslationVarMap::new()),
                    &ColorRgba::default(),
                    15000.0,
                    Icons::Warning,
                    13.0,
                );
            }
        }

        let failed_assets = crate::render::renderer::G_RENDERER
            .pin()
            .failed_assets_no
            .get();
        if failed_assets > 0 {
            let vars: TranslationVarMap = [("count".to_string(), failed_assets.to_string())]
                .into_iter()
                .collect();
            overlay().pin().add_notification(
                &i18n_engine().localize(I18nKeys::NotifFailedAssets, &vars),
                &ColorRgba::new(1.0, 0.1, 0.1, 1.0),
                15000.0,
                Icons::Error,
                13.0,
            );
        }

        let deprecations = crate::config::config_manager::mgr()
            .map(|m| m.deprecation_notices())
            .unwrap_or_default();
        if !deprecations.is_empty() {
            let vars: TranslationVarMap = [("count".to_string(), deprecations.len().to_string())]
                .into_iter()
                .collect();
            overlay().pin().add_notification(
                &i18n_engine().localize(I18nKeys::NotifDeprecatedConfigOpts, &vars),
                &ColorRgba::default(),
                12000.0,
                Icons::Warning,
                13.0,
            );
        }

        if !self.watchdog_write_fd.borrow().is_valid() && pnowatchdog.get() == 0 {
            overlay().pin().add_notification(
                &i18n_engine().localize(I18nKeys::NotifNoWatchdog, &TranslationVarMap::new()),
                &ColorRgba::new(1.0, 0.1, 0.1, 1.0),
                15000.0,
                Icons::Warning,
                13.0,
            );
        }

        if !crate::render::renderer::G_RENDERER.pin().fp16_supported() {
            overlay().pin().add_notification(
                &i18n_engine().localize(I18nKeys::NotifNoFp16, &TranslationVarMap::new()),
                &ColorRgba::default(),
                12000.0,
                Icons::Warning,
                13.0,
            );
        }

        if self.safe_mode.get() {
            self.open_safe_mode_box();
        }
    }

    /// Opens the safe mode box.
    fn open_safe_mode_box(&self) {
        use crate::helpers::async_dialog_box::AsyncDialogBox;
        use crate::i18n::engine::{I18nKeys, i18n_engine};

        let none = TranslationVarMap::new();
        let opt_load = i18n_engine().localize(I18nKeys::SafeModeButtonLoadConfig, &none);
        let opt_open = i18n_engine().localize(I18nKeys::SafeModeButtonOpenCrashReportDir, &none);
        let opt_ok = i18n_engine().localize(I18nKeys::SafeModeButtonUnderstood, &none);

        let box_ = AsyncDialogBox::create(
            &i18n_engine().localize(I18nKeys::SafeModeTitle, &none),
            &i18n_engine().localize(I18nKeys::SafeModeDescription, &none),
            vec![opt_load.clone(), opt_open.clone(), opt_ok.clone()],
        );

        // Nothing is shown when no dialog can be displayed.
        if !box_.valid() {
            return;
        }
        let promise = box_.open();
        if !promise.valid() {
            return;
        }

        promise.then(move |result| {
            if result.has_error() {
                return;
            }

            let res = result.result();

            let Some(this) = G_COMPOSITOR.try_pin() else {
                return;
            };

            if res.starts_with(&opt_load) {
                this.safe_mode.set(false);
                if let Some(mgr) = crate::config::config_manager::mgr() {
                    mgr.reload();
                }
            } else if res.starts_with(&opt_open) {
                let mut report_path = String::new();
                let home = std::env::var("HOME").ok();
                let cache_home = std::env::var("XDG_CACHE_HOME").ok();

                if let Some(cache_home) = cache_home.filter(|c| !c.is_empty()) {
                    report_path += &cache_home;
                    report_path += "/hyperwm/";
                } else if let Some(home) = home.filter(|h| !h.is_empty()) {
                    report_path += &home;
                    report_path += "/.cache/hyperwm/";
                }
                let mut proc_ =
                    hyperwm_utils::os::process::Process::new("xdg-open", vec![report_path]);

                proc_.run_async();

                // reopen
                this.open_safe_mode_box();
            }
        });
    }

    /// Returns the preferred image description.
    pub fn get_preferred_image_description(&self) -> PImageDescription {
        use crate::helpers::cm::color_management::{
            ImageDescription, ImageDescriptionData, color_primaries, get_default_image_description,
        };

        if !crate::protocols::color_management::PROTO_COLOR_MANAGEMENT.valid() {
            log!(
                Err,
                "FIXME: color management protocol is not enabled, returning empty image description"
            );
            return get_default_image_description();
        }
        log!(
            Warn,
            "FIXME: color management protocol is enabled, determine correct preferred image description"
        );
        // should determine some common settings to avoid unnecessary transformations while keeping maximum displayable precision
        let monitors = crate::state::monitor_state_tracker::IMonitorStateTracker::monitors(
            &*crate::state::monitor_state::monitor_state(),
        );
        if monitors.len() == 1 {
            monitors[0].image_description.get()
        } else {
            ImageDescription::from_data(&ImageDescriptionData {
                primaries: color_primaries::BT709,
                ..Default::default()
            })
        }
    }

    /// Returns the hdr image description.
    pub fn get_hdr_image_description(&self) -> PImageDescription {
        use crate::helpers::cm::color_management::{
            default_hdr_image_description, get_default_image_description,
        };

        if !crate::protocols::color_management::PROTO_COLOR_MANAGEMENT.valid() {
            log!(
                Err,
                "FIXME: color management protocol is not enabled, returning empty image description"
            );
            return get_default_image_description();
        }

        use crate::helpers::cm::color_management::{
            HDR_MAX_LUMINANCE, HDR_MIN_LUMINANCE, HDR_REF_LUMINANCE, ImageDescription,
            ImageDescriptionData, PcLuminances, Primaries, TransferFunction, get_primaries,
        };

        // the only monitor whose EDID has HDR metadata (other monitors may be SDR)
        let monitors = crate::state::monitor_state_tracker::IMonitorStateTracker::monitors(
            &*crate::state::monitor_state::monitor_state(),
        );
        let mut with_hdr = monitors.iter().filter(|m| {
            m.output.get().valid()
                && m.output
                    .get()
                    .output_base()
                    .parsed_edid
                    .borrow()
                    .hdr_metadata
                    .is_some()
        });
        let single = match (with_hdr.next(), with_hdr.next()) {
            (Some(only), None) => only.clone(),
            _ => hyperwm_utils::memory::Sp::null(),
        };
        if single.valid() {
            ImageDescription::from_data(&ImageDescriptionData {
                transfer_function: TransferFunction::St2084Pq,
                primaries_name_set: true,
                primaries_named: Primaries::Bt2020,
                primaries: *get_primaries(Primaries::Bt2020),
                mastering_primaries: single.get_mastering_primaries(),
                luminances: PcLuminances {
                    min: single.min_luminance(HDR_MIN_LUMINANCE),
                    max: single.max_luminance(HDR_MAX_LUMINANCE as i32) as u32,
                    reference: HDR_REF_LUMINANCE as u32,
                },
                mastering_luminances: single.get_mastering_luminances(),
                max_cll: single.max_cll() as u32,
                max_fall: single.max_fall() as u32,
                ..Default::default()
            })
        } else {
            default_hdr_image_description()
        }
    }

    /// The HDR image description `quirks:prefer_hdr` offers a surface on
    /// `monitor`: the monitor's own description while it is in HDR, the HDR
    /// description built from its EDID and monitor rule when it supports
    /// HDR, otherwise (no monitor, an SDR monitor) the compositor-wide one.
    pub fn get_hdr_image_description_for_monitor(
        &self,
        monitor: &crate::desktop::desktop_types::MonitorWp,
    ) -> PImageDescription {
        use crate::helpers::cm_type::CmType;

        if crate::protocols::color_management::PROTO_COLOR_MANAGEMENT.valid()
            && let Some(monitor) = monitor.try_pin()
        {
            if matches!(monitor.cm_type.get(), CmType::Hdr | CmType::HdrEdid)
                && monitor.image_description.valid()
            {
                return monitor.image_description.get();
            }
            if monitor.supports_hdr() {
                return monitor.get_hdr_image_description(CmType::Hdr);
            }
        }

        self.get_hdr_image_description()
    }

    /// Returns whether it should change preferred image description.
    pub fn should_change_preferred_image_description(&self) -> bool {
        log!(
            Warn,
            "FIXME: color management protocol is enabled and outputs changed, check preferred image description changes"
        );
        false
    }

    /// Returns the vt nr.
    pub fn get_vt_nr(&self) -> Option<u32> {
        if !self.backend.pin().has_session() {
            return None;
        }

        let mut ttynum: u32 = 0;
        if let Ok(fd) = rustix::fs::open(
            "/dev/tty",
            rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::NOCTTY | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        ) {
            if let Some(active) = vt_get_state_active(&fd) {
                ttynum = u32::from(active);
            }
        }

        if ttynum == 0 {
            return None;
        }

        Some(ttynum)
    }
}

/// `ioctl(fd, VT_GETSTATE, &st)` → `st.v_active`.
fn vt_get_state_active(fd: &std::os::fd::OwnedFd) -> Option<u16> {
    /// `struct vt_stat` (linux/vt.h).
    #[repr(C)]
    #[derive(Default)]
    struct VtStat {
        v_active: u16,
        v_signal: u16,
        v_state: u16,
    }
    /// `VT_GETSTATE` (linux/vt.h).
    const VT_GETSTATE: rustix::ioctl::Opcode = 0x5603;

    // SAFETY: VT_GETSTATE fills a `struct vt_stat`.
    let st =
        unsafe { rustix::ioctl::ioctl(fd, rustix::ioctl::Getter::<VT_GETSTATE, VtStat>::new()) };
    st.ok().map(|st| st.v_active)
}

/// An rlimit value as printed for `rlim_t` (`RLIM_INFINITY` is the largest
/// value).
fn rlim_str(v: Option<u64>) -> String {
    match v {
        Some(v) => v.to_string(),
        None => u64::MAX.to_string(),
    }
}

global!(
    pub static G_COMPOSITOR: Compositor
);

#[cfg(test)]
mod tests {
    use super::*;

    fn c() -> Compositor {
        Compositor::new(true)
    }

    #[test]
    fn vector_args_without_whitespace_return_relative_to() {
        let rel = Vector2D::new(100.0, 50.0);
        assert_eq!(c().parse_window_vector_args_relative("10", &rel), rel);
        assert_eq!(c().parse_window_vector_args_relative("", &rel), rel);
    }

    #[test]
    fn vector_args_relative_deltas() {
        // X = x + relative_to.x, Y = y + relative_to.y
        let rel = Vector2D::new(100.0, 50.0);
        assert_eq!(
            c().parse_window_vector_args_relative("10 -20", &rel),
            Vector2D::new(110.0, 30.0)
        );
        // percent: x * 0.01 * relative_to.x + relative_to.x
        assert_eq!(
            c().parse_window_vector_args_relative("50% 10%", &rel),
            Vector2D::new(150.0, 55.0)
        );
        // tabs separate as well
        assert_eq!(
            c().parse_window_vector_args_relative("1\t2", &rel),
            Vector2D::new(101.0, 52.0)
        );
    }

    #[test]
    fn vector_args_exact_pixels() {
        let rel = Vector2D::new(100.0, 50.0);
        assert_eq!(
            c().parse_window_vector_args_relative("exact 300 200", &rel),
            Vector2D::new(300.0, 200.0)
        );
    }

    #[test]
    fn vector_args_not_numbers_return_relative_to() {
        let rel = Vector2D::new(7.0, 8.0);
        assert_eq!(c().parse_window_vector_args_relative("a b", &rel), rel);
        // floats are not numbers without allowfloat
        assert_eq!(c().parse_window_vector_args_relative("1.5 2", &rel), rel);
    }

    #[test]
    fn random_stays_in_range() {
        for max in [0u64, 1, 5, i32::MAX as u64] {
            for _ in 0..64 {
                assert!(random_up_to(max) <= max);
            }
        }
    }

    #[test]
    fn rlimit_values_print_like_rlim_t() {
        assert_eq!(rlim_str(Some(1024)), "1024");
        assert_eq!(rlim_str(None), u64::MAX.to_string());
    }
}
