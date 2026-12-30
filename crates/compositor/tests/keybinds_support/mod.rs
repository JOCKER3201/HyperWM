// HyperWM test support for the unit keybinds' tests: input devices without a backend behind them, a keymap
// compiled from text (no xkb data files), and the managers the keybind
// manager reaches, installed on a private display. Nothing touches the
// session, real hardware, $HOME or /tmp.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendType,
};
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::actions::config_actions;
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::devices::i_hid::{HidBase, IHID};
use hyperwm_compositor::devices::i_keyboard::{
    IKeyboard, KeyboardBase, KeyboardKeyEvent, i_keyboard_get_capabilities_base,
    i_keyboard_get_type_base,
};
use hyperwm_compositor::devices::i_pointer::{
    IPointer, PointerAxisEvent, PointerBase, PointerButtonEvent, i_pointer_get_capabilities_base,
    i_pointer_get_type_base,
};
use hyperwm_compositor::keybinds::bind::{
    Bind, BindFlags, BindFollowUp, BindMetadata, BindResult, ExtraBindArgs, PBind,
};
use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybind_mgr};
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionManager, G_DYNAMIC_PERMISSION_MANAGER,
};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::protocols::core::compositor::{PROTO_COMPOSITOR, WlCompositorProtocol};
use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::input_capture::{InputCaptureProtocol, PROTO_INPUT_CAPTURE};
use hyperwm_compositor::protocols::shortcuts_inhibit::{
    KeyboardShortcutsInhibitProtocol, PROTO_SHORTCUTS_INHIBIT,
};
use hyperwm_protocols::wayland;
use hyperwm_test_client::client;
use hyperwm_test_client::client::wayland::{
    CcWlCompositor, CcWlDataDeviceManager, CcWlRegistry, CcWlSeat,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_test_client::{Interface, Proxy};
use hyperwm_utils::memory::{Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Display, EventLoop};
use hyperwm_xkb::context::xkb_context_new;
use hyperwm_xkb::keymap::xkb_keymap_new_from_string;
use hyperwm_xkb::keysym::xkb_keysym_from_name;
use hyperwm_xkb::state::xkb_state_new;
use hyperwm_xkb::xkbcommon::xkbcommon::{
    Keysym, XKB_CONTEXT_NO_DEFAULT_INCLUDES, XKB_KEYMAP_COMPILE_NO_FLAGS,
    XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYSYM_CASE_INSENSITIVE,
};

/// The xkb keycodes of the test keymap (evdev code + 8).
pub const KC_ESC: u32 = 9;
pub const KC_TAB: u32 = 23;
pub const KC_Q: u32 = 24;
pub const KC_W: u32 = 25;
pub const KC_T: u32 = 28;
pub const KC_LCTL: u32 = 37;
pub const KC_A: u32 = 38;
pub const KC_D: u32 = 40;
pub const KC_F: u32 = 41;
pub const KC_K: u32 = 45;
pub const KC_LFSH: u32 = 50;
pub const KC_X: u32 = 53;
pub const KC_C: u32 = 54;
pub const KC_B: u32 = 56;
pub const KC_RTSH: u32 = 62;
pub const KC_LALT: u32 = 64;
pub const KC_CAPS: u32 = 66;
pub const KC_F1: u32 = 67;
pub const KC_NMLK: u32 = 77;
pub const KC_LWIN: u32 = 133;
pub const KC_VT1: u32 = 200;

/// `BTN_LEFT`, `BTN_RIGHT`.
pub const BTN_LEFT: u32 = 272;
pub const BTN_RIGHT: u32 = 273;

/// A keymap with a handful of keys, without any include.
pub const KEYMAP: &str = r#"
xkb_keymap {
xkb_keycodes "test" {
    minimum = 8;
    maximum = 255;
    <ESC> = 9;
    <TAB> = 23;
    <Q> = 24;
    <W> = 25;
    <T> = 28;
    <LCTL> = 37;
    <A> = 38;
    <D> = 40;
    <F> = 41;
    <K> = 45;
    <LFSH> = 50;
    <X> = 53;
    <C> = 54;
    <B> = 56;
    <RTSH> = 62;
    <LALT> = 64;
    <CAPS> = 66;
    <FK01> = 67;
    <NMLK> = 77;
    <LWIN> = 133;
    <VT1> = 200;
};
xkb_types "test" {
    virtual_modifiers NumLock;
    type "ONE_LEVEL" {
        modifiers = none;
        map[none] = Level1;
        level_name[Level1] = "Any";
    };
    type "ALPHABETIC" {
        modifiers = Shift+Lock;
        map[Shift] = Level2;
        map[Lock] = Level2;
        level_name[Level1] = "Base";
        level_name[Level2] = "Caps";
    };
};
xkb_compat "test" {
    interpret Any + Any {
        action = SetMods(modifiers=modMapMods, clearLocks);
    };
};
xkb_symbols "test" {
    key <ESC> { type = "ONE_LEVEL", [ Escape ] };
    key <TAB> { type = "ONE_LEVEL", [ Tab ] };
    key <Q> { type = "ALPHABETIC", [ q, Q ] };
    key <W> { type = "ALPHABETIC", [ w, W ] };
    key <T> { type = "ALPHABETIC", [ t, T ] };
    key <A> { type = "ALPHABETIC", [ a, A ] };
    key <D> { type = "ALPHABETIC", [ d, D ] };
    key <F> { type = "ALPHABETIC", [ f, F ] };
    key <K> { type = "ALPHABETIC", [ k, K ] };
    key <X> { type = "ALPHABETIC", [ x, X ] };
    key <C> { type = "ALPHABETIC", [ c, C ] };
    key <B> { type = "ALPHABETIC", [ b, B ] };
    key <LFSH> { type = "ONE_LEVEL", [ Shift_L ] };
    key <RTSH> { type = "ONE_LEVEL", [ Shift_R ] };
    key <LCTL> { type = "ONE_LEVEL", [ Control_L ] };
    key <LALT> { type = "ONE_LEVEL", [ Alt_L ] };
    key <CAPS> { type = "ONE_LEVEL", [ Caps_Lock ] };
    key <NMLK> { type = "ONE_LEVEL", [ Num_Lock ] };
    key <FK01> { type = "ONE_LEVEL", [ F1 ] };
    key <LWIN> { type = "ONE_LEVEL", [ Super_L ] };
    key <VT1> { type = "ONE_LEVEL", [ XF86Switch_VT_1 ] };
    modifier_map Shift { <LFSH>, <RTSH> };
    modifier_map Control { <LCTL> };
    modifier_map Mod1 { <LALT> };
    modifier_map Mod4 { <LWIN> };
};
};
"#;

/// `xkb_keysym_from_name(name, XKB_KEYSYM_CASE_INSENSITIVE)`.
pub fn sym(name: &str) -> Keysym {
    xkb_keysym_from_name(name, XKB_KEYSYM_CASE_INSENSITIVE)
}

/// A device that is only an `IHID`.
pub struct TestHid {
    base: HidBase,
}

impl TestHid {
    pub fn new(name: &str) -> Sp<TestHid> {
        let hid = make_shared(TestHid {
            base: HidBase::default(),
        });
        hid.base.config_name.set(name.to_string());
        hid
    }

    pub fn as_hid(this: &Sp<TestHid>) -> Sp<dyn IHID> {
        upcast!(this, dyn IHID)
    }
}

impl hyperwm_utils::memory::Object for TestHid {}
hyperwm_utils::impl_castable!(TestHid: dyn IHID);

impl IHID for TestHid {
    fn hid_base(&self) -> &HidBase {
        &self.base
    }

    fn get_capabilities(&self) -> u32 {
        hyperwm_compositor::devices::i_hid::HidCapabilityType::Keyboard as u32
    }
}

/// A keyboard on the test keymap, with no backend behind it.
pub struct TestKeyboard {
    hid: HidBase,
    kb: KeyboardBase,
}

impl TestKeyboard {
    /// A keyboard named `name` with a repeat delay of 30 ms and 100
    /// repeats per second.
    pub fn new(name: &str) -> Sp<TestKeyboard> {
        let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).expect("xkb context");
        let keymap = xkb_keymap_new_from_string(
            &ctx,
            KEYMAP,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            XKB_KEYMAP_COMPILE_NO_FLAGS,
        )
        .expect("the test keymap compiles");

        let kb = KeyboardBase::default();
        kb.xkb_keymap.set(Some(keymap.clone()));
        kb.xkb_state.set(Some(xkb_state_new(&keymap)));
        kb.xkb_static_state.set(Some(xkb_state_new(&keymap)));
        kb.xkb_sym_state.set(Some(xkb_state_new(&keymap)));
        kb.repeat_delay.set(30);
        kb.repeat_rate.set(100);

        let k = make_shared(TestKeyboard {
            hid: HidBase::default(),
            kb,
        });
        k.hid.config_name.set(name.to_string());
        k
    }

    pub fn as_keyboard(this: &Sp<TestKeyboard>) -> Sp<dyn IKeyboard> {
        upcast!(this, dyn IKeyboard)
    }

    pub fn as_hid(this: &Sp<TestKeyboard>) -> Sp<dyn IHID> {
        upcast!(this, dyn IHID)
    }
}

