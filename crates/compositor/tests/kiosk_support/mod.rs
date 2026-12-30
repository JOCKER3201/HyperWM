// HyperWM test support (unit kiosk of fleet Picture
// and tools; docs/KIOSK.md): the in-process compositor of the kiosk tests.
// The compositor's protocol manager with every global, the managers a
// window reaches, hyperwm-backend's headless backend with a fake allocator
// (outputs that connect through `Monitor::on_connect`, as in tests/monitor.rs),
// the kiosk manager with a private runtime directory under
// CARGO_TARGET_TMPDIR, and clients: ordinary ones over a socketpair and
// kiosk ones through the socket of a kiosk output. Nothing touches the
// user's session, $XDG_RUNTIME_DIR or /tmp.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
    IBackendImplementation,
};
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::output::output::IOutput;
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp};
use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::kiosk::kiosk_manager::{G_KIOSK_MANAGER, KioskManager};
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::anr_manager::{AnrManager, G_ANR_MANAGER};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::protocol_manager::{G_PROTOCOL_MANAGER, ProtocolManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::state::state as workspace_state;
use hyperwm_test_client::client::wayland::{CcWlCompositor, CcWlSurface};
use hyperwm_test_client::client::xdg_shell::{
    CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XDG_WM_BASE_INTERFACE,
};
use hyperwm_test_client::client::{
    wayland as client_wayland, xdg_dialog_v1 as client_dialog, xdg_shell as client_xdg,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_test_client::{Connection, Interface};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Wp, make_shared, make_shared_cyclic, make_unique, make_unique_cyclic,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Display;

#[path = "../common/mod.rs"]
pub mod common;
use common::{Fixture as CompositorFixture, Globals};

// ---------------------------------------------------------------------------
// The headless backend
// ---------------------------------------------------------------------------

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

/// An allocator that hands out storage-less buffers.
struct FakeAllocator {
    backend: Wp<Backend>,
}

impl Object for FakeAllocator {}
hyperwm_utils::impl_castable!(FakeAllocator: dyn IAllocator);

impl IAllocator for FakeAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let buffer = make_shared(FakeBuffer {
            base: BufferBase::default(),
        });
        buffer.base.size.set(params.size);
        upcast!(buffer, dyn IBuffer)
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

/// A texture the surfaces get on commit, as the renderer would give them.
struct FakeTexture {
    base: TextureBase,
}

impl Object for FakeTexture {}
hyperwm_utils::impl_castable!(FakeTexture: dyn ITexture);

impl ITexture for FakeTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }
    fn update(&self, _drm_format: u32, _pixels: *mut u8, _stride: u32, _damage: &Region) {}
}

pub fn fake_texture() -> Sp<dyn ITexture> {
    upcast!(
        make_shared(FakeTexture {
            base: TextureBase::default()
        }),
        dyn ITexture
    )
}

fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect()
}

