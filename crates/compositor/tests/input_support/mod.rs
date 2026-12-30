// HyperWM test support (owner: the unit input-core
// of fleet Desktop; docs/DESKTOP.md): the in-process compositor of the input
// manager's tests. A display with `G_COMPOSITOR`, the event loop manager, a
// fresh event bus, every option at its default (with overrides), the desktop
// states, the seat, pointer, keybind, layout and session lock managers, the
// input manager (its real constructor), the globals a client needs (wl_seat,
// wl_compositor, wl_data_device_manager, layer shell, xdg shell), one
// monitor with a fake output, simulated input devices on hyperwm-backend's
// test environment (fixture sysfs tree, fake seat, libinput on simulated
// evdev nodes; crates/backend/tests/common) and a client of
// hyperwm-test-client over a socketpair that records what its seat
// receives. Nothing touches the user's session, real devices,
// $XDG_RUNTIME_DIR or /tmp.

#![allow(dead_code, unused_imports)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_backend::backend::backend::IBackendImplementation;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::backend::session::Session;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::output::output::{IOutput, OutputBase, OutputMode};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_manager::{
    self, ConfigManagerType, ConfigOptionReply, IConfigManager,
};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::{LayerSurfaceSp, MonitorSp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::layer_surface::LayerSurface;
use hyperwm_compositor::event::event_bus::{bus, reset_bus};
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybind_mgr};
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::input::gesture_recognition::{
    G_GESTURE_RECOGNITION, GestureRecognition,
};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::input::trackpad::trackpad_gestures::trackpad_gestures;
use hyperwm_compositor::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::core::subcompositor::{
    PROTO_SUBCOMPOSITOR, WlSubcompositorProtocol,
};
use hyperwm_compositor::protocols::cursor_shape::{CursorShapeProtocol, PROTO_CURSOR_SHAPE};
use hyperwm_compositor::protocols::fractional_scale::{FractionalScaleProtocol, PROTO_FRACTIONAL};
use hyperwm_compositor::protocols::idle_inhibit::{IdleInhibitProtocol, PROTO_IDLE_INHIBIT};
use hyperwm_compositor::protocols::idle_notify::{IdleNotifyProtocol, PROTO_IDLE};
use hyperwm_compositor::protocols::layer_shell::{
    LayerShellProtocol, LayerShellResource, PROTO_LAYER_SHELL,
};
use hyperwm_compositor::protocols::pointer_constraints::{
    PROTO_CONSTRAINTS, PointerConstraintsProtocol,
};
use hyperwm_compositor::protocols::relative_pointer::{
    PROTO_RELATIVE_POINTER, RelativePointerProtocol,
};
use hyperwm_compositor::protocols::xdg_output::{PROTO_XDG_OUTPUT, XdgOutputProtocol};
use hyperwm_compositor::protocols::xdg_shell::{PROTO_XDG_SHELL, XdgShellProtocol};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_compositor::state::workspace::target::Target;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceType,
};
use hyperwm_protocols as server;
use hyperwm_test_client::Proxy;
use hyperwm_test_client::client::wayland::{
    CcWlCompositor, CcWlKeyboard, CcWlPointer, CcWlSeat, CcWlSurface, CcWlTouch,
    WlKeyboardKeyState, WlPointerAxis, WlPointerButtonState,
};
use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZwlrLayerShellV1Layer, ZwlrLayerSurfaceV1Anchor,
    ZwlrLayerSurfaceV1KeyboardInteractivity,
};
use hyperwm_test_client::client::{
    wayland as client_wayland, wlr_layer_shell_unstable_v1 as client_layer,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Display;

/// The window backend without a client (desktop-state's test support): the
/// windows of these tests get a real client surface of the fixture.
#[path = "../desktop_state_support/mod.rs"]
pub mod desktop_state_support;

/// hyperwm-backend's test environment (fixture sysfs tree, fake seat,
/// simulated evdev devices, vendored libinput quirks).
#[path = "../../../backend/tests/common/mod.rs"]
pub mod backend_env;

pub use backend_env::{InputDeviceSpec, TestEnv, TestInputDevice, wait_for};

pub const TOP: u32 = 1;
pub const BOTTOM: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;

// ---------------------------------------------------------------------------
// Fakes
// ---------------------------------------------------------------------------

pub struct FakeTexture {
    pub base: TextureBase,
}

impl Object for FakeTexture {}
hyperwm_utils::impl_castable!(FakeTexture: dyn ITexture);

impl ITexture for FakeTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, _drm_format: u32, _pixels: *mut u8, _stride: u32, _damage: &Region) {}
}

