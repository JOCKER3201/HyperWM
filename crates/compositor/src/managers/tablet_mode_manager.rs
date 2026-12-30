// HyperWM (fleet Desktop, docs/DESKTOP.md section 4.10): tablet mode, which
// HyperWM takes over from HyperDE's session script as mutter does in GNOME.
// Translated from HyperDE's `hyperde` script (`TABLET_MODES`, `tablet_state`,
// `control_tablet`, `run_tablet`; this project's code, see docs/DESKTOP.md
// section 6): tablet mode is on when the setting says "on", or when it says
// "auto" and a tablet mode switch is on. HyperDE learnt about the switch from
// binds on the switch's events; HyperWM's input manager calls `on_switch` for
// the switches libinput reports as tablet mode switches, and `set_has_switch`
// with whether one is present after a switch appears or goes away. As
// HyperDE's `control_tablet` did, every change looks at the automatic
// rotation again.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::config::config_value::ConfigValue;
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::rotation_manager::G_ROTATION_MANAGER;

/// The `desktop:tablet_mode` setting (HyperDE's `TABLET_MODES`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TabletModeSetting {
    /// Follows a convertible's tablet mode switch.
    #[default]
    Auto = 0,
    /// Held on.
    On = 1,
    /// Held off.
    Off = 2,
}

impl TabletModeSetting {
    /// The setting of the option's value (0 auto, 1 on, 2 off); anything
    /// else is auto.
    pub fn from_option(value: i64) -> TabletModeSetting {
        match value {
            1 => TabletModeSetting::On,
            2 => TabletModeSetting::Off,
            _ => TabletModeSetting::Auto,
        }
    }

    /// The setting's name, as HyperDE's `tablet_state()` reports `mode`.
    pub fn name(self) -> &'static str {
        match self {
            TabletModeSetting::Auto => "auto",
            TabletModeSetting::On => "on",
            TabletModeSetting::Off => "off",
        }
    }
}

/// The tablet mode state (HyperDE's `tablet_state()`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabletModeState {
    /// The setting.
    pub mode: TabletModeSetting,
    /// Whether a tablet mode switch reports tablet mode.
    pub switch_on: bool,
    /// Whether a tablet mode switch exists.
    pub has_switch: bool,
    /// Whether tablet mode is active.
    pub active: bool,
}

impl TabletModeState {
    /// HyperDE's `active = mode == "on" or (mode == "auto" and switch)`.
    pub fn compute_active(mode: TabletModeSetting, switch_on: bool) -> bool {
        mode == TabletModeSetting::On || (mode == TabletModeSetting::Auto && switch_on)
    }
}

/// The tablet mode's events.
#[derive(Default)]
pub struct TabletModeEvents {
    /// The state changed (the embedding forwards `TabletModeChanged`; the
    /// rotation follows).
    pub changed: SignalT<TabletModeState>,
}

/// The manager's listeners.
#[derive(Default)]
struct TabletModeListeners {
    config_reloaded: ListenerHandle,
}

/// The tablet mode manager.
pub struct TabletModeManager {
    /// Its events.
    pub events: TabletModeEvents,
    /// The current state.
    state: Mut<TabletModeState>,
    listeners: Mut<TabletModeListeners>,
}

impl Object for TabletModeManager {}
hyperwm_utils::impl_castable!(TabletModeManager);

impl TabletModeManager {
    /// The manager in its first state (auto, no switch), without listeners;
    /// `create` reads the setting and follows configuration reloads.
    pub fn new() -> TabletModeManager {
        TabletModeManager {
            events: TabletModeEvents::default(),
            state: Mut::new(TabletModeState::default()),
            listeners: Mut::new(TabletModeListeners::default()),
        }
    }

    /// The manager with the setting of `desktop:tablet_mode`, following
    /// configuration reloads.
    pub fn create() -> Up<TabletModeManager> {
        let mgr = make_unique_cyclic(|this: &Wp<TabletModeManager>| {
            let s = TabletModeManager::new();
            let t = this.clone();
            s.listeners.borrow_mut().config_reloaded =
                bus().events.config.reloaded.listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.reload_config();
                    }
                });
            s
        });
        let setting = Self::configured_setting();
        mgr.state.borrow_mut().mode = setting;
        let active = TabletModeState::compute_active(setting, false);
        mgr.state.borrow_mut().active = active;
        mgr
    }

    /// `desktop:tablet_mode` (auto when the option is not there).
    fn configured_setting() -> TabletModeSetting {
        let value = ConfigValue::<i64>::new("desktop:tablet_mode");
        if !value.good() {
            return TabletModeSetting::Auto;
        }
        TabletModeSetting::from_option(value.get())
    }

    /// The state.
    pub fn state(&self) -> TabletModeState {
        self.state.get()
    }

    /// Whether tablet mode is active.
    pub fn active(&self) -> bool {
        self.state.borrow().active
    }

    /// A tablet mode switch toggled (from the new-switch
    /// listener for switches libinput reports as tablet mode switches;
    /// HyperDE's `switch-on` and `switch-off` requests).
    pub fn on_switch(&self, enabled: bool) {
        let mut next = self.state.get();
        next.switch_on = enabled;
        self.apply(next);
    }

    /// Whether a tablet mode switch is present (the input manager tells it
    /// after a switch appears or goes away). When none is left, no switch
    /// reports tablet mode any more.
    pub fn set_has_switch(&self, has_switch: bool) {
        let mut next = self.state.get();
        next.has_switch = has_switch;
        if !has_switch {
            next.switch_on = false;
        }
        self.apply(next);
    }

    /// Sets the setting (HyperDE's `auto`, `on` and `off` requests).
    pub fn set_mode(&self, mode: TabletModeSetting) {
        let mut next = self.state.get();
        next.mode = mode;
        self.apply(next);
    }

    /// The `desktop:tablet_mode` option changed.
    pub fn reload_config(&self) {
        self.set_mode(Self::configured_setting());
    }

    /// Takes the next state: publishes it when it changed and looks at the
    /// rotation again (HyperDE's `publish_tablet_mode` and
    /// `update_rotation`).
    fn apply(&self, mut next: TabletModeState) {
        next.active = TabletModeState::compute_active(next.mode, next.switch_on);

        let previous = self.state.replace(next);
        if previous != next {
            if previous.active != next.active {
                log!(
                    Info,
                    "tablet mode {}",
                    if next.active { "on" } else { "off" }
                );
            }
            self.events.changed.emit(next);
        }

        if let Some(rotation) = G_ROTATION_MANAGER.try_pin() {
            rotation.update();
        }
    }
}

impl Default for TabletModeManager {
    fn default() -> Self {
        TabletModeManager::new()
    }
}

global!(
    /// The tablet mode manager (created with the managers at startup).
    pub static G_TABLET_MODE_MANAGER: TabletModeManager
);
