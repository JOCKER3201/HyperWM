// HyperWM (docs/DESKTOP.md section 4.15): the power button. On a laptop,
// tablet, convertible or phone, and on every machine with
// `desktop:power_button` "suspend", HyperWM takes the power button over from
// logind, as phones and GNOME on laptops do: it holds logind's
// `handle-power-key` inhibitor, so logind does not power the machine off, and
// a press of the key suspends the device, or wakes the displays when DPMS has
// turned one off. The press that wakes the device from suspend arrives right
// after the resume and is ignored. With "logind", or with "auto" on a desktop
// machine, logind's own `HandlePowerKey` applies as before. Only physical
// keyboards reach this (the input manager leaves virtual keyboards out), so a
// client cannot suspend the machine.
//
// Owner: the hyperwm session; docs/DESKTOP.md.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::config::shared::actions::config_actions;
use crate::devices::i_keyboard::KeyboardKeyEvent;
use crate::event::event_bus::bus;
use crate::log;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The evdev code of the power key (`KEY_POWER`).
pub const KEY_POWER: u32 = 116;

/// How long after a suspend request a press is taken for the press that woke
/// the device. The monotonic clock stands still while the machine sleeps, so
/// after a resume only the time before the suspend and since the resume count.
pub const WAKE_GRACE: Duration = Duration::from_secs(3);

/// SMBIOS chassis types of portable machines: portable (8), laptop (9),
/// notebook (10), hand held (11), sub notebook (14), tablet (30), convertible
/// (31), detachable (32).
pub const PORTABLE_DMI_CHASSIS: [u32; 8] = [8, 9, 10, 11, 14, 30, 31, 32];

/// Device tree `chassis-type` values of portable machines.
pub const PORTABLE_DT_CHASSIS: [&str; 5] = ["laptop", "tablet", "handset", "convertible", "watch"];

/// The `desktop:power_button` setting.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PowerButtonSetting {
    /// HyperWM handles the key on a portable machine; logind elsewhere.
    #[default]
    Auto = 0,
    /// HyperWM handles the key on every machine.
    Suspend = 1,
    /// logind's `HandlePowerKey` applies.
    Logind = 2,
}

impl PowerButtonSetting {
    /// The setting of the option's value (0 auto, 1 suspend, 2 logind);
    /// anything else is auto.
    pub fn from_option(value: i64) -> PowerButtonSetting {
        match value {
            1 => PowerButtonSetting::Suspend,
            2 => PowerButtonSetting::Logind,
            _ => PowerButtonSetting::Auto,
        }
    }
}

/// What the machine says about its form factor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineFacts {
    /// `/sys/class/dmi/id/chassis_type` (SMBIOS, x86 and some ARM machines).
    pub dmi_chassis: Option<u32>,
    /// The device tree's `chassis-type` (ARM machines).
    pub dt_chassis: Option<String>,
    /// Whether a battery that powers the machine is present (a power supply
    /// of type `Battery` whose scope is not `Device`: a mouse's or a
    /// headset's battery does not count).
    pub system_battery: bool,
}

impl MachineFacts {
    /// Reads the facts below `root` (`/` on a real machine).
    pub fn read(root: &Path) -> MachineFacts {
        let text = |relative: &str| -> Option<String> {
            std::fs::read(root.join(relative)).ok().map(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .trim_end_matches(['\0', '\n', ' '])
                    .to_owned()
            })
        };
        let dmi_chassis = text("sys/class/dmi/id/chassis_type").and_then(|t| t.parse().ok());
        let dt_chassis = text("sys/firmware/devicetree/base/chassis-type")
            .or_else(|| text("proc/device-tree/chassis-type"))
            .filter(|t| !t.is_empty());
        let mut system_battery = false;
        if let Ok(entries) = std::fs::read_dir(root.join("sys/class/power_supply")) {
            for entry in entries.flatten() {
                let read = |name: &str| {
                    std::fs::read_to_string(entry.path().join(name))
                        .map(|t| t.trim().to_owned())
                        .unwrap_or_default()
                };
                if read("type") == "Battery" && read("scope") != "Device" {
                    system_battery = true;
                }
            }
        }
        MachineFacts {
            dmi_chassis,
            dt_chassis,
            system_battery,
        }
    }

    /// Whether the machine is a laptop, tablet, convertible or phone: its
    /// SMBIOS chassis or device tree says so, or a battery powers it.
    pub fn portable(&self) -> bool {
        self.dmi_chassis
            .is_some_and(|c| PORTABLE_DMI_CHASSIS.contains(&c))
            || self
                .dt_chassis
                .as_deref()
                .is_some_and(|c| PORTABLE_DT_CHASSIS.contains(&c))
            || self.system_battery
    }
}

