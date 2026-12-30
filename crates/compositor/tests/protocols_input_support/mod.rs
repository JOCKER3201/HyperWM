// HyperWM test support (owner: the unit protocols-input of fleet Desktop;
// docs/DESKTOP.md): the in-process compositor of the input protocols' tests. A
// display with `G_COMPOSITOR`, the event loop manager, a fresh event bus, the
// seat, input, session lock, layout, token and pointer managers, the
// configuration manager (never loaded: every option at its default), the
// globals of wl_compositor, wl_seat, layer shell and the nineteen input
// protocols, a monitor with a fake output, and clients of
// hyperwm-test-client over socketpairs. Nothing touches the user's session,
// $HOME, $XDG_RUNTIME_DIR or /tmp.

// Each test target uses part of the support.
#![allow(dead_code, unused_imports)]

pub use std::cell::{Cell, RefCell};
pub use std::rc::Rc;

pub use hyperwm_backend::backend::backend::IBackendImplementation;
pub use hyperwm_backend::backend::misc::DrmFormat;
pub use hyperwm_backend::output::output::{IOutput, OutputBase, OutputMode};
pub use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
pub use hyperwm_compositor::config::config_manager::{IConfigManager, set_mgr};
pub use hyperwm_compositor::config::manager::LuaConfigManager;
pub use hyperwm_compositor::desktop::desktop_types::{LayerSurfaceSp, MonitorSp};
pub use hyperwm_compositor::desktop::state::focus_state::focus_state;
pub use hyperwm_compositor::desktop::state::layer_state::layer_state;
pub use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
pub use hyperwm_compositor::desktop::state::window_state::window_state;
pub use hyperwm_compositor::desktop::view::layer_surface::{LayerAlpha, LayerSurface};
pub use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable;
pub use hyperwm_compositor::desktop::view::view::IView;
pub use hyperwm_compositor::desktop::view::wl_surface::WlSurface;
pub use hyperwm_compositor::event::event_bus::{bus, reset_bus};
pub use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
pub use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
pub use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
pub use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionManager, G_DYNAMIC_PERMISSION_MANAGER,
};
pub use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
pub use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
pub use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
pub use hyperwm_compositor::output::monitor::Monitor;
pub use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
pub use hyperwm_compositor::protocols::core::compositor::{
    PROTO_COMPOSITOR, WlCompositorProtocol, WlSurfaceResource,
};
pub use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol, WlSeatResource};
pub use hyperwm_compositor::protocols::fractional_scale::{
    FractionalScaleProtocol, PROTO_FRACTIONAL,
};
pub use hyperwm_compositor::protocols::layer_shell::{
    LayerShellProtocol, LayerShellResource, PROTO_LAYER_SHELL,
};
pub use hyperwm_compositor::render::texture::{ITexture, TextureBase};
pub use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
pub use hyperwm_protocols as server;
pub use hyperwm_test_client::client;
pub use hyperwm_test_client::client::wayland::{
    CcWlCompositor, CcWlPointer, CcWlRegistry, CcWlSeat, CcWlSurface,
};
pub use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZwlrLayerShellV1Layer, ZwlrLayerSurfaceV1Anchor,
};
pub use hyperwm_test_client::harness::{TestClient, dispatch_server};
pub use hyperwm_test_client::{Fixed, Interface, Proxy};
pub use hyperwm_utils::animation::IBaseAnimatedVariable;
pub use hyperwm_utils::math::{CBox, Region, Vector2D};
pub use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_shared, make_unique, make_unique_cyclic};
pub use hyperwm_utils::signal::ListenerHandle;
pub use hyperwm_utils::upcast;
pub use hyperwm_wayland_server::Display;

