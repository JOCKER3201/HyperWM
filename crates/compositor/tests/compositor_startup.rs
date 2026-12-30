// HyperWM test: the compositor
// starts in process on hyperwm-backend's headless and null backends, a
// client connects over a socketpair and binds every global the compositor
// creates at the versions of the protocol manager (src/managers/protocol_manager.rs),
// and the compositor shuts down cleanly (start_compositor,
// stop_compositor through SIGTERM, cleanup). One case starts the compositor
// nested on hyperwm-backend's in-process Wayland host (the nested Wayland
// backend, the default backend list): the host
// window becomes the WAYLAND-1 monitor, frames drawn on lavapipe reach the
// host as dmabufs, and a host resize changes the monitor's mode.
//
// The environment is private: XDG_RUNTIME_DIR, XDG_CONFIG_HOME,
// XDG_CACHE_HOME and HOME under CARGO_TARGET_TMPDIR, and private Lua settings
// directories (HYPERDE_CONFIG_DIR, HYPERDE_DEFAULTS_DIR, HYPERDE_STATE_DIR)
// whose packaged defaults are comments only. No session bus is needed. The
// environment is process-wide, so the tests take a lock.

use std::cell::{Cell, RefCell};

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use std::rc::Rc;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_compositor::compositor::{BackendRequest, Compositor, DrmInfo, G_COMPOSITOR};
use hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use hyperwm_compositor::managers::protocol_manager::G_PROTOCOL_MANAGER;
use hyperwm_embed::{Host, Registration, Shell, ShellFactory, Snapshot};
use hyperwm_test_client::client::wayland::{CcWlCallback, CcWlDisplay, CcWlRegistry};
use hyperwm_test_client::{Connection, Interface, client};
use hyperwm_utils::memory::{Sp, Wp, make_shared, make_unique};
use hyperwm_utils::os::file_descriptor::FileDescriptor;

use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;

use std::os::fd::{AsRawFd, FromRawFd};

