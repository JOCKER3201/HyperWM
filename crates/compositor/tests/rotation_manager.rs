// HyperWM test (fleet Desktop, unit session-managers):
// automatic rotation (managers/rotation_manager.rs, docs/DESKTOP.md section
// 4.10). Expected values come from HyperDE's script (`ORIENTATION_TRANSFORMS`,
// `BUILTIN_OUTPUT_PREFIXES`, `rotation_output`, `rotation_rule`,
// `rotation_state`, `rotation_target`) and its tests
// `test_rotation_follows_the_accelerometer_in_tablet_mode`,
// `test_rotation_settings` and `test_orientations_map_as_mutter_maps_them`
// (this project's code), and from iio-sensor-proxy's documented D-Bus
// interface (net.hadess.SensorProxy), which a fake service on a private
// dbus-daemon provides; the system bus is never contacted.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

mod desktop_state_support;
mod session_support;

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::rotation_manager::{
    AutoRotateSetting, BUILTIN_OUTPUT_PREFIXES, G_ROTATION_MANAGER, ORIENTATION_TRANSFORMS,
    Orientation, RotationManager, RotationState, SENSOR_PROXY_INTERFACE, SENSOR_PROXY_NAME,
    SENSOR_PROXY_PATH, SensorBus, SensorEvent, rotation_output, rotation_rule,
};
use hyperwm_compositor::managers::tablet_mode_manager::{G_TABLET_MODE_MANAGER, TabletModeManager};
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use session_support::SessionDesk as Desk;

/// The panel of HyperDE's rotation tests: eDP-1, 1920x1080 at 60 Hz, at
/// 0x0, scale 1.25.
fn panel(desk: &Desk) -> MonitorSp {
    let m = desk.monitor("eDP-1", Vector2D::new(0.0, 0.0));
    m.scale.set(1.25);
    m
}

/// The transform of the rule named `output` in the monitor rule manager.
fn rule_transform(output: &str) -> Option<u32> {
    monitor_rule_mgr()
        .pin()
        .all()
        .iter()
        .find(|r| r.name == output)
        .map(|r| r.transform.0)
}

#[test]
fn orientations_map_as_mutter_maps_them() {
    assert_eq!(
        ORIENTATION_TRANSFORMS,
        [
            (Orientation::Normal, 0),
            (Orientation::LeftUp, 1),
            (Orientation::BottomUp, 2),
            (Orientation::RightUp, 3),
        ]
    );
    for (name, o, t) in [
        ("normal", Orientation::Normal, Some(0)),
        ("left-up", Orientation::LeftUp, Some(1)),
        ("bottom-up", Orientation::BottomUp, Some(2)),
        ("right-up", Orientation::RightUp, Some(3)),
        ("undefined", Orientation::Undefined, None),
        ("sideways", Orientation::Undefined, None),
    ] {
        assert_eq!(Orientation::from_name(name), o);
        assert_eq!(o.transform(), t);
    }
    assert_eq!(Orientation::LeftUp.name(), "left-up");
    assert_eq!(BUILTIN_OUTPUT_PREFIXES, ["eDP", "LVDS", "DSI"]);
    assert_eq!(AutoRotateSetting::from_option(0), AutoRotateSetting::Off);
    assert_eq!(AutoRotateSetting::from_option(1), AutoRotateSetting::Tablet);
    assert_eq!(AutoRotateSetting::from_option(2), AutoRotateSetting::Always);
}