impl hyperwm_utils::memory::Object for TestKeyboard {}
hyperwm_utils::impl_castable!(TestKeyboard: dyn IKeyboard, dyn IHID);

impl IHID for TestKeyboard {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        i_keyboard_get_capabilities_base(self)
    }

    fn get_type(&self) -> hyperwm_compositor::devices::i_hid::HidType {
        i_keyboard_get_type_base(self)
    }
}

impl IKeyboard for TestKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.kb
    }

    fn is_virtual(&self) -> bool {
        false
    }

    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IKeyboard> {
        Sp::null()
    }
}

/// A pointer with no backend behind it.
pub struct TestPointer {
    hid: HidBase,
    ptr: PointerBase,
}

impl TestPointer {
    pub fn new(name: &str) -> Sp<TestPointer> {
        let p = make_shared(TestPointer {
            hid: HidBase::default(),
            ptr: PointerBase::default(),
        });
        p.hid.config_name.set(name.to_string());
        p
    }

    pub fn as_pointer(this: &Sp<TestPointer>) -> Sp<dyn IPointer> {
        upcast!(this, dyn IPointer)
    }

    pub fn as_hid(this: &Sp<TestPointer>) -> Sp<dyn IHID> {
        upcast!(this, dyn IHID)
    }
}

impl hyperwm_utils::memory::Object for TestPointer {}
hyperwm_utils::impl_castable!(TestPointer: dyn IPointer, dyn IHID);