/// Whether HyperWM handles the power button with this setting on this machine.
pub fn handles(setting: PowerButtonSetting, facts: &MachineFacts) -> bool {
    match setting {
        PowerButtonSetting::Auto => facts.portable(),
        PowerButtonSetting::Suspend => true,
        PowerButtonSetting::Logind => false,
    }
}

/// What a press of the power key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    /// A display is off: turn every display on.
    WakeDisplays,
    /// Suspend the device.
    Suspend,
    /// The press that woke the device from suspend: nothing.
    Ignore,
}

/// The action of a press at `now`, after the last suspend request at
/// `last_suspend`, with a display off or not. A press on a dark display
/// lights it, also right after a resume.
pub fn on_press(now: Instant, last_suspend: Option<Instant>, any_display_off: bool) -> PowerAction {
    if any_display_off {
        return PowerAction::WakeDisplays;
    }
    if last_suspend.is_some_and(|t| now.saturating_duration_since(t) < WAKE_GRACE) {
        return PowerAction::Ignore;
    }
    PowerAction::Suspend
}

/// The manager's listeners.
#[derive(Default)]
struct PowerButtonListeners {
    config_reloaded: ListenerHandle,
}

/// The power button manager.
pub struct PowerButtonManager {
    facts: MachineFacts,
    setting: Mut<PowerButtonSetting>,
    /// Whether HyperWM handles the key now.
    active: Mut<bool>,
    /// logind's `handle-power-key` inhibitor while it is held (taken in a
    /// thread, so a slow bus never holds up the compositor).
    inhibitor: Arc<Mutex<Option<zbus::zvariant::OwnedFd>>>,
    /// Bumped on every change, so a late answer to an old request is dropped.
    inhibitor_epoch: Arc<AtomicU64>,
    last_suspend: Mut<Option<Instant>>,
    listeners: Mut<PowerButtonListeners>,
}

impl Object for PowerButtonManager {}
hyperwm_utils::impl_castable!(PowerButtonManager);

impl PowerButtonManager {
    /// The manager for `facts`, handling nothing yet; `create` reads the
    /// machine and the setting and follows configuration reloads.
    pub fn new(facts: MachineFacts) -> PowerButtonManager {
        PowerButtonManager {
            facts,
            setting: Mut::new(PowerButtonSetting::Auto),
            active: Mut::new(false),
            inhibitor: Arc::new(Mutex::new(None)),
            inhibitor_epoch: Arc::new(AtomicU64::new(0)),
            last_suspend: Mut::new(None),
            listeners: Mut::new(PowerButtonListeners::default()),
        }
    }