#[test]
fn the_output_to_rotate_and_its_rule() {
    let desk = Desk::new(&[]);
    let dp = desk.monitor("DP-1", Vector2D::new(1920.0, 0.0));
    let edp = desk.monitor("eDP-1", Vector2D::new(0.0, 0.0));
    let lvds = desk.monitor("LVDS-2", Vector2D::new(0.0, 1080.0));
    let monitors = vec![dp.clone(), edp.clone(), lvds.clone()];

    // the first built-in panel, else the one named
    assert!(rotation_output(&monitors, "") == Some(edp.clone()));
    assert!(rotation_output(&monitors, "DP-1") == Some(dp.clone()));
    assert!(rotation_output(&monitors, "HDMI-A-1").is_none());
    assert!(rotation_output(std::slice::from_ref(&dp), "").is_none());

    // HyperDE's example: eDP-1, mode "2400x1600@59.999", position "0x0",
    // scale 1.5, transform 3.
    edp.pixel_size.set(Vector2D::new(2400.0, 1600.0));
    // (the monitor layout placed the monitors; the rule keeps where it is)
    edp.position.set(Vector2D::new(0.0, 0.0));
    edp.refresh_rate.set(59.9994);
    edp.scale.set(1.5);
    let rule = rotation_rule(&edp, 3, &[]);
    assert_eq!(rule.name, "eDP-1");
    assert_eq!(rule.resolution, Vector2D::new(2400.0, 1600.0));
    assert!((rule.refresh_rate - 59.999).abs() < 1e-4);
    assert_eq!(rule.offset, Vector2D::new(0.0, 0.0));
    assert_eq!(rule.scale, 1.5);
    assert_eq!(rule.transform, wayland::WlOutputTransform(3));

    // A monitor-list entry named after the output starts from that rule:
    // its other fields stay.
    let existing = MonitorRule {
        name: "eDP-1".into(),
        vrr: Some(1),
        icc_file: "panel.icc".into(),
        ..MonitorRule::default()
    };
    let rule = rotation_rule(&edp, 1, &[existing]);
    assert_eq!(rule.vrr, Some(1));
    assert_eq!(rule.icc_file, "panel.icc");
    assert_eq!(rule.transform, wayland::WlOutputTransform(1));
    drop(desk);
}

/// A rotation desk: tablet mode and rotation managers set globally, with
/// `options` served.
struct RotationDesk {
    desk: Desk,
}