pub use hyperwm_compositor::protocols::cursor_shape::{CursorShapeProtocol, PROTO_CURSOR_SHAPE};
pub use hyperwm_compositor::protocols::focus_grab::{FocusGrabProtocol, PROTO_FOCUS_GRAB};
pub use hyperwm_compositor::protocols::global_shortcuts::{
    GlobalShortcutsProtocol, PROTO_GLOBAL_SHORTCUTS,
};
pub use hyperwm_compositor::protocols::hotkey::{HotkeyProtocol, PROTO_HOTKEY};
pub use hyperwm_compositor::protocols::idle_inhibit::{IdleInhibitProtocol, PROTO_IDLE_INHIBIT};
pub use hyperwm_compositor::protocols::idle_notify::{IdleNotifyProtocol, PROTO_IDLE};
pub use hyperwm_compositor::protocols::input_capture::{InputCaptureProtocol, PROTO_INPUT_CAPTURE};
pub use hyperwm_compositor::protocols::input_method_v2::{InputMethodV2Protocol, PROTO_IME};
pub use hyperwm_compositor::protocols::pointer_constraints::{
    PROTO_CONSTRAINTS, PointerConstraintsProtocol,
};
pub use hyperwm_compositor::protocols::pointer_gestures::{
    PROTO_POINTER_GESTURES, PointerGesturesProtocol,
};
pub use hyperwm_compositor::protocols::pointer_warp::{PROTO_POINTER_WARP, PointerWarpProtocol};
pub use hyperwm_compositor::protocols::relative_pointer::{
    PROTO_RELATIVE_POINTER, RelativePointerProtocol,
};
pub use hyperwm_compositor::protocols::shortcuts_inhibit::{
    KeyboardShortcutsInhibitProtocol, PROTO_SHORTCUTS_INHIBIT,
};
pub use hyperwm_compositor::protocols::tablet::{PROTO_TABLET, TabletV2Protocol};
pub use hyperwm_compositor::protocols::text_input_v1::{PROTO_TEXT_INPUT_V1, TextInputV1Protocol};
pub use hyperwm_compositor::protocols::text_input_v3::{PROTO_TEXT_INPUT_V3, TextInputV3Protocol};
pub use hyperwm_compositor::protocols::virtual_keyboard::{
    PROTO_VIRTUAL_KEYBOARD, VirtualKeyboardProtocol,
};
pub use hyperwm_compositor::protocols::virtual_pointer::{
    PROTO_VIRTUAL_POINTER, VirtualPointerProtocol,
};
pub use hyperwm_compositor::protocols::xdg_output::{PROTO_XDG_OUTPUT, XdgOutputProtocol};
pub use hyperwm_compositor::protocols::xx_hotkey::{PROTO_XX_HOTKEY, XxHotkeyProtocol};

/// A texture the commit handlers see as a buffer.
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

pub fn fake_texture() -> Sp<dyn ITexture> {
    upcast!(
        make_shared(FakeTexture {
            base: TextureBase::default()
        }),
        dyn ITexture
    )
}

/// A backend without devices: no cursor plane, no formats, no allocator.
pub struct FakeBackend;

impl Object for FakeBackend {}
hyperwm_utils::impl_castable!(FakeBackend: dyn IBackendImplementation);

impl IBackendImplementation for FakeBackend {
    fn type_(&self) -> hyperwm_backend::backend::backend::BackendType {
        hyperwm_backend::backend::backend::BackendType::Headless
    }
    fn start(&self) -> bool {
        true
    }
    fn poll_fds(&self) -> Vec<Sp<hyperwm_backend::backend::backend::PollFd>> {
        Vec::new()
    }
    fn drm_fd(&self) -> std::os::fd::RawFd {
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
    fn preferred_allocator(&self) -> Sp<dyn hyperwm_backend::allocator::allocator::IAllocator> {
        Sp::null()
    }
    fn get_allocators(&self) -> Vec<Sp<dyn hyperwm_backend::allocator::allocator::IAllocator>> {
        Vec::new()
    }
    fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        Wp::default()
    }
    fn drm_render_node_fd(&self) -> std::os::fd::RawFd {
        -1
    }
}

/// An output that is never committed.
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

