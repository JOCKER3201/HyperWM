// HyperWM (fleet Desktop, docs/DESKTOP.md section 4.10): automatic rotation of
// the built-in panel from the accelerometer, which HyperWM takes over from
// HyperDE's session script as mutter does in GNOME. Translated from HyperDE's
// `hyperde` script (`AUTO_ROTATE_MODES`, `ORIENTATION_TRANSFORMS`,
// `BUILTIN_OUTPUT_PREFIXES`, `parse_sensor_line`, `rotation_output`,
// `rotation_rule`, `rotation_state`, `rotation_target`, `update_rotation`,
// `apply_rotation`, `control_rotation`, `run_rotation`; this project's code).
// The accelerometer is read from iio-sensor-proxy over its documented D-Bus
// interface (`net.hadess.SensorProxy` on the system bus:
// `ClaimAccelerometer`, `ReleaseAccelerometer`, the properties
// `HasAccelerometer` and `AccelerometerOrientation`), with zbus in a thread
// that talks to the event loop through an eventfd and a channel
// (docs/CONVENTIONS.md, section 11); iio-sensor-proxy's code (GPL) is never
// read.
//
// HyperDE's script turned the panel by writing the monitor with the output's
// mode, place and scale and the new transform, and the touch and tablet
// transforms of `input:touchdevice` and `input:tablet`; HyperWM adds the same
// monitor rule to the monitor rule manager and applies it at once; the
// touchscreens and pens of the turned panel take its transform from
// `input_transform_for`, which the input manager asks. HyperDE's
// $HYPERDE_ROTATION_CONFIG, which its configuration applied again on every
// load, is the rule this manager adds again after a configuration reload.
// HyperDE's rotation switch (`hyperde rotation on|off`) is the rotation lock:
// `desktop:rotation_lock`, or the embedded shell's `Host::set_rotation_lock`.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::{EventSource, FdMask};
use rustix::event::{EventfdFlags, eventfd};

use crate::config::config_value::ConfigValue;
use crate::config::shared::monitor::monitor_rule::MonitorRule;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::desktop::desktop_types::MonitorSp;
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// iio-sensor-proxy's bus name, object and interface.
pub const SENSOR_PROXY_NAME: &str = "net.hadess.SensorProxy";
/// iio-sensor-proxy's object path.
pub const SENSOR_PROXY_PATH: &str = "/net/hadess/SensorProxy";
/// iio-sensor-proxy's interface.
pub const SENSOR_PROXY_INTERFACE: &str = "net.hadess.SensorProxy";

/// The interface of the signal the compositor sends its own sensor thread to
/// wake it up when it should stop.
const STOP_INTERFACE: &str = "org.hyperde.HyperWM.Rotation";
/// The object path of that signal.
const STOP_PATH: &str = "/org/hyperde/HyperWM/Rotation";
/// The member of that signal.
const STOP_MEMBER: &str = "Stop";

/// The `desktop:auto_rotate` setting (HyperDE's `auto_rotate`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AutoRotateSetting {
    /// No automatic rotation (the default).
    #[default]
    Off = 0,
    /// Only in tablet mode (HyperDE's default).
    Tablet = 1,
    /// Always.
    Always = 2,
}

impl AutoRotateSetting {
    /// The setting of the option's value (0 off, 1 tablet, 2 always);
    /// anything else is off.
    pub fn from_option(value: i64) -> AutoRotateSetting {
        match value {
            1 => AutoRotateSetting::Tablet,
            2 => AutoRotateSetting::Always,
            _ => AutoRotateSetting::Off,
        }
    }
}

/// The accelerometer's orientation (iio-sensor-proxy's
/// `AccelerometerOrientation`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// `undefined`, or no accelerometer.
    #[default]
    Undefined = 0,
    /// `normal`: transform 0.
    Normal,
    /// `left-up`: transform 1.
    LeftUp,
    /// `bottom-up`: transform 2.
    BottomUp,
    /// `right-up`: transform 3.
    RightUp,
}

impl Orientation {
    /// The orientation iio-sensor-proxy names (`undefined` for any other
    /// name).
    pub fn from_name(name: &str) -> Orientation {
        match name {
            "normal" => Orientation::Normal,
            "left-up" => Orientation::LeftUp,
            "bottom-up" => Orientation::BottomUp,
            "right-up" => Orientation::RightUp,
            _ => Orientation::Undefined,
        }
    }

