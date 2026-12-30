// HyperWM test support for the unit window's tests: a window backend with no client behind it that records
// what the window asks of it, the options a window reads, the stage-2
// managers it reaches (their contract stubs, docs/DESKTOP.md section 3.1)
// and a monitor with a visible workspace to map windows on.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp, WorkspaceSp};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window::Window;
use hyperwm_compositor::desktop::view::window::window_backend::{
    BackendClientId, BackendMetadata, BackendState, BackendTraits, BackendType, ClientGeometry,
    GeometryHints, IWindowBackend, WindowBackendBase,
};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, make_unique};
use hyperwm_utils::upcast;

/// A window backend without a client: every request is recorded.
pub struct RecordingBackend {
    pub base: WindowBackendBase,
    pub metadata: RefCell<BackendMetadata>,
    pub traits: RefCell<BackendTraits>,
    pub hints: Cell<GeometryHints>,
    pub geometry: Cell<CBox>,
    pub pid: Cell<i32>,
    pub kind: Cell<BackendType>,
    pub parent: RefCell<WindowWp>,
    pub window: RefCell<WindowWp>,
    pub surface: RefCell<Sp<WlSurfaceResource>>,
    pub valid: Cell<bool>,
    /// `configure(logical_box, monitor, force)` calls: the box and `force`.
    pub configures: RefCell<Vec<(CBox, bool)>>,
    /// `acknowledge_configure(client_box)` calls.
    pub acks: RefCell<Vec<CBox>>,
    pub active: RefCell<Vec<bool>>,
    pub suspended: RefCell<Vec<bool>>,
    pub fullscreen: RefCell<Vec<bool>>,
    pub closes: Cell<u32>,
    pub pings: Cell<u32>,
    pub suspend_supported: Cell<bool>,
}

impl Default for RecordingBackend {
    fn default() -> Self {
        RecordingBackend {
            base: WindowBackendBase::new(),
            metadata: RefCell::new(BackendMetadata::default()),
            traits: RefCell::new(BackendTraits::default()),
            hints: Cell::new(GeometryHints::default()),
            geometry: Cell::new(CBox::default()),
            pid: Cell::new(0),
            kind: Cell::new(BackendType::Wayland),
            parent: RefCell::new(WindowWp::default()),
            window: RefCell::new(WindowWp::default()),
            surface: RefCell::new(Sp::null()),
            valid: Cell::new(true),
            configures: RefCell::new(Vec::new()),
            acks: RefCell::new(Vec::new()),
            active: RefCell::new(Vec::new()),
            suspended: RefCell::new(Vec::new()),
            fullscreen: RefCell::new(Vec::new()),
            closes: Cell::new(0),
            pings: Cell::new(0),
            suspend_supported: Cell::new(true),
        }
    }
}

impl Object for RecordingBackend {}
hyperwm_utils::impl_castable!(RecordingBackend: dyn IWindowBackend);

impl IWindowBackend for RecordingBackend {
    fn window_backend_base(&self) -> &WindowBackendBase {
        &self.base
    }
    fn valid(&self) -> bool {
        self.valid.get()
    }
    fn is_mapped(&self) -> bool {
        false
    }
    fn type_(&self) -> BackendType {
        self.kind.get()
    }
    fn pid(&self) -> i32 {
        self.pid.get()
    }
    fn surface(&self) -> Sp<WlSurfaceResource> {
        self.surface.borrow().clone()
    }
    fn parent(&self) -> WindowSp {
        self.parent.borrow().lock()
    }
    fn client_id(&self) -> BackendClientId {
        BackendClientId::default()
    }
    fn initial_commit(&self) -> bool {
        false
    }
    fn geometry(&self) -> ClientGeometry {
        ClientGeometry {
            box_: self.geometry.get(),
            position_authoritative: false,
        }
    }
    fn geometry_hints(&self, _: BackendState) -> GeometryHints {
        self.hints.get()
    }
    fn metadata(&self) -> BackendMetadata {
        self.metadata.borrow().clone()
    }
    fn traits(&self) -> BackendTraits {
        *self.traits.borrow()
    }
    fn surface_scale(&self) -> f64 {
        1.0
    }
    fn reported_size(&self) -> Vector2D {
        Vector2D::default()
    }
    fn client_to_logical(&self, box_: &CBox, _: MonitorSp) -> CBox {
        *box_
    }
    fn logical_to_client(&self, box_: &CBox, _: MonitorSp) -> CBox {
        *box_
    }
    fn surface_local_to_buffer(&self, local: Vector2D) -> Vector2D {
        local
    }
    fn buffer_to_surface_local(&self, buffer: Vector2D) -> Vector2D {
        buffer
    }
    fn configure(&self, logical_box: &CBox, _: MonitorSp, force: bool) {
        self.configures.borrow_mut().push((*logical_box, force));
    }
    fn acknowledge_configure(&self, client_box: &CBox) {
        self.acks.borrow_mut().push(*client_box);
    }
    fn set_active(&self, active: bool) {
        self.active.borrow_mut().push(active);
    }
    fn set_fullscreen(&self, fullscreen: bool) {
        self.fullscreen.borrow_mut().push(fullscreen);
    }
    fn set_maximized(&self, _: bool) {}
    fn set_resizing(&self, _: bool) {}
    fn set_suspended(&self, suspended: bool) -> bool {
        if !self.suspend_supported.get() {
            return false;
        }
        self.suspended.borrow_mut().push(suspended);
        true
    }
    fn set_minimized(&self, _: bool) {}
    fn restack_to_top(&self) {}
    fn close(&self) {
        self.closes.set(self.closes.get() + 1);
    }
    fn ping(&self) {
        self.pings.set(self.pings.get() + 1);
    }
    fn attach(&self, window: WindowWp) {
        *self.window.borrow_mut() = window;
    }
}