/// A 1920x1080 monitor at `pos`, added to the monitor state.
pub fn add_monitor(name: &str, id: i64, pos: Vector2D) -> MonitorSp {
    let backend = upcast!(make_shared(FakeBackend), dyn IBackendImplementation);
    let output = make_shared(FakeOutput {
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
        pixel_size: Vector2D::new(1920.0, 1080.0),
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
    let size = Vector2D::new(1920.0, 1080.0);
    monitor.size.set(size);
    monitor.pixel_size.set(size);
    monitor.transformed_size.set(size);
    monitor.scale.set(1.0);
    monitor.refresh_rate.set(60.0);
    monitor.dpms_status.set(true);
    monitor_state().add(monitor.clone());
    bus().events.monitor.added.emit(monitor.clone());
    focus_state().raw_monitor_focus(monitor.clone());
    monitor
}

/// Points `$XDG_RUNTIME_DIR` of this test process at a private directory
/// under the target directory (once): input capture sessions open their EIS
/// socket there (the EIS server takes `$XDG_RUNTIME_DIR/eis-N`), never in the
/// user's runtime directory.
pub fn private_runtime_dir() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("pi-runtime");
        std::fs::create_dir_all(&dir).expect("private runtime dir");
        // SAFETY: set once, before any test of this process reads it (every
        // test starts with `Env::with`, which calls this first); the
        // process has no C code that reads the environment concurrently,
        // and std serialises its own environment access.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };
    });
}

/// Which protocol globals an [`Env`] creates.
#[derive(Clone, Copy, Default)]
pub struct Protocols {
    pub layer_shell: bool,
}

/// The in-process compositor; dropping it resets everything in reverse
/// order.
pub struct Env {
    pub display: Display,
    layer_shell: bool,
}

impl Env {
    /// The compositor with every input protocol at the version the protocol
    /// manager binds.
    pub fn new() -> Env {
        Env::with(Protocols::default())
    }