/// An output that is never committed, on the test's null backend.
pub struct FakeOutput {
    pub base: OutputBase,
    pub backend: Sp<dyn IBackendImplementation>,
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

/// A 1920x1080 monitor at `pos` with a fake output on `backend`, added to
/// the monitor state.
pub fn add_monitor(name: &str, id: i64, pos: Vector2D, backend: &Sp<Backend>) -> MonitorSp {
    let implementation = backend
        .get_implementations()
        .first()
        .cloned()
        .unwrap_or_default();
    let output = make_shared(FakeOutput {
        base: OutputBase::default(),
        backend: implementation.clone(),
    });
    // a swapchain without an allocator: it never gets buffers
    output
        .base
        .swapchain
        .set(hyperwm_backend::allocator::swapchain::Swapchain::create(
            Sp::null(),
            implementation,
        ));
    output.base.name.set(name.to_owned());
    let size = Vector2D::new(1920.0, 1080.0);
    let mode = OutputMode {
        pixel_size: size,
        refresh_rate: 60000,
        preferred: true,
        ..OutputMode::default()
    };
    output.base.modes.borrow_mut().push(make_shared(mode));
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.id.set(id);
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
    // the monitor arrangement announces the new layout (the pointer manager
    // learns the monitors' boxes from it)
    bus().events.monitor.layout_changed.emit(());
    monitor
}

/// Every option at its default (`all_config_values()` through the typed
/// value types), with `overrides` on top; keep the slots alive.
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

// ---------------------------------------------------------------------------
// A configuration manager over the served options
// ---------------------------------------------------------------------------

/// A value of a device section.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceValue {
    Int(i32),
    Float(f32),
    Str(String),
    Vec(f64, f64),
}

/// `Config::mgr()` for the tests: the served options and device sections
/// written by the test (`input:device` entries of the `devices` list).
pub struct TestConfigManager {
    pub slots: HashMap<String, ConfigSlotRef>,
    pub devices: RefCell<HashMap<String, HashMap<String, DeviceValue>>>,
}

impl Object for TestConfigManager {}
hyperwm_utils::impl_castable!(TestConfigManager: dyn IConfigManager);

impl TestConfigManager {
    fn device_value(&self, dev: &str, field: &str) -> Option<DeviceValue> {
        self.devices
            .borrow()
            .get(dev)
            .and_then(|d| d.get(field).cloned())
    }
}

