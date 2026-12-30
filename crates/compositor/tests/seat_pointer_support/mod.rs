// HyperWM test support for the unit
// seat-pointer-devices' tests: a private environment (HOME, the XDG data and
// configuration directories, the Xcursor search path and the xkb data of
// hyperwm-xkb's tests, all under CARGO_TARGET_TMPDIR or the source tree), a
// configuration manager that serves every option's default with overrides,
// fake backend devices and outputs, and the managers' setup. Nothing here
// reads or writes the user's home, configuration, dconf database, session
// bus, $XDG_RUNTIME_DIR or /tmp, and no real device is opened.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

use hyperwm_backend::allocator::allocator::IAllocator;
use hyperwm_backend::backend::backend::{BackendType, IBackendImplementation, PollFd};
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_backend::output::output::{IOutput, OutputBase};
use hyperwm_compositor::config::config_manager::{
    ConfigManagerType, ConfigOptionReply, IConfigManager, set_mgr,
};
use hyperwm_compositor::config::config_value::{ConfigData, ConfigSlot, ConfigSlotRef};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::upcast;

static ENV: Once = Once::new();

/// The private base directory of this test process.
pub fn base_dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("spd-{}", std::process::id()))
}

/// A fresh, empty directory under the private base directory.
pub fn fresh_dir(name: &str) -> PathBuf {
    let d = base_dir().join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("test directory");
    d
}

/// The private icon directory (`$XCURSOR_PATH` and `$XDG_DATA_DIRS/icons`).
pub fn icons_dir() -> PathBuf {
    base_dir().join("data").join("icons")
}

/// The xkb data of hyperwm-xkb's tests.
pub fn xkb_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../xkb/tests/data")
}

/// Makes the process environment private (once per test process): every
/// test of a binary calls this before it reads the environment.
pub fn isolate_env() {
    ENV.call_once(|| {
        let base = base_dir();
        let _ = std::fs::remove_dir_all(&base);
        for d in ["home", "config", "data/icons", "data-home", "cache"] {
            std::fs::create_dir_all(base.join(d)).expect("private directory");
        }
        let set = |k: &str, v: &Path| {
            // SAFETY: the tests of this process change the environment only
            // here, once, before any of them reads it (`call_once` orders the
            // other tests after this).
            unsafe { std::env::set_var(k, v) };
        };
        set("HOME", &base.join("home"));
        set("XDG_CONFIG_HOME", &base.join("config"));
        set("XDG_DATA_HOME", &base.join("data-home"));
        set("XDG_DATA_DIRS", &base.join("data"));
        set("XDG_CACHE_HOME", &base.join("cache"));
        set("XCURSOR_PATH", &base.join("data/icons"));
        set("XKB_CONFIG_ROOT", &xkb_root());
        for k in [
            "XCURSOR_THEME",
            "XCURSOR_SIZE",
            "XKB_DEFAULT_RULES",
            "XKB_DEFAULT_MODEL",
            "XKB_DEFAULT_LAYOUT",
            "XKB_DEFAULT_VARIANT",
            "XKB_DEFAULT_OPTIONS",
            "XKB_CONFIG_EXTRA_PATH",
            "XLOCALEDIR",
            "GSETTINGS_SCHEMA_DIR",
            "HYPERWM_CONFIG",
        ] {
            // SAFETY: as above.
            unsafe { std::env::remove_var(k) };
        }
    });
}

/// A configuration manager for the tests: every option of
/// `all_config_values()` with its default, `overrides` on top, and device
/// values (`get_device_*`) from a table.
pub struct TestConfigManager {
    slots: HashMap<String, ConfigSlotRef>,
    device: RefCell<HashMap<(String, String), i64>>,
    config_path: String,
}

impl Object for TestConfigManager {}
hyperwm_utils::impl_castable!(TestConfigManager: dyn IConfigManager);