impl RotationDesk {
    fn new(options: &[(&'static str, ConfigData)]) -> RotationDesk {
        let desk = Desk::new(options);
        G_TABLET_MODE_MANAGER.set(TabletModeManager::create());
        RotationDesk { desk }
    }

    /// The rotation manager without a sensor thread (the sensor's events are
    /// handed in by the test).
    fn manager(&self) -> hyperwm_utils::memory::Pinned<RotationManager> {
        G_ROTATION_MANAGER.pin()
    }
}

impl Drop for RotationDesk {
    fn drop(&mut self) {
        G_ROTATION_MANAGER.reset();
        G_TABLET_MODE_MANAGER.reset();
    }
}

#[test]
fn rotation_follows_the_accelerometer_in_tablet_mode() {
    // auto_rotate = "tablet" (HyperDE's default); no sensor thread: the
    // manager is built from its members and gets the sensor's events.
    let d = RotationDesk::new(&[("desktop:auto_rotate", ConfigData::Int(1))]);
    let _panel = panel(&d.desk);
    G_ROTATION_MANAGER.set(hyperwm_utils::memory::make_unique(RotationManager::new()));
    let r = d.manager();

    r.on_sensor_event(SensorEvent::Available(Orientation::Normal));
    assert_eq!(
        r.state(),
        RotationState {
            mode: AutoRotateSetting::Tablet,
            available: true,
            locked: false,
            active: false,
            orientation: Orientation::Normal,
            transform: 0,
        }
    );

    // Out of tablet mode the panel stays as it is.
    r.on_sensor_event(SensorEvent::Orientation(Orientation::LeftUp));
    assert_eq!(r.state().orientation, Orientation::LeftUp);
    assert_eq!(r.applied_transform(), None);
    assert_eq!(rule_transform("eDP-1"), None);

    // In tablet mode it follows the accelerometer, and the touchscreen and
    // the pen with it.
    drop(r);
    G_TABLET_MODE_MANAGER.pin().on_switch(true);
    let r = d.manager();
    assert_eq!(r.applied_transform(), Some(1));
    assert_eq!(r.applied_output(), "eDP-1");
    assert!(r.state().active);
    assert_eq!(r.state().transform, 1);
    let rule = monitor_rule_mgr()
        .pin()
        .all()
        .into_iter()
        .find(|r| r.name == "eDP-1")
        .expect("the rotation rule");
    // monitor({ output = "eDP-1", mode = "1920x1080@60.000", position = "0x0", scale = 1.25, transform = 1 })
    assert_eq!(rule.resolution, Vector2D::new(1920.0, 1080.0));
    assert!((rule.refresh_rate - 60.0).abs() < 1e-4);
    assert_eq!(rule.offset, Vector2D::new(0.0, 0.0));
    assert_eq!(rule.scale, 1.25);
    assert_eq!(rule.transform, wayland::WlOutputTransform(1));
    // touchdevice and tablet transform = 1 for the panel and devices of no output
    assert_eq!(r.input_transform_for("eDP-1"), Some(1));
    assert_eq!(r.input_transform_for(""), Some(1));
    assert_eq!(r.input_transform_for("DP-1"), None);

    r.on_sensor_event(SensorEvent::Orientation(Orientation::BottomUp));
    assert_eq!(r.applied_transform(), Some(2));
    assert_eq!(rule_transform("eDP-1"), Some(2));

    // Turned off (the rotation lock), the picture stays as it is.
    r.set_locked(true);
    assert!(r.state().locked);
    assert!(!r.state().active);
    r.on_sensor_event(SensorEvent::Orientation(Orientation::RightUp));
    assert_eq!(r.applied_transform(), Some(2));
    // turned on, it follows again
    r.set_locked(false);
    assert_eq!(r.applied_transform(), Some(3));
    assert_eq!(r.state().orientation, Orientation::RightUp);

    // Upright: transform 0, and the input transforms go back to the options.
    r.on_sensor_event(SensorEvent::Orientation(Orientation::Normal));
    assert_eq!(r.applied_transform(), Some(0));
    assert_eq!(rule_transform("eDP-1"), Some(0));
    assert_eq!(r.input_transform_for("eDP-1"), None);
    // undefined changes nothing
    r.on_sensor_event(SensorEvent::Orientation(Orientation::Undefined));
    assert_eq!(r.applied_transform(), Some(0));
    r.on_sensor_event(SensorEvent::Orientation(Orientation::LeftUp));
    assert_eq!(r.applied_transform(), Some(1));

    // Out of tablet mode it goes back upright.
    drop(r);
    G_TABLET_MODE_MANAGER.pin().on_switch(false);
    let r = d.manager();
    assert_eq!(r.applied_transform(), Some(0));
    assert!(!r.state().active);
    r.on_sensor_event(SensorEvent::Orientation(Orientation::RightUp));
    assert_eq!(r.applied_transform(), Some(0));

    // The accelerometer goes away: not available, orientation undefined.
    r.on_sensor_event(SensorEvent::Unavailable);
    assert!(!r.state().available);
    assert_eq!(r.state().orientation, Orientation::Undefined);
}

#[test]
fn upright_is_left_alone_until_hyperwm_turned_the_panel() {
    let d = RotationDesk::new(&[("desktop:auto_rotate", ConfigData::Int(2))]);
    let _panel = panel(&d.desk);
    G_ROTATION_MANAGER.set(hyperwm_utils::memory::make_unique(RotationManager::new()));
    let r = d.manager();
    r.on_sensor_event(SensorEvent::Available(Orientation::Normal));
    assert_eq!(r.applied_transform(), None);
    assert_eq!(rule_transform("eDP-1"), None);
    assert!(r.state().active, "always: the panel follows");
}

#[test]
fn rotation_settings() {
    // Always, also out of tablet mode, on the output named.
    let d = RotationDesk::new(&[
        ("desktop:auto_rotate", ConfigData::Int(2)),
        ("desktop:rotate_output", ConfigData::String("DP-1".into())),
    ]);
    let _panel = panel(&d.desk);
    let dp = d.desk.monitor("DP-1", Vector2D::new(1920.0, 0.0));
    dp.pixel_size.set(Vector2D::new(2560.0, 1440.0));
    dp.refresh_rate.set(144.0);
    dp.scale.set(1.0);
    G_ROTATION_MANAGER.set(hyperwm_utils::memory::make_unique(RotationManager::new()));
    let r = d.manager();
    r.on_sensor_event(SensorEvent::Available(Orientation::RightUp));
    assert_eq!(r.applied_transform(), Some(3));
    assert_eq!(r.applied_output(), "DP-1");
    let rule = monitor_rule_mgr()
        .pin()
        .all()
        .into_iter()
        .find(|r| r.name == "DP-1")
        .expect("the rotation rule");
    // output = "DP-1", mode = "2560x1440@144.000", position = "1920x0", scale = 1.0
    assert_eq!(rule.resolution, Vector2D::new(2560.0, 1440.0));
    assert!((rule.refresh_rate - 144.0).abs() < 1e-4);
    assert_eq!(rule.offset, Vector2D::new(1920.0, 0.0));
    assert_eq!(rule.scale, 1.0);
    assert_eq!(rule_transform("eDP-1"), None);
    drop(r);
    drop(d);

    // auto_rotate = "off": nothing turns, nothing is available.
    let d = RotationDesk::new(&[("desktop:auto_rotate", ConfigData::Int(0))]);
    let _panel = panel(&d.desk);
    G_ROTATION_MANAGER.set(hyperwm_utils::memory::make_unique(RotationManager::new()));
    G_TABLET_MODE_MANAGER.pin().on_switch(true);
    let r = d.manager();
    r.on_sensor_event(SensorEvent::Available(Orientation::LeftUp));
    assert_eq!(r.applied_transform(), None);
    assert!(!r.state().available);
    assert_eq!(r.state().mode, AutoRotateSetting::Off);
    assert!(!r.sensor_running());
}

#[test]
fn a_missing_panel_is_tried_again_when_a_monitor_comes() {
    let d = RotationDesk::new(&[("desktop:auto_rotate", ConfigData::Int(2))]);
    // no built-in panel yet
    let _dp = d.desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    G_ROTATION_MANAGER.set(RotationManager::create_with_bus(SensorBus::Address(
        "unix:path=/nonexistent/hyperwm-test-bus".into(),
    )));
    let r = d.manager();
    r.on_sensor_event(SensorEvent::Available(Orientation::LeftUp));
    assert_eq!(r.applied_transform(), None);
    drop(r);
    // a panel comes (monitor.added): it is turned
    let _panel = panel(&d.desk);
    assert_eq!(d.manager().applied_transform(), Some(1));
    assert_eq!(rule_transform("eDP-1"), Some(1));
}

#[test]
fn a_reload_keeps_the_panels_rotation_and_a_changed_lock_option_wins() {
    let d = RotationDesk::new(&[("desktop:auto_rotate", ConfigData::Int(2))]);
    let _panel = panel(&d.desk);
    G_ROTATION_MANAGER.set(RotationManager::create_with_bus(SensorBus::Address(
        "unix:path=/nonexistent/hyperwm-test-bus".into(),
    )));
    let r = d.manager();
    r.on_sensor_event(SensorEvent::Available(Orientation::BottomUp));
    assert_eq!(rule_transform("eDP-1"), Some(2));
    drop(r);

    // the configuration's monitor rules replace every rule on a reload; the
    // rotation is given again (HyperDE's finish.lua)
    monitor_rule_mgr().pin().clear();
    bus().events.config.reloaded.emit(());
    assert_eq!(rule_transform("eDP-1"), Some(2));

    // the shell's rotation lock holds until desktop:rotation_lock changes
    d.manager().set_locked(true);
    assert!(d.manager().state().locked);
    bus().events.config.reloaded.emit(());
    assert!(d.manager().state().locked, "the option did not change");
}

// --- iio-sensor-proxy on a private bus ------------------------------------

/// A private dbus-daemon, stopped (by its PID) on drop.
struct Bus {
    child: Child,
    address: String,
    dir: PathBuf,
}

impl Bus {
    fn start(tag: &str) -> Option<Bus> {
        let daemon = ["/usr/bin/dbus-daemon", "/bin/dbus-daemon"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.is_file())?;
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("rotation-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("bus.conf");
        std::fs::write(
            &config,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>system</type>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                dir.join("bus").display()
            ),
        )
        .unwrap();
        let mut child = Command::new(daemon)
            .arg(format!("--config-file={}", config.display()))
            .arg("--nofork")
            .arg("--print-address=1")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        Some(Bus {
            child,
            address: line.trim().to_owned(),
            dir,
        })
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// What the fake iio-sensor-proxy holds and saw.
#[derive(Default)]
struct SensorData {
    has: bool,
    orientation: String,
    claims: u32,
    releases: u32,
}

/// The fake net.hadess.SensorProxy.
struct FakeSensor {
    data: Arc<Mutex<SensorData>>,
}

#[zbus::interface(name = "net.hadess.SensorProxy")]
impl FakeSensor {
    fn claim_accelerometer(&self) {
        self.data.lock().unwrap().claims += 1;
    }

    fn release_accelerometer(&self) {
        self.data.lock().unwrap().releases += 1;
    }

    #[zbus(property)]
    fn has_accelerometer(&self) -> bool {
        self.data.lock().unwrap().has
    }

    #[zbus(property)]
    fn accelerometer_orientation(&self) -> String {
        self.data.lock().unwrap().orientation.clone()
    }
}

/// The fake service on `bus`.
struct Sensor {
    conn: zbus::blocking::Connection,
    data: Arc<Mutex<SensorData>>,
}

impl Sensor {
    fn start(bus: &Bus, orientation: &str) -> Sensor {
        let data = Arc::new(Mutex::new(SensorData {
            has: true,
            orientation: orientation.to_owned(),
            ..SensorData::default()
        }));
        let conn = zbus::blocking::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .serve_at(SENSOR_PROXY_PATH, FakeSensor { data: data.clone() })
            .unwrap()
            .name(SENSOR_PROXY_NAME)
            .unwrap()
            .build()
            .unwrap();
        Sensor { conn, data }
    }

    /// The accelerometer turned: the property and its PropertiesChanged.
    fn turn(&self, orientation: &str) {
        self.data.lock().unwrap().orientation = orientation.to_owned();
        let mut changed: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
        changed.insert(
            "AccelerometerOrientation",
            zbus::zvariant::Value::from(orientation),
        );
        self.conn
            .emit_signal(
                None::<&str>,
                SENSOR_PROXY_PATH,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &(SENSOR_PROXY_INTERFACE, changed, Vec::<&str>::new()),
            )
            .unwrap();
    }

    fn claims(&self) -> u32 {
        self.data.lock().unwrap().claims
    }

    fn releases(&self) -> u32 {
        self.data.lock().unwrap().releases
    }
}

/// Runs the desk's event loop until `done` holds (ten seconds at most).
fn run_until(desk: &Desk, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        desk.event_loop.dispatch(50).expect("dispatch");
    }
}

#[test]
fn the_accelerometer_comes_from_iio_sensor_proxy_over_dbus() {
    let Some(bus) = Bus::start("sensor") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let sensor = Sensor::start(&bus, "normal");

    let d = RotationDesk::new(&[("desktop:auto_rotate", ConfigData::Int(2))]);
    let _panel = panel(&d.desk);
    G_ROTATION_MANAGER.set(RotationManager::create_with_bus(SensorBus::Address(
        bus.address.clone(),
    )));
    assert!(d.manager().sensor_running());

    // claimed and read: available, normal (upright: left alone)
    run_until(&d.desk, "the accelerometer", || {
        d.manager().state().available
    });
    assert_eq!(sensor.claims(), 1);
    assert_eq!(d.manager().state().orientation, Orientation::Normal);
    assert_eq!(d.manager().applied_transform(), None);

    // turned: AccelerometerOrientation changed
    sensor.turn("left-up");
    run_until(&d.desk, "left-up", || {
        d.manager().state().orientation == Orientation::LeftUp
    });
    assert_eq!(d.manager().applied_transform(), Some(1));
    assert_eq!(rule_transform("eDP-1"), Some(1));

    // iio-sensor-proxy goes away: unavailable
    drop(sensor);
    run_until(&d.desk, "the accelerometer to go away", || {
        !d.manager().state().available
    });
    assert_eq!(d.manager().state().orientation, Orientation::Undefined);

    // it comes back: claimed again
    let sensor = Sensor::start(&bus, "bottom-up");
    run_until(&d.desk, "the accelerometer again", || {
        d.manager().state().available
    });
    assert_eq!(sensor.claims(), 1);
    assert_eq!(d.manager().state().orientation, Orientation::BottomUp);
    assert_eq!(d.manager().applied_transform(), Some(2));

    // the manager ends: the accelerometer is released
    G_ROTATION_MANAGER.reset();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sensor.releases() == 0 {
        assert!(
            Instant::now() < deadline,
            "the accelerometer was not released"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(d);
}

#[test]
fn no_iio_sensor_proxy_means_no_accelerometer() {
    let Some(bus) = Bus::start("absent") else {
        println!("skipped: dbus-daemon not installed");
        return;
    };
    let d = RotationDesk::new(&[("desktop:auto_rotate", ConfigData::Int(1))]);
    let _panel = panel(&d.desk);
    G_ROTATION_MANAGER.set(RotationManager::create_with_bus(SensorBus::Address(
        bus.address.clone(),
    )));
    // the claim fails: the thread reports no accelerometer, which is the
    // first state already; give it time and check nothing turned
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        d.desk.event_loop.dispatch(50).expect("dispatch");
    }
    assert!(!d.manager().state().available);
    assert_eq!(d.manager().applied_transform(), None);
}