use hyperwm_backend::backend::backend::PrimaryAllocatorFactory;
use hyperwm_backend::backend::session_environment::OpenSeatFn;
use hyperwm_backend::buffer::buffer::{
    BufferBase, BufferType, DmabufAttrs, buffer_base_destructor,
};
use hyperwm_compositor::managers::event_loop::event_loop_timer::EventLoopTimer;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_drm::{DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Mut;
use hyperwm_vulkan::{Context, ContextOptions, vk};

/// hyperwm-backend's test environment on the mock DRM device (fixture sysfs
/// tree, fake seat, socket-pair udev monitors, vendored libinput quirks).
#[path = "../../backend/tests/common/mod.rs"]
mod backend_env;

/// The compositor's globals in creation order, with their versions
/// (the protocol manager; the globals that depend on the renderer and the DRM
/// device follow, see `RENDERER_GLOBALS_WITHOUT_DRM`).
const EXPECTED_GLOBALS: &[(&str, u32)] = &[
    ("wl_seat", 9),
    ("wl_data_device_manager", 3),
    ("wl_compositor", 6),
    ("wl_subcompositor", 1),
    ("wl_shm", 2),
    ("wp_viewporter", 1),
    ("wp_tearing_control_manager_v1", 1),
    ("wp_fractional_scale_manager_v1", 1),
    ("zxdg_output_manager_v1", 3),
    ("wp_cursor_shape_manager_v1", 2),
    ("zwp_idle_inhibit_manager_v1", 1),
    ("zwp_relative_pointer_manager_v1", 1),
    ("zxdg_decoration_manager_v1", 2),
    ("wp_alpha_modifier_v1", 1),
    ("zwlr_gamma_control_manager_v1", 1),
    ("ext_foreign_toplevel_list_v1", 1),
    ("zwp_pointer_gestures_v1", 3),
    ("zwlr_foreign_toplevel_manager_v1", 3),
    ("zwp_keyboard_shortcuts_inhibit_manager_v1", 1),
    ("zwp_text_input_manager_v1", 1),
    ("zwp_text_input_manager_v3", 1),
    ("zwp_pointer_constraints_v1", 1),
    ("zwlr_output_power_manager_v1", 1),
    ("xdg_activation_v1", 1),
    ("ext_idle_notifier_v1", 2),
    ("hyperwm_lock_notifier_v1", 1),
    ("ext_session_lock_manager_v1", 1),
    ("zwp_input_method_manager_v2", 1),
    ("zwp_virtual_keyboard_manager_v1", 1),
    ("zwlr_virtual_pointer_manager_v1", 2),
    ("zwlr_output_manager_v1", 4),
    ("org_kde_kwin_server_decoration_manager", 1),
    ("hyperwm_focus_grab_manager_v1", 1),
    ("zwp_tablet_manager_v2", 1),
    ("zwlr_layer_shell_v1", 5),
    ("wp_presentation", 2),
    ("xdg_wm_base", 7),
    ("zwlr_data_control_manager_v1", 2),
    ("zwp_primary_selection_device_manager_v1", 1),
    ("xwayland_shell_v1", 1),
    ("hyperwm_toplevel_mapping_manager_v1", 1),
    ("hyperwm_global_shortcuts_manager_v1", 1),
    ("xdg_wm_dialog_v1", 1),
    ("wp_single_pixel_buffer_manager_v1", 1),
    ("wp_security_context_manager_v1", 1),
    ("hyperwm_ctm_control_manager_v1", 2),
    ("hyperwm_input_capture_manager_v1", 2),
    ("hyperwm_surface_manager_v1", 2),
    ("wp_content_type_manager_v1", 1),
    ("xdg_toplevel_tag_manager_v1", 1),
    ("xdg_system_bell_v1", 1),
    ("vicinae_hotkey_manager_v1", 1),
    ("xx_hotkey_manager_v1", 1),
    ("ext_workspace_manager_v1", 1),
    ("ext_data_control_manager_v1", 1),
    ("wp_pointer_warp_v1", 1),
    ("wp_fifo_manager_v1", 1),
    ("zxdg_exporter_v2", 1),
    ("zxdg_importer_v2", 1),
    ("ext_background_effect_manager_v1", 1),
    ("wp_commit_timing_manager_v1", 1),
    ("zwlr_screencopy_manager_v1", 3),
    ("hyperwm_toplevel_export_manager_v1", 2),
    ("ext_output_image_capture_source_manager_v1", 1),
    ("ext_foreign_toplevel_image_capture_source_manager_v1", 1),
    ("hyperwm_workspace_image_capture_source_manager_v1", 1),
    ("ext_image_copy_capture_manager_v1", 1),
    ("wp_color_manager_v1", 3),
];

/// The client interface of a global's interface name.
fn client_interface(name: &str) -> &'static Interface {
    match name {
        "wl_seat" => &client::wayland::WL_SEAT_INTERFACE,
        "wl_data_device_manager" => &client::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
        "wl_compositor" => &client::wayland::WL_COMPOSITOR_INTERFACE,
        "wl_subcompositor" => &client::wayland::WL_SUBCOMPOSITOR_INTERFACE,
        "wl_shm" => &client::wayland::WL_SHM_INTERFACE,
        "wp_viewporter" => &client::viewporter::WP_VIEWPORTER_INTERFACE,
        "wp_fractional_scale_manager_v1" => {
            &client::fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE
        }
        "zwlr_layer_shell_v1" => {
            &client::wlr_layer_shell_unstable_v1::ZWLR_LAYER_SHELL_V1_INTERFACE
        }
        "wp_presentation" => &client::presentation_time::WP_PRESENTATION_INTERFACE,
        "xdg_wm_base" => &client::xdg_shell::XDG_WM_BASE_INTERFACE,
        "wp_single_pixel_buffer_manager_v1" => {
            &client::single_pixel_buffer_v1::WP_SINGLE_PIXEL_BUFFER_MANAGER_V1_INTERFACE
        }
        "wp_content_type_manager_v1" => {
            &client::content_type_v1::WP_CONTENT_TYPE_MANAGER_V1_INTERFACE
        }
        "zxdg_decoration_manager_v1" => &client::xdg_decoration_unstable_v1::ZXDG_DECORATION_MANAGER_V1_INTERFACE,
        "ext_foreign_toplevel_list_v1" => &client::ext_foreign_toplevel_list_v1::EXT_FOREIGN_TOPLEVEL_LIST_V1_INTERFACE,
        "zwlr_foreign_toplevel_manager_v1" => &client::wlr_foreign_toplevel_management_unstable_v1::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
        "xdg_activation_v1" => &client::xdg_activation_v1::XDG_ACTIVATION_V1_INTERFACE,
        "hyperwm_lock_notifier_v1" => &client::hyperwm_lock_notify_v1::HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
        "ext_session_lock_manager_v1" => &client::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
        "org_kde_kwin_server_decoration_manager" => &client::kde_server_decoration::ORG_KDE_KWIN_SERVER_DECORATION_MANAGER_INTERFACE,
        "zwlr_data_control_manager_v1" => &client::wlr_data_control_unstable_v1::ZWLR_DATA_CONTROL_MANAGER_V1_INTERFACE,
        "zwp_primary_selection_device_manager_v1" => &client::primary_selection_unstable_v1::ZWP_PRIMARY_SELECTION_DEVICE_MANAGER_V1_INTERFACE,
        "xwayland_shell_v1" => &client::xwayland_shell_v1::XWAYLAND_SHELL_V1_INTERFACE,
        "hyperwm_toplevel_mapping_manager_v1" => &client::hyperwm_toplevel_mapping_v1::HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
        "xdg_wm_dialog_v1" => &client::xdg_dialog_v1::XDG_WM_DIALOG_V1_INTERFACE,
        "wp_security_context_manager_v1" => &client::security_context_v1::WP_SECURITY_CONTEXT_MANAGER_V1_INTERFACE,
        "xdg_toplevel_tag_manager_v1" => &client::xdg_toplevel_tag_v1::XDG_TOPLEVEL_TAG_MANAGER_V1_INTERFACE,
        "xdg_system_bell_v1" => &client::xdg_system_bell_v1::XDG_SYSTEM_BELL_V1_INTERFACE,
        "ext_workspace_manager_v1" => &client::ext_workspace_v1::EXT_WORKSPACE_MANAGER_V1_INTERFACE,
        "ext_data_control_manager_v1" => &client::ext_data_control_v1::EXT_DATA_CONTROL_MANAGER_V1_INTERFACE,
        "zxdg_exporter_v2" => &client::xdg_foreign_unstable_v2::ZXDG_EXPORTER_V2_INTERFACE,
        "zxdg_importer_v2" => &client::xdg_foreign_unstable_v2::ZXDG_IMPORTER_V2_INTERFACE,
        "wp_cursor_shape_manager_v1" => &client::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
        "zwp_idle_inhibit_manager_v1" => &client::idle_inhibit_unstable_v1::ZWP_IDLE_INHIBIT_MANAGER_V1_INTERFACE,
        "zwp_relative_pointer_manager_v1" => &client::relative_pointer_unstable_v1::ZWP_RELATIVE_POINTER_MANAGER_V1_INTERFACE,
        "zwp_pointer_gestures_v1" => &client::pointer_gestures_unstable_v1::ZWP_POINTER_GESTURES_V1_INTERFACE,
        "zwp_keyboard_shortcuts_inhibit_manager_v1" => &client::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
        "zwp_text_input_manager_v1" => &client::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
        "zwp_text_input_manager_v3" => &client::text_input_unstable_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE,
        "zwp_pointer_constraints_v1" => &client::pointer_constraints_unstable_v1::ZWP_POINTER_CONSTRAINTS_V1_INTERFACE,
        "ext_idle_notifier_v1" => &client::ext_idle_notify_v1::EXT_IDLE_NOTIFIER_V1_INTERFACE,
        "zwp_input_method_manager_v2" => &client::input_method_unstable_v2::ZWP_INPUT_METHOD_MANAGER_V2_INTERFACE,
        "zwp_virtual_keyboard_manager_v1" => &client::virtual_keyboard_unstable_v1::ZWP_VIRTUAL_KEYBOARD_MANAGER_V1_INTERFACE,
        "zwlr_virtual_pointer_manager_v1" => &client::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
        "hyperwm_focus_grab_manager_v1" => &client::hyperwm_focus_grab_v1::HYPERWM_FOCUS_GRAB_MANAGER_V1_INTERFACE,
        "zwp_tablet_manager_v2" => &client::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE,
        "hyperwm_global_shortcuts_manager_v1" => &client::hyperwm_global_shortcuts_v1::HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_INTERFACE,
        "hyperwm_input_capture_manager_v1" => &client::hyperwm_input_capture_v1::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
        "vicinae_hotkey_manager_v1" => &client::vicinae_hotkey_v1::VICINAE_HOTKEY_MANAGER_V1_INTERFACE,
        "xx_hotkey_manager_v1" => &client::xx_hotkey_v1::XX_HOTKEY_MANAGER_V1_INTERFACE,
        "wp_pointer_warp_v1" => &client::pointer_warp_v1::WP_POINTER_WARP_V1_INTERFACE,
        "wp_tearing_control_manager_v1" => &client::tearing_control_v1::WP_TEARING_CONTROL_MANAGER_V1_INTERFACE,
        "zxdg_output_manager_v1" => &client::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
        "wp_alpha_modifier_v1" => &client::alpha_modifier_v1::WP_ALPHA_MODIFIER_V1_INTERFACE,
        "zwlr_gamma_control_manager_v1" => &client::wlr_gamma_control_unstable_v1::ZWLR_GAMMA_CONTROL_MANAGER_V1_INTERFACE,
        "zwlr_output_power_manager_v1" => &client::wlr_output_power_management_unstable_v1::ZWLR_OUTPUT_POWER_MANAGER_V1_INTERFACE,
        "zwlr_output_manager_v1" => &client::wlr_output_management_unstable_v1::ZWLR_OUTPUT_MANAGER_V1_INTERFACE,
        "hyperwm_ctm_control_manager_v1" => &client::hyperwm_ctm_control_v1::HYPERWM_CTM_CONTROL_MANAGER_V1_INTERFACE,
        "hyperwm_surface_manager_v1" => &client::hyperwm_surface_v1::HYPERWM_SURFACE_MANAGER_V1_INTERFACE,
        "wp_fifo_manager_v1" => &client::fifo_v1::WP_FIFO_MANAGER_V1_INTERFACE,
        "ext_background_effect_manager_v1" => &client::ext_background_effect_v1::EXT_BACKGROUND_EFFECT_MANAGER_V1_INTERFACE,
        "wp_commit_timing_manager_v1" => &client::commit_timing_v1::WP_COMMIT_TIMING_MANAGER_V1_INTERFACE,
        "zwlr_screencopy_manager_v1" => &client::wlr_screencopy_unstable_v1::ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
        "hyperwm_toplevel_export_manager_v1" => &client::hyperwm_toplevel_export_v1::HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE,
        "ext_output_image_capture_source_manager_v1" => &client::ext_image_capture_source_v1::EXT_OUTPUT_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
        "ext_foreign_toplevel_image_capture_source_manager_v1" => &client::ext_image_capture_source_v1::EXT_FOREIGN_TOPLEVEL_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
        "hyperwm_workspace_image_capture_source_manager_v1" => &client::hyperwm_workspace_image_capture_source_v1::HYPERWM_WORKSPACE_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
        "ext_image_copy_capture_manager_v1" => &client::ext_image_copy_capture_v1::EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE,
        "wp_color_manager_v1" => &client::color_management_v1::WP_COLOR_MANAGER_V1_INTERFACE,
        "wp_drm_lease_device_v1" => &client::drm_lease_v1::WP_DRM_LEASE_DEVICE_V1_INTERFACE,
        "wl_output" => &client::wayland::WL_OUTPUT_INTERFACE,
        "wl_drm" => &client::wayland_drm::WL_DRM_INTERFACE,
        "zwp_linux_dmabuf_v1" => &client::linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
        "wp_linux_drm_syncobj_manager_v1" => &client::linux_drm_syncobj_v1::WP_LINUX_DRM_SYNCOBJ_MANAGER_V1_INTERFACE,
        other => panic!("no client interface for {other}"),
    }
}

// ---------------------------------------------------------------------------
// The private environment
// ---------------------------------------------------------------------------

/// The process environment is shared by every test of this binary.
static ENV_LOCK: Mutex<()> = Mutex::new(());

/// `setenv` for this test process (the tests hold `ENV_LOCK`).
fn set_env(name: &str, value: impl AsRef<std::ffi::OsStr>) {
    // SAFETY: every test of this binary holds ENV_LOCK while it changes or
    // reads the environment.
    unsafe { std::env::set_var(name, value) }
}

/// `unsetenv` for this test process (the tests hold `ENV_LOCK`).
fn unset_env(name: &str) {
    // SAFETY: see `set_env`.
    unsafe { std::env::remove_var(name) }
}

/// Selects lavapipe as the only Vulkan driver of this process before the
/// renderer's device is created at startup (`G_VULKAN`, the compositor's
/// init_managers): the tests never load a hardware driver
/// (docs/FOUNDATION.md, "Vulkan tests"). Returns false without lavapipe; the
/// startup then cannot create its renderer and the tests skip.
fn select_lavapipe() -> bool {
    static SELECTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: every test of this binary holds ENV_LOCK while it changes or
    // reads the environment, and the Vulkan loader reads it only during the
    // startup that follows under the same lock.
    *SELECTED.get_or_init(|| unsafe { hyperwm_vulkan::testing::use_lavapipe() })
}

/// The private directories of one test.
struct World {
    dir: PathBuf,
    runtime_dir: PathBuf,
}