    pub fn with(protocols: Protocols) -> Env {
        private_runtime_dir();
        reset_bus();
        let _ = layer_state();
        let _ = window_state();
        let _ = other_view_state();
        let manager = LuaConfigManager::create();
        set_mgr(upcast!(manager, dyn IConfigManager));

        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(comp));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));
        // the timers fire from `EventLoop::dispatch` (`Env::wait_for`)
        G_EVENT_LOOP_MANAGER.pin().watch_timers();

        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server::wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(this, &server::wayland::WL_SEAT_INTERFACE, 9, "WLSeat")
        }));
        // the monitor arrangement updates the xdg outputs
        PROTO_XDG_OUTPUT.set(make_unique_cyclic(|this| {
            XdgOutputProtocol::new(
                this,
                &server::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
                3,
                "XDGOutput",
            )
        }));
        if protocols.layer_shell {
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
        }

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
        PROTO_POINTER_GESTURES.set(make_unique_cyclic(|this| {
            PointerGesturesProtocol::new(
                this,
                &server::pointer_gestures_unstable_v1::ZWP_POINTER_GESTURES_V1_INTERFACE,
                3,
                "PointerGestures",
            )
        }));
        PROTO_SHORTCUTS_INHIBIT.set(make_unique_cyclic(|this| {
            KeyboardShortcutsInhibitProtocol::new(
                this,
                &server::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
                1,
                "ShortcutsInhibit",
            )
        }));
        PROTO_TEXT_INPUT_V1.set(make_unique_cyclic(|this| {
            TextInputV1Protocol::new(
                this,
                &server::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
                1,
                "TextInputV1",
            )
        }));
        PROTO_TEXT_INPUT_V3.set(make_unique_cyclic(|this| {
            TextInputV3Protocol::new(
                this,
                &server::text_input_unstable_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE,
                1,
                "TextInputV3",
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
        PROTO_IME.set(make_unique_cyclic(|this| {
            InputMethodV2Protocol::new(
                this,
                &server::input_method_unstable_v2::ZWP_INPUT_METHOD_MANAGER_V2_INTERFACE,
                1,
                "IMEv2",
            )
        }));
        PROTO_VIRTUAL_KEYBOARD.set(make_unique_cyclic(|this| {
            VirtualKeyboardProtocol::new(
                this,
                &server::virtual_keyboard_unstable_v1::ZWP_VIRTUAL_KEYBOARD_MANAGER_V1_INTERFACE,
                1,
                "VirtualKeyboard",
            )
        }));
        PROTO_VIRTUAL_POINTER.set(make_unique_cyclic(|this| {
            VirtualPointerProtocol::new(
                this,
                &server::wlr_virtual_pointer_unstable_v1::ZWLR_VIRTUAL_POINTER_MANAGER_V1_INTERFACE,
                2,
                "VirtualPointer",
            )
        }));
        PROTO_FOCUS_GRAB.set(make_unique_cyclic(|this| {
            FocusGrabProtocol::new(
                this,
                &server::hyperwm_focus_grab_v1::HYPERWM_FOCUS_GRAB_MANAGER_V1_INTERFACE,
                1,
                "FocusGrab",
            )
        }));
        PROTO_TABLET.set(make_unique_cyclic(|this| {
            TabletV2Protocol::new(
                this,
                &server::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE,
                1,
                "TabletV2",
            )
        }));
        PROTO_GLOBAL_SHORTCUTS.set(make_unique_cyclic(|this| {
            GlobalShortcutsProtocol::new(
                this,
                &server::hyperwm_global_shortcuts_v1::HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_INTERFACE,
                1,
                "GlobalShortcuts",
            )
        }));
        PROTO_INPUT_CAPTURE.set(make_unique_cyclic(|this| {
            InputCaptureProtocol::new(
                this,
                &server::hyperwm_input_capture_v1::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
                2,
                "InputCapture",
            )
        }));
        PROTO_HOTKEY.set(make_unique_cyclic(|this| {
            HotkeyProtocol::new(
                this,
                &server::vicinae_hotkey_v1::VICINAE_HOTKEY_MANAGER_V1_INTERFACE,
                1,
                "Hotkey",
            )
        }));
        PROTO_XX_HOTKEY.set(make_unique_cyclic(|this| {
            XxHotkeyProtocol::new(
                this,
                &server::xx_hotkey_v1::XX_HOTKEY_MANAGER_V1_INTERFACE,
                1,
                "XXHotkey",
            )
        }));
        PROTO_POINTER_WARP.set(make_unique_cyclic(|this| {
            PointerWarpProtocol::new(
                this,
                &server::pointer_warp_v1::WP_POINTER_WARP_V1_INTERFACE,
                1,
                "PointerWarp",
            )
        }));

        // the managers after the protocols, as the compositor's manager initialisation creates
        // them after the protocol manager (the seat manager listens for new seat
        // resources)
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        hyperwm_compositor::keybinds::manager::ensure_mgr();
        G_INPUT_MANAGER.set(InputManager::create());
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(DynamicPermissionManager::new()));
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));

        Env {
            display,
            layer_shell: protocols.layer_shell,
        }
    }

    /// Connects a client and reads the globals.
    pub fn connect(&self) -> Client {
        let tc = TestClient::connect(&self.display);
        let (registry, globals) = tc.globals(&self.display);
        Client {
            tc,
            registry,
            globals,
        }
    }

    /// Pumps both ends of `client` until a round trip completes.
    pub fn roundtrip(&self, client: &Client) {
        client.tc.roundtrip(&self.display);
    }

    /// Dispatches pending server work and reads on the client (no round
    /// trip).
    pub fn pump(&self, client: &Client) {
        dispatch_server(&self.display);
        let _ = client.tc.conn.read_events();
    }

    /// Pumps both ends until the client got a protocol error; returns
    /// (object id, code, message).
    pub fn expect_error(&self, client: &Client) -> (u32, u32, String) {
        for _ in 0..100 {
            dispatch_server(&self.display);
            let _ = client.tc.conn.read_events();
            if let Some(error) = client.tc.conn.protocol_error() {
                return error;
            }
        }
        panic!("no protocol error");
    }

    /// Dispatches the server's event loop (timers included) for up to
    /// `max_ms` milliseconds, reading the client after each dispatch, until
    /// `done` holds.
    pub fn wait_for(&self, client: &Client, max_ms: u64, done: impl Fn() -> bool) -> bool {
        let start = std::time::Instant::now();
        loop {
            let _ = self.display.get_event_loop().dispatch(5);
            self.display.flush_clients();
            let _ = client.tc.conn.read_events();
            if done() {
                return true;
            }
            if start.elapsed().as_millis() as u64 > max_ms {
                return false;
            }
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.display.destroy_clients();
        layer_state().clear();
        window_state().clear();
        other_view_state().clear();
        // The compositor's cleanup resets the input manager before the protocols
        G_INPUT_MANAGER.reset();
        G_DYNAMIC_PERMISSION_MANAGER.reset();
        PROTO_POINTER_WARP.reset();
        PROTO_XX_HOTKEY.reset();
        PROTO_HOTKEY.reset();
        PROTO_INPUT_CAPTURE.reset();
        PROTO_GLOBAL_SHORTCUTS.reset();
        PROTO_TABLET.reset();
        PROTO_FOCUS_GRAB.reset();
        PROTO_VIRTUAL_POINTER.reset();
        PROTO_VIRTUAL_KEYBOARD.reset();
        PROTO_IME.reset();
        PROTO_IDLE.reset();
        PROTO_CONSTRAINTS.reset();
        PROTO_TEXT_INPUT_V3.reset();
        PROTO_TEXT_INPUT_V1.reset();
        PROTO_SHORTCUTS_INHIBIT.reset();
        PROTO_POINTER_GESTURES.reset();
        PROTO_RELATIVE_POINTER.reset();
        PROTO_IDLE_INHIBIT.reset();
        PROTO_CURSOR_SHAPE.reset();
        if self.layer_shell {
            PROTO_LAYER_SHELL.reset();
            PROTO_FRACTIONAL.reset();
        }
        monitor_state().finish();
        PROTO_XDG_OUTPUT.reset();
        PROTO_SEAT.reset();
        PROTO_COMPOSITOR.reset();
        pointer_manager::mgr().reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        hyperwm_compositor::keybinds::manager::mgr().reset();
        G_SEAT_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        reset_monitor_state();
        hyperwm_compositor::hotkeys::manager::reset_mgr();
        self.display.destroy();
        reset_bus();
        set_mgr(Up::null());
    }
}