    /// iio-sensor-proxy's name of the orientation.
    pub fn name(self) -> &'static str {
        match self {
            Orientation::Undefined => "undefined",
            Orientation::Normal => "normal",
            Orientation::LeftUp => "left-up",
            Orientation::BottomUp => "bottom-up",
            Orientation::RightUp => "right-up",
        }
    }

    /// HyperDE's `ORIENTATION_TRANSFORMS`: the output transform that keeps
    /// the picture upright (wl_output.transform, counter-clockwise), as
    /// GNOME's mutter maps them; `None` for `undefined`.
    pub fn transform(self) -> Option<u8> {
        ORIENTATION_TRANSFORMS
            .iter()
            .find(|(o, _)| *o == self)
            .map(|(_, t)| *t)
    }
}

/// HyperDE's `ORIENTATION_TRANSFORMS`: the left edge up is the device turned
/// clockwise, so the picture turns 90 degrees back.
pub const ORIENTATION_TRANSFORMS: [(Orientation, u8); 4] = [
    (Orientation::Normal, 0),
    (Orientation::LeftUp, 1),
    (Orientation::BottomUp, 2),
    (Orientation::RightUp, 3),
];

/// The connector names of built-in panels (HyperDE's
/// `BUILTIN_OUTPUT_PREFIXES`); `desktop:rotate_output` names another output.
pub const BUILTIN_OUTPUT_PREFIXES: [&str; 3] = ["eDP", "LVDS", "DSI"];

/// The rotation state (HyperDE's `rotation_state()`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RotationState {
    /// The setting.
    pub mode: AutoRotateSetting,
    /// Whether an accelerometer reports the orientation (and the setting is
    /// not off).
    pub available: bool,
    /// The rotation lock (`desktop:rotation_lock`, or the embedded shell's
    /// `Host::set_rotation_lock`).
    pub locked: bool,
    /// The panel turns with the accelerometer now.
    pub active: bool,
    pub orientation: Orientation,
    /// The transform applied to the panel (0 to 3).
    pub transform: u8,
}

/// The rotation's events.
#[derive(Default)]
pub struct RotationEvents {
    /// The state changed (the embedding forwards `TabletModeChanged` with
    /// the orientation).
    pub changed: SignalT<RotationState>,
}

/// Where the sensor thread finds iio-sensor-proxy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SensorBus {
    /// The system bus (iio-sensor-proxy's home).
    System,
    /// A bus at this address (tests: a private dbus-daemon).
    Address(String),
}

/// What the sensor thread reports (HyperDE's `parse_sensor_line`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SensorEvent {
    /// The accelerometer is there, with this orientation.
    Available(Orientation),
    /// The orientation changed.
    Orientation(Orientation),
    /// No accelerometer, or iio-sensor-proxy went away.
    Unavailable,
}

/// The accelerometer as the manager sees it (HyperDE's `Sensor`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SensorState {
    available: bool,
    orientation: Orientation,
}

/// What the compositor's thread and the sensor thread share.
struct SensorShared {
    /// Set when the thread should end.
    stop: AtomicBool,
    /// The thread's connection, for the stop signal (set once connected).
    conn: Mutex<Option<zbus::blocking::Connection>>,
    /// Written after each event (the event loop wakes up).
    wake: OwnedFd,
    /// The events.
    tx: Mutex<Sender<SensorEvent>>,
}

impl SensorShared {
    /// Hands an event to the compositor's thread.
    fn send(&self, event: SensorEvent) {
        let sent = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(event)
            .is_ok();
        if sent {
            let _ = rustix::io::write(&self.wake, &1u64.to_ne_bytes());
        }
    }
}

/// The running sensor thread.
struct SensorThread {
    shared: Arc<SensorShared>,
    rx: Receiver<SensorEvent>,
    source: Option<EventSource>,
}

impl SensorThread {
    /// Ends the thread: it releases the accelerometer and closes its
    /// connection on its own (the thread is not waited for, so a stalled
    /// bus never stalls the compositor).
    fn stop(mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let conn = self
            .shared
            .conn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(conn) = conn {
            if let Some(name) = conn.unique_name() {
                let name = name.to_string();
                let _ = conn.emit_signal(
                    Some(name.as_str()),
                    STOP_PATH,
                    STOP_INTERFACE,
                    STOP_MEMBER,
                    &(),
                );
            }
        }
        if let Some(source) = self.source.take() {
            source.remove();
        }
    }
}