/// A window on a fresh [`RecordingBackend`], set up by `setup` before the
/// window is created.
pub fn window_with(setup: impl FnOnce(&RecordingBackend)) -> WindowSp {
    let backend = make_unique(RecordingBackend::default());
    setup(&backend);
    let backend: Up<dyn IWindowBackend> = upcast!(backend, dyn IWindowBackend);
    Window::create(backend)
}

/// A window with the given class and title.
pub fn test_window(app_id: &str, title: &str) -> WindowSp {
    window_with(|b| {
        let mut m = b.metadata.borrow_mut();
        m.app_id = app_id.to_string();
        m.title = title.to_string();
    })
}

/// The recording backend of a window made by [`window_with`].
pub fn backend_of(window: &WindowSp) -> &RecordingBackend {
    let any: &dyn std::any::Any = window.backend();
    any.downcast_ref::<RecordingBackend>()
        .expect("a window on a recording backend")
}

/// Emits the backend's map event.
pub fn map(window: &WindowSp) {
    backend_of(window).base.events.map.emit(());
}

/// Emits the backend's unmap event.
pub fn unmap(window: &WindowSp) {
    backend_of(window).base.events.unmap.emit(());
}

/// Emits the backend's commit event.
pub fn commit(window: &WindowSp, initial: bool) {
    backend_of(window).base.events.commit.emit(initial);
}

/// Emits the backend's destroy event.
pub fn destroy(window: &WindowSp) {
    backend_of(window).base.events.destroy.emit(());
}

/// Serves every option with its default (`all_config_values()`, as the
/// configuration manager registers them) and `overrides` on top; keep the
/// returned slots alive for the test.
pub fn serve_options(overrides: &[(&'static str, ConfigData)]) -> HashMap<String, ConfigSlotRef> {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    for (name, data) in overrides {
        slots.insert(name.to_string(), ConfigSlot::shared(data.clone(), false));
    }
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

/// The stage-2 managers a window reaches, as their contract stubs, and the
/// desktop state's singletons (created before any window, as the
/// compositor's manager initialisation does).
pub fn install_managers() {
    use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
    use hyperwm_compositor::managers::anr_manager::{AnrManager, G_ANR_MANAGER};
    use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
    use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
    use hyperwm_compositor::managers::session_lock_manager::{
        G_SESSION_LOCK_MANAGER, SessionLockManager,
    };
    use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
    G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
    G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
    G_INPUT_MANAGER.set(make_unique(InputManager::new()));
    G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
    G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
    G_ANR_MANAGER.set(make_unique(AnrManager::default()));
    window_tracker();
    window_state();
    fading_out_state();
    view_state();
}

/// A monitor without an output at `pos` with `size`.
pub fn test_monitor(name: &str, pos: Vector2D, size: Vector2D) -> MonitorSp {
    use hyperwm_compositor::output::monitor::Monitor;
    let m = hyperwm_utils::memory::make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_string());
    m.id.set(0);
    m.position.set(pos);
    m.size.set(size);
    m.enabled.set(true);
    m
}

/// A visible regular workspace `id` on `monitor`, made its active one.
pub fn test_workspace(id: u32, monitor: &MonitorSp) -> WorkspaceSp {
    let ws = RegularWorkspace::create(
        WorkspaceNumberedId::new(id),
        monitor.clone(),
        String::new(),
        true,
    );
    ws.set_visible(true);
    monitor.active_workspace.set(ws.clone());
    ws
}

/// An event loop manager on a private display (no socket), reset on drop.
pub struct LoopFixture {
    pub display: hyperwm_wayland_server::Display,
    pub event_loop: hyperwm_wayland_server::EventLoop,
}

impl LoopFixture {
    pub fn new() -> LoopFixture {
        use hyperwm_compositor::managers::event_loop::event_loop_manager::{
            EventLoopManager, G_EVENT_LOOP_MANAGER,
        };
        let display = hyperwm_wayland_server::Display::create().expect("wl_display_create");
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));
        LoopFixture {
            display,
            event_loop,
        }
    }

    /// Runs the queued idle callbacks (`do_later`).
    pub fn dispatch(&self) {
        self.event_loop.dispatch(0).expect("dispatch");
    }
}