/// Serves every option at its default (`all_config_values()`), with
/// `overrides` on top.
fn serve_options(overrides: &[(&'static str, ConfigData)]) -> HashMap<String, ConfigSlotRef> {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    for (name, data) in overrides {
        slots.insert(name.to_string(), ConfigSlot::shared(data.clone(), true));
    }
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

pub fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

pub fn rule(name: &str) -> MonitorRule {
    MonitorRule {
        name: name.to_string(),
        ..MonitorRule::default()
    }
}

pub fn kiosk_rule(name: &str) -> MonitorRule {
    MonitorRule {
        name: name.to_string(),
        kiosk: true,
        ..MonitorRule::default()
    }
}

// ---------------------------------------------------------------------------
// The world
// ---------------------------------------------------------------------------

/// The in-process compositor.
pub struct World {
    pub backend: Sp<Backend>,
    pub headless: Sp<dyn IBackendImplementation>,
    pub outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    /// The private runtime directory: the kiosk sockets live here.
    pub dir: PathBuf,
    _new_output: ListenerHandle,
    _options: HashMap<String, ConfigSlotRef>,
    pub compositor: CompositorFixture,
}

impl World {
    pub fn new(tag: &str) -> World {
        World::with_options(tag, &[])
    }

    /// A world whose options are the defaults, with `extra` on top.
    pub fn with_options(tag: &str, extra: &[(&'static str, ConfigData)]) -> World {
        let compositor = CompositorFixture::new(Globals::default());
        let mut overrides: Vec<(&'static str, ConfigData)> = vec![(
            // the clients are this test process: no initial workspace token
            "misc:initial_workspace_tracking",
            ConfigData::Int(0),
        )];
        overrides.extend(extra.iter().cloned());
        let options = serve_options(&overrides);

        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("kiosk-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("runtime directory");

        let display = compositor.display.clone();
        window_state();
        layer_state();
        other_view_state();
        view_state();
        fading_out_state();
        hyperwm_compositor::desktop::history::window_history_tracker::window_tracker();

        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        G_ANR_MANAGER.set(make_unique(AnrManager::default()));
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        hyperwm_compositor::pointer::pointer_manager::mgr().set(make_unique_cyclic(
            hyperwm_compositor::pointer::pointer_manager::PointerManager::new,
        ));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        // every global of the compositor, the wl_output of each monitor among them
        G_PROTOCOL_MANAGER.set(make_unique(ProtocolManager::new()));
        display.set_global_filter(Some(Rc::new(
            hyperwm_compositor::compositor::filter_globals,
        )));
        // the timers fire from the loop the tests dispatch
        hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER
            .pin()
            .watch_timers();

        // the kiosk manager, after the managers it reads and before the first output
        G_KIOSK_MANAGER.set(KioskManager::create());
        G_KIOSK_MANAGER.pin().set_runtime_dir(Some(dir.clone()));

        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Headless,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            &BackendOptions::default(),
        );
        assert!(backend.valid());
        let allocator = make_shared_cyclic::<FakeAllocator>(|_| FakeAllocator {
            backend: backend.downgrade(),
        });
        backend
            .primary_allocator
            .set(upcast!(allocator, dyn IAllocator));
        let headless = backend.get_implementations()[0].clone();

        let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
        let sink = outputs.clone();
        let new_output = backend
            .events
            .new_output
            .listen(move |output| sink.borrow_mut().push(output.clone()));

        World {
            backend,
            headless,
            outputs,
            dir,
            _new_output: new_output,
            _options: options,
            compositor,
        }
    }

    pub fn display(&self) -> &Display {
        &self.compositor.display
    }

    /// Adds a monitor rule.
    pub fn add_rule(&self, rule: MonitorRule) {
        monitor_rule_mgr().pin().add(rule);
    }

    /// A new headless output named `name` becomes a monitor (a panel of about
    /// 102 PPI: scale 1) and its connection runs.
    pub fn monitor(&self, name: &str) -> MonitorSp {
        assert!(self.headless.create_output(name));
        let output = self.outputs.borrow().last().unwrap().clone();
        output.output_base().physical_size.set(v(480.0, 270.0));
        monitor_state().add_output(output.clone());
        self.dispatch();
        monitor_state()
            .all_monitors()
            .into_iter()
            .find(|m| m.name.get() == name)
            .expect("the monitor of the output")
    }

    /// Runs the compositor's pending work and the event loop once.
    pub fn dispatch(&self) {
        self.compositor.dispatch();
        self.display()
            .get_event_loop()
            .dispatch(0)
            .expect("dispatch");
        self.display().flush_clients();
    }

    /// Dispatches for `ms` milliseconds.
    pub fn run_for(&self, ms: u64) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < deadline {
            self.display()
                .get_event_loop()
                .dispatch(5)
                .expect("dispatch");
            self.display().flush_clients();
            self.compositor.dispatch();
        }
    }

    /// Dispatches until `cond` holds or `ms` passed.
    pub fn run_until(&self, ms: u64, cond: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < deadline {
            if cond() {
                return true;
            }
            self.display()
                .get_event_loop()
                .dispatch(5)
                .expect("dispatch");
            self.display().flush_clients();
            self.compositor.dispatch();
        }
        cond()
    }

    /// An ordinary client (a socketpair), with `wl_compositor` and `xdg_wm_base` bound.
    pub fn desktop_client(&self) -> Client {
        let tc = TestClient::connect(self.display());
        Client::new(tc, self.display())
    }

    /// A client that connects through the socket of the kiosk output `connector`.
    pub fn kiosk_client(&self, connector: &str) -> Client {
        let path = self.dir.join(format!("kiosk-{connector}"));
        let before = self.display().get_client_list().len();
        let stream = UnixStream::connect(&path).expect("connect to the kiosk socket");
        // the compositor accepts the connection from its event loop
        assert!(
            self.run_until(2000, || self.display().get_client_list().len() > before),
            "the compositor accepted the kiosk client"
        );
        let server_client = self
            .display()
            .get_client_list()
            .into_iter()
            .last()
            .expect("the new client");
        let conn = Connection::connect_to_fd(OwnedFd::from(stream));
        let display = hyperwm_test_client::client::wayland::CcWlDisplay::new(conn.display());
        Client::new(
            TestClient {
                server_client,
                conn,
                display,
            },
            self.display(),
        )
    }
}

impl Drop for World {
    fn drop(&mut self) {
        G_KIOSK_MANAGER.reset();
        self.display().destroy_clients();
        workspace_state().clear();
        monitor_state().finish();
        hyperwm_compositor::state::fallback_state::reset_fallback_state();
        reset_monitor_state();
        monitor_rule_mgr().pin().clear();
        G_PROTOCOL_MANAGER.reset();
        hyperwm_compositor::pointer::pointer_manager::mgr().reset();
        G_SEAT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_ANR_MANAGER.reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

// ---------------------------------------------------------------------------
// Clients
// ---------------------------------------------------------------------------

/// A client: its registry's globals and the interfaces windows need.
pub struct Client {
    pub tc: TestClient,
    /// The globals the registry announced so far (it keeps listening).
    announced: Rc<RefCell<Vec<(u32, String, u32)>>>,
    pub registry: Sp<hyperwm_test_client::client::wayland::CcWlRegistry>,
    pub compositor: Sp<CcWlCompositor>,
    pub wm_base: Sp<CcXdgWmBase>,
}

/// width, height and states of every `xdg_toplevel.configure`.
pub type Configures = Rc<RefCell<Vec<(i32, i32, Vec<u32>)>>>;

/// A layer surface of a client.
pub struct LayerSurface {
    _shell: Sp<hyperwm_test_client::client::wlr_layer_shell_unstable_v1::CcZwlrLayerShellV1>,
    _surface: Sp<CcWlSurface>,
    _layer_surface:
        Sp<hyperwm_test_client::client::wlr_layer_shell_unstable_v1::CcZwlrLayerSurfaceV1>,
}

/// A toplevel and the window the compositor made of it.
pub struct Toplevel {
    pub surface: Sp<CcWlSurface>,
    pub server_surface: Sp<WlSurfaceResource>,
    pub xdg: Sp<CcXdgSurface>,
    pub toplevel: Sp<CcXdgToplevel>,
    pub window: WindowSp,
    /// width, height and states of every `xdg_toplevel.configure`.
    pub configures: Configures,
    pub serials: Rc<RefCell<Vec<u32>>>,
    pub closes: Rc<Cell<u32>>,
    texture: Rc<Cell<bool>>,
    _texture_listener: ListenerHandle,
}

impl Client {
    fn new(tc: TestClient, display: &Display) -> Client {
        let registry = hyperwm_test_client::client::wayland::CcWlRegistry::new(
            tc.display.send_get_registry().expect("get_registry"),
        );
        let announced = Rc::new(RefCell::new(Vec::new()));
        let a = announced.clone();
        registry.set_global(move |_, name, interface, version| {
            a.borrow_mut().push((name, interface.to_owned(), version))
        });
        tc.roundtrip(display);
        let globals = announced.borrow().clone();
        let compositor = CcWlCompositor::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_COMPOSITOR_INTERFACE,
            6,
        ));
        let wm_base = CcXdgWmBase::new(TestClient::bind(
            &registry,
            &globals,
            &XDG_WM_BASE_INTERFACE,
            7,
        ));
        tc.roundtrip(display);
        Client {
            tc,
            announced,
            registry,
            compositor,
            wm_base,
        }
    }

    pub fn roundtrip(&self, display: &Display) {
        self.tc.roundtrip(display);
    }

    /// Whether the registry announced a global of `interface`.
    pub fn has_global(&self, interface: &str) -> bool {
        self.announced
            .borrow()
            .iter()
            .any(|(_, i, _)| i == interface)
    }

    /// How many `wl_output` globals the registry announced.
    pub fn outputs(&self) -> usize {
        self.announced
            .borrow()
            .iter()
            .filter(|(_, i, _)| i == "wl_output")
            .count()
    }

    /// Binds a global.
    pub fn bind(&self, interface: &'static Interface, version: u32) -> hyperwm_test_client::Proxy {
        let globals = self.announced.borrow().clone();
        TestClient::bind(&self.registry, &globals, interface, version)
    }

    /// A layer surface on the `layer` layer (0 background to 3 overlay) with the
    /// output the compositor picks (the client names none), committed once.
    pub fn layer(&self, display: &Display, layer: u32) -> LayerSurface {
        use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
            CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZWLR_LAYER_SHELL_V1_INTERFACE,
            ZwlrLayerShellV1Layer,
        };
        let shell = CcZwlrLayerShellV1::new(self.bind(&ZWLR_LAYER_SHELL_V1_INTERFACE, 5));
        let surface = CcWlSurface::new(self.compositor.send_create_surface().expect("surface"));
        let layer_surface = CcZwlrLayerSurfaceV1::new(
            shell
                .send_get_layer_surface(&surface, None, ZwlrLayerShellV1Layer(layer), "kiosk-test")
                .expect("get_layer_surface"),
        );
        self.roundtrip(display);
        layer_surface.send_set_size(100, 50);
        surface.send_commit();
        self.roundtrip(display);
        LayerSurface {
            _shell: shell,
            _surface: surface,
            _layer_surface: layer_surface,
        }
    }

    /// A new toplevel (not yet committed): the window exists, not mapped.
    pub fn toplevel(&self, display: &Display) -> Toplevel {
        self.toplevel_with_parent(display, None)
    }

    /// A new toplevel with a parent (`xdg_toplevel.set_parent`).
    pub fn toplevel_with_parent(&self, display: &Display, parent: Option<&Toplevel>) -> Toplevel {
        let surface = CcWlSurface::new(self.compositor.send_create_surface().expect("surface"));
        self.roundtrip(display);
        let server_surface = WlSurfaceResource::from_resource(
            &self
                .tc
                .server_client
                .get_object(surface.proxy().unwrap().id())
                .unwrap(),
        );
        // the surface's texture on every commit, before the role's commit handler runs
        let texture = Rc::new(Cell::new(false));
        let t = texture.clone();
        let w = server_surface.downgrade();
        let texture_listener = server_surface.events.commit.listen(move |_| {
            let surface = w.pin();
            if t.get() {
                surface.current.borrow_mut().texture = fake_texture();
            }
        });

        let created = Rc::new(RefCell::new(Vec::<WindowSp>::new()));
        let c = created.clone();
        let _l = bus()
            .events
            .window
            .create
            .listen(move |w: &WindowSp| c.borrow_mut().push(w.clone()));

        let xdg = CcXdgSurface::new(self.wm_base.send_get_xdg_surface(&surface).expect("xdg"));
        let toplevel = CcXdgToplevel::new(xdg.send_get_toplevel().expect("toplevel"));
        if let Some(parent) = parent {
            toplevel.send_set_parent(Some(&parent.toplevel));
        }
        let configures = Rc::new(RefCell::new(Vec::new()));
        let c = configures.clone();
        toplevel.set_configure(move |_, w, h, states| c.borrow_mut().push((w, h, u32s(states))));
        let closes = Rc::new(Cell::new(0));
        let cl = closes.clone();
        toplevel.set_close(move |_| cl.set(cl.get() + 1));
        let serials = Rc::new(RefCell::new(Vec::new()));
        let s = serials.clone();
        xdg.set_configure(move |_, serial| s.borrow_mut().push(serial));
        self.roundtrip(display);

        assert_eq!(created.borrow().len(), 1, "get_toplevel creates one window");
        let window = created.borrow()[0].clone();
        Toplevel {
            surface,
            server_surface,
            xdg,
            toplevel,
            window,
            configures,
            serials,
            closes,
            texture,
            _texture_listener: texture_listener,
        }
    }

    /// The initial commit, the ack of its configure, then a commit with a
    /// texture: the toplevel maps.
    pub fn map(&self, display: &Display, t: &Toplevel) {
        t.surface.send_commit();
        self.roundtrip(display);
        let serial = *t
            .serials
            .borrow()
            .last()
            .expect("a configure after the initial commit");
        t.xdg.send_ack_configure(serial);
        t.texture.set(true);
        t.surface.send_damage(0, 0, 1, 1);
        t.surface.send_commit();
        self.roundtrip(display);
    }
}

impl Toplevel {
    /// Gives the surface `texture` in place of the stand-in the commits give,
    /// at `size` logical pixels (a real renderer's texture, for the tests that
    /// read pixels back). Later commits keep it.
    pub fn show(&self, texture: Sp<dyn ITexture>, size: Vector2D, buffer_size: Vector2D) {
        self.texture.set(false);
        let mut current = self.server_surface.current.borrow_mut();
        current.texture = texture;
        current.size = size;
        current.buffer_size = buffer_size;
    }
}

/// The states of an `xdg_toplevel.configure` (xdg-shell's enum values).
pub const STATE_FULLSCREEN: u32 = 2;
pub const STATE_ACTIVATED: u32 = 4;

/// Marks the toplevel as a dialog with xdg-dialog-v1.
pub fn mark_dialog(client: &Client, display: &Display, t: &Toplevel) {
    let manager = client_dialog::CcXdgWmDialogV1::new(
        client.bind(&client_dialog::XDG_WM_DIALOG_V1_INTERFACE, 1),
    );
    let dialog = client_dialog::CcXdgDialogV1::new(
        manager
            .send_get_xdg_dialog(&t.toplevel)
            .expect("get_xdg_dialog"),
    );
    client.roundtrip(display);
    // the objects stay with the toplevel
    std::mem::forget(dialog);
    std::mem::forget(manager);
}

/// Used so that `client_xdg` stays referenced where a test needs the module.
pub fn _xdg_module() -> &'static str {
    client_xdg::XDG_WM_BASE_INTERFACE.name
}