impl IHID for TestPointer {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }

    fn get_capabilities(&self) -> u32 {
        i_pointer_get_capabilities_base(self)
    }

    fn get_type(&self) -> hyperwm_compositor::devices::i_hid::HidType {
        i_pointer_get_type_base(self)
    }
}

impl IPointer for TestPointer {
    fn pointer_base(&self) -> &PointerBase {
        &self.ptr
    }

    fn is_virtual(&self) -> bool {
        false
    }

    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IPointer> {
        Sp::null()
    }
}

/// Points `HOME` and the XDG directories at a private directory under the
/// target directory, once, so nothing the xkb context looks up is the
/// user's.
pub fn private_home() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let home = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("keybinds-home");
        std::fs::create_dir_all(&home).expect("the private home");
        // SAFETY: runs once, before the first test of the process touches the
        // environment through the xkb context; no thread reads the
        // environment through the C library here.
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("XDG_CONFIG_HOME", home.join("config"));
            std::env::set_var("XDG_DATA_HOME", home.join("data"));
            std::env::set_var("XDG_RUNTIME_DIR", &home);
        }
    });
}

/// Serves every option of the configuration with its default
/// (`all_config_values()`), `overrides` on top; keep the slots alive.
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

/// The managers the keybind manager reaches, on a private display; the
/// keybind manager is created last, so its timers are registered.
pub struct Env {
    display: Display,
    keymap_file: std::path::PathBuf,
    pub event_loop: EventLoop,
    _slots: HashMap<String, ConfigSlotRef>,
    pub keyboard: Sp<TestKeyboard>,
    pub pointer: Sp<TestPointer>,
    protocols: bool,
}