impl World {
    /// `None` (the test skips) without lavapipe.
    fn new(tag: &str) -> Option<World> {
        if !select_lavapipe() {
            hyperwm_vulkan::testing::skip(
                "lavapipe: the compositor creates its Vulkan renderer at startup",
            );
            return None;
        }
        // short paths: the socket path must fit sockaddr_un's 108 bytes
        let dir =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let runtime_dir = dir.join("r");
        let config_home = dir.join("config");
        let cache_home = dir.join("cache");
        let home = dir.join("home");
        let settings = dir.join("settings");
        let defaults = dir.join("defaults");
        let state = dir.join("state");
        for d in [
            &runtime_dir,
            &config_home,
            &cache_home,
            &home,
            &settings,
            &defaults,
            &state,
        ] {
            std::fs::create_dir_all(d).expect("test directory");
        }
        std::fs::write(
            defaults.join("hyperwm.lua"),
            "-- the test's packaged defaults\n",
        )
        .expect("packaged defaults");

        set_env("XDG_RUNTIME_DIR", &runtime_dir);
        // Xwayland (started in STAGE_LATE) finds no binary and touches no
        // socket or lock file: its directories are private ones (unit
        // xwayland; tests/xwayland_server.rs runs the real one).
        hyperwm_compositor::xwayland::server::set_environment(
            hyperwm_compositor::xwayland::server::XWaylandEnvironment {
                socket_dir: dir.join("x11"),
                lock_dir: dir.clone(),
                binary: dir.join("no-xwayland").display().to_string(),
                ..Default::default()
            },
        );
        set_env("XDG_CONFIG_HOME", &config_home);
        set_env("XDG_CACHE_HOME", &cache_home);
        set_env("HOME", &home);
        set_env("XDG_DATA_HOME", dir.join("data"));
        set_env("HYPERDE_CONFIG_DIR", &settings);
        set_env("HYPERDE_DEFAULTS_DIR", &defaults);
        set_env("HYPERDE_STATE_DIR", &state);
        // no crash reporter (signal handlers, panic hook) in the test process
        set_env("HYPERWM_NO_CRASHREPORTER", "1");
        set_env("HYPERWM_NO_SD_NOTIFY", "1");
        set_env("HYPERWM_NO_SD_VARS", "1");
        for name in [
            "WAYLAND_DISPLAY",
            "XDG_CURRENT_DESKTOP",
            "HYPERWM_INSTANCE_SIGNATURE",
            "NOTIFY_SOCKET",
            "MANAGERPID",
            "HYPERWM_CONFIG",
            "HYPERDE_SAFE_MODE",
            "HYPERDE_MODE",
            "DBUS_SESSION_BUS_ADDRESS",
            "DCONF_PROFILE",
        ] {
            unset_env(name);
        }

        Some(World { dir, runtime_dir })
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// Backends
// ---------------------------------------------------------------------------

/// An allocator that hands out no buffers: the backend refuses to start a
/// headless backend without a primary allocator, and no output is created
/// in these tests.
struct NoBuffersAllocator {
    backend: Wp<Backend>,
}

impl hyperwm_utils::memory::Object for NoBuffersAllocator {}
hyperwm_utils::impl_castable!(NoBuffersAllocator: dyn IAllocator);

impl IAllocator for NoBuffersAllocator {
    fn acquire(
        &self,
        _params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        Sp::null()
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

fn headless_request() -> BackendRequest {
    BackendRequest {
        implementations: vec![BackendImplementationOptions {
            backend_type: BackendType::Headless,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        options: BackendOptions::default(),
        primary_allocator: Some(Rc::new(|backend| {
            hyperwm_utils::upcast!(make_shared(NoBuffersAllocator { backend }), dyn IAllocator)
        })),
    }
}

fn null_request() -> BackendRequest {
    BackendRequest {
        implementations: vec![BackendImplementationOptions {
            backend_type: BackendType::Null,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        options: BackendOptions::default(),
        primary_allocator: None,
    }
}

// ---------------------------------------------------------------------------
// The client thread
// ---------------------------------------------------------------------------

/// What the client thread saw.
#[derive(Debug, Default)]
struct ClientReport {
    /// The registry's globals in announcement order: (interface, version).
    globals: Vec<(String, u32)>,
    /// The version of each bound proxy, by interface.
    bound: Vec<(String, u32)>,
    /// A protocol error, if the compositor sent one.
    protocol_error: Option<String>,
    /// Whether the second client, through the named socket, finished a
    /// round trip.
    socket_roundtrip: bool,
    /// The lock file's contents while the compositor ran.
    lock_file: Option<String>,
    /// Whether the compositor closed the connection at shutdown.
    hangup: bool,
    /// What went wrong on the client's side.
    failure: Option<String>,
}

/// Writes to the stop eventfd when dropped, so the compositor stops even when
/// the client thread fails.
struct StopOnDrop(Option<OwnedFd>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(fd) = self.0.take() {
            let _ = rustix::io::write(&fd, &1u64.to_ne_bytes());
        }
    }
}

/// Waits until `stream` is readable (or `deadline` passes).
fn wait_readable(stream: &UnixStream, deadline: Instant) -> bool {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return false;
    }
    let fd = stream.as_fd();
    let mut fds = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];
    let timeout = rustix::event::Timespec {
        tv_sec: left.as_secs() as _,
        tv_nsec: left.subsec_nanos() as _,
    };
    matches!(rustix::event::poll(&mut fds, Some(&timeout)), Ok(n) if n > 0)
}

/// `wl_display_roundtrip` on a connection driven from this thread.
fn roundtrip(conn: &Connection, display: &CcWlDisplay, stream: &UnixStream) -> Result<(), String> {
    let proxy = display.send_sync().ok_or("wl_display.sync")?;
    let callback = CcWlCallback::new(proxy);
    let done = Rc::new(Cell::new(false));
    let d = done.clone();
    callback.set_done(move |_, _| d.set(true));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done.get() {
        if !wait_readable(stream, deadline) {
            return Err("no wl_callback.done within 20 s".to_string());
        }
        conn.read_events()
            .map_err(|e| format!("client read: {e}"))?;
        if let Some(error) = conn.protocol_error() {
            return Err(format!("protocol error: {error:?}"));
        }
    }
    Ok(())
}

/// The client: binds every global over the socketpair, connects a second
/// time through the named socket, reads the lock file, then asks the
/// compositor to stop and waits for it to close the connection.
fn client_main(
    stream: UnixStream,
    socket_path: PathBuf,
    lock_path: PathBuf,
    stop: OwnedFd,
) -> ClientReport {
    let stop = StopOnDrop(Some(stop));
    let mut report = ClientReport::default();
    if let Err(e) = client_steps(&stream, &socket_path, &lock_path, stop, &mut report) {
        report.failure = Some(e);
    }
    report
}

fn client_steps(
    stream: &UnixStream,
    socket_path: &Path,
    lock_path: &Path,
    stop: StopOnDrop,
    report: &mut ClientReport,
) -> Result<(), String> {
    let conn = Connection::connect_to_fd(OwnedFd::from(
        stream.try_clone().map_err(|e| e.to_string())?,
    ));
    let display = CcWlDisplay::new(conn.display());
    let registry = CcWlRegistry::new(display.send_get_registry().ok_or("get_registry")?);
    let globals = Rc::new(RefCell::new(Vec::<(u32, String, u32)>::new()));
    let g = globals.clone();
    registry.set_global(move |_, name, interface, version| {
        g.borrow_mut().push((name, interface.to_owned(), version))
    });
    roundtrip(&conn, &display, stream)?;
    let globals = globals.borrow().clone();
    report.globals = globals.iter().map(|(_, i, v)| (i.clone(), *v)).collect();

    // bind every global at its announced version
    let mut proxies = Vec::new();
    for (name, interface, version) in &globals {
        let proxy = registry
            .send_bind(*name, client_interface(interface), *version)
            .ok_or_else(|| format!("bind {interface}"))?;
        report.bound.push((interface.clone(), proxy.version()));
        proxies.push(proxy);
    }
    let bound = roundtrip(&conn, &display, stream);
    report.protocol_error = conn.protocol_error().map(|e| format!("{e:?}"));
    bound?;

    // a second client through the named socket
    let named = UnixStream::connect(socket_path).map_err(|e| format!("connect: {e}"))?;
    let named_conn =
        Connection::connect_to_fd(OwnedFd::from(named.try_clone().map_err(|e| e.to_string())?));
    let named_display = CcWlDisplay::new(named_conn.display());
    roundtrip(&named_conn, &named_display, &named)?;
    report.socket_roundtrip = true;

    report.lock_file = std::fs::read_to_string(lock_path).ok();

    // stop the compositor and wait for the hangup
    drop(stop);
    let deadline = Instant::now() + Duration::from_secs(20);
    while wait_readable(stream, deadline) {
        match conn.read_events() {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                report.hangup = true;
                break;
            }
            Err(_) => {
                report.hangup = true;
                break;
            }
            Ok(_) => {}
        }
    }
    drop(proxies);
    Ok(())
}

// ---------------------------------------------------------------------------
// A test shell
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ShellLog {
    registered: Cell<u32>,
    unregistering: Cell<u32>,
    snapshot_restarts: Cell<Option<u32>>,
}

struct TestShell(Rc<ShellLog>);

impl Shell for TestShell {
    fn registration(&self) -> Registration {
        Registration::new("compositor-startup test shell")
    }

    fn registered(&mut self, _host: Rc<dyn Host>, snapshot: Snapshot) {
        self.0.registered.set(self.0.registered.get() + 1);
        self.0.snapshot_restarts.set(Some(snapshot.restarts));
    }

    fn unregistering(&mut self) {
        self.0.unregistering.set(self.0.unregistering.get() + 1);
    }
}

// ---------------------------------------------------------------------------
// One startup
// ---------------------------------------------------------------------------

/// Resets what a test left in this thread's globals, also when the test
/// panics, so that the next test on the same thread starts from empty
/// globals. (Dropping the configuration manager during thread-local
/// destruction is safe on its own.)
struct Teardown;

impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(c) = G_COMPOSITOR.try_pin() {
            // the compositor must not run cleanup again on drop
            c.is_shutting_down.set(true);
        }
        hyperwm_compositor::config::config_manager::set_mgr(hyperwm_utils::memory::Up::null());
        hyperwm_compositor::lua::reset_engine();
        // a test that failed before cleanup: the renderer, then its device
        hyperwm_compositor::render::renderer::G_RENDERER.reset();
        hyperwm_compositor::render::vulkan::G_VULKAN.reset();
        G_PROTOCOL_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
    }
}

/// What `run_startup` observed on the compositor's side.
struct Observed {
    report: ClientReport,
    socket_name: String,
    instance_path: String,
    wayland_display_while_running: Option<String>,
    current_desktop_while_running: Option<String>,
    signature_env_while_running: Option<String>,
    signature: String,
    protocol_manager_after_cleanup: bool,
    event_loop_manager_after_cleanup: bool,
    drm: DrmInfo,
    drm_render_node: DrmInfo,
    has_session: bool,
    /// The renderer of the running compositor: `G_VULKAN` and
    /// `G_RENDERER` existed, on a Vulkan device, with the Vulkan backend.
    renderer_while_running: bool,
    /// A pixel of the frame the running renderer drew (`draw_frame`), as
    /// B8G8R8A8 bytes.
    drawn_pixel: Option<[u8; 4]>,
    /// Whether the renderer outlived cleanup.
    renderer_after_cleanup: bool,
    /// The protocol manager's condition of the DRM syncobj global while
    /// running: the renderer's explicit sync and the device's timelines.
    explicit_sync_global: bool,
}

/// Draws an off-screen frame (FULL_FAKE) with the renderer startup created:
/// a 4 x 4 framebuffer cleared to (0.25, 0.5, 0.75, 1) through the
/// renderer's draw API, then read back. The frame ends as
/// VkRenderer::end_render ends it without the render pass's walk (unit
/// pass-scene): the final blit, the end of the session, the wait for the
/// submission.
fn draw_frame() -> Option<[u8; 4]> {
    use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
    use hyperwm_compositor::helpers::color::ColorRgba;
    use hyperwm_compositor::output::monitor::Monitor;
    use hyperwm_compositor::render::framebuffer::IFramebuffer;
    use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
    use hyperwm_compositor::render::renderer::G_RENDERER;
    use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
    use hyperwm_compositor::render::vulkan::G_VULKAN;
    use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
    use hyperwm_utils::math::{Region, Vector2D};

    let renderer = G_RENDERER.try_pin()?;
    let vkimpl = G_VULKAN.try_pin()?;
    let monitor = make_shared(Monitor::new(Sp::null()));
    monitor.self_.set(monitor.downgrade());
    monitor.name.set("startup-test".to_owned());
    for size in [
        &monitor.size,
        &monitor.pixel_size,
        &monitor.transformed_size,
    ] {
        size.set(Vector2D::new(4.0, 4.0));
    }
    monitor.drm_format.set(DRM_FORMAT_ARGB8888);
    monitor
        .image_description
        .set(get_default_image_description());
    let fb = hyperwm_utils::upcast!(VkFramebuffer::create("startup test"), dyn IFramebuffer);
    if !fb.alloc(4, 4, DRM_FORMAT_ARGB8888) {
        return None;
    }
    fb.set_image_description(get_default_image_description());

    let mut damage = Region::from_rect(0.0, 0.0, 4.0, 4.0);
    if !renderer.begin_full_fake_render(&monitor, &mut damage, fb.clone()) {
        return None;
    }
    renderer.draw_clear(
        &renderer.context,
        &ClearData {
            color: ColorRgba::new(0.25, 0.5, 0.75, 1.0),
        },
        &damage,
    );
    vkimpl.end(&renderer.context);
    renderer.finish_render();
    vkimpl.finish();

    let mut out = vec![0u8; 64];
    if !vkimpl.read_texture_pixels(
        &fb.get_texture(),
        0,
        0,
        4,
        4,
        DRM_FORMAT_ARGB8888,
        16,
        &mut out,
    ) {
        return None;
    }
    drop(fb);
    drop(monitor);
    Some([out[20], out[21], out[22], out[23]])
}

/// Starts the compositor with `request` (and `shell`), runs the client
/// thread against it and stops it through SIGTERM, as a session would.
fn run_startup(world: &World, request: BackendRequest, shell: Option<ShellFactory>) -> Observed {
    let _teardown = Teardown;
    let compositor = Compositor::try_new(false).expect("Compositor::try_new");
    G_COMPOSITOR.set(make_unique(compositor));
    G_COMPOSITOR.pin().backend_request.set(Some(request));
    G_COMPOSITOR.pin().embedded_shell.set(shell);

    G_COMPOSITOR.pin().init_server(String::new(), -1);

    assert!(G_COMPOSITOR.pin().initialized.get());
    assert!(G_PROTOCOL_MANAGER.valid());
    assert!(G_EVENT_LOOP_MANAGER.valid());
    // HyperWM's window overview, created with HyperWM's managers (docs/OVERVIEW.md section 12.4.7).
    assert!(hyperwm_compositor::overview::manager::G_OVERVIEW_MANAGER.valid());
    // init_managers(STAGE_BASICINIT): the Vulkan backend, then the renderer on it.
    let renderer_while_running = hyperwm_compositor::render::vulkan::G_VULKAN.valid()
        && hyperwm_compositor::render::renderer::G_RENDERER
            .try_pin()
            .is_some_and(|r| r.type_() == hyperwm_compositor::render::renderer::RendererType::Vk);
    let drawn_pixel = draw_frame();
    let explicit_sync_global = hyperwm_compositor::render::renderer::G_RENDERER
        .try_pin()
        .is_some_and(|r| r.explicit_sync_supported())
        && G_COMPOSITOR.pin().supports_drm_syncobj_timeline();

    let socket_name = G_COMPOSITOR.pin().wl_display_socket.get();
    let instance_path = G_COMPOSITOR.pin().instance_path.get();
    let signature = G_COMPOSITOR.pin().instance_signature.get();
    let wayland_display_while_running = std::env::var("WAYLAND_DISPLAY").ok();
    let current_desktop_while_running = std::env::var("XDG_CURRENT_DESKTOP").ok();
    let signature_env_while_running = std::env::var("HYPERWM_INSTANCE_SIGNATURE").ok();
    let drm = G_COMPOSITOR.pin().drm.get();
    let drm_render_node = G_COMPOSITOR.pin().drm_render_node.get();
    let has_session = G_COMPOSITOR.pin().backend.pin().has_session();

    // the client over a socketpair
    let (client_end, server_end) = UnixStream::pair().expect("socketpair");
    let _server_client = G_COMPOSITOR
        .pin()
        .display()
        .create_client(OwnedFd::from(server_end))
        .expect("create_client");

    // the client asks for the stop through an eventfd; the compositor raises
    // SIGTERM on its own thread, which its signal source (blocked in this
    // thread, read from a signalfd) turns into stop_compositor
    // (an eventfd: a pipe would also report a hangup once the client closes
    // its end, and do_on_readable drops a waiter on hangup without running it)
    let stop_read =
        rustix::event::eventfd(0, rustix::event::EventfdFlags::CLOEXEC).expect("eventfd");
    let stop_write = stop_read.try_clone().expect("dup eventfd");
    let _waiter =
        G_EVENT_LOOP_MANAGER
            .pin()
            .do_on_readable(FileDescriptor::from(stop_read), || {
                // SAFETY: raise(3) on this thread, where SIGTERM is blocked and read from the signalfd.
                unsafe {
                    libc::raise(libc::SIGTERM);
                }
            });

    let socket_path = world.runtime_dir.join(&socket_name);
    let lock_path = Path::new(&instance_path).join("hyperwm.lock");
    let client =
        std::thread::spawn(move || client_main(client_end, socket_path, lock_path, stop_write));

    G_COMPOSITOR.pin().event_loop().dispatch(0).unwrap();
    G_COMPOSITOR.pin().start_compositor();

    assert!(G_COMPOSITOR.pin().is_shutting_down.get());

    G_COMPOSITOR.pin().cleanup();
    let renderer_after_cleanup = hyperwm_compositor::render::renderer::G_RENDERER.valid()
        || hyperwm_compositor::render::vulkan::G_VULKAN.valid();
    let protocol_manager_after_cleanup = G_PROTOCOL_MANAGER.valid();
    let event_loop_manager_after_cleanup = G_EVENT_LOOP_MANAGER.valid();
    // The overview goes with the managers at teardown.
    assert!(!hyperwm_compositor::overview::manager::G_OVERVIEW_MANAGER.valid());
    G_COMPOSITOR.reset();

    let report = client.join().expect("client thread");

    Observed {
        report,
        socket_name,
        instance_path,
        wayland_display_while_running,
        current_desktop_while_running,
        signature_env_while_running,
        signature,
        protocol_manager_after_cleanup,
        event_loop_manager_after_cleanup,
        drm,
        drm_render_node,
        has_session,
        renderer_while_running,
        drawn_pixel,
        renderer_after_cleanup,
        explicit_sync_global,
    }
}

/// The renderer's globals on a backend without a DRM device: linux-dmabuf
/// (the renderer has DRM formats); no wl_drm (MesaDRM finds no device) and no
/// DRM syncobj (no timeline support without a device). The protocol manager
/// creates them last.
const RENDERER_GLOBALS_WITHOUT_DRM: &[(&str, u32)] = &[("zwp_linux_dmabuf_v1", 5)];

/// The checks every startup without a DRM device passes.
fn check_startup(world: &World, observed: &Observed) {
    check_startup_with(world, observed, RENDERER_GLOBALS_WITHOUT_DRM);
}

/// `check_startup` with globals announced after `EXPECTED_GLOBALS` (the DRM
/// lease global of each DRM backend, added by
/// protocols-output).
fn check_startup_with(world: &World, observed: &Observed, extra: &[(&str, u32)]) {
    let report = &observed.report;
    assert_eq!(report.failure, None, "client: {report:?}");
    assert_eq!(report.protocol_error, None);

    let expected: Vec<(String, u32)> = EXPECTED_GLOBALS
        .iter()
        .chain(extra.iter())
        .map(|(i, v)| (i.to_string(), *v))
        .collect();
    assert_eq!(
        report.globals, expected,
        "globals in creation order and versions"
    );
    assert_eq!(report.bound, expected, "every global bound at its version");

    // init_server: the first free candidate, avoiding wayland-0
    assert_eq!(observed.socket_name, "wayland-1");
    assert!(report.socket_roundtrip);
    assert_eq!(
        observed.wayland_display_while_running.as_deref(),
        Some("wayland-1")
    );
    assert_eq!(
        observed.current_desktop_while_running.as_deref(),
        Some("HyperWM")
    );
    assert_eq!(
        observed.signature_env_while_running.as_deref(),
        Some(observed.signature.as_str())
    );

    // $XDG_RUNTIME_DIR/hyperwm/<signature>, the signature being
    // GIT_COMMIT_HASH (empty), the time and a random number
    let instances = world.runtime_dir.join("hyperwm");
    assert_eq!(
        observed.instance_path,
        format!("{}/{}", instances.display(), observed.signature)
    );
    let parts: Vec<&str> = observed.signature.split('_').collect();
    assert_eq!(parts.len(), 3, "{}", observed.signature);
    assert_eq!(parts[0], hyperwm_compositor::version::GIT_COMMIT_HASH);
    assert!(parts[1].parse::<u64>().is_ok());
    assert!(parts[2].parse::<u32>().is_ok_and(|n| n <= i32::MAX as u32));

    // create_lock_file: the PID and the socket
    assert_eq!(
        report.lock_file.as_deref(),
        Some(format!("{}\nwayland-1\n", std::process::id()).as_str())
    );

    // cleanup: the clients are gone, the lock file and the sockets removed,
    // the environment cleaned, the managers reset
    assert!(
        report.hangup,
        "the compositor closes the client at shutdown"
    );
    assert!(
        !Path::new(&observed.instance_path)
            .join("hyperwm.lock")
            .exists()
    );
    assert!(!world.runtime_dir.join("wayland-1").exists());
    assert!(!world.runtime_dir.join("wayland-1.lock").exists());
    assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
    assert!(std::env::var_os("HYPERWM_INSTANCE_SIGNATURE").is_none());
    assert!(std::env::var_os("XDG_CURRENT_DESKTOP").is_none());
    // the renderer: created at startup, drawing, gone after cleanup
    assert!(
        observed.renderer_while_running,
        "G_VULKAN and G_RENDERER exist while running"
    );
    // (0.25, 0.5, 0.75, 1) as B8G8R8A8 UNORM: round(c * 255)
    assert_eq!(
        observed.drawn_pixel,
        Some([191, 128, 64, 255]),
        "the running renderer draws"
    );
    assert!(
        !observed.renderer_after_cleanup,
        "cleanup destroys the renderer and its device"
    );
    assert!(!observed.protocol_manager_after_cleanup);
    assert!(!observed.event_loop_manager_after_cleanup);
    assert!(!G_COMPOSITOR.valid());
}

#[test]
fn startup_headless_binds_every_global_and_shuts_down() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("headless") else {
        return;
    };

    let observed = run_startup(&world, headless_request(), None);
    check_startup(&world, &observed);
}

#[test]
fn startup_registers_the_builtin_dispatchers() {
    use hyperwm_compositor::config::dispatchers::registry::registry;

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("headless-dispatchers") else {
        return;
    };

    let observed = run_startup(&world, headless_request(), None);
    check_startup(&world, &observed);

    // init_managers creates the KeybindManager, whose dispatchers are the
    // built-ins of the classic syntax
    let registry = registry();
    assert!(registry.contains("exec"));
    let result = registry.dispatch("noop", "");
    assert!(result.success, "noop: {result:?}");
    assert!(result.error.is_empty(), "noop: {result:?}");
}

#[test]
fn startup_headless_has_no_drm_device() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("headless-drm") else {
        return;
    };

