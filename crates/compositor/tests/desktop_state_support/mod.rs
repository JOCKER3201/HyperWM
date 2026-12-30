// HyperWM test support for the unit desktop-state's tests: a window backend with no client behind it, so windows can
// be created in-process, and the options the desktop state reads.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use hyperwm_compositor::desktop::view::window::window::Window;
use hyperwm_compositor::desktop::view::window::window_backend::{
    BackendClientId, BackendMetadata, BackendState, BackendTraits, BackendType, ClientGeometry,
    GeometryHints, IWindowBackend, WindowBackendBase,
};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, make_unique};
use hyperwm_utils::upcast;

/// A window backend without a client: every request is recorded or ignored.
pub struct TestWindowBackend {
    pub base: WindowBackendBase,
    pub metadata: RefCell<BackendMetadata>,
    pub traits: RefCell<BackendTraits>,
    pub geometry: Cell<CBox>,
    pub pid: Cell<i32>,
    pub kind: Cell<BackendType>,
    pub parent: RefCell<WindowWp>,
    pub window: RefCell<WindowWp>,
    pub active: Cell<Option<bool>>,
    pub suspended: Cell<Option<bool>>,
    pub surface: RefCell<Sp<WlSurfaceResource>>,
    /// The close requests received (added by overview-glue for the overview's tests; desktop-state keeps it).
    pub closes: Cell<u32>,
}

impl Default for TestWindowBackend {
    fn default() -> Self {
        TestWindowBackend {
            base: WindowBackendBase::new(),
            metadata: RefCell::new(BackendMetadata::default()),
            traits: RefCell::new(BackendTraits {
                wants_focus: true,
                ..BackendTraits::default()
            }),
            geometry: Cell::new(CBox::default()),
            pid: Cell::new(0),
            kind: Cell::new(BackendType::Wayland),
            parent: RefCell::new(WindowWp::default()),
            window: RefCell::new(WindowWp::default()),
            active: Cell::new(None),
            suspended: Cell::new(None),
            surface: RefCell::new(Sp::null()),
            closes: Cell::new(0),
        }
    }
}

impl Object for TestWindowBackend {}
hyperwm_utils::impl_castable!(TestWindowBackend: dyn IWindowBackend);

impl IWindowBackend for TestWindowBackend {
    fn window_backend_base(&self) -> &WindowBackendBase {
        &self.base
    }
    fn valid(&self) -> bool {
        true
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
        GeometryHints::default()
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
        self.geometry.get().size()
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
    fn configure(&self, logical_box: &CBox, _: MonitorSp, _: bool) {
        self.geometry.set(*logical_box);
    }
    fn acknowledge_configure(&self, _: &CBox) {}
    fn set_active(&self, active: bool) {
        self.active.set(Some(active));
    }
    fn set_fullscreen(&self, _: bool) {}
    fn set_maximized(&self, _: bool) {}
    fn set_resizing(&self, _: bool) {}
    fn set_suspended(&self, suspended: bool) -> bool {
        self.suspended.set(Some(suspended));
        true
    }
    fn set_minimized(&self, _: bool) {}
    fn restack_to_top(&self) {}
    fn close(&self) {
        self.closes.set(self.closes.get() + 1);
    }
    fn ping(&self) {}
    fn attach(&self, window: WindowWp) {
        *self.window.borrow_mut() = window;
    }
}

/// A window on a [`TestWindowBackend`] with the given metadata.
pub fn test_window(app_id: &str, title: &str, tag: Option<&str>) -> WindowSp {
    test_window_on(app_id, title, tag, Sp::null())
}

/// A window on a [`TestWindowBackend`] whose surface is `surface`.
pub fn test_window_on(
    app_id: &str,
    title: &str,
    tag: Option<&str>,
    surface: Sp<WlSurfaceResource>,
) -> WindowSp {
    let backend = make_unique(TestWindowBackend::default());
    *backend.surface.borrow_mut() = surface;
    {
        let mut m = backend.metadata.borrow_mut();
        m.app_id = app_id.to_string();
        m.title = title.to_string();
        m.tag = tag.map(str::to_string);
    }
    let backend: Up<dyn IWindowBackend> = upcast!(backend, dyn IWindowBackend);
    let window = Window::create(backend);
    window.metadata().update_app_id(app_id);
    window.metadata().initialize_on_first_map(title, app_id);
    window
}

/// The test backend of a window made by [`test_window`].
pub fn backend_of(window: &WindowSp) -> &TestWindowBackend {
    let any: &dyn std::any::Any = window.backend();
    any.downcast_ref::<TestWindowBackend>()
        .expect("a test window")
}

/// Serves every option of the configuration with its default
/// (`all_config_values()`, as the configuration manager registers them),
/// with `overrides` on top; keep the returned slots alive for the test.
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

/// No overrides: every option keeps its default.
pub fn default_options() -> Vec<(&'static str, ConfigData)> {
    Vec::new()
}

/// The stage-2 managers a mapped window reaches, as their contract stubs
/// (docs/DESKTOP.md, section 3.1).
pub fn install_managers() {
    use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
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
}

/// A monitor without an output at `pos` with `size`, named `name`.
pub fn test_monitor(name: &str, pos: Vector2D, size: Vector2D) -> MonitorSp {
    use hyperwm_compositor::output::monitor::Monitor;
    let m = hyperwm_utils::memory::make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_string());
    m.position.set(pos);
    m.size.set(size);
    m.enabled.set(true);
    m
}

/// Maps a test window (its backend's map event).
pub fn map(window: &WindowSp) {
    backend_of(window).base.events.map.emit(());
}

/// An event loop manager on a private display (no socket), reset on drop.
pub struct LoopFixture {
    _display: hyperwm_wayland_server::Display,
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
            _display: display,
            event_loop,
        }
    }

    pub fn dispatch(&self) {
        self.event_loop.dispatch(0).expect("dispatch");
    }
}

impl Drop for LoopFixture {
    fn drop(&mut self) {
        hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER.reset();
    }
}
