// HyperWM test support (fleet Desktop, unit embed-desktop): the
// desktop the embedded shell's tests run on. Monitors with an output that is
// never committed, workspaces in the workspace state, windows on a test
// backend without a client (tests/desktop_state_support) and the stage-2
// managers the desktop model reaches, on a private display and event loop.
// Every option keeps its default.
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.

#![allow(dead_code)]

use std::collections::HashMap;

use std::cell::Cell;
use std::os::fd::RawFd;

use hyperwm_backend::allocator::allocator::IAllocator;
use hyperwm_backend::backend::backend::{BackendType, IBackendImplementation, PollFd};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::output::output::{IOutput, OutputBase, OutputMode};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::history::workspace_history_tracker::workspace_tracker;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::devices::i_hid::{HidBase, HidCapabilityType, IHID};
use hyperwm_compositor::devices::i_keyboard::{IKeyboard, KeyboardBase};
use hyperwm_compositor::embed::registration::stop_shell;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::pointer_manager;
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_compositor::state::workspace::target::Target;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceType,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared, make_unique_cyclic};
use hyperwm_utils::upcast;

use crate::desktop_state_support::{
    LoopFixture, install_managers, map, serve_options, test_window_on,
};
use crate::surface_support::{Client, Env, create_surface};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_test_client::client::wayland::{CcWlCompositor, CcWlSurface};

/// A backend implementation that only reports its capabilities (none: no
/// cursor plane, the pointer manager draws a software cursor).
pub struct TestBackend {
    pub caps: Cell<u32>,
}

impl Object for TestBackend {}
hyperwm_utils::impl_castable!(TestBackend: dyn IBackendImplementation);

impl IBackendImplementation for TestBackend {
    fn type_(&self) -> BackendType {
        BackendType::Headless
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
        self.caps.get()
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

/// An output that is never committed. Its state test answers `test_ok`
/// (false unless a test sets it), and it reports `gamma_size` gamma ramp
/// entries (0 unless a test sets them).
pub struct FakeOutput {
    pub base: OutputBase,
    pub backend: Sp<TestBackend>,
    pub test_ok: Cell<bool>,
    pub gamma_size: Cell<usize>,
}

impl Object for FakeOutput {}
hyperwm_utils::impl_castable!(FakeOutput: dyn IOutput);

impl IOutput for FakeOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        false
    }
    fn test(&self) -> bool {
        self.test_ok.get()
    }
    fn get_gamma_size(&self) -> usize {
        self.gamma_size.get()
    }
    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        // No backend: the monitor stays as the test sets it up (Monitor's
        // on_connect leaves monitors without a backed output alone).
        Sp::null()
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

/// The desktop of a test; dropping it tears everything down. It has a
/// display with wl_compositor (tests/surface_support) and a connected test
/// client whose surfaces the windows get.
pub struct Desk {
    pub client: Client,
    pub compositor: Sp<CcWlCompositor>,
    surfaces: std::cell::RefCell<Vec<Sp<CcWlSurface>>>,
    pub event_loop: LoopFixture,
    _options: HashMap<String, ConfigSlotRef>,
    pub env: Env,
}

impl Desk {
    /// A desktop without monitors.
    pub fn new() -> Desk {
        Desk::with_options(&[])
    }