    let observed = run_startup(&world, headless_request(), None);
    check_startup(&world, &observed);
    // init_server: no DRM device, no syncobj support, no session
    assert_eq!(
        observed.drm,
        DrmInfo {
            fd: -1,
            syncobj_support: false
        }
    );
    assert_eq!(
        observed.drm_render_node,
        DrmInfo {
            fd: -1,
            syncobj_support: false
        }
    );
    assert!(!observed.has_session);
}

#[test]
fn startup_on_the_mock_drm_device() {
    use hyperwm_drm::DRM_MODE_CONNECTOR_EDP;
    use hyperwm_drm_mock::{
        MockCaps, MockConnectorConfig, MockDrmConfig, MockPlaneConfig, cvt_rb_mode,
    };

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("drm") else {
        return;
    };

    // one GPU with a render node, timeline syncobjs and one connected panel
    let env = backend_env::TestEnv::new(
        "compositor-startup-drm",
        vec![MockDrmConfig {
            primary_minor: 0,
            render_minor: Some(128),
            crtcs: 1,
            planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
            connectors: vec![MockConnectorConfig::connected(
                DRM_MODE_CONNECTOR_EDP,
                vec![cvt_rb_mode(640, 480, 60)],
                (300, 200),
            )],
            caps: MockCaps {
                syncobj: true,
                syncobj_timeline: true,
                ..MockCaps::default()
            },
            ..MockDrmConfig::default()
        }],
    );

    // the default backend list without the nested Wayland fallback
    let request = BackendRequest {
        implementations: vec![
            BackendImplementationOptions {
                backend_type: BackendType::Headless,
                backend_request_mode: BackendRequestMode::Mandatory,
            },
            BackendImplementationOptions {
                backend_type: BackendType::Drm,
                backend_request_mode: BackendRequestMode::IfAvailable,
            },
        ],
        options: env.backend_options(true),
        primary_allocator: None,
    };

    let observed = run_startup(&world, request, None);
    // the DRM lease protocol of the DRM backend (wp_drm_lease_device_v1 1),
    // then the panel's wl_output 4, created when its
    // monitor is added after the protocol manager
    // and the renderer's globals on the device: the DRM syncobj manager
    // (with the renderer's explicit sync), wl_drm and linux-dmabuf
    let mut extra = vec![("wp_drm_lease_device_v1", 1)];
    if observed.explicit_sync_global {
        extra.push(("wp_linux_drm_syncobj_manager_v1", 1));
    }
    extra.extend([("wl_drm", 2), ("zwp_linux_dmabuf_v1", 5), ("wl_output", 4)]);
    check_startup_with(&world, &observed, &extra);

    // init_server: the DRM device and its render node, both with timeline
    // syncobjs (drm_get_cap(DRM_CAP_SYNCOBJ_TIMELINE)); the session of the seat
    assert!(observed.drm.fd >= 0);
    assert!(observed.drm.syncobj_support);
    assert!(observed.drm_render_node.fd >= 0);
    assert!(observed.drm_render_node.syncobj_support);
    assert!(observed.has_session);
    drop(env);
}