/// A property of iio-sensor-proxy (`Get`).
fn sensor_property(
    conn: &zbus::blocking::Connection,
    name: &str,
) -> zbus::Result<zbus::zvariant::OwnedValue> {
    let reply = conn.call_method(
        Some(SENSOR_PROXY_NAME),
        SENSOR_PROXY_PATH,
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &(SENSOR_PROXY_INTERFACE, name),
    )?;
    reply.body().deserialize::<zbus::zvariant::OwnedValue>()
}

/// Claims the accelerometer and reads it.
fn claim_and_read(conn: &zbus::blocking::Connection) -> SensorEvent {
    let claimed = conn.call_method(
        Some(SENSOR_PROXY_NAME),
        SENSOR_PROXY_PATH,
        Some(SENSOR_PROXY_INTERFACE),
        "ClaimAccelerometer",
        &(),
    );
    if let Err(e) = claimed {
        log!(Debug, "rotation: cannot claim the accelerometer: {}", e);
        return SensorEvent::Unavailable;
    }
    read_sensor(conn)
}

/// Reads `HasAccelerometer` and `AccelerometerOrientation`.
fn read_sensor(conn: &zbus::blocking::Connection) -> SensorEvent {
    let has = sensor_property(conn, "HasAccelerometer")
        .ok()
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false);
    if !has {
        return SensorEvent::Unavailable;
    }
    let orientation = sensor_property(conn, "AccelerometerOrientation")
        .ok()
        .and_then(|v| String::try_from(v).ok())
        .unwrap_or_default();
    SensorEvent::Available(Orientation::from_name(&orientation))
}

/// Adds a match rule on the bus.
fn add_match(conn: &zbus::blocking::Connection, rule: &str) -> zbus::Result<()> {
    conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "AddMatch",
        &(rule,),
    )
    .map(|_| ())
}

/// The sensor thread: claims the accelerometer, reports its orientation
/// until it is told to stop, then releases it.
fn sensor_main(bus: SensorBus, shared: Arc<SensorShared>) {
    let conn = match &bus {
        SensorBus::System => zbus::blocking::Connection::system(),
        SensorBus::Address(address) => {
            zbus::blocking::connection::Builder::address(address.as_str()).and_then(|b| b.build())
        }
    };
    let conn = match conn {
        Ok(conn) => conn,
        Err(e) => {
            log!(Debug, "rotation: cannot reach the system bus: {}", e);
            shared.send(SensorEvent::Unavailable);
            return;
        }
    };

    let messages = zbus::blocking::MessageIterator::from(&conn);

    let properties_rule = format!(
        "type='signal',sender='{SENSOR_PROXY_NAME}',path='{SENSOR_PROXY_PATH}',interface='org.freedesktop.DBus.Properties',member='PropertiesChanged'"
    );
    let owner_rule = format!(
        "type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{SENSOR_PROXY_NAME}'"
    );
    if let Err(e) = add_match(&conn, &properties_rule).and_then(|()| add_match(&conn, &owner_rule))
    {
        log!(Debug, "rotation: cannot follow iio-sensor-proxy: {}", e);
    }

    *shared.conn.lock().unwrap_or_else(PoisonError::into_inner) = Some(conn.clone());
    if shared.stop.load(Ordering::SeqCst) {
        return;
    }

    shared.send(claim_and_read(&conn));

    for message in messages {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(message) = message else {
            break;
        };
        let header = message.header();
        if header.message_type() != zbus::message::Type::Signal {
            continue;
        }
        let interface = header
            .interface()
            .map(|i| i.to_string())
            .unwrap_or_default();
        let member = header.member().map(|m| m.to_string()).unwrap_or_default();

        if interface == STOP_INTERFACE && member == STOP_MEMBER {
            if shared.stop.load(Ordering::SeqCst) {
                break;
            }
            continue;
        }

        if interface == "org.freedesktop.DBus" && member == "NameOwnerChanged" {
            let Ok((name, _old, new)) = message.body().deserialize::<(String, String, String)>()
            else {
                continue;
            };
            if name != SENSOR_PROXY_NAME {
                continue;
            }
            if new.is_empty() {
                // iio-sensor-proxy vanished
                shared.send(SensorEvent::Unavailable);
            } else {
                shared.send(claim_and_read(&conn));
            }
            continue;
        }

        if interface == "org.freedesktop.DBus.Properties" && member == "PropertiesChanged" {
            let path = header.path().map(|p| p.to_string()).unwrap_or_default();
            if path != SENSOR_PROXY_PATH {
                continue;
            }
            type Changed = (
                String,
                HashMap<String, zbus::zvariant::OwnedValue>,
                Vec<String>,
            );
            let Ok((iface, changed, invalidated)) = message.body().deserialize::<Changed>() else {
                continue;
            };
            if iface != SENSOR_PROXY_INTERFACE {
                continue;
            }

            let touched = |p: &str| changed.contains_key(p) || invalidated.iter().any(|i| i == p);
            if touched("HasAccelerometer")
                || invalidated.iter().any(|i| i == "AccelerometerOrientation")
            {
                shared.send(read_sensor(&conn));
            } else if let Some(v) = changed.get("AccelerometerOrientation") {
                let orientation = String::try_from(v.clone()).unwrap_or_default();
                shared.send(SensorEvent::Orientation(Orientation::from_name(
                    &orientation,
                )));
            }
        }
    }

    let _ = conn.call_method(
        Some(SENSOR_PROXY_NAME),
        SENSOR_PROXY_PATH,
        Some(SENSOR_PROXY_INTERFACE),
        "ReleaseAccelerometer",
        &(),
    );
}