impl TestConfigManager {
    fn int_of(&self, name: &str) -> i64 {
        match self.slots.get(name) {
            Some(slot) => slot.with_data(|d| match d {
                ConfigData::Int(i) => *i,
                ConfigData::Bool(b) => *b as i64,
                ConfigData::Float(f) => *f as i64,
                _ => 0,
            }),
            None => 0,
        }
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
        if let Some(v) = self
            .device
            .borrow()
            .get(&(dev.to_string(), field.to_string()))
        {
            return *v as i32;
        }
        self.int_of(fallback) as i32
    }
    fn get_device_float(&self, _dev: &str, _field: &str, fallback: &str) -> f32 {
        self.int_of(fallback) as f32
    }
    fn get_device_vec(&self, _dev: &str, _field: &str, _fallback: &str) -> Vector2D {
        Vector2D::default()
    }
    fn get_device_string(&self, _dev: &str, _field: &str, _fallback: &str) -> String {
        String::new()
    }
    fn device_config_explicitly_set(&self, dev: &str, field: &str) -> bool {
        self.device
            .borrow()
            .contains_key(&(dev.to_string(), field.to_string()))
    }
    fn device_config_exists(&self, dev: &str) -> bool {
        self.device.borrow().keys().any(|(d, _)| d == dev)
    }
    fn get_config_value(&self, _name: &str) -> ConfigOptionReply {
        ConfigOptionReply::default()
    }
    fn get_config_slot(&self, name: &str) -> Option<ConfigSlotRef> {
        self.slots.get(name).cloned()
    }
    fn get_main_config_path(&self) -> String {
        self.config_path.clone()
    }
    fn current_config_path(&self) -> String {
        self.config_path.clone()
    }
    fn get_config_string(&self) -> String {
        String::new()
    }
    fn get_config_paths(&self) -> Vec<String> {
        vec![self.config_path.clone()]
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
    fn generate_default_config(&self, _path: &Path, _safe_mode: bool) -> Result<(), String> {
        Ok(())
    }
    fn warn_deprecated(&self, _what: String, _why: String) {}
    fn clear_deprecations(&self) {}
    fn deprecation_notices(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Removes the configuration manager again.
pub struct ConfigGuard;

impl Drop for ConfigGuard {
    fn drop(&mut self) {
        set_mgr(Up::null());
    }
}

/// Installs a [`TestConfigManager`] with `overrides` and device values
/// (`(device, field, value)`); the configuration path is a private
/// directory.
pub fn install_config(
    overrides: &[(&str, ConfigData)],
    device: &[(&str, &str, i64)],
) -> ConfigGuard {
    isolate_env();
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    for (name, data) in overrides {
        slots.insert(name.to_string(), ConfigSlot::shared(data.clone(), true));
    }
    let device = device
        .iter()
        .map(|(d, f, v)| ((d.to_string(), f.to_string()), *v))
        .collect();
    let config_path = base_dir().join("config").join("hyperwm.conf");
    set_mgr(upcast!(
        make_unique(TestConfigManager {
            slots,
            device: RefCell::new(device),
            config_path: config_path.to_string_lossy().into_owned(),
        }),
        dyn IConfigManager
    ));
    ConfigGuard
}

/// A backend implementation that only reports its capabilities.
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

/// An output that records the cursor requests it gets.
pub struct TestOutput {
    pub base: OutputBase,
    pub backend: Sp<TestBackend>,
    /// `set_cursor` calls: (buffer was set, hotspot).
    pub set_cursor_calls: RefCell<Vec<(bool, Vector2D)>>,
    /// `move_cursor` positions.
    pub move_cursor_calls: RefCell<Vec<Vector2D>>,
    /// What `set_cursor` answers.
    pub accept_cursor: Cell<bool>,
    /// Whether `get_backend` answers the backend (the monitor state's
    /// `on_connect` commits a monitor whose output has a backend; the tests
    /// register their monitors before they enable it).
    pub backend_enabled: Cell<bool>,
}

impl Object for TestOutput {}
hyperwm_utils::impl_castable!(TestOutput: dyn IOutput);

impl IOutput for TestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }
    fn commit(&self) -> bool {
        true
    }
    fn test(&self) -> bool {
        true
    }
    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        if !self.backend_enabled.get() {
            return Sp::null();
        }
        upcast!(self.backend.clone(), dyn IBackendImplementation)
    }
    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }
    fn set_cursor(&self, buffer: Sp<dyn IBuffer>, hotspot: &Vector2D) -> bool {
        self.set_cursor_calls
            .borrow_mut()
            .push((buffer.valid(), *hotspot));
        self.accept_cursor.get()
    }
    fn move_cursor(&self, coord: &Vector2D, _skip_schedule: bool) {
        self.move_cursor_calls.borrow_mut().push(*coord);
    }
    fn pending_page_flip(&self) -> bool {
        false
    }
    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// A test output whose backend has the capabilities `caps`.
pub fn test_output(name: &str, caps: u32) -> Sp<TestOutput> {
    let output = make_shared(TestOutput {
        base: OutputBase::default(),
        backend: make_shared(TestBackend {
            caps: Cell::new(caps),
        }),
        set_cursor_calls: RefCell::new(Vec::new()),
        move_cursor_calls: RefCell::new(Vec::new()),
        accept_cursor: Cell::new(true),
        backend_enabled: Cell::new(true),
    });
    output.base.name.set(name.to_owned());
    output
}

/// A monitor on `output` at `pos` with logical `size` and `scale`.
pub fn test_monitor(
    output: &Sp<TestOutput>,
    pos: Vector2D,
    size: Vector2D,
    scale: f32,
) -> MonitorSp {
    let monitor = make_shared(Monitor::new(upcast!(output.clone(), dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.name.set(output.base.name.get());
    monitor.position.set(pos);
    monitor.size.set(size);
    monitor.pixel_size.set(size * f64::from(scale));
    monitor.transformed_size.set(size * f64::from(scale));
    monitor.scale.set(scale);
    monitor.enabled.set(true);
    monitor.dpms_status.set(true);
    monitor
}

/// Shared helper: an `Rc<RefCell<Vec<T>>>` event log.
pub fn log<T>() -> Rc<RefCell<Vec<T>>> {
    Rc::new(RefCell::new(Vec::new()))
}