impl Env {
    /// With the default options.
    pub fn new() -> Env {
        Env::with_options(&[])
    }

    pub fn with_options(overrides: &[(&'static str, ConfigData)]) -> Env {
        Env::build(overrides, false)
    }

    /// As [`Env::with_options`], with the globals of wl_compositor, wl_seat,
    /// keyboard-shortcuts-inhibit and hyperwm-input-capture on the display
    /// (clients connect with [`Env::connect`]) and the permission manager.
    pub fn with_protocols(overrides: &[(&'static str, ConfigData)]) -> Env {
        Env::build(overrides, true)
    }

    fn build(overrides: &[(&'static str, ConfigData)], protocols: bool) -> Env {
        private_home();

        // the translation state of the manager compiles this keymap (`input:kb_file`)
        static FILES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let keymap_file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "keybinds-keymap-{}-{}.xkb",
            std::process::id(),
            FILES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&keymap_file, KEYMAP).expect("the keymap file");

        let mut options: Vec<(&'static str, ConfigData)> = vec![
            ("binds:scroll_event_delay", ConfigData::Int(0)),
            (
                "input:kb_file",
                ConfigData::String(keymap_file.to_string_lossy().into_owned()),
            ),
        ];
        options.extend(overrides.iter().cloned());
        let slots = serve_options(&options);

        let display = Display::create().expect("wl_display_create");
        let event_loop = display.get_event_loop();

        let c = Compositor::new(true);
        c.wl_display.set(Some(display.clone()));
        G_COMPOSITOR.set(make_unique(c));

        // the null backend has no session: no VT to switch to
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Null,
                ..Default::default()
            }],
            &BackendOptions::default(),
        );
        assert!(backend.valid());
        G_COMPOSITOR.pin().backend.set(backend);
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));
        G_EVENT_LOOP_MANAGER.pin().watch_timers();

        if protocols {
            // the protocols before the seat manager, which listens for new seat resources
            PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
                WlCompositorProtocol::new(
                    this,
                    &hyperwm_protocols::wayland::WL_COMPOSITOR_INTERFACE,
                    6,
                    "WLCompositor",
                )
            }));
            PROTO_SEAT.set(make_unique_cyclic(|this| {
                WlSeatProtocol::new(
                    this,
                    &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
                    9,
                    "WLSeat",
                )
            }));
            PROTO_DATA.set(make_unique_cyclic(|this| {
                WlDataDeviceProtocol::new(
                    this,
                    &hyperwm_protocols::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
                    3,
                    "WLDataDevice",
                )
            }));
            PROTO_SHORTCUTS_INHIBIT.set(make_unique_cyclic(|this| {
                KeyboardShortcutsInhibitProtocol::new(
                    this,
                    &hyperwm_protocols::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
                    1,
                    "KeyboardShortcutsInhibit",
                )
            }));
            PROTO_INPUT_CAPTURE.set(make_unique_cyclic(|this| {
                InputCaptureProtocol::new(
                    this,
                    &hyperwm_protocols::hyperwm_input_capture_v1::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
                    2,
                    "InputCapture",
                )
            }));
            G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(DynamicPermissionManager::new()));
        }

        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        pointer_manager::mgr().set(hyperwm_utils::memory::make_unique_cyclic(
            PointerManager::new,
        ));
        config_actions::reset_state();

        let keyboard = TestKeyboard::new("test-keyboard");
        G_SEAT_MANAGER
            .pin()
            .keyboard
            .set(TestKeyboard::as_keyboard(&keyboard).downgrade());
        let pointer = TestPointer::new("test-pointer");

        keybind_mgr().set(make_unique(KeybindManager::new()));

        Env {
            display,
            keymap_file,
            event_loop,
            _slots: slots,
            keyboard,
            pointer,
            protocols,
        }
    }

    pub fn kb(&self) -> Sp<dyn IKeyboard> {
        TestKeyboard::as_keyboard(&self.keyboard)
    }

    pub fn mouse(&self) -> Sp<dyn IPointer> {
        TestPointer::as_pointer(&self.pointer)
    }

    /// Dispatches the loop for `ms` milliseconds.
    pub fn pump_for(&self, ms: u64) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            self.event_loop.dispatch(2).expect("dispatch");
        }
    }

    /// Dispatches until `done` or three seconds passed; returns `done()`.
    pub fn pump(&self, done: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        while !done() && start.elapsed() < Duration::from_secs(3) {
            self.event_loop.dispatch(5).expect("dispatch");
        }
        done()
    }

    /// A client of the display with its registry (needs
    /// [`Env::with_protocols`]).
    pub fn connect(&self) -> Client {
        assert!(self.protocols, "Env::with_protocols");
        let tc = TestClient::connect(&self.display);
        let (registry, globals) = tc.globals(&self.display);
        Client {
            tc,
            registry,
            globals,
        }
    }

    /// A round trip of `client`.
    pub fn roundtrip(&self, client: &Client) {
        client.tc.roundtrip(&self.display);
    }

    /// Makes `modifiers` (an xkb modifier mask, `1 << 6` is Mod4) the
    /// depressed modifiers of the test keyboard and lets the input manager
    /// take them over, as `InputManager::on_keyboard_mod` does when the
    /// keyboard reports them.
    pub fn set_depressed_mods(&self, modifiers: u32) {
        kbase(&self.keyboard).modifiers_state.borrow_mut().depressed = modifiers;
        G_INPUT_MANAGER.pin().on_keyboard_mod(self.kb());
    }

    /// A key press (xkb keycode `code`) on the test keyboard; true when the
    /// key passes on to the client.
    pub fn press(&self, code: u32) -> bool {
        self.key(&self.kb(), code, true)
    }

    /// A key release.
    pub fn release(&self, code: u32) -> bool {
        self.key(&self.kb(), code, false)
    }

    /// A key event of `keyboard`, at time 1.
    pub fn key(&self, keyboard: &Sp<dyn IKeyboard>, code: u32, pressed: bool) -> bool {
        self.key_at(keyboard, code, pressed, 1)
    }

    /// A key event of `keyboard` at `time_ms`.
    pub fn key_at(
        &self,
        keyboard: &Sp<dyn IKeyboard>,
        code: u32,
        pressed: bool,
        time_ms: u32,
    ) -> bool {
        keybind_mgr().pin().on_key_event(
            &KeyboardKeyEvent {
                time_ms,
                keycode: code - 8,
                update_mods: false,
                state: if pressed {
                    wayland::WlKeyboardKeyState::PRESSED
                } else {
                    wayland::WlKeyboardKeyState::RELEASED
                },
            },
            keyboard.clone(),
        )
    }

    /// A button event; true when it passes on.
    pub fn button(&self, button: u32, pressed: bool) -> bool {
        keybind_mgr().pin().on_mouse_event(
            &PointerButtonEvent {
                time_ms: 1,
                button,
                state: if pressed {
                    wayland::WlPointerButtonState::PRESSED
                } else {
                    wayland::WlPointerButtonState::RELEASED
                },
                mouse: true,
            },
            self.mouse(),
            false,
        )
    }

    /// A wheel event along `axis` with `delta`; true when it passes on.
    pub fn scroll(&self, axis: wayland::WlPointerAxis, delta: f64) -> bool {
        keybind_mgr().pin().on_axis_event(
            &PointerAxisEvent {
                time_ms: 1,
                source: wayland::WlPointerAxisSource::WHEEL,
                axis,
                relative_direction: wayland::WlPointerAxisRelativeDirection::IDENTICAL,
                delta,
                delta_discrete: 0,
                mouse: true,
            },
            self.mouse(),
        )
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if self.protocols {
            self.display.destroy_clients();
        }
        hyperwm_compositor::hotkeys::manager::reset_mgr();
        keybind_mgr().reset();
        pointer_manager::mgr().reset();
        G_LAYOUT_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        if self.protocols {
            G_DYNAMIC_PERMISSION_MANAGER.reset();
            PROTO_INPUT_CAPTURE.reset();
            PROTO_SHORTCUTS_INHIBIT.reset();
            PROTO_DATA.reset();
            PROTO_SEAT.reset();
            PROTO_COMPOSITOR.reset();
        }
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        set_populate_hook(None);
        flush_caches();
        let _ = std::fs::remove_file(&self.keymap_file);
        let _ = &self.display;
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

    /// wl_compositor 6.
    pub fn compositor(&self) -> Sp<CcWlCompositor> {
        CcWlCompositor::new(self.bind(&client::wayland::WL_COMPOSITOR_INTERFACE, 6))
    }

    /// wl_data_device_manager 3.
    pub fn data_device_manager(&self) -> Sp<CcWlDataDeviceManager> {
        CcWlDataDeviceManager::new(self.bind(&client::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE, 3))
    }

    /// wl_seat 9.
    pub fn seat(&self) -> Sp<CcWlSeat> {
        CcWlSeat::new(self.bind(&client::wayland::WL_SEAT_INTERFACE, 9))
    }
}

