// The options of the touch gestures (long press, bottom swipe) and HyperWM's
// own options for what it takes over from HyperDE's session script as mutter
// does in GNOME (tablet mode, automatic rotation, workspaces per monitor) and
// for the power button of portable machines;
// docs/DESKTOP.md section 5 describes them, with their names, types, defaults,
// ranges and descriptions. They are kept apart from `config_values()`;
// `all_config_values()` is both, in that order.

//! The touch gesture options and HyperWM's own options.

use std::cell::RefCell;

use hyperwm_utils::memory::Sp;

use super::config_values::{
    BoolValue, BoolValueOptions, IValue, IntValue, IntValueOptions, SValueOptions, StringValue,
    StringValueOptions, config_values, make_config_value, option_map, upcast_value,
};

/// Where an option of this table comes from: the source named in the
/// `Origin` line of its schema description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtraOrigin {
    /// The document that describes the option, or what HyperWM takes the
    /// option over from.
    pub source: &'static str,
}

const TOUCH: &str = "docs/DESKTOP.md section 5";
const DESKTOP: &str = "what HyperDE's session script did, taken over as mutter does in GNOME";
const POWER: &str = "docs/DESKTOP.md section 4.15";
const OVERVIEW: &str =
    "hyper-shell's window overview (recents), drawn by HyperWM itself: docs/OVERVIEW.md";

/// The origin of every option of this table, by name.
pub const EXTRA_ORIGINS: &[(&str, ExtraOrigin)] = &[
    (
        "input:touchdevice:long_press_right_click",
        ExtraOrigin { source: TOUCH },
    ),
    (
        "input:touchdevice:long_press_time",
        ExtraOrigin { source: TOUCH },
    ),
    (
        "input:touchdevice:long_press_native_selection",
        ExtraOrigin { source: TOUCH },
    ),
    ("gestures:bottom_swipe_touch", ExtraOrigin { source: TOUCH }),
    (
        "gestures:bottom_swipe_touch_zone",
        ExtraOrigin { source: TOUCH },
    ),
    (
        "gestures:bottom_swipe_touch_fast_zone",
        ExtraOrigin { source: TOUCH },
    ),
    (
        "gestures:bottom_swipe_touch_fast_time",
        ExtraOrigin { source: TOUCH },
    ),
    ("desktop:tablet_mode", ExtraOrigin { source: DESKTOP }),
    ("desktop:auto_rotate", ExtraOrigin { source: DESKTOP }),
    ("desktop:rotate_output", ExtraOrigin { source: DESKTOP }),
    ("desktop:rotation_lock", ExtraOrigin { source: DESKTOP }),
    (
        "desktop:workspaces_per_monitor",
        ExtraOrigin { source: DESKTOP },
    ),
    ("desktop:overview", ExtraOrigin { source: OVERVIEW }),
    ("desktop:power_button", ExtraOrigin { source: POWER }),
];

/// The origin of `name` when it is an option of this table.
pub fn extra_origin(name: &str) -> Option<ExtraOrigin> {
    EXTRA_ORIGINS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, o)| *o)
}

fn ms<T: SValueOptions + IValue>(
    name: &'static str,
    description: &'static str,
    def: T::Def,
    options: T::Type,
) -> Sp<dyn IValue> {
    upcast_value(make_config_value::<T>(name, description, def, options))
}