/// A connected test client with its registry.
pub struct Client {
    pub tc: TestClient,
    pub registry: Sp<CcWlRegistry>,
    pub globals: Vec<(u32, String, u32)>,
}

impl Client {
    /// Binds the global `interface` at `version`.
    pub fn bind(&self, interface: &'static Interface, version: u32) -> Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    /// The announced version of a global, by interface name.
    pub fn global_version(&self, name: &str) -> Option<u32> {
        self.globals
            .iter()
            .find(|(_, i, _)| i == name)
            .map(|(_, _, v)| *v)
    }

    /// The server's object with a client-side id.
    pub fn server_object(&self, id: u32) -> Option<hyperwm_wayland_server::Resource> {
        self.tc.server_client.get_object(id)
    }

    /// Binds wl_compositor 6.
    pub fn compositor(&self) -> Sp<CcWlCompositor> {
        CcWlCompositor::new(self.bind(&client::wayland::WL_COMPOSITOR_INTERFACE, 6))
    }

    /// Binds wl_seat 9.
    pub fn seat(&self) -> Sp<CcWlSeat> {
        CcWlSeat::new(self.bind(&client::wayland::WL_SEAT_INTERFACE, 9))
    }
}

/// The id of a client proxy.
pub fn proxy_id(proxy: &Option<Proxy>) -> u32 {
    proxy.as_ref().expect("proxy").id()
}

/// A client surface and the server's `CWLSurfaceResource`.
pub struct Surf {
    pub surface: Sp<CcWlSurface>,
    pub server: Sp<WlSurfaceResource>,
}

/// Creates a surface and returns it with the server resource (after a round
/// trip).
pub fn create_surface(env: &Env, client: &Client, compositor: &CcWlCompositor) -> Surf {
    let surface = CcWlSurface::new(compositor.send_create_surface().expect("create_surface"));
    env.roundtrip(client);
    let id = surface.proxy().expect("surface proxy").id();
    let server =
        WlSurfaceResource::from_resource(&client.server_object(id).expect("server surface"));
    assert!(server.valid());
    Surf { surface, server }
}

/// The server's `CWLSeatResource` of a client's wl_seat.
pub fn server_seat(client: &Client, seat: &CcWlSeat) -> Sp<WlSeatResource> {
    let id = seat.proxy().expect("seat proxy").id();
    WlSeatResource::from_resource(Some(&client.server_object(id).expect("server seat")))
}

/// Gives the pointer focus to `surface` and `seat` as the seat manager does
/// (the seat state's `pointer_focus` and `pointer_focus_resource`).
pub fn set_pointer_focus(surface: &Sp<WlSurfaceResource>, seat: &Sp<WlSeatResource>) {
    let sm = G_SEAT_MANAGER.pin();
    let mut s = sm.state.borrow_mut();
    s.pointer_focus = surface.downgrade();
    s.pointer_focus_resource = seat.downgrade();
}

/// Clears the pointer focus.
pub fn clear_pointer_focus() {
    let sm = G_SEAT_MANAGER.pin();
    let mut s = sm.state.borrow_mut();
    s.pointer_focus = Wp::default();
    s.pointer_focus_resource = Wp::default();
}

/// A shared counter.
pub fn counter() -> Rc<Cell<u32>> {
    Rc::new(Cell::new(0))
}

/// A layer surface: the client objects, the protocol resource and its view.
pub struct Layer {
    pub layer_surface: Sp<CcZwlrLayerSurfaceV1>,
    pub server: Sp<LayerShellResource>,
    pub surf: Surf,
    pub configures: Rc<RefCell<Vec<(u32, u32, u32)>>>,
    pub _texture: ListenerHandle,
}

impl Layer {
    pub fn view(&self) -> LayerSurfaceSp {
        LayerSurface::from_view(self.surf.server.desktop_surface.pin().view())
    }
}

/// A mapped layer surface of `size` anchored at the top left corner of the
/// monitor (needs `Protocols { layer_shell: true }` and a monitor).
pub fn mapped_layer(
    env: &Env,
    client: &Client,
    compositor: &CcWlCompositor,
    size: (u32, u32),
) -> Layer {
    let layer_shell = CcZwlrLayerShellV1::new(client.bind(
        &client::wlr_layer_shell_unstable_v1::ZWLR_LAYER_SHELL_V1_INTERFACE,
        5,
    ));
    let surf = create_surface(env, client, compositor);
    let w = surf.server.downgrade();
    let attached = Rc::new(Cell::new(false));
    let a = attached.clone();
    let texture = surf.server.events.commit.listen(move |_| {
        if !a.get() {
            return;
        }
        let surface = w.pin();
        surface.current.borrow_mut().texture = fake_texture();
    });
    let layer_surface = CcZwlrLayerSurfaceV1::new(
        layer_shell
            .send_get_layer_surface(&surf.surface, None, ZwlrLayerShellV1Layer(2), "test")
            .expect("get_layer_surface"),
    );
    let configures = Rc::new(RefCell::new(Vec::new()));
    let c = configures.clone();
    layer_surface.set_configure(move |_, serial, w, h| c.borrow_mut().push((serial, w, h)));
    env.roundtrip(client);
    let server = PROTO_LAYER_SHELL
        .pin()
        .layers()
        .last()
        .expect("server layer")
        .clone();
    layer_surface.send_set_size(size.0, size.1);
    layer_surface.send_set_anchor(ZwlrLayerSurfaceV1Anchor(1 | 4));
    surf.surface.send_commit();
    env.roundtrip(client);
    let serial = configures.borrow().last().expect("configure").0;
    layer_surface.send_ack_configure(serial);
    attached.set(true);
    surf.surface.send_damage(0, 0, 1, 1);
    surf.surface.send_commit();
    env.roundtrip(client);
    // the fade-in and the geometry animations end at once (no frames tick)
    let ls = LayerSurface::from_view(surf.server.desktop_surface.pin().view());
    ls.alpha()
        .get(LayerAlpha::Fade as u8)
        .pin()
        .warp(true, true);
    ls.geometric.position_animation().pin().warp(true, true);
    ls.geometric.size_animation().pin().warp(true, true);
    Layer {
        layer_surface,
        server,
        surf,
        configures,
        _texture: texture,
    }
}
