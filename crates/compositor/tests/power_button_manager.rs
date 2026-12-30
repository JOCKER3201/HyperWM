// HyperWM tests (docs/DESKTOP.md section 4.15): the power button's decisions:
// which machines are portable (SMBIOS chassis, device tree chassis, a system
// battery; a peripheral's battery does not count), when HyperWM handles the
// key for each setting, and what a press does (wake a dark display, suspend,
// or ignore the press that woke the device). The sysfs trees are written
// under CARGO_TARGET_TMPDIR.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hyperwm_compositor::managers::power_button_manager::{
    KEY_POWER, MachineFacts, PowerAction, PowerButtonSetting, WAKE_GRACE, handles, on_press,
};

/// An empty machine root named `tag`.
fn root(tag: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("power-button")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_power_key_is_evdev_116() {
    assert_eq!(KEY_POWER, 116);
}

#[test]
fn a_desktop_without_a_battery_is_not_portable() {
    let r = root("desktop");
    write(&r, "sys/class/dmi/id/chassis_type", "3\n");
    let facts = MachineFacts::read(&r);
    assert_eq!(facts.dmi_chassis, Some(3));
    assert!(!facts.system_battery);
    assert!(!facts.portable());
    assert!(!handles(PowerButtonSetting::Auto, &facts));
    assert!(handles(PowerButtonSetting::Suspend, &facts));
    assert!(!handles(PowerButtonSetting::Logind, &facts));
}

#[test]
fn laptops_tablets_and_convertibles_are_portable_by_their_smbios_chassis() {
    for chassis in [8, 9, 10, 11, 14, 30, 31, 32] {
        let r = root(&format!("dmi-{chassis}"));
        write(&r, "sys/class/dmi/id/chassis_type", &format!("{chassis}\n"));
        let facts = MachineFacts::read(&r);
        assert!(facts.portable(), "chassis type {chassis}");
        assert!(
            handles(PowerButtonSetting::Auto, &facts),
            "chassis type {chassis}"
        );
        assert!(
            !handles(PowerButtonSetting::Logind, &facts),
            "chassis type {chassis}"
        );
    }
}

#[test]
fn an_arm_tablet_is_portable_by_its_device_tree_chassis() {
    for (chassis, portable) in [
        ("tablet", true),
        ("handset", true),
        ("laptop", true),
        ("convertible", true),
        ("desktop", false),
        ("embedded", false),
    ] {
        let r = root(&format!("dt-{chassis}"));
        // the property is a NUL-terminated string
        write(
            &r,
            "sys/firmware/devicetree/base/chassis-type",
            &format!("{chassis}\0"),
        );
        let facts = MachineFacts::read(&r);
        assert_eq!(facts.dt_chassis.as_deref(), Some(chassis));
        assert_eq!(facts.portable(), portable, "chassis-type {chassis}");
    }
}

#[test]
fn a_system_battery_makes_a_machine_portable_and_a_headset_battery_does_not() {
    let r = root("battery");
    write(&r, "sys/class/dmi/id/chassis_type", "3\n");
    write(
        &r,
        "sys/class/power_supply/hidpp_battery_0/type",
        "Battery\n",
    );
    write(
        &r,
        "sys/class/power_supply/hidpp_battery_0/scope",
        "Device\n",
    );
    write(&r, "sys/class/power_supply/AC/type", "Mains\n");
    let facts = MachineFacts::read(&r);
    assert!(!facts.system_battery);
    assert!(!facts.portable());

    write(&r, "sys/class/power_supply/BAT0/type", "Battery\n");
    let facts = MachineFacts::read(&r);
    assert!(facts.system_battery);
    assert!(facts.portable());
    assert!(handles(PowerButtonSetting::Auto, &facts));
}

#[test]
fn the_setting_reads_the_option_values() {
    assert_eq!(PowerButtonSetting::from_option(0), PowerButtonSetting::Auto);
    assert_eq!(
        PowerButtonSetting::from_option(1),
        PowerButtonSetting::Suspend
    );
    assert_eq!(
        PowerButtonSetting::from_option(2),
        PowerButtonSetting::Logind
    );
    assert_eq!(PowerButtonSetting::from_option(7), PowerButtonSetting::Auto);
    assert_eq!(PowerButtonSetting::default(), PowerButtonSetting::Auto);
}

#[test]
fn a_press_suspends_and_wakes() {
    let t0 = Instant::now();
    // the first press with the displays on suspends
    assert_eq!(on_press(t0, None, false), PowerAction::Suspend);
    // the press that woke the device arrives right after the resume: ignored
    assert_eq!(
        on_press(t0 + Duration::from_millis(400), Some(t0), false),
        PowerAction::Ignore
    );
    // a press on a dark display lights it, also right after a resume
    assert_eq!(
        on_press(t0 + Duration::from_millis(400), Some(t0), true),
        PowerAction::WakeDisplays
    );
    assert_eq!(on_press(t0, None, true), PowerAction::WakeDisplays);
    // after the grace time a press suspends again
    assert_eq!(
        on_press(t0 + WAKE_GRACE + Duration::from_millis(1), Some(t0), false),
        PowerAction::Suspend
    );
}
