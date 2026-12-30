// HyperWM test support for the unit session-managers' tests: a desktop on a private display and event loop, with
// `G_COMPOSITOR` (configuration-only, so nothing reads the environment),
// every option served with its default or an override, the stage-2 contract
// stubs the desktop model reaches, the desktop states, the xdg-output
// protocol the monitor layout reports to, the pointer manager, and monitors
// with an output that is never committed on a backend that does nothing.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

#![allow(dead_code)]

use std::collections::HashMap;
use std::time::{Duration, Instant};

use std::os::fd::RawFd;

use hyperwm_backend::allocator::allocator::IAllocator;
use hyperwm_backend::backend::backend::{BackendType, IBackendImplementation, PollFd};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::output::output::{IOutput, OutputBase, OutputMode};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::history::workspace_history_tracker::workspace_tracker;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::event::event_bus::{bus, reset_bus};
use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::protocols::xdg_output::{PROTO_XDG_OUTPUT, XdgOutputProtocol};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_compositor::state::workspace::target::Target;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceType,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Display, EventLoop};

use crate::desktop_state_support::{install_managers, serve_options};

/// A backend that does nothing (no cursor plane, no formats).
pub struct TestBackend;

impl Object for TestBackend {}
hyperwm_utils::impl_castable!(TestBackend: dyn IBackendImplementation);

impl IBackendImplementation for TestBackend {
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

/// An output that is never committed, on a [`TestBackend`].
pub struct TestOutput {
    pub base: OutputBase,
    backend: Sp<dyn IBackendImplementation>,
}

impl Object for TestOutput {}
hyperwm_utils::impl_castable!(TestOutput: dyn IOutput);

impl IOutput for TestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        false
    }
    fn test(&self) -> bool {
        false
    }
    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        self.backend.clone()
    }
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn pending_page_flip(&self) -> bool {
        false
    }
    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// The desktop of a test; dropping it tears everything down.
pub struct SessionDesk {
    pub display: Display,
    pub event_loop: EventLoop,
    _options: HashMap<String, ConfigSlotRef>,
}

impl SessionDesk {
    /// A desktop without monitors whose options keep their defaults but
    /// `overrides`.
    pub fn new(overrides: &[(&'static str, ConfigData)]) -> SessionDesk {
        reset_bus();
        let options = serve_options(overrides);
        let display = Display::create().expect("display");
        let event_loop = display.get_event_loop();
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(event_loop.clone()));
        G_COMPOSITOR.set(make_unique(comp));
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));
        install_desktop_parts();
        SessionDesk {
            display,
            event_loop,
            _options: options,
        }
    }

    /// A monitor named `name` at `pos` with `size` pixels (see
    /// [`add_monitor`]).
    pub fn monitor_sized(&self, name: &str, pos: Vector2D, size: Vector2D) -> MonitorSp {
        add_monitor(name, pos, size)
    }

    /// A 1920x1080 monitor named `name` at `pos`.
    pub fn monitor(&self, name: &str, pos: Vector2D) -> MonitorSp {
        self.monitor_sized(name, pos, Vector2D::new(1920.0, 1080.0))
    }

    /// The numbered workspace `id` on `monitor` (created through the
    /// workspace state, or the one that exists).
    pub fn workspace(&self, id: u32, monitor: &MonitorSp) -> WorkspaceSp {
        let target = Target {
            id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(id))),
            address: id.to_string(),
            display_name: id.to_string(),
            type_: WorkspaceType::Normal,
        };
        let existing = state().find(&target);
        if existing.valid() {
            return existing;
        }
        state().create(&target, monitor.clone(), true)
    }

    /// Shows `workspace` on `monitor` and focuses the monitor.
    pub fn show(&self, monitor: &MonitorSp, workspace: &WorkspaceSp) {
        workspace.set_visible(true);
        monitor.active_workspace.set(workspace.clone());
        focus_state().raw_monitor_focus(monitor.clone());
    }

    /// Runs the event loop until `done` holds (ten seconds at most).
    pub fn run_until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.event_loop.dispatch(50).expect("dispatch");
        }
    }

    /// Runs the event loop for `ms` milliseconds.
    pub fn run_for(&self, ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < deadline {
            self.event_loop.dispatch(10).expect("dispatch");
        }
    }
}

impl Drop for SessionDesk {
    fn drop(&mut self) {
        remove_desktop_parts();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        reset_bus();
        set_populate_hook(None);
        flush_caches();
    }
}

/// A monitor named `name` at `pos` with `size` pixels at 60 Hz and scale 1,
/// with an output that is never committed, added to the monitor state and
/// announced (`monitor.added`).
pub fn add_monitor(name: &str, pos: Vector2D, size: Vector2D) -> MonitorSp {
    let backend = hyperwm_utils::upcast!(make_shared(TestBackend), dyn IBackendImplementation);
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
        backend: backend.clone(),
    });
    // a swapchain without an allocator: it never gets buffers
    output
        .base
        .swapchain
        .set(hyperwm_backend::allocator::swapchain::Swapchain::create(
            Sp::null(),
            backend,
        ));
    output.base.name.set(name.to_owned());
    let mode = OutputMode {
        pixel_size: size,
        refresh_rate: 60000,
        preferred: true,
        ..OutputMode::default()
    };
    output.base.modes.borrow_mut().push(make_shared(mode));
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.name.set(name.to_owned());
    monitor.enabled.set(true);
    monitor.position.set(pos);
    monitor.size.set(size);
    monitor.pixel_size.set(size);
    monitor.transformed_size.set(size);
    monitor.scale.set(1.0);
    monitor.refresh_rate.set(60.0);
    monitor.dpms_status.set(true);
    monitor_state().add(monitor.clone());
    bus().events.monitor.added.emit(monitor.clone());
    monitor
}

/// The desktop parts of a test on an existing `G_COMPOSITOR` and event loop
/// manager: the stage-2 contract stubs, the pointer manager, the xdg-output
/// protocol and the desktop states ([`remove_desktop_parts`] takes them
/// down).
pub fn install_desktop_parts() {
    install_managers();
    pointer_manager::mgr().set(make_unique_cyclic(pointer_manager::PointerManager::new));
    PROTO_XDG_OUTPUT.set(make_unique_cyclic(|this| {
        XdgOutputProtocol::new(
            this,
            &hyperwm_protocols::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
            3,
            "zxdg_output_manager_v1",
        )
    }));
    window_tracker();
    workspace_tracker();
    window_state();
    layer_state();
    other_view_state();
    view_state();
}

/// Takes down what [`install_desktop_parts`] set up (not `G_COMPOSITOR`
/// and the event loop manager).
pub fn remove_desktop_parts() {
    window_state().clear();
    layer_state().clear();
    other_view_state().clear();
    state().clear();
    monitor_state().finish();
    reset_monitor_state();
    PROTO_XDG_OUTPUT.reset();
    pointer_manager::mgr().reset();
    G_TOKEN_MANAGER.reset();
    G_LAYOUT_MANAGER.reset();
    G_INPUT_MANAGER.reset();
    G_SESSION_LOCK_MANAGER.reset();
    G_SEAT_MANAGER.reset();
}