fn kbase(keyboard: &Sp<TestKeyboard>) -> &KeyboardBase {
    &keyboard.kb
}

/// What the binds of a test log: `(name, pressed)` in order.
pub type Log = Rc<RefCell<Vec<(String, bool)>>>;

pub fn new_log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

/// The entries of `log` as `name` or `name!` (released).
pub fn entries(log: &Log) -> Vec<String> {
    log.borrow()
        .iter()
        .map(|(n, p)| if *p { n.clone() } else { format!("{n}!") })
        .collect()
}

/// What a test bind answers.
#[derive(Clone, Default)]
pub struct Answer {
    pub pass_event: bool,
    pub success: Option<bool>,
    pub error: String,
    pub follow_up: Option<BindFollowUp>,
}

/// A bind on `keys` that logs `name` with the state it was invoked with
/// (the config actions' pass-pressed state) and answers `answer`; added
/// to the keybind manager.
pub fn add_bind(
    keys: &[&str],
    flags: BindFlags,
    name: &str,
    log: &Log,
    answer: Answer,
    args: ExtraBindArgs,
) -> PBind {
    let bind = make_bind(keys, flags, name, log, answer, args);
    keybind_mgr().pin().add_bind(bind)
}

/// As [`add_bind`], without adding it.
pub fn make_bind(
    keys: &[&str],
    flags: BindFlags,
    name: &str,
    log: &Log,
    answer: Answer,
    args: ExtraBindArgs,
) -> Bind {
    let log = log.clone();
    let name = name.to_string();
    Bind::make(
        keys.iter().map(|k| k.to_string()).collect(),
        flags,
        Some(Rc::new(move || {
            log.borrow_mut().push((
                name.clone(),
                config_actions::state().pass_pressed.get() != 0,
            ));
            BindResult {
                pass_event: answer.pass_event,
                success: answer.success.unwrap_or(true),
                error: answer.error.clone(),
                follow_up: answer.follow_up.unwrap_or(BindFollowUp::None),
            }
        })),
        args,
    )
    .expect("a valid bind")
}

/// Extra bind args with only a submap.
pub fn in_submap(submap: &str) -> ExtraBindArgs {
    ExtraBindArgs {
        metadata: BindMetadata {
            submap: submap.to_string(),
            ..BindMetadata::default()
        },
        ..ExtraBindArgs::default()
    }
}

/// A counter shared with a callback.
pub fn counter() -> Rc<Cell<u32>> {
    Rc::new(Cell::new(0))
}