/// The touch gesture options and HyperWM's own, in this order.
pub fn get_hyperwm_config_values() -> Vec<Sp<dyn IValue>> {
    vec![
        // input:touchdevice: (after input:touchdevice:enabled)
        ms::<BoolValue>(
            "input:touchdevice:long_press_right_click",
            "A single finger held still on a touch device right-clicks where it rests.",
            false,
            BoolValueOptions::default(),
        ),
        ms::<IntValue>(
            "input:touchdevice:long_press_time",
            "How long, in ms, the finger has to rest for long_press_right_click.",
            500,
            IntValueOptions {
                min: Some(100),
                max: Some(5000),
                ..Default::default()
            },
        ),
        ms::<BoolValue>(
            "input:touchdevice:long_press_native_selection",
            "long_press_right_click leaves a resting finger to programs built on Chromium or Gecko, which select the word under it or open their own menu.",
            true,
            BoolValueOptions::default(),
        ),
        // gestures: (after gestures:workspace_swipe_touch_invert)
        ms::<BoolValue>(
            "gestures:bottom_swipe_touch",
            "take a swipe from the bottom edge of a touchscreen from the client and report it as the bottomswipe IPC event",
            false,
            BoolValueOptions::default(),
        ),
        ms::<IntValue>(
            "gestures:bottom_swipe_touch_zone",
            "in px, how close to the bottom edge of a touchscreen a bottom swipe has to start",
            32,
            IntValueOptions {
                min: Some(1),
                max: Some(500),
                ..Default::default()
            },
        ),
        ms::<IntValue>(
            "gestures:bottom_swipe_touch_fast_zone",
            "in px, how far from the bottom edge of a touchscreen a finger already moving up quickly may go down and still start a bottom swipe, for a touchscreen that sees a finger swiped in off its bezel late; 0 for none",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(1000),
                ..Default::default()
            },
        ),
        ms::<IntValue>(
            "gestures:bottom_swipe_touch_fast_time",
            "in ms, how soon after going down a finger beyond bottom_swipe_touch_zone has to have moved up past the touch slop",
            30,
            IntValueOptions {
                min: Some(1),
                max: Some(500),
                ..Default::default()
            },
        ),
        // desktop: (HyperWM)
        ms::<IntValue>(
            "desktop:tablet_mode",
            "tablet mode: auto follows a convertible's tablet mode switch, on and off hold it",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("auto", 0), ("on", 1), ("off", 2)])),
                ..Default::default()
            },
        ),
        ms::<IntValue>(
            "desktop:auto_rotate",
            "automatic rotation of the built-in panel with the accelerometer (iio-sensor-proxy): off, only in tablet mode, or always",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("off", 0), ("tablet", 1), ("always", 2)])),
                ..Default::default()
            },
        ),
        ms::<StringValue>(
            "desktop:rotate_output",
            "the output automatic rotation turns; empty for the first built-in panel (eDP, LVDS or DSI)",
            "",
            StringValueOptions::default(),
        ),
        ms::<BoolValue>(
            "desktop:rotation_lock",
            "keep the panel's rotation as it is (the rotation lock of automatic rotation)",
            false,
            BoolValueOptions::default(),
        ),
        ms::<IntValue>(
            "desktop:workspaces_per_monitor",
            "workspaces per monitor: the monitor at index k of the order (connected monitors from the left, then from the top; an unplugged one keeps its place) holds workspaces k*N+1 to (k+1)*N; 0 for off",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(100),
                ..Default::default()
            },
        ),
        ms::<BoolValue>(
            "desktop:overview",
            "the window overview (desks as rows over the wallpaper, a desk's live windows as a row of covers, docs/OVERVIEW.md); off: the overview dispatcher does nothing and bottom-edge swipes are posted as the bottomswipe IPC events",
            true,
            BoolValueOptions::default(),
        ),
        ms::<IntValue>(
            "desktop:power_button",
            "the power button: auto suspends a laptop, tablet, convertible or phone with it and wakes the displays when one is off, and leaves a desktop machine to logind; suspend does that on every machine; logind leaves the key to logind's HandlePowerKey",
            0,
            IntValueOptions {
                min: Some(0),
                max: Some(2),
                map: Some(option_map(&[("auto", 0), ("suspend", 1), ("logind", 2)])),
                ..Default::default()
            },
        ),
    ]
}

thread_local! {
    static HYPERWM_CONFIG_VALUES: RefCell<Option<Vec<Sp<dyn IValue>>>> = const { RefCell::new(None) };
}

/// The touch gesture options and HyperWM's own (this thread's table,
/// built on first use).
pub fn hyperwm_config_values() -> Vec<Sp<dyn IValue>> {
    if let Some(values) = HYPERWM_CONFIG_VALUES.with(|v| v.borrow().clone()) {
        return values;
    }
    let values = get_hyperwm_config_values();
    HYPERWM_CONFIG_VALUES.with(|v| *v.borrow_mut() = Some(values.clone()));
    values
}

/// Every option the compositor knows: the general table, then this one.
pub fn all_config_values() -> Vec<Sp<dyn IValue>> {
    let mut values = config_values();
    values.extend(hyperwm_config_values());
    values
}