// ---------------------------------------------------------------------------
// Nested on a Wayland host
// ---------------------------------------------------------------------------

/// hyperwm-backend's in-process Wayland host compositor, listening on a
/// private socket under CARGO_TARGET_TMPDIR (never the session's compositor).
#[path = "../../backend/tests/wayland_host/mod.rs"]
mod wayland_host;

/// A swapchain buffer of the nested output: an exportable linear image of the
/// test's lavapipe device, which the backend hands to the host as a dmabuf.
struct LavapipeBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
    dmabuf: hyperwm_vulkan::Dmabuf,
    _image: hyperwm_vulkan::image::Image,
}

impl hyperwm_utils::memory::Object for LavapipeBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(LavapipeBuffer: dyn IBuffer);

impl IBuffer for LavapipeBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        0
    }
    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }
    fn update(&self, _damage: &hyperwm_utils::math::Region) {}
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

impl LavapipeBuffer {
    /// `(st_dev, st_ino)` of the first plane's file, as the host records the
    /// plane it received.
    fn file_id(&self) -> (u64, u64) {
        wayland_host::file_id_of(&self.dmabuf.planes[0].fd)
    }

    /// The four bytes of pixel (`x`, `y`), read through a second import of
    /// the dmabuf.
    fn pixel(&self, ctx: &Context, x: u32, y: u32) -> Option<[u8; 4]> {
        let planes = self.dmabuf.plane_refs();
        let import = self.dmabuf.as_import(&planes);
        let texture = hyperwm_vulkan::Texture::from_dmabuf(ctx, &import).ok()?;
        let width = self.dmabuf.width;
        let mut out = vec![0u8; (width * self.dmabuf.height * 4) as usize];
        texture.read_pixels(width * 4, &mut out).ok()?;
        let at = ((y * width + x) * 4) as usize;
        Some([out[at], out[at + 1], out[at + 2], out[at + 3]])
    }
}