impl Drop for LoopFixture {
    fn drop(&mut self) {
        hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER.reset();
    }
}

/// A desktop with one monitor and one visible workspace, focused, the
/// options and managers a window needs, and a client whose wl_surfaces the
/// windows of [`Desktop::window_with`] sit on.
pub struct Desktop {
    pub slots: HashMap<String, ConfigSlotRef>,
    pub event_loop: LoopFixture,
    pub client: hyperwm_test_client::harness::TestClient,
    pub compositor: Sp<hyperwm_test_client::client::wayland::CcWlCompositor>,
    pub monitor: MonitorSp,
    pub workspace: WorkspaceSp,
}

impl Desktop {
    pub fn new(overrides: &[(&'static str, ConfigData)]) -> Desktop {
        use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
        use hyperwm_compositor::desktop::state::focus_state::focus_state;
        use hyperwm_compositor::protocols::core::compositor::{
            PROTO_COMPOSITOR, WlCompositorProtocol,
        };
        use hyperwm_test_client::client::wayland as client_wayland;
        use hyperwm_test_client::harness::TestClient;
        use hyperwm_utils::memory::make_unique_cyclic;

        let slots = serve_options(overrides);
        let event_loop = LoopFixture::new();
        let compositor = Compositor::new(true);
        compositor.wl_display.set(Some(event_loop.display.clone()));
        compositor
            .wl_event_loop
            .set(Some(event_loop.event_loop.clone()));
        G_COMPOSITOR.set(make_unique(compositor));
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &hyperwm_protocols::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        {
            use hyperwm_compositor::protocols::fractional_scale::{
                FractionalScaleProtocol, PROTO_FRACTIONAL,
            };
            PROTO_FRACTIONAL.set(make_unique_cyclic(|this| {
                FractionalScaleProtocol::new(
                    this,
                    &hyperwm_protocols::fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE,
                    1,
                    "FractionalScale",
                )
            }));
        }
        install_managers();

        let client = TestClient::connect(&event_loop.display);
        let (registry, globals) = client.globals(&event_loop.display);
        let compositor =
            hyperwm_test_client::client::wayland::CcWlCompositor::new(TestClient::bind(
                &registry,
                &globals,
                &client_wayland::WL_COMPOSITOR_INTERFACE,
                6,
            ));
        client.roundtrip(&event_loop.display);

        let monitor = test_monitor(
            "HEADLESS-1",
            Vector2D::new(0.0, 0.0),
            Vector2D::new(1920.0, 1080.0),
        );
        let workspace = test_workspace(1, &monitor);
        focus_state().raw_monitor_focus(monitor.clone());
        Desktop {
            slots,
            event_loop,
            client,
            compositor,
            monitor,
            workspace,
        }
    }

    /// Sets an option for the rest of the test.
    pub fn set(&self, name: &str, data: ConfigData) {
        self.slots
            .get(name)
            .unwrap_or_else(|| panic!("option {name}"))
            .set_data(data);
    }

    /// A new wl_surface of the desktop's client, as the server sees it.
    pub fn surface(&self) -> Sp<WlSurfaceResource> {
        let surface = hyperwm_test_client::client::wayland::CcWlSurface::new(
            self.compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.client.roundtrip(&self.event_loop.display);
        let id = surface.proxy().expect("surface proxy").id();
        let resource = self
            .client
            .server_client
            .get_object(id)
            .expect("server wl_surface");
        // the client proxy may go: the server resource lives until the client disconnects
        std::mem::forget(surface);
        WlSurfaceResource::from_resource(&resource)
    }

    /// A window on a fresh [`RecordingBackend`] with a surface of its own,
    /// set up by `setup` before the window is created.
    pub fn window_with(&self, setup: impl FnOnce(&RecordingBackend)) -> WindowSp {
        let surface = self.surface();
        window_with(|b| {
            *b.surface.borrow_mut() = surface;
            setup(b);
        })
    }

    /// A window with a surface, the given class and title.
    pub fn window(&self, app_id: &str, title: &str) -> WindowSp {
        self.window_with(|b| {
            let mut m = b.metadata.borrow_mut();
            m.app_id = app_id.to_string();
            m.title = title.to_string();
        })
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        use hyperwm_compositor::compositor::G_COMPOSITOR;
        use hyperwm_compositor::protocols::core::compositor::PROTO_COMPOSITOR;
        self.event_loop.display.destroy_clients();
        hyperwm_compositor::protocols::fractional_scale::PROTO_FRACTIONAL.reset();
        PROTO_COMPOSITOR.reset();
        G_COMPOSITOR.reset();
    }
}