impl IConfigManager for TestConfigManager {
    fn type_(&self) -> ConfigManagerType {
        ConfigManagerType::Lua
    }
    fn init(&self) {}
    fn reload(&self) {}
    fn verify(&self) -> String {
        String::new()
    }
    fn get_device_int(&self, dev: &str, field: &str, fallback: &str) -> i32 {
        match self.device_value(dev, field) {
            Some(DeviceValue::Int(v)) => v,
            _ if !fallback.is_empty() => {
                hyperwm_compositor::config::config_value::ConfigValue::<i64>::new(fallback).get()
                    as i32
            }
            _ => 0,
        }
    }
    fn get_device_float(&self, dev: &str, field: &str, fallback: &str) -> f32 {
        match self.device_value(dev, field) {
            Some(DeviceValue::Float(v)) => v,
            _ if !fallback.is_empty() => {
                hyperwm_compositor::config::config_value::ConfigValue::<f32>::new(fallback).get()
            }
            _ => 0.0,
        }
    }
    fn get_device_vec(&self, dev: &str, field: &str, fallback: &str) -> Vector2D {
        match self.device_value(dev, field) {
            Some(DeviceValue::Vec(x, y)) => Vector2D::new(x, y),
            _ if !fallback.is_empty() => {
                let v = hyperwm_compositor::config::config_value::ConfigValue::<
                    hyperwm_config::shared::types::Vec2,
                >::new(fallback)
                .get();
                Vector2D::new(v.x as f64, v.y as f64)
            }
            _ => Vector2D::default(),
        }
    }
    fn get_device_string(&self, dev: &str, field: &str, fallback: &str) -> String {
        match self.device_value(dev, field) {
            Some(DeviceValue::Str(v)) => v,
            _ if !fallback.is_empty() => {
                let s =
                    hyperwm_compositor::config::config_value::ConfigValue::<String>::new(fallback)
                        .get();
                if s == hyperwm_config::macros::STRVAL_EMPTY {
                    String::new()
                } else {
                    s
                }
            }
            _ => String::new(),
        }
    }
    fn device_config_explicitly_set(&self, dev: &str, field: &str) -> bool {
        self.device_value(dev, field).is_some()
    }
    fn device_config_exists(&self, dev: &str) -> bool {
        self.devices.borrow().contains_key(dev)
    }
    fn get_config_value(&self, _name: &str) -> ConfigOptionReply {
        ConfigOptionReply::default()
    }
    fn get_config_slot(&self, name: &str) -> Option<ConfigSlotRef> {
        self.slots.get(name).cloned()
    }
    fn get_main_config_path(&self) -> String {
        String::new()
    }
    fn current_config_path(&self) -> String {
        String::new()
    }
    fn get_config_string(&self) -> String {
        String::new()
    }
    fn get_config_paths(&self) -> Vec<String> {
        Vec::new()
    }
    fn config_loaded(&self) -> bool {
        true
    }
    fn config_verif_passed(&self) -> bool {
        true
    }
    fn get_errors(&self) -> String {
        String::new()
    }
    fn generate_default_config(
        &self,
        _path: &std::path::Path,
        _safe_mode: bool,
    ) -> Result<(), String> {
        Ok(())
    }
    fn warn_deprecated(&self, _what: String, _why: String) {}
    fn clear_deprecations(&self) {}
    fn deprecation_notices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// The test configuration manager in `Config::mgr()`.
pub fn config_mgr() -> hyperwm_utils::memory::Pinned<TestConfigManager> {
    hyperwm_utils::memory::dynamic_pointer_cast::<TestConfigManager, _>(
        &TEST_CONFIG.with(|c| c.borrow().clone()),
    )
    .try_pin()
    .expect("the test configuration manager")
}

thread_local! {
    static TEST_CONFIG: RefCell<hyperwm_utils::memory::Wp<dyn IConfigManager>> = RefCell::new(hyperwm_utils::memory::Wp::null());
}

/// Writes `field` of the device section `dev`.
pub fn set_device_config(dev: &str, field: &str, value: DeviceValue) {
    config_mgr()
        .devices
        .borrow_mut()
        .entry(dev.to_string())
        .or_default()
        .insert(field.to_string(), value);
}

// ---------------------------------------------------------------------------
// What the client's seat received
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum SeatEvent {
    PointerEnter {
        surface: u32,
        x: f64,
        y: f64,
    },
    PointerLeave {
        surface: u32,
    },
    PointerMotion {
        x: f64,
        y: f64,
    },
    PointerButton {
        button: u32,
        pressed: bool,
    },
    PointerAxis {
        axis: u32,
        value: f64,
    },
    PointerAxisValue120 {
        axis: u32,
        value120: i32,
    },
    PointerFrame,
    KeyboardEnter {
        surface: u32,
    },
    KeyboardLeave {
        surface: u32,
    },
    Key {
        key: u32,
        pressed: bool,
    },
    Modifiers {
        depressed: u32,
        latched: u32,
        locked: u32,
        group: u32,
    },
    TouchDown {
        surface: u32,
        id: i32,
        x: f64,
        y: f64,
    },
    TouchUp {
        id: i32,
    },
    TouchMotion {
        id: i32,
        x: f64,
        y: f64,
    },
    TouchCancel,
}

pub type SeatLog = Rc<RefCell<Vec<SeatEvent>>>;

fn proxy_id(p: Option<&Proxy>) -> u32 {
    p.map(|p| p.id()).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

/// A client surface with its server resource and a texture switch.
pub struct Surf {
    pub surface: Sp<CcWlSurface>,
    pub server: Sp<WlSurfaceResource>,
    /// On commit: `Some(true)` gives the surface a texture of `size` (a
    /// buffer the test has no pixels for), `Some(false)` takes it away.
    pub texture: Rc<Cell<Option<bool>>>,
    /// The size of the texture `texture` gives.
    pub size: Rc<Cell<Vector2D>>,
    pub _listener: ListenerHandle,
}

impl Surf {
    pub fn id(&self) -> u32 {
        self.surface.proxy().expect("surface proxy").id()
    }
}

/// A mapped layer surface.
pub struct Layer {
    pub layer_surface: Sp<CcZwlrLayerSurfaceV1>,
    pub server: Sp<LayerShellResource>,
    pub surf: Surf,
    pub configures: Rc<RefCell<Vec<(u32, u32, u32)>>>,
}

impl Layer {
    pub fn view(&self) -> LayerSurfaceSp {
        LayerSurface::from_view(self.surf.server.desktop_surface.pin().view())
    }
}

/// The simulated devices' world: the backend's test environment, a null
/// backend with a session on the fake seat, libinput on simulated nodes.
pub struct Devices {
    pub env: TestEnv,
    pub backend: Sp<Backend>,
    pub session: Sp<hyperwm_backend::backend::session::Session>,
    _listeners: Vec<ListenerHandle>,
}

impl Devices {
    fn new(name: &str) -> Devices {
        let env = TestEnv::new(name, vec![]);
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Null,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            &env.backend_options(false),
        );
        assert!(backend.valid());
        let session = Session::attempt(backend.clone());
        assert!(session.valid(), "{:?}", env.logs.borrow());
        backend.session.set(session.clone());
        backend.ready.set(true);

        // the compositor's init_all_signals: the backend's new devices go to the input manager.
        let listeners = vec![
            backend.events.new_pointer.listen(|dev| {
                let im = G_INPUT_MANAGER.pin();
                im.new_backend_mouse(dev.clone());
                im.update_capabilities();
            }),
            backend.events.new_keyboard.listen(|dev| {
                let im = G_INPUT_MANAGER.pin();
                im.new_backend_keyboard(dev.clone());
                im.update_capabilities();
            }),
            backend.events.new_touch.listen(|dev| {
                let im = G_INPUT_MANAGER.pin();
                im.new_touch_device(dev.clone());
                im.update_capabilities();
            }),
            backend.events.new_switch.listen(|dev| {
                G_INPUT_MANAGER.pin().new_switch(dev.clone());
            }),
        ];

        Devices {
            env,
            backend,
            session,
            _listeners: listeners,
        }
    }

    /// libinput's pending events to the backend's devices.
    pub fn dispatch(&self) {
        self.session.dispatch_libinput_events();
    }

    /// Writes events (each `(type, code, value)`) and a `SYN_REPORT`, then
    /// dispatches them.
    pub fn send(&self, dev: &TestInputDevice, events: &[(u16, u16, i32)]) {
        for &(t, c, v) in events {
            dev.event(t, c, v);
        }
        dev.sync();
        self.dispatch();
    }

    /// Writes events and a `SYN_REPORT`, then dispatches past libinput's
    /// timers (a button release waits for its debounce timer; libinput's
    /// `DEBOUNCE_TIMEOUT_BOUNCE` is 25 ms).
    pub fn send_settled(&self, dev: &TestInputDevice, events: &[(u16, u16, i32)]) {
        self.send(dev, events);
        std::thread::sleep(std::time::Duration::from_millis(40));
        self.dispatch();
    }

    /// Adds a simulated device and dispatches until the backend announced it.
    pub fn add(&self, spec: &InputDeviceSpec) -> TestInputDevice {
        let dev = self.env.add_input_device(spec);
        let name = spec.name.clone();
        let session = self.session.clone();
        assert!(
            wait_for(
                || self.dispatch(),
                || session.libinput_devices.any(|d| d.name.get() == name)
            ),
            "{} never appeared: {:?}",
            spec.name,
            self.env.logs.borrow()
        );
        dev
    }
}

pub struct Fixture {
    pub display: Display,
    pub client: TestClient,
    pub registry: Sp<hyperwm_test_client::client::wayland::CcWlRegistry>,
    pub globals: Vec<(u32, String, u32)>,
    pub compositor: Sp<CcWlCompositor>,
    pub layer_shell: Sp<CcZwlrLayerShellV1>,
    pub seat: Sp<CcWlSeat>,
    pub pointer: Option<Sp<CcWlPointer>>,
    pub keyboard: Option<Sp<CcWlKeyboard>>,
    pub touch: Option<Sp<CcWlTouch>>,
    pub log: SeatLog,
    pub monitor: MonitorSp,
    pub devices: Devices,
    _options: HashMap<String, ConfigSlotRef>,
}

impl Fixture {
    /// The compositor with every option at its default but `overrides`;
    /// `name` names the simulated devices' fixture tree.
    pub fn new(name: &str, overrides: &[(&'static str, ConfigData)]) -> Fixture {
        // the keymaps come from libxkbcommon's test data (crates/xkb/tests/data), never the host's
        // SAFETY: tests of this target set it to the same value; nothing reads the environment concurrently in setup.
        unsafe {
            std::env::set_var(
                "XKB_CONFIG_ROOT",
                concat!(env!("CARGO_MANIFEST_DIR"), "/../xkb/tests/data"),
            );
        }

        reset_bus();
        let _ = layer_state();
        let _ = window_state();
        let _ = other_view_state();
        let _ = view_state();
        let options = serve_options(overrides);
        let manager: hyperwm_utils::memory::Up<dyn IConfigManager> = upcast!(
            make_unique(TestConfigManager {
                slots: options.clone(),
                devices: RefCell::new(HashMap::new()),
            }),
            dyn IConfigManager
        );
        TEST_CONFIG.with(|c| *c.borrow_mut() = manager.downgrade());
        config_manager::set_mgr(manager);

        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(comp));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));
        // the timers fire from the loop the tests dispatch
        G_EVENT_LOOP_MANAGER.pin().watch_timers();

        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(this, &server::wayland::WL_SEAT_INTERFACE, 9, "WLSeat")
        }));
        PROTO_DATA.set(make_unique_cyclic(|this| {
            WlDataDeviceProtocol::new(
                this,
                &server::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
                3,
                "WLDataDevice",
            )
        }));
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        PROTO_SUBCOMPOSITOR.set(make_unique_cyclic(|this| {
            WlSubcompositorProtocol::new(
                this,
                &server::wayland::WL_SUBCOMPOSITOR_INTERFACE,
                1,
                "WLSubcompositor",
            )
        }));
        PROTO_FRACTIONAL.set(make_unique_cyclic(|this| {
            FractionalScaleProtocol::new(
                this,
                &server::fractional_scale_v1::WP_FRACTIONAL_SCALE_MANAGER_V1_INTERFACE,
                1,
                "FractionalScale",
            )
        }));
        PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
            LayerShellProtocol::new(
                this,
                &server::wlr_layer_shell_unstable_v1::ZWLR_LAYER_SHELL_V1_INTERFACE,
                5,
                "LayerShell",
            )
        }));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(
                this,
                &server::xdg_shell::XDG_WM_BASE_INTERFACE,
                7,
                "XDGShell",
            )
        }));
        PROTO_CURSOR_SHAPE.set(make_unique_cyclic(|this| {
            CursorShapeProtocol::new(
                this,
                &server::cursor_shape_v1::WP_CURSOR_SHAPE_MANAGER_V1_INTERFACE,
                2,
                "CursorShape",
            )
        }));
        PROTO_IDLE_INHIBIT.set(make_unique_cyclic(|this| {
            IdleInhibitProtocol::new(
                this,
                &server::idle_inhibit_unstable_v1::ZWP_IDLE_INHIBIT_MANAGER_V1_INTERFACE,
                1,
                "IdleInhibit",
            )
        }));
        PROTO_RELATIVE_POINTER.set(make_unique_cyclic(|this| {
            RelativePointerProtocol::new(
                this,
                &server::relative_pointer_unstable_v1::ZWP_RELATIVE_POINTER_MANAGER_V1_INTERFACE,
                1,
                "RelativePointer",
            )
        }));
        PROTO_CONSTRAINTS.set(make_unique_cyclic(|this| {
            PointerConstraintsProtocol::new(
                this,
                &server::pointer_constraints_unstable_v1::ZWP_POINTER_CONSTRAINTS_V1_INTERFACE,
                1,
                "PointerConstraints",
            )
        }));
        PROTO_IDLE.set(make_unique_cyclic(|this| {
            IdleNotifyProtocol::new(
                this,
                &server::ext_idle_notify_v1::EXT_IDLE_NOTIFIER_V1_INTERFACE,
                2,
                "IdleNotify",
            )
        }));
        PROTO_XDG_OUTPUT.set(make_unique_cyclic(|this| {
            XdgOutputProtocol::new(
                this,
                &server::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
                3,
                "zxdg_output_manager_v1",
            )
        }));

        // init_managers' order: the seat and session lock managers, the
        // keybind manager, the pointer manager, then the input manager.
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        keybind_mgr().set(make_unique(KeybindManager::new()));
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));
        G_INPUT_MANAGER.set(InputManager::create());
        // HyperWM: the gesture recognition, right after the input manager (docs/DESKTOP.md, section 4.13)
        G_GESTURE_RECOGNITION.set(make_unique(GestureRecognition::new()));
        G_GESTURE_RECOGNITION.pin().reload_config();

        let devices = Devices::new(name);

        let monitor = add_monitor("TEST-1", 0, Vector2D::new(0.0, 0.0), &devices.backend);
        // workspace 1, shown on the monitor (the workspace state's own creation path)
        if !monitor.active_workspace.get().valid() {
            let target = Target {
                id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(1))),
                address: "1".to_string(),
                display_name: "1".to_string(),
                type_: WorkspaceType::Normal,
            };
            let ws = state().create(&target, monitor.clone(), true);
            ws.set_visible(true);
            monitor.active_workspace.set(ws);
        }
        focus_state().raw_monitor_focus(monitor.clone());

        let client = TestClient::connect(&display);
        let (registry, globals) = client.globals(&display);
        let compositor = CcWlCompositor::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_COMPOSITOR_INTERFACE,
            6,
        ));
        let layer_shell = CcZwlrLayerShellV1::new(TestClient::bind(
            &registry,
            &globals,
            &client_layer::ZWLR_LAYER_SHELL_V1_INTERFACE,
            5,
        ));
        let seat = CcWlSeat::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_SEAT_INTERFACE,
            9,
        ));

        let f = Fixture {
            display,
            client,
            registry,
            globals,
            compositor,
            layer_shell,
            seat,
            pointer: None,
            keyboard: None,
            touch: None,
            log: Rc::new(RefCell::new(Vec::new())),
            monitor,
            devices,
            _options: options,
        };
        f.roundtrip();
        f
    }

    pub fn roundtrip(&self) {
        self.client.roundtrip(&self.display);
    }

    /// Binds the global `interface` at `version` for the client.
    pub fn bind(&self, interface: &'static hyperwm_test_client::Interface, version: u32) -> Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    /// Runs the compositor's event loop and the client for `ms` milliseconds.
    pub fn run_for(&self, ms: u64) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        let event_loop = self.display.get_event_loop();
        while std::time::Instant::now() < deadline {
            event_loop.dispatch(5).expect("dispatch");
            self.roundtrip();
        }
    }

    /// Moves the simulated mouse so that the cursor lands on `(x, y)`
    /// (libinput's unaccelerated counts are logical pixels with
    /// `input:force_no_accel`).
    pub fn move_to(&self, mouse: &TestInputDevice, x: f64, y: f64) {
        let now = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
        let dx = (x - now.x).round() as i32;
        let dy = (y - now.y).round() as i32;
        let mut events = Vec::new();
        if dx != 0 {
            events.push((hypertk_evdev::EV_REL, hypertk_evdev::REL_X, dx));
        }
        if dy != 0 {
            events.push((hypertk_evdev::EV_REL, hypertk_evdev::REL_Y, dy));
        }
        if !events.is_empty() {
            self.devices.send(mouse, &events);
        }
        assert_eq!(
            G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
            Vector2D::new(x, y),
            "the cursor did not land where the mouse was moved"
        );
    }

    /// The client's wl_pointer, wl_keyboard and wl_touch, recording into
    /// `log` (after the seat announced its capabilities).
    pub fn bind_seat_devices(&mut self) {
        let log = self.log.clone();
        let pointer = CcWlPointer::new(self.seat.send_get_pointer().expect("get_pointer"));
        {
            let l = log.clone();
            pointer.set_enter(move |_, _, s, x, y| {
                l.borrow_mut().push(SeatEvent::PointerEnter {
                    surface: proxy_id(s),
                    x: x.to_f64(),
                    y: y.to_f64(),
                })
            });
            let l = log.clone();
            pointer.set_leave(move |_, _, s| {
                l.borrow_mut().push(SeatEvent::PointerLeave {
                    surface: proxy_id(s),
                })
            });
            let l = log.clone();
            pointer.set_motion(move |_, _, x, y| {
                l.borrow_mut().push(SeatEvent::PointerMotion {
                    x: x.to_f64(),
                    y: y.to_f64(),
                })
            });
            let l = log.clone();
            pointer.set_button(move |_, _, _, button, state| {
                l.borrow_mut().push(SeatEvent::PointerButton {
                    button,
                    pressed: state == WlPointerButtonState::PRESSED,
                })
            });
            let l = log.clone();
            pointer.set_axis(move |_, _, axis, value| {
                l.borrow_mut().push(SeatEvent::PointerAxis {
                    axis: axis.0,
                    value: value.to_f64(),
                })
            });
            let l = log.clone();
            pointer.set_axis_value120(move |_, axis, value120| {
                l.borrow_mut().push(SeatEvent::PointerAxisValue120 {
                    axis: axis.0,
                    value120,
                })
            });
            let l = log.clone();
            pointer.set_frame(move |_| l.borrow_mut().push(SeatEvent::PointerFrame));
        }
        let keyboard = CcWlKeyboard::new(self.seat.send_get_keyboard().expect("get_keyboard"));
        {
            let l = log.clone();
            keyboard.set_enter(move |_, _, s, _| {
                l.borrow_mut().push(SeatEvent::KeyboardEnter {
                    surface: proxy_id(s),
                })
            });
            let l = log.clone();
            keyboard.set_leave(move |_, _, s| {
                l.borrow_mut().push(SeatEvent::KeyboardLeave {
                    surface: proxy_id(s),
                })
            });
            let l = log.clone();
            keyboard.set_key(move |_, _, _, key, state| {
                l.borrow_mut().push(SeatEvent::Key {
                    key,
                    pressed: state == WlKeyboardKeyState::PRESSED,
                })
            });
            let l = log.clone();
            keyboard.set_modifiers(move |_, _, depressed, latched, locked, group| {
                l.borrow_mut().push(SeatEvent::Modifiers {
                    depressed,
                    latched,
                    locked,
                    group,
                })
            });
        }
        let touch = CcWlTouch::new(self.seat.send_get_touch().expect("get_touch"));
        {
            let l = log.clone();
            touch.set_down(move |_, _, _, s, id, x, y| {
                l.borrow_mut().push(SeatEvent::TouchDown {
                    surface: proxy_id(s),
                    id,
                    x: x.to_f64(),
                    y: y.to_f64(),
                })
            });
            let l = log.clone();
            touch.set_up(move |_, _, _, id| l.borrow_mut().push(SeatEvent::TouchUp { id }));
            let l = log.clone();
            touch.set_motion(move |_, _, id, x, y| {
                l.borrow_mut().push(SeatEvent::TouchMotion {
                    id,
                    x: x.to_f64(),
                    y: y.to_f64(),
                })
            });
            let l = log.clone();
            touch.set_cancel(move |_| l.borrow_mut().push(SeatEvent::TouchCancel));
        }
        self.pointer = Some(pointer);
        self.keyboard = Some(keyboard);
        self.touch = Some(touch);
        self.roundtrip();
    }

    /// Takes what the client's seat received so far.
    pub fn take_log(&self) -> Vec<SeatEvent> {
        self.roundtrip();
        std::mem::take(&mut *self.log.borrow_mut())
    }

    pub fn surface(&self) -> Surf {
        let surface = CcWlSurface::new(
            self.compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        self.roundtrip();
        let id = surface.proxy().expect("surface proxy").id();
        let server = WlSurfaceResource::from_resource(
            &self
                .client
                .server_client
                .get_object(id)
                .expect("server wl_surface"),
        );
        assert!(server.valid());
        let texture = Rc::new(Cell::new(None));
        let size = Rc::new(Cell::new(Vector2D::default()));
        let t = texture.clone();
        let sz = size.clone();
        let w = server.downgrade();
        let listener = server.events.commit.listen(move |_| {
            let surface = w.pin();
            match t.get() {
                Some(true) => {
                    let mut current = surface.current.borrow_mut();
                    current.texture = upcast!(
                        make_shared(FakeTexture {
                            base: TextureBase::default()
                        }),
                        dyn ITexture
                    );
                    current.size = sz.get();
                }
                Some(false) => {
                    let mut current = surface.current.borrow_mut();
                    current.texture = Sp::null();
                    current.size = Vector2D::default();
                }
                None => {}
            }
        });
        Surf {
            surface,
            server,
            texture,
            size,
            _listener: listener,
        }
    }

    /// A mapped window at `b` whose surface is a client surface of `b`'s
    /// size (a test window backend; desktop-state's test support).
    pub fn window(
        &self,
        app_id: &str,
        b: hyperwm_utils::math::CBox,
    ) -> (hyperwm_compositor::desktop::desktop_types::WindowSp, Surf) {
        let surf = self.surface();
        surf.texture.set(Some(true));
        surf.size.set(b.size());
        surf.surface.send_commit();
        self.roundtrip();
        let w = desktop_state_support::test_window_on(app_id, app_id, None, surf.server.clone());
        desktop_state_support::map(&w);
        w.geometric
            .position_animation()
            .pin()
            .set_value_and_warp(b.pos());
        w.geometric
            .size_animation()
            .pin()
            .set_value_and_warp(b.size());
        {
            use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable as _;
            w.alpha().warp(false);
        }
        (w, surf)
    }

    /// A mapped layer surface of `size` anchored at `anchor` on `layer`,
    /// with `interactivity`.
    pub fn layer(&self, layer: u32, size: (u32, u32), anchor: u32, interactivity: u32) -> Layer {
        let surf = self.surface();
        let layer_surface = CcZwlrLayerSurfaceV1::new(
            self.layer_shell
                .send_get_layer_surface(
                    &surf.surface,
                    None,
                    ZwlrLayerShellV1Layer(layer),
                    "input-test",
                )
                .expect("get_layer_surface"),
        );
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        layer_surface.set_configure(move |_, serial, w, h| c.borrow_mut().push((serial, w, h)));
        self.roundtrip();
        let server = PROTO_LAYER_SHELL
            .pin()
            .layers()
            .last()
            .expect("server layer")
            .clone();
        layer_surface.send_set_size(size.0, size.1);
        layer_surface.send_set_anchor(ZwlrLayerSurfaceV1Anchor(anchor));
        layer_surface.send_set_keyboard_interactivity(ZwlrLayerSurfaceV1KeyboardInteractivity(
            interactivity,
        ));
        surf.surface.send_commit();
        self.roundtrip();
        let serial = configures.borrow().last().expect("configure").0;
        layer_surface.send_ack_configure(serial);
        surf.texture.set(Some(true));
        surf.size
            .set(Vector2D::new(f64::from(size.0), f64::from(size.1)));
        surf.surface.send_damage(0, 0, size.0 as i32, size.1 as i32);
        surf.surface.send_commit();
        self.roundtrip();
        let layer = Layer {
            layer_surface,
            server,
            surf,
            configures,
        };
        // the fade-in ends at once (no animation tick runs in the tests): a layer at alpha 0 takes no input
        {
            use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable as _;
            layer.view().alpha().warp(false);
        }
        layer
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        hyperwm_compositor::embed::registration::stop_shell();
        hyperwm_compositor::managers::input::touch::set_proc_maps_reader(None);
        G_GESTURE_RECOGNITION.reset();
        if let Some(tg) = trackpad_gestures().try_pin() {
            tg.clear_gestures();
            tg.set_builtin_bindings(false, false, false);
            tg.clear_active();
        }
        if let Some(swipe) = unified_workspace_swipe().try_pin() {
            swipe.abandon();
        }
        self.display.destroy_clients();
        layer_state().clear();
        window_state().clear();
        other_view_state().clear();
        state().clear();
        G_INPUT_MANAGER.reset();
        pointer_manager::mgr().reset();
        keybind_mgr().reset();
        PROTO_IDLE.reset();
        PROTO_CONSTRAINTS.reset();
        PROTO_RELATIVE_POINTER.reset();
        PROTO_IDLE_INHIBIT.reset();
        PROTO_CURSOR_SHAPE.reset();
        PROTO_XDG_OUTPUT.reset();
        PROTO_XDG_SHELL.reset();
        PROTO_LAYER_SHELL.reset();
        PROTO_FRACTIONAL.reset();
        PROTO_SUBCOMPOSITOR.reset();
        PROTO_COMPOSITOR.reset();
        PROTO_DATA.reset();
        PROTO_SEAT.reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        reset_monitor_state();
        self.display.destroy();
        config_manager::set_mgr(hyperwm_utils::memory::Up::null());
        reset_bus();
        set_populate_hook(None);
        flush_caches();
    }
}