/// The nested backend's primary allocator, made by
/// `BackendOptions::primary_allocator_factory` for the render node the
/// backend opened: linear images of a lavapipe device of its own (as
/// production's Vulkan allocator owns a device apart from the renderer's).
/// It owns the reopened node.
struct LavapipeAllocator {
    backend: Wp<Backend>,
    ctx: Context,
    drm_fd: OwnedFd,
    buffers: Mut<Vec<Wp<LavapipeBuffer>>>,
}

impl hyperwm_utils::memory::Object for LavapipeAllocator {}
hyperwm_utils::impl_castable!(LavapipeAllocator: dyn IAllocator);

impl IAllocator for LavapipeAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let format = if params.format == DRM_FORMAT_INVALID {
            DRM_FORMAT_XRGB8888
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
        let buffer = make_shared(LavapipeBuffer {
            base: BufferBase::default(),
            attrs,
            dmabuf,
            _image: image,
        });
        buffer.base.size.set(params.size);
        self.buffers.push(buffer.downgrade());
        hyperwm_utils::upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> i32 {
        self.drm_fd.as_raw_fd()
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::Vulkan
    }
}

impl LavapipeAllocator {
    /// The live buffer whose first plane is the file `file`.
    fn buffer_of_file(&self, file: (u64, u64)) -> Option<Sp<LavapipeBuffer>> {
        self.buffers
            .get()
            .into_iter()
            .filter(|b| !b.expired())
            .map(|b| b.lock())
            .find(|b| b.file_id() == file)
    }
}

/// A `primary_allocator_factory` making a `LavapipeAllocator` on `ctx`; the
/// allocator is also stored in `slot`.
fn lavapipe_allocator_factory(
    ctx: Context,
    slot: Rc<RefCell<Sp<LavapipeAllocator>>>,
) -> PrimaryAllocatorFactory {
    Rc::new(move |fd, backend| {
        // SAFETY: `Backend::start` hands the reopened node to the factory, which owns it.
        let drm_fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let allocator = make_shared(LavapipeAllocator {
            backend,
            ctx: ctx.clone(),
            drm_fd,
            buffers: Mut::new(Vec::new()),
        });
        *slot.borrow_mut() = allocator.clone();
        hyperwm_utils::upcast!(allocator, dyn IAllocator)
    })
}

/// The latest dmabuf the output's surface (the surface of the host's first
/// `xdg_toplevel`) committed: its index in the host's buffers, its size and
/// its format.
fn latest_frame(record: &wayland_host::Record) -> Option<(usize, i32, i32, u32)> {
    let toplevel = record.toplevels.first()?;
    let surface = record.surfaces.get(toplevel.surface)?;
    let index = surface
        .commits
        .iter()
        .rev()
        .find_map(|c| match c.attached {
            Some(Some(index)) => Some(index),
            _ => None,
        })?;
    match &record.buffers.get(index)?.kind {
        wayland_host::BufferKind::Dmabuf {
            width,
            height,
            format,
            ..
        } => Some((index, *width, *height, *format)),
        wayland_host::BufferKind::Shm { .. } => None,
    }
}

/// The host's side between frames, as a compositor showing the window does:
/// it answers the frame callbacks and releases each committed buffer once
/// the next one replaced it.
struct HostDriver {
    host: wayland_host::Host,
    /// The output surface's commits already looked at.
    seen_commits: Cell<usize>,
    /// The buffer on screen.
    shown: Cell<Option<usize>>,
}

impl HostDriver {
    fn serve(&self) {
        let record = self.host.record();
        if record.pending_frames > 0 {
            self.host.send(wayland_host::Command::FrameDone);
        }
        let Some(surface) = record
            .toplevels
            .first()
            .and_then(|t| record.surfaces.get(t.surface))
        else {
            return;
        };
        for commit in surface.commits.iter().skip(self.seen_commits.get()) {
            if let Some(Some(index)) = commit.attached
                && let Some(previous) = self.shown.replace(Some(index))
                && previous != index
            {
                self.host
                    .send(wayland_host::Command::Release { buffer: previous });
            }
        }
        self.seen_commits.set(surface.commits.len());
    }
}

/// One frame the host received: the host buffer's size and format, the
/// monitor's pixel size at that point, and a pixel of the buffer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NestedFrame {
    buffer_size: (i32, i32),
    format: u32,
    monitor_size: Vector2D,
    pixel: Option<[u8; 4]>,
}

/// What `run_nested` observed on the compositor's side.
#[derive(Debug, Default)]
struct NestedObserved {
    /// The backend's implementations after `Backend::start`.
    implementations: Vec<BackendType>,
    has_session: bool,
    drm: Option<DrmInfo>,
    renderer_while_running: bool,
    /// The monitors' names when the first frame arrived.
    monitors: Vec<String>,
    /// The backend of the WAYLAND-1 monitor's output.
    monitor_backend: Option<BackendType>,
    /// The first frame at the host's first configure.
    first: Option<NestedFrame>,
    /// The first frame after the host's resize.
    resized: Option<NestedFrame>,
    failure: Option<String>,
}

/// The pixel `run_nested` reads: left of the middle, away from the error bar
/// and notifications (top) and the cursor.
fn probe(size: (i32, i32)) -> (u32, u32) {
    (4, (size.1 / 2) as u32)
}

/// The host's resize of the window: `xdg_toplevel.configure(800, 600)`.
const RESIZED: (i32, i32) = (800, 600);