    /// The manager of this machine with the setting of
    /// `desktop:power_button`, following configuration reloads.
    pub fn create() -> Up<PowerButtonManager> {
        let mgr = make_unique_cyclic(|this: &Wp<PowerButtonManager>| {
            let s = PowerButtonManager::new(MachineFacts::read(Path::new("/")));
            let t = this.clone();
            s.listeners.borrow_mut().config_reloaded =
                bus().events.config.reloaded.listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.reload_config();
                    }
                });
            s
        });
        mgr.reload_config();
        mgr
    }

    /// `desktop:power_button` (auto when the option is not there).
    fn configured_setting() -> PowerButtonSetting {
        let value = ConfigValue::<i64>::new("desktop:power_button");
        if !value.good() {
            return PowerButtonSetting::Auto;
        }
        PowerButtonSetting::from_option(value.get())
    }

    /// The machine's facts.
    pub fn facts(&self) -> &MachineFacts {
        &self.facts
    }

    /// Whether HyperWM handles the power button now.
    pub fn active(&self) -> bool {
        self.active.get()
    }

    /// The `desktop:power_button` option may have changed.
    pub fn reload_config(&self) {
        self.set_setting(Self::configured_setting());
    }

    /// Takes the setting: holds logind's inhibitor while HyperWM handles the
    /// key and lets it go otherwise.
    pub fn set_setting(&self, setting: PowerButtonSetting) {
        self.setting.set(setting);
        let want = handles(setting, &self.facts);
        if want == self.active.get() {
            return;
        }
        self.active.set(want);
        if want {
            log!(
                Info,
                "power button: suspends the device ({}), logind's handling is inhibited",
                if setting == PowerButtonSetting::Suspend {
                    "desktop:power_button suspend"
                } else {
                    "a portable machine"
                }
            );
            self.take_inhibitor();
        } else {
            log!(Info, "power button: left to logind");
            self.release_inhibitor();
        }
    }

    fn take_inhibitor(&self) {
        let epoch = self.inhibitor_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let slot = self.inhibitor.clone();
        let current = self.inhibitor_epoch.clone();
        let spawned = std::thread::Builder::new()
            .name("power-button-inhibitor".to_owned())
            .spawn(move || match inhibit_power_key() {
                Ok(fd) => {
                    if current.load(Ordering::SeqCst) == epoch {
                        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(fd);
                    }
                }
                Err(e) => log!(
                    Warn,
                    "power button: logind's handle-power-key inhibitor was refused ({e}); logind may act on the key too"
                ),
            });
        if let Err(e) = spawned {
            log!(Warn, "power button: cannot start the inhibitor thread: {e}");
        }
    }

    fn release_inhibitor(&self) {
        self.inhibitor_epoch.fetch_add(1, Ordering::SeqCst);
        // Closing the descriptor ends the inhibitor.
        drop(
            self.inhibitor
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
        );
    }

    /// A key of a physical keyboard: whether the power button took it.
    pub fn on_key(&self, event: &KeyboardKeyEvent) -> bool {
        if !self.active.get() || event.keycode != KEY_POWER {
            return false;
        }
        if event.state != wayland::WlKeyboardKeyState::PRESSED {
            // The release of a press this manager took.
            return true;
        }
        let now = Instant::now();
        let any_display_off = monitor_state()
            .all_monitors()
            .iter()
            .any(|m| m.enabled.get() && !m.dpms_status.get());
        match on_press(now, self.last_suspend.get(), any_display_off) {
            PowerAction::WakeDisplays => {
                log!(Info, "power button: waking the displays");
                let _ = config_actions::dpms(config_actions::TogglableAction::Enable, None);
            }
            PowerAction::Suspend => {
                log!(Info, "power button: suspending");
                self.last_suspend.set(Some(now));
                request_suspend();
            }
            PowerAction::Ignore => {
                log!(
                    Info,
                    "power button: the press that woke the device, ignored"
                );
            }
        }
        true
    }
}

impl Drop for PowerButtonManager {
    fn drop(&mut self) {
        self.release_inhibitor();
    }
}

/// logind's manager on the system bus.
const LOGIND_NAME: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

/// Takes logind's `handle-power-key` inhibitor (block mode); held while the
/// descriptor is open.
fn inhibit_power_key() -> zbus::Result<zbus::zvariant::OwnedFd> {
    let conn = zbus::blocking::Connection::system()?;
    let reply = conn.call_method(
        Some(LOGIND_NAME),
        LOGIND_PATH,
        Some(LOGIND_MANAGER),
        "Inhibit",
        &(
            "handle-power-key",
            "HyperWM",
            "The power button suspends the device and wakes the displays",
            "block",
        ),
    )?;
    reply.body().deserialize::<zbus::zvariant::OwnedFd>()
}

/// Asks logind to suspend (not interactively), in a thread.
fn request_suspend() {
    let spawned = std::thread::Builder::new()
        .name("power-button-suspend".to_owned())
        .spawn(|| {
            let result = zbus::blocking::Connection::system().and_then(|conn| {
                conn.call_method(
                    Some(LOGIND_NAME),
                    LOGIND_PATH,
                    Some(LOGIND_MANAGER),
                    "Suspend",
                    &(false,),
                )
                .map(|_| ())
            });
            if let Err(e) = result {
                log!(Warn, "power button: logind did not suspend: {e}");
            }
        });
    if let Err(e) = spawned {
        log!(Warn, "power button: cannot start the suspend thread: {e}");
    }
}

impl Default for PowerButtonManager {
    fn default() -> Self {
        PowerButtonManager::new(MachineFacts::default())
    }
}

global!(
    /// The power button manager (created with the managers at startup).
    pub static G_POWER_BUTTON_MANAGER: PowerButtonManager
);