/// HyperDE's `rotation_output`: the output to rotate, the one named, else the
/// first built-in panel; `None` if there is none.
pub fn rotation_output(monitors: &[MonitorSp], name: &str) -> Option<MonitorSp> {
    monitors
        .iter()
        .find(|m| {
            let output = m.name.get();
            if !name.is_empty() {
                output == name
            } else {
                BUILTIN_OUTPUT_PREFIXES
                    .iter()
                    .any(|p| output.starts_with(p))
            }
        })
        .cloned()
}

/// HyperDE's `rotation_rule`: the monitor rule that turns the output
/// to `transform` and keeps its mode, place and scale; it starts from the
/// rule named after the output, if any.
pub fn rotation_rule(monitor: &MonitorSp, transform: u8, existing: &[MonitorRule]) -> MonitorRule {
    let name = monitor.name.get();
    let mut rule = existing
        .iter()
        .find(|r| r.name == name)
        .cloned()
        .unwrap_or_else(|| MonitorRule {
            name: name.clone(),
            ..MonitorRule::default()
        });

    let pixel_size = monitor.pixel_size.get();
    // the mode is written as "WxH@R.RRR" and read back
    let refresh = format!("{:.3}", monitor.refresh_rate.get())
        .parse::<f32>()
        .unwrap_or(0.0);
    rule.resolution = Vector2D::new(pixel_size.x.trunc(), pixel_size.y.trunc());
    rule.refresh_rate = refresh;
    let position = monitor.position.get();
    rule.offset = Vector2D::new(position.x.trunc(), position.y.trunc());
    rule.scale = monitor.scale.get();
    rule.transform = wayland::WlOutputTransform(u32::from(transform));
    rule
}

/// The manager's listeners.
#[derive(Default)]
struct RotationListeners {
    config_reloaded: ListenerHandle,
    monitor_added: ListenerHandle,
}

/// The rotation manager.
pub struct RotationManager {
    /// Its events.
    pub events: RotationEvents,
    /// The current state (HyperDE's `rotation_published`).
    state: Mut<RotationState>,
    /// The manager itself, for the sensor's event loop source.
    self_: Mut<Wp<RotationManager>>,
    /// Where the sensor thread finds iio-sensor-proxy.
    bus: Mut<SensorBus>,
    /// The accelerometer (HyperDE's `self.sensor`).
    sensor: Mut<SensorState>,
    /// The running sensor thread.
    thread: Mut<Option<SensorThread>>,
    /// The transform HyperWM gave the panel (HyperDE's `applied_transform`;
    /// `None` while HyperWM never turned it).
    applied_transform: Mut<Option<u8>>,
    /// The output that transform was given to.
    applied_output: Mut<String>,
    /// The last problem, logged once until it changes.
    problem: Mut<Option<String>>,
    /// The embedded shell's rotation lock (`Host::set_rotation_lock`), which
    /// overrides `desktop:rotation_lock` until that option changes.
    host_locked: Mut<Option<bool>>,
    /// `desktop:rotation_lock` as last read.
    config_locked: Mut<bool>,
    listeners: Mut<RotationListeners>,
}