/// Starts the compositor with `request` (nested on the host behind
/// `driver`), waits on the compositor's own event loop for the WAYLAND-1
/// monitor's first frame, resizes the host window, waits for the frame at the
/// new size and stops the compositor through SIGTERM.
fn run_nested(
    request: BackendRequest,
    driver: Rc<HostDriver>,
    allocator: Rc<RefCell<Sp<LavapipeAllocator>>>,
) -> NestedObserved {
    let _teardown = Teardown;
    G_COMPOSITOR.set(make_unique(
        Compositor::try_new(false).expect("Compositor::try_new"),
    ));
    G_COMPOSITOR.pin().backend_request.set(Some(request));
    G_COMPOSITOR.pin().init_server(String::new(), -1);
    assert!(G_COMPOSITOR.pin().initialized.get());

    let observed = Rc::new(RefCell::new(NestedObserved {
        implementations: G_COMPOSITOR
            .pin()
            .backend
            .pin()
            .get_implementations()
            .iter()
            .map(|i| i.type_())
            .collect(),
        has_session: G_COMPOSITOR.pin().backend.pin().has_session(),
        drm: Some(G_COMPOSITOR.pin().drm.get()),
        renderer_while_running: hyperwm_compositor::render::renderer::G_RENDERER
            .try_pin()
            .is_some_and(|r| r.type_() == hyperwm_compositor::render::renderer::RendererType::Vk),
        ..NestedObserved::default()
    }));

    // The scenario runs on the compositor's thread, from a timer of its
    // event loop, every 5 ms.
    let deadline = Instant::now() + Duration::from_secs(60);
    let resize_sent = Cell::new(false);
    let finished = Cell::new(false);
    let o = observed.clone();
    let step = move |timer: Sp<EventLoopTimer>| {
        if finished.get() {
            return;
        }
        driver.serve();
        let stop = |failure: Option<String>| {
            o.borrow_mut().failure = failure;
            finished.set(true);
            // SAFETY: raise(3) on this thread, where SIGTERM is blocked and read from the signalfd.
            unsafe {
                libc::raise(libc::SIGTERM);
            }
        };
        if Instant::now() > deadline {
            stop(Some(format!(
                "no {} within 60 s; host: {:?}",
                if resize_sent.get() {
                    "frame after the resize"
                } else {
                    "first frame"
                },
                driver.host.record()
            )));
            return;
        }

        let record = driver.host.record();
        let monitor = monitor_state()
            .all_monitors()
            .into_iter()
            .find(|m| m.name.get() == "WAYLAND-1");
        let (Some(monitor), Some((index, width, height, format))) =
            (monitor, latest_frame(&record))
        else {
            timer.update_timeout(Some(Duration::from_millis(5)));
            return;
        };
        let wanted = if resize_sent.get() {
            RESIZED
        } else {
            (1280, 720)
        };
        if (width, height) != wanted {
            timer.update_timeout(Some(Duration::from_millis(5)));
            return;
        }

        // the frame's commands finished before the read-back
        hyperwm_compositor::render::vulkan::G_VULKAN.pin().finish();
        let pixel = match &record.buffers[index].kind {
            wayland_host::BufferKind::Dmabuf { planes, .. } => allocator
                .borrow()
                .buffer_of_file(planes[0].file)
                .and_then(|b| {
                    let (x, y) = probe((width, height));
                    b.pixel(&allocator.borrow().ctx, x, y)
                }),
            wayland_host::BufferKind::Shm { .. } => None,
        };
        let frame = NestedFrame {
            buffer_size: (width, height),
            format,
            monitor_size: monitor.pixel_size.get(),
            pixel,
        };

        if !resize_sent.get() {
            {
                let mut o = o.borrow_mut();
                o.first = Some(frame);
                o.monitors = monitor_state()
                    .all_monitors()
                    .iter()
                    .map(|m| m.name.get())
                    .collect();
                o.monitor_backend = Some(monitor.output.get().get_backend().type_());
            }
            resize_sent.set(true);
            driver.host.send(wayland_host::Command::Configure {
                toplevel: 0,
                width: RESIZED.0,
                height: RESIZED.1,
            });
            timer.update_timeout(Some(Duration::from_millis(5)));
            return;
        }

        o.borrow_mut().resized = Some(frame);
        stop(None);
    };
    let timer = make_shared(EventLoopTimer::new(
        Some(Duration::from_millis(5)),
        Rc::new(step),
    ));
    G_EVENT_LOOP_MANAGER.pin().add_timer(timer.clone());

    G_COMPOSITOR.pin().event_loop().dispatch(0).unwrap();
    G_COMPOSITOR.pin().start_compositor();
    assert!(G_COMPOSITOR.pin().is_shutting_down.get());

    G_COMPOSITOR.pin().cleanup();
    G_COMPOSITOR.reset();
    drop(timer);

    Rc::try_unwrap(observed)
        .map(RefCell::into_inner)
        .unwrap_or_else(|o| std::mem::take(&mut *o.borrow_mut()))
}

#[test]
fn startup_nested_on_a_wayland_host() {
    use hyperwm_drm_mock::MockDrmConfig;

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("nested") else {
        return;
    };
    // the allocator's own device (lavapipe, selected by World::new)
    let ctx = Context::new(&ContextOptions {
        application_name: "hyperwm-compositor compositor_startup nested allocator".into(),
        allow_software: true,
        ..Default::default()
    })
    .expect("a lavapipe context");
    if !ctx.extensions().dmabuf {
        hyperwm_vulkan::testing::skip(
            "VK_EXT_external_memory_dma_buf: the nested output's buffers are dmabufs",
        );
        return;
    }

    // The mock GPU whose render node (renderD128) the host names as its main
    // device, so that the backend opens it through the test environment. The
    // seat refuses to open, as it does for a compositor nested in a running
    // session (the session is taken): the DRM backend fails and the nested
    // Wayland backend carries the outputs.
    let mut env =
        backend_env::TestEnv::new("compositor-startup-nested", vec![MockDrmConfig::default()]);
    let refuse: OpenSeatFn = Rc::new(|_listener| Err(rustix::io::Errno::BUSY));
    env.environment.open_seat = refuse;
    let host = wayland_host::Host::start(
        "cs-nested",
        wayland_host::HostConfig::new(backend_env::makedev(226, 128)),
    );
    let allocator: Rc<RefCell<Sp<LavapipeAllocator>>> = Rc::default();
    let mut options = env.backend_options(false);
    options.wayland_connect = Some(host.connector());
    options.primary_allocator_factory =
        Some(lavapipe_allocator_factory(ctx.clone(), allocator.clone()));
    let driver = Rc::new(HostDriver {
        host,
        seen_commits: Cell::new(0),
        shown: Cell::new(None),
    });

    // the default backend list: headless, DRM if available, the nested Wayland fallback
    let request = BackendRequest {
        implementations: vec![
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
        options,
        primary_allocator: None,
    };

    let observed = run_nested(request, driver.clone(), allocator.clone());
    assert_eq!(observed.failure, None, "{observed:?}");

    // Backend::create: the DRM backend found no session ("Failed to open a
    // session") and was skipped; headless and Wayland started, no session
    assert!(env.logged("Failed to open a session"));
    assert_eq!(
        observed.implementations,
        vec![BackendType::Headless, BackendType::Wayland]
    );
    assert!(!observed.has_session);
    // init_server: the DRM fd is the render node the nested backend opened
    // (the nested backend's DRM fd), and an allocator was made for it
    assert!(observed.drm.expect("the DRM device").fd >= 0);
    assert!(allocator.borrow().valid());
    assert!(
        observed.renderer_while_running,
        "G_VULKAN and G_RENDERER exist while running"
    );

    // the host's window: one xdg_toplevel named after the output
    let record = driver.host.record();
    assert_eq!(record.toplevels.len(), 1);
    assert_eq!(
        record.toplevels[0].title.as_deref(),
        Some("HyperWM - WAYLAND-1")
    );
    assert_eq!(record.toplevels[0].app_id.as_deref(), Some("hyperwm"));

    // the output is the WAYLAND-1 monitor; the host's first configure has no
    // size, so it is the nested backend's 1280x720
    assert_eq!(observed.monitors, vec!["WAYLAND-1".to_string()]);
    assert_eq!(observed.monitor_backend, Some(BackendType::Wayland));
    let first = observed.first.expect("the first frame");
    assert_eq!(first.monitor_size, Vector2D::new(1280.0, 720.0));
    // a frame drawn on lavapipe reached the host as a dmabuf of the mode's
    // size in the monitor's format (8 bits: XRGB8888, the host's first
    // linear format)
    assert_eq!(first.buffer_size, (1280, 720));
    assert_eq!(first.format, DRM_FORMAT_XRGB8888);
    // nothing but the background there: misc:background_color 0xff111111
    // (config_values.rs), cleared as UNORM round(0x11 / 255 * 255) = 0x11 in
    // XRGB8888's byte order B, G, R (the X byte is not compared)
    let pixel = first.pixel.expect("the first frame's pixel");
    assert_eq!(
        &pixel[..3],
        &[0x11, 0x11, 0x11],
        "the background of the first frame"
    );

    // the host's resize arrives as the output's state event (the nested
    // backend's apply_configure) and becomes the monitor's mode (the
    // monitor's state listener for an output the backend lets the user create)
    let resized = observed.resized.expect("the frame after the resize");
    assert_eq!(
        resized.monitor_size,
        Vector2D::new(RESIZED.0 as f64, RESIZED.1 as f64)
    );
    assert_eq!(resized.buffer_size, RESIZED);
    assert_eq!(resized.format, DRM_FORMAT_XRGB8888);
    let pixel = resized.pixel.expect("the resized frame's pixel");
    assert_eq!(
        &pixel[..3],
        &[0x11, 0x11, 0x11],
        "the background after the resize"
    );
    assert!(
        record.acked_configures.len() >= 2,
        "both configures acknowledged: {:?}",
        record.acked_configures
    );

    // cleanup closed the connection to the host
    let deadline = Instant::now() + Duration::from_secs(5);
    while driver.host.record().clients != 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        driver.host.record().clients,
        0,
        "the compositor left the host at cleanup"
    );
    drop(allocator);
    drop(driver);
    drop(env);
    drop(world);
}

#[test]
fn startup_null_binds_every_global_and_shuts_down() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("null") else {
        return;
    };

    let observed = run_startup(&world, null_request(), None);
    check_startup(&world, &observed);
}