    /// A desktop without monitors whose options keep their defaults but
    /// `overrides`.
    pub fn with_options(overrides: &[(&'static str, ConfigData)]) -> Desk {
        // The pointer manager (the pointer module's `mgr()`, which the first monitor's
        // default cursor warp needs) is created before the display resets the
        // event bus, so its monitor listeners stay on the old bus: they read
        // the cursor plane of the output's backend, and the test monitors'
        // outputs have no backend (so that Monitor::on_connect leaves them
        // as the test sets them up).
        pointer_manager::mgr().set(make_unique_cyclic(pointer_manager::PointerManager::new));
        // The display and G_COMPOSITOR first (this resets the event bus).
        let env = Env::new();
        // wl_seat (the seat manager sends its focus to the seat's
        // resources), before the client reads the globals.
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
                9,
                "WLSeat",
            )
        }));
        let options = serve_options(overrides);
        let event_loop = LoopFixture::new();
        install_managers();
        // The desktop state exists before any window or layer surface (as
        // the compositor creates it at startup).
        window_tracker();
        workspace_tracker();
        window_state();
        layer_state();
        other_view_state();
        view_state();
        let client = env.connect();
        let compositor = client.compositor();
        Desk {
            client,
            compositor,
            surfaces: std::cell::RefCell::new(Vec::new()),
            event_loop,
            _options: options,
            env,
        }
    }

    /// A surface of the test client (the server's resource).
    pub fn surface(&self) -> Sp<WlSurfaceResource> {
        let (surface, server) = create_surface(&self.env, &self.client, &self.compositor);
        self.surfaces.borrow_mut().push(surface);
        server
    }

    /// Pumps the client until a round trip completes.
    pub fn roundtrip(&self) {
        self.env.roundtrip(&self.client);
    }

    /// A 1920x1080 monitor named `name` at `pos`, with an output (make,
    /// model, the serial `SERIAL-<name>`, one preferred mode), added to the
    /// monitor state (which gives it its id) and announced
    /// (`monitor.added`).
    pub fn monitor(&self, name: &str, pos: Vector2D) -> MonitorSp {
        self.monitor_with_output(name, pos).0
    }

    /// [`Desk::monitor`] with its fake output.
    pub fn monitor_with_output(&self, name: &str, pos: Vector2D) -> (MonitorSp, Sp<FakeOutput>) {
        let backend = make_shared(TestBackend { caps: Cell::new(0) });
        let output = make_shared(FakeOutput {
            base: OutputBase::default(),
            backend: backend.clone(),
            test_ok: Cell::new(false),
            gamma_size: Cell::new(0),
        });
        // A swapchain without an allocator (the monitor's state test reads
        // its options); it never gets buffers.
        output
            .base
            .swapchain
            .set(hyperwm_backend::allocator::swapchain::Swapchain::create(
                Sp::null(),
                upcast!(backend, dyn IBackendImplementation),
            ));
        output.base.name.set(name.to_owned());
        output.base.make.set("Test Make".to_owned());
        output.base.model.set("Test Model".to_owned());
        output.base.serial.set(format!("SERIAL-{name}"));
        output.base.physical_size.set(Vector2D::new(600.0, 340.0));
        let mode = OutputMode {
            pixel_size: Vector2D::new(1920.0, 1080.0),
            refresh_rate: 60000,
            preferred: true,
            ..Default::default()
        };
        output.base.modes.borrow_mut().push(make_shared(mode));
        let monitor = make_shared(Monitor::new(upcast!(output.clone(), dyn IOutput)));
        monitor.self_.set(monitor.downgrade());
        monitor.name.set(name.to_owned());
        monitor
            .description
            .set(format!("Test Make Test Model SERIAL-{name}"));
        monitor.enabled.set(true);
        monitor.position.set(pos);
        let size = Vector2D::new(1920.0, 1080.0);
        monitor.size.set(size);
        monitor.pixel_size.set(size);
        monitor.transformed_size.set(size);
        monitor.scale.set(1.0);
        monitor.refresh_rate.set(60.0);
        monitor.dpms_status.set(true);
        monitor_state().add(monitor.clone());
        bus().events.monitor.added.emit(monitor.clone());
        (monitor, output)
    }

    /// The id the embedding gives `monitor` (its id).
    pub fn output_id(monitor: &MonitorSp) -> hyperwm_embed::OutputId {
        hyperwm_embed::OutputId(monitor.id.get())
    }

    /// The numbered workspace `id` on `monitor` (created through the
    /// workspace state, or the one the monitor's connection created).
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

    /// A mapped window of `app_id` with `title` on the focused monitor's
    /// workspace, placed at `b`.
    pub fn window(&self, app_id: &str, title: &str, b: CBox) -> WindowSp {
        let w = test_window_on(app_id, title, None, self.surface());
        map(&w);
        w.geometric
            .position_animation()
            .pin()
            .set_value_and_warp(b.pos());
        w.geometric
            .size_animation()
            .pin()
            .set_value_and_warp(b.size());
        w
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        stop_shell();
        window_state().clear();
        layer_state().clear();
        other_view_state().clear();
        state().clear();
        monitor_state().finish();
        reset_monitor_state();
        pointer_manager::mgr().reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        PROTO_SEAT.reset();
        set_populate_hook(None);
        flush_caches();
        self.surfaces.borrow_mut().clear();
    }
}

/// A keyboard device of the seat with no backend behind it.
pub struct TestKeyboard {
    pub base: KeyboardBase,
    pub hid: HidBase,
}

impl Object for TestKeyboard {}
hyperwm_utils::impl_castable!(TestKeyboard: dyn IKeyboard);

impl IHID for TestKeyboard {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }
    fn get_capabilities(&self) -> u32 {
        HidCapabilityType::Keyboard as u32
    }
}

impl IKeyboard for TestKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.base
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        Sp::default()
    }
}

/// A keyboard made the seat's keyboard and
/// one of the input manager's devices, so that the
/// seat has the keyboard capability.
pub fn seat_keyboard() -> Sp<dyn IKeyboard> {
    let kb = make_shared(TestKeyboard {
        base: KeyboardBase::default(),
        hid: HidBase::default(),
    });
    let kb: Sp<dyn IKeyboard> = upcast!(kb, dyn IKeyboard);
    let input = G_INPUT_MANAGER.pin();
    input.keyboards.push(kb.clone());
    input.hids.push(upcast!(kb.clone(), dyn IHID).downgrade());
    drop(input);
    G_SEAT_MANAGER.pin().keyboard.set(kb.downgrade());
    kb
}