impl Object for RotationManager {
    fn destructor(&self) {
        if let Some(thread) = self.thread.take() {
            thread.stop();
        }
    }
}
hyperwm_utils::impl_castable!(RotationManager);

impl RotationManager {
    /// The manager's members, without listeners or a sensor thread (`create`
    /// sets them up).
    pub fn new() -> RotationManager {
        RotationManager {
            events: RotationEvents::default(),
            state: Mut::new(RotationState::default()),
            self_: Mut::new(Wp::null()),
            bus: Mut::new(SensorBus::System),
            sensor: Mut::new(SensorState::default()),
            thread: Mut::new(None),
            applied_transform: Mut::new(None),
            applied_output: Mut::new(String::new()),
            problem: Mut::new(None),
            host_locked: Mut::new(None),
            config_locked: Mut::new(false),
            listeners: Mut::new(RotationListeners::default()),
        }
    }

    /// The manager on the system bus; it claims the accelerometer when the
    /// setting is not off.
    pub fn create() -> Up<RotationManager> {
        Self::create_with_bus(SensorBus::System)
    }

    /// The manager with iio-sensor-proxy on `bus`.
    pub fn create_with_bus(sensor_bus: SensorBus) -> Up<RotationManager> {
        let mgr = make_unique_cyclic(|this: &Wp<RotationManager>| {
            let s = RotationManager {
                self_: Mut::new(this.clone()),
                bus: Mut::new(sensor_bus),
                ..RotationManager::new()
            };

            let t = this.clone();
            s.listeners.borrow_mut().config_reloaded =
                bus().events.config.reloaded.listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.on_config_reloaded();
                    }
                });
            let t = this.clone();
            s.listeners.borrow_mut().monitor_added = bus().events.monitor.added.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.update();
                }
            });
            s
        });
        mgr.config_locked.set(Self::configured_lock());
        mgr.update();
        mgr
    }

    /// `desktop:auto_rotate` (off when the option is not there).
    fn configured_mode() -> AutoRotateSetting {
        let value = ConfigValue::<i64>::new("desktop:auto_rotate");
        if !value.good() {
            return AutoRotateSetting::Off;
        }
        AutoRotateSetting::from_option(value.get())
    }

    /// `desktop:rotate_output` (empty when the option is not there).
    fn configured_output() -> String {
        let value = ConfigValue::<String>::new("desktop:rotate_output");
        if !value.good() {
            return String::new();
        }
        value.get()
    }

    /// `desktop:rotation_lock` (false when the option is not there).
    fn configured_lock() -> bool {
        let value = ConfigValue::<bool>::new("desktop:rotation_lock");
        value.good() && value.get()
    }

    /// The state.
    pub fn state(&self) -> RotationState {
        self.state.get()
    }

    /// Whether the rotation is locked.
    fn locked(&self) -> bool {
        self.host_locked.get().unwrap_or(self.config_locked.get())
    }

    /// Whether tablet mode is active.
    fn tablet_active() -> bool {
        G_TABLET_MODE_MANAGER.try_pin().is_some_and(|t| t.active())
    }

    /// Sets the rotation lock (`Host::set_rotation_lock`; HyperDE's
    /// `rotation on|off`).
    pub fn set_locked(&self, locked: bool) {
        self.host_locked.set(Some(locked));
        log!(
            Info,
            "automatic rotation turned {}",
            if locked { "off" } else { "on" }
        );
        self.update();
    }

    /// The touch and tablet transform (0 to 7, the calibration matrices of
    /// `MATRICES`) for the devices mapped to `output_name` while the panel
    /// is rotated; `None` leaves `input:touchdevice:transform` and
    /// `input:tablet:transform` in force (the touch and tablet configuration of
    /// the input manager ask this). As HyperDE set the
    /// global `input:touchdevice` and `input:tablet` transforms, a device
    /// mapped to no output (an empty name) follows the turned panel too.
    pub fn input_transform_for(&self, output_name: &str) -> Option<i32> {
        let transform = self.applied_transform.get()?;
        if transform == 0 {
            return None;
        }
        if !output_name.is_empty() && output_name != self.applied_output.get() {
            return None;
        }
        Some(i32::from(transform))
    }

    /// The sensor thread reported (HyperDE's `Sensor.handle_line`).
    pub fn on_sensor_event(&self, event: SensorEvent) {
        let mut sensor = self.sensor.get();
        match event {
            SensorEvent::Available(orientation) => {
                sensor.available = true;
                sensor.orientation = orientation;
            }
            SensorEvent::Orientation(orientation) => {
                sensor.orientation = orientation;
            }
            SensorEvent::Unavailable => {
                sensor.available = false;
                sensor.orientation = Orientation::Undefined;
            }
        }
        self.sensor.set(sensor);
        self.update();
    }

    /// The options were loaded again: the setting, the output and the lock,
    /// and the rotation HyperWM gave the panel, which the reload replaced
    /// with the configured monitor rules (HyperDE's script).
    fn on_config_reloaded(&self) {
        let lock = Self::configured_lock();
        if lock != self.config_locked.get() {
            self.config_locked.set(lock);
            self.host_locked.set(None);
        }

        if let Some(transform) = self.applied_transform.get() {
            if transform != 0 {
                let monitors = monitor_state().monitors();
                if let Some(monitor) = monitors
                    .iter()
                    .find(|m| m.name.get() == self.applied_output.get())
                {
                    self.add_rotation_rule(monitor, transform);
                }
            }
        }

        self.update();
    }

    /// HyperDE's `rotation_target`: the transform the built-in panel should
    /// get now, or `None` to leave it as it is.
    fn rotation_target(&self) -> Option<u8> {
        let mode = Self::configured_mode();
        let applied = self.applied_transform.get();
        if mode == AutoRotateSetting::Off {
            return None;
        }
        if mode == AutoRotateSetting::Tablet && !Self::tablet_active() {
            // Out of tablet mode the panel goes back upright, if HyperWM turned it.
            return if applied.is_some_and(|t| t != 0) {
                Some(0)
            } else {
                None
            };
        }
        let sensor = self.sensor.get();
        if self.locked() || !sensor.available {
            // Turned off, the picture stays the way it is, as Android's auto-rotate does.
            return None;
        }
        let transform = sensor.orientation.transform();
        // Upright already, unless HyperWM turned it.
        if transform == Some(0) && applied.is_none() {
            return None;
        }
        transform
    }

    /// Starts or stops the sensor thread for the setting.
    fn ensure_sensor(&self, mode: AutoRotateSetting) {
        let running = self.thread.borrow().is_some();
        if mode == AutoRotateSetting::Off {
            if running {
                if let Some(thread) = self.thread.take() {
                    thread.stop();
                }
                self.sensor.set(SensorState::default());
            }
            return;
        }
        if running {
            return;
        }

        let Some(event_loop_manager) = G_EVENT_LOOP_MANAGER.try_pin() else {
            log!(
                Err,
                "rotation: no event loop, cannot follow the accelerometer"
            );
            return;
        };

        let wake = match eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK) {
            Ok(fd) => fd,
            Err(e) => {
                log!(Err, "rotation: eventfd failed: {}", e);
                return;
            }
        };

        let (tx, rx) = channel();
        let shared = Arc::new(SensorShared {
            stop: AtomicBool::new(false),
            conn: Mutex::new(None),
            wake,
            tx: Mutex::new(tx),
        });

        let this = self.self_.get();
        let source = event_loop_manager.event_loop().add_fd(
            shared.wake.as_fd(),
            FdMask::READABLE,
            move |_, _| {
                if let Some(this) = this.try_pin() {
                    this.drain_sensor_events();
                }
                0
            },
        );
        let source = match source {
            Ok(source) => source,
            Err(e) => {
                log!(Err, "rotation: cannot watch the sensor thread: {}", e);
                return;
            }
        };

        let bus = self.bus.get();
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("hyperwm-rotation".to_string())
            .spawn(move || sensor_main(bus, thread_shared));
        if let Err(e) = spawned {
            log!(Err, "rotation: cannot start the sensor thread: {}", e);
            source.remove();
            return;
        }

        self.thread.set(Some(SensorThread {
            shared,
            rx,
            source: Some(source),
        }));
    }

    /// Reads the eventfd and handles the events the sensor thread sent.
    fn drain_sensor_events(&self) {
        let mut events = Vec::new();
        {
            let thread = self.thread.borrow();
            let Some(thread) = thread.as_ref() else {
                return;
            };
            let mut buf = [0u8; 8];
            let _ = rustix::io::read(&thread.shared.wake, &mut buf);
            while let Ok(event) = thread.rx.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            self.on_sensor_event(event);
        }
    }

    /// Adds the rule that turns `monitor` to `transform` and applies it.
    fn add_rotation_rule(&self, monitor: &MonitorSp, transform: u8) {
        let mgr = monitor_rule_mgr().pin();
        let rule = rotation_rule(monitor, transform, &mgr.all());
        mgr.add(rule);
        // HyperDE's script waited for the rule to be applied; in
        // process it is applied at once, as a configuration reload does.
        mgr.ensure_monitor_status();
    }

    /// HyperDE's `apply_rotation`: turns the built-in panel, the
    /// touchscreens and the pens to `transform`; `Ok` when done, else what
    /// went wrong.
    fn apply_rotation(&self, transform: u8) -> Result<(), String> {
        let rotate_output = Self::configured_output();
        let monitors = monitor_state().monitors();
        let Some(monitor) = rotation_output(&monitors, &rotate_output) else {
            return Err(if !rotate_output.is_empty() {
                format!("no output named {rotate_output}")
            } else {
                "no built-in panel to turn".to_string()
            });
        };

        self.add_rotation_rule(&monitor, transform);
        self.applied_output.set(monitor.name.get());

        log!(
            Info,
            "rotation: {} turned to transform {} (orientation {})",
            monitor.name.get(),
            transform,
            self.sensor.get().orientation.name()
        );
        Ok(())
    }

    /// The options or the tablet mode changed, or the accelerometer
    /// reported (HyperDE's `update_rotation`).
    pub fn update(&self) {
        let mode = Self::configured_mode();
        self.ensure_sensor(mode);

        let target = self.rotation_target();
        if let Some(target) = target {
            if Some(target) != self.applied_transform.get() {
                match self.apply_rotation(target) {
                    Ok(()) => {
                        self.applied_transform.set(Some(target));
                        // The touchscreens and pens follow (input_transform_for).
                        if let Some(input) = G_INPUT_MANAGER.try_pin() {
                            input.set_touch_device_configs(hyperwm_utils::memory::Sp::null());
                            input.set_tablet_configs();
                        }
                        self.problem.set(None);
                    }
                    Err(problem) => {
                        // Logged once until it changes; tried again when a monitor comes.
                        if self.problem.get().as_deref() != Some(problem.as_str()) {
                            log!(Warn, "rotation: {}", problem);
                        }
                        self.problem.set(Some(problem));
                    }
                }
            }
        }

        self.publish(mode);
    }

    /// HyperDE's `publish_rotation`: emits the state when it changed.
    fn publish(&self, mode: AutoRotateSetting) {
        let sensor = self.sensor.get();
        let follows = mode == AutoRotateSetting::Always
            || (mode == AutoRotateSetting::Tablet && Self::tablet_active());
        let available = mode != AutoRotateSetting::Off && sensor.available;
        let locked = self.locked();
        let state = RotationState {
            mode,
            available,
            locked,
            active: available && follows && !locked,
            orientation: if sensor.available {
                sensor.orientation
            } else {
                Orientation::Undefined
            },
            transform: self.applied_transform.get().unwrap_or(0),
        };

        let previous = self.state.replace(state);
        if previous != state {
            self.events.changed.emit(state);
        }
    }

    /// The output HyperWM turned (empty while it turned none).
    pub fn applied_output(&self) -> String {
        self.applied_output.get()
    }

    /// The transform HyperWM gave the panel (`None` while it never turned
    /// it).
    pub fn applied_transform(&self) -> Option<u8> {
        self.applied_transform.get()
    }

    /// Whether the sensor thread runs.
    pub fn sensor_running(&self) -> bool {
        self.thread.borrow().is_some()
    }
}

impl Default for RotationManager {
    fn default() -> Self {
        RotationManager::new()
    }
}

global!(
    /// The rotation manager (created with the managers at startup).
    pub static G_ROTATION_MANAGER: RotationManager
);