#[test]
fn startup_with_shell_registers_it_once_and_stops_it() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("shell") else {
        return;
    };

    let log = Rc::new(ShellLog::default());
    let l = log.clone();
    let factory: ShellFactory = Rc::new(move || Box::new(TestShell(l.clone())) as Box<dyn Shell>);

    let observed = run_startup(&world, headless_request(), Some(factory));
    check_startup(&world, &observed);

    assert_eq!(
        log.registered.get(),
        1,
        "startCompositor registers the shell once"
    );
    assert_eq!(log.snapshot_restarts.get(), Some(0));
    assert_eq!(log.unregistering.get(), 1, "cleanup stops the shell");
}

#[test]
fn startup_takes_over_a_handed_over_socket() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("handover") else {
        return;
    };

    let _teardown = Teardown;
    // --socket NAME --wayland-fd FD: a listening socket made by the parent
    let path = world.runtime_dir.join("handover-0");
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("listening socket");
    let fd = std::os::fd::IntoRawFd::into_raw_fd(listener);

    G_COMPOSITOR.set(make_unique(
        Compositor::try_new(false).expect("Compositor::try_new"),
    ));
    G_COMPOSITOR.pin().backend_request.set(Some(null_request()));
    G_COMPOSITOR.pin().init_server("handover-0".to_string(), fd);

    assert_eq!(G_COMPOSITOR.pin().wl_display_socket.get(), "handover-0");
    assert_eq!(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        Some("handover-0")
    );
    // the descriptor is close-on-exec now
    // SAFETY: F_GETFD on the descriptor the display holds.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
    // no candidate socket was created
    assert!(!world.runtime_dir.join("wayland-1").exists());

    // a client through the handed-over socket sees the globals
    let stream = UnixStream::connect(&path).expect("connect");
    let conn = Connection::connect_to_fd(OwnedFd::from(stream.try_clone().unwrap()));
    let display = CcWlDisplay::new(conn.display());
    let registry = CcWlRegistry::new(display.send_get_registry().unwrap());
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    registry.set_global(move |_, _, interface, version| {
        s.borrow_mut().push((interface.to_owned(), version))
    });
    let sync = CcWlCallback::new(display.send_sync().unwrap());
    let done = Rc::new(Cell::new(false));
    let d = done.clone();
    sync.set_done(move |_, _| d.set(true));
    let event_loop = G_COMPOSITOR.pin().event_loop();
    for _ in 0..200 {
        event_loop.dispatch(10).expect("dispatch");
        G_COMPOSITOR.pin().display().flush_clients();
        let _ = conn.read_events();
        if done.get() {
            break;
        }
    }
    assert!(done.get());
    assert_eq!(
        seen.borrow().len(),
        EXPECTED_GLOBALS.len() + RENDERER_GLOBALS_WITHOUT_DRM.len()
    );

    G_COMPOSITOR.pin().stop_compositor();
    G_COMPOSITOR.pin().cleanup();
    G_COMPOSITOR.reset();
    drop(conn);
}

#[test]
fn stop_compositor_marks_shutdown_and_globals_are_whitelisted() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("stop") else {
        return;
    };

    let _teardown = Teardown;
    G_COMPOSITOR.set(make_unique(
        Compositor::try_new(false).expect("Compositor::try_new"),
    ));
    G_COMPOSITOR.pin().backend_request.set(Some(null_request()));
    G_COMPOSITOR.pin().init_server(String::new(), -1);

    // is_global_privileged: the whitelisted globals are not privileged, a
    // global outside the whitelist (here a screencopy manager) is
    let display = G_COMPOSITOR.pin().display();
    let compositor_global = hyperwm_compositor::protocols::core::compositor::PROTO_COMPOSITOR
        .pin()
        .get_global()
        .expect("wl_compositor global");
    let xdg_global = hyperwm_compositor::protocols::xdg_shell::PROTO_XDG_SHELL
        .pin()
        .get_global()
        .expect("xdg_wm_base global");
    let foreign = hyperwm_wayland_server::Global::create(
        &display,
        &hyperwm_protocols::wlr_screencopy_unstable_v1::ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
        3,
        |_, _, _| {},
    )
    .expect("screencopy global");
    assert!(
        !G_PROTOCOL_MANAGER
            .pin()
            .is_global_privileged(&compositor_global)
    );
    assert!(!G_PROTOCOL_MANAGER.pin().is_global_privileged(&xdg_global));
    assert!(G_PROTOCOL_MANAGER.pin().is_global_privileged(&foreign));
    foreign.destroy();
    // the capture protocols' own globals are privileged as well: sandboxed
    // (security-context) clients never see them
    {
        use hyperwm_compositor::protocols::image_capture_source::PROTO_IMAGE_CAPTURE_SOURCE;
        use hyperwm_compositor::protocols::image_copy_capture::PROTO_IMAGE_COPY_CAPTURE;
        use hyperwm_compositor::protocols::screencopy::PROTO_SCREENCOPY;
        use hyperwm_compositor::protocols::toplevel_export::PROTO_TOPLEVEL_EXPORT;
        let sources = PROTO_IMAGE_CAPTURE_SOURCE.pin();
        let (output, toplevel, workspace) = sources.protocols();
        let capture_globals = [
            PROTO_SCREENCOPY.pin().get_global(),
            PROTO_TOPLEVEL_EXPORT.pin().get_global(),
            output.get_global(),
            toplevel.get_global(),
            workspace.get_global(),
            PROTO_IMAGE_COPY_CAPTURE.pin().get_global(),
        ];
        for global in capture_globals {
            let global = global.expect("capture global");
            assert!(G_PROTOCOL_MANAGER.pin().is_global_privileged(&global));
        }
    }
    drop(display);

    // stop_compositor marks the shutdown (wl_display_terminate; the loop is
    // not entered here: wl_display_run sets `run` again when it starts)
    G_COMPOSITOR.pin().stop_compositor();
    assert!(G_COMPOSITOR.pin().is_shutting_down.get());

    G_COMPOSITOR.pin().cleanup();
    // dropping the compositor does not clean up a second time
    G_COMPOSITOR.reset();
    assert!(!world.runtime_dir.join("wayland-1").exists());
}

#[test]
fn compositor_without_xdg_runtime_dir_bails_out() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unset_env("XDG_RUNTIME_DIR");
    // "$XDG_RUNTIME_DIR/hyperwm" starts with "/hyperwm": Compositor::try_new fails
    assert_eq!(
        Compositor::try_new(false).err().as_deref(),
        Some("Compositor() failed")
    );
}

#[test]
fn compositor_for_config_verification_touches_nothing() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unset_env("XDG_RUNTIME_DIR");
    unset_env("HYPERWM_INSTANCE_SIGNATURE");

    // Compositor::try_new(true) returns before reading the environment
    let c = Compositor::try_new(true).expect("Compositor::try_new(true)");
    assert!(c.only_config_verification.get());
    assert!(c.instance_signature.get().is_empty());
    assert!(c.runtime_root.get().is_empty());
    assert!(c.session_active.get());
    assert!(c.dpms_state_on.get());
    assert!(c.wants_xwayland.get());
    assert_eq!(c.drm.get().fd, -1);
    assert_eq!(c.drm_render_node.get().fd, -1);
    assert!(!c.supports_drm_syncobj_timeline());
    assert!(std::env::var_os("HYPERWM_INSTANCE_SIGNATURE").is_none());
}

#[test]
fn compositor_creates_its_instance_directory() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(world) = World::new("instance") else {
        return;
    };

    let c = Compositor::try_new(false).expect("Compositor::try_new");
    let path = PathBuf::from(c.instance_path.get());
    assert!(path.is_dir());
    assert_eq!(
        path.parent(),
        Some(world.runtime_dir.join("hyperwm").as_path())
    );
    // S_IRWXU
    let mode = std::fs::metadata(&path).unwrap();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
        0o700
    );
    assert_eq!(
        std::env::var("HYPERWM_INSTANCE_SIGNATURE").ok(),
        Some(c.instance_signature.get())
    );
    // never initialized: the cleanup on drop has no display to clean
    drop(make_unique(c));
}

#[test]
fn watchdog_fd_receives_the_messages() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let c = Compositor::try_new(true).expect("Compositor::try_new(true)");
    assert!(
        !c.write_watchdog_fd("init".to_string()),
        "no watchdog fd yet"
    );

    let (read, write) = rustix::pipe::pipe().expect("pipe");
    let raw = std::os::fd::IntoRawFd::into_raw_fd(write);
    assert!(c.set_watchdog_fd(raw));
    // set_watchdog_fd adds FD_CLOEXEC
    // SAFETY: F_GETFD on the descriptor the compositor holds.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
    assert!(flags & libc::FD_CLOEXEC != 0);

    assert!(c.write_watchdog_fd("init".to_string()));
    assert!(c.write_watchdog_fd("end".to_string()));
    let mut buf = [0u8; 16];
    let n = rustix::io::read(&read, &mut buf).expect("read");
    assert_eq!(&buf[..n], b"init\nend\n");
}
