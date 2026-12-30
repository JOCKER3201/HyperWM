// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The key table of `hyperde.lua` (the catalogue's content).

use hypertk_luaconf::catalogue::{Apply, KeyDesc, Storage, ValueType};
use hypertk_luaconf::value::{KeyPath, Value};

use crate::{MOVED_KEYS, PHONE_MAX_DIAGONAL, TABLET_MODES};

pub(crate) const MAX_SECONDS: f64 = 86_400.0;

fn key(
    path: &str,
    ty: ValueType,
    default: Value,
    apply: Apply,
    summary: &str,
    description: &str,
) -> KeyDesc {
    KeyDesc {
        path: KeyPath(path.split('.').map(str::to_owned).collect()),
        ty,
        default,
        summary: summary.to_owned(),
        description: description.to_owned(),
        apply,
        storage: Storage::Setting,
        legacy_id: None,
        secret: false,
        bridge: None,
    }
}

fn strings(parts: &[&str]) -> Value {
    Value::List(parts.iter().map(|s| Value::Str((*s).to_owned())).collect())
}

fn string_list() -> ValueType {
    ValueType::Array(Box::new(ValueType::Str))
}

fn seconds() -> ValueType {
    ValueType::Double {
        min: 0.0,
        max: MAX_SECONDS,
    }
}

fn tablet_modes() -> ValueType {
    ValueType::Enum(TABLET_MODES.iter().map(|m| (*m).to_owned()).collect())
}

/// The session's own keys (the TOML file's top level).
fn session_keys() -> Vec<KeyDesc> {
    let next = Apply::NextLogin;
    vec![
        key(
            "compositor",
            // A bare string is a one-element list; `Any` lets both through and
            // `command_words` normalises.
            ValueType::Any,
            strings(&["start-hyperwm", "--path", "hyper-shell"]),
            next,
            "Compositor command (HyperDE mode)",
            "The compositor of the HyperDE mode: hyper-shell behind HyperWM's crash watchdog. A list of the program and its arguments (a single string is a program without arguments).",
        ),
        key(
            "standalone_compositor",
            ValueType::Any,
            strings(&["start-hyperwm", "--path", "hyperwm"]),
            next,
            "Compositor command (standalone mode)",
            "The compositor of the standalone mode: HyperWM behind its watchdog. A list of the program and its arguments (a single string is a program without arguments).",
        ),
        key(
            "session_bus",
            string_list(),
            strings(&["dbus-daemon", "--session"]),
            next,
            "Session bus command",
            "The message bus started when the login session has none; HyperDE adds --nofork and --print-address.",
        ),
        key(
            "activation_env_command",
            string_list(),
            strings(&["dinitctl", "setenv"]),
            next,
            "Activation environment command",
            "The command that hands the session's variables to the service manager that starts the bus's activated services; HyperDE appends one NAME=VALUE argument per variable. An empty list turns it off.",
        ),
        key(
            "stop_timeout",
            seconds(),
            Value::Float(5.0),
            next,
            "Service stop timeout",
            "Seconds a service gets to end after SIGTERM.",
        ),
        key(
            "env_timeout",
            seconds(),
            Value::Float(10.0),
            next,
            "Environment report timeout",
            "Seconds the services wait for the compositor's environment report.",
        ),
        key(
            "end_grace",
            seconds(),
            Value::Float(5.0),
            next,
            "End-of-session grace",
            "Seconds apps get at the end of the session, once for their close requests and once after SIGTERM.",
        ),
        key(
            "dialog_timeout",
            ValueType::Int {
                min: 0,
                max: i64::from(u32::MAX),
            },
            Value::Int(60),
            next,
            "End-session dialog countdown",
            "Seconds of the shell's end-session dialog countdown; 0 means no countdown.",
        ),
        key(
            "autostart",
            ValueType::Bool,
            Value::Bool(false),
            next,
            "XDG autostart",
            "Whether the XDG autostart entries start. Unset, the mode decides (HyperDE mode on, standalone off).",
        ),
        key(
            "portals",
            ValueType::Bool,
            Value::Bool(false),
            next,
            "Start the portals",
            "Whether HyperDE starts the portals. Unset, the mode decides (HyperDE mode on, standalone off).",
        ),
        key(
            "accessibility",
            ValueType::Bool,
            Value::Bool(false),
            next,
            "Accessibility bus",
            "Whether HyperDE starts the accessibility bus and turns it on. Unset, the mode decides (HyperDE mode on, standalone off).",
        ),
    ]
}

/// The developer options (`dev`): none applies unless `dev.enabled` is true.
fn dev_keys() -> Vec<KeyDesc> {
    let live = Apply::Live;
    vec![
        key(
            "dev.enabled",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Developer options",
            "No other developer option applies unless this is true.",
        ),
        key(
            "dev.tablet_mode",
            tablet_modes(),
            Value::Str("auto".into()),
            live,
            "Tablet mode",
            "Tablet mode while developer options are enabled: auto, on or off.",
        ),
        key(
            "dev.phone",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Play a phone",
            "Lay one output out as a phone's screen of dev.phone_diagonal inches.",
        ),
        key(
            "dev.phone_diagonal",
            ValueType::Double {
                min: 0.1,
                max: PHONE_MAX_DIAGONAL,
            },
            Value::Float(6.5),
            live,
            "Phone diagonal",
            "The diagonal in inches of the screen that plays the phone; at most 7.",
        ),
        key(
            "dev.phone_output",
            ValueType::Str,
            Value::Str(String::new()),
            live,
            "Phone output",
            "The output that plays the phone; empty: none.",
        ),
        key(
            "dev.shell_dev",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Shell developer IPC",
            "Turns on the shell's developer IPC.",
        ),
        key(
            "dev.shell_debug",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Shell debug overlay",
            "Turns on the shell's overlay of what it knows about each screen.",
        ),
        key(
            "dev.touch_first",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Touch-first layout",
            "The shell's touch layout whatever the input devices are.",
        ),
        key(
            "dev.verbose",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Verbose log",
            "HyperDE's own log at the debug level.",
        ),
    ]
}

/// The background apps' settings (`apps` and `background`).
fn app_keys() -> Vec<KeyDesc> {
    let live = Apply::Live;
    let background_never_stop = key(
        "background.never_stop",
        string_list(),
        Value::List(Vec::new()),
        live,
        "Apps that are never stopped",
        "App ids (desktop ids without .desktop) the system never stops: they are not frozen, not napped, the memory dialog never names them first and their OOM score is not raised.",
    );
    let freeze = key(
        "background.freeze",
        ValueType::Bool,
        Value::Bool(false),
        live,
        "Freeze background apps",
        "Freeze apps built with HyperTK some seconds after all their windows went to the background.",
    );
    let delay = key(
        "background.freeze_delay",
        ValueType::Int { min: 1, max: 3600 },
        Value::Int(10),
        live,
        "Freezing delay",
        "Seconds between all windows of an app entering the background and the app being frozen.",
    );
    vec![
        key(
            "apps.*",
            // A string, a number, a boolean or a list of strings, handed to the
            // background apps as text (`apps_text`). The names are the
            // background apps' own (`stop-grace-ms`, `nap-cpu-weight`, ...),
            // so they are written `["stop-grace-ms"] = 5000`.
            ValueType::Any,
            Value::Nil,
            live,
            "Background apps setting",
            "One setting of the background apps by its name, for example [\"stop-grace-ms\"] = 5000 or terminal = { \"xdg-terminal-exec\" }. The value is a string, a number, a boolean or a list of strings.",
        ),
        background_never_stop,
        freeze,
        delay,
    ]
}

/// The portal's six values.
pub(crate) fn portal_keys() -> Vec<KeyDesc> {
    let live = Apply::Live;
    vec![
        key(
            "portal.toplevel_dynamic_bind",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Dynamic toplevel binding",
            "Whether the portal binds the toplevel capture protocols dynamically.",
        ),
        key(
            "portal.screencopy.max_fps",
            // The old reader took any integer: above 0 it is the limit
            // (clamped by the portal), 0 or less means no limit.
            ValueType::Int {
                min: i64::MIN,
                max: i64::MAX,
            },
            Value::Int(120),
            live,
            "Screen sharing frame rate limit",
            "The highest frame rate of a screen sharing session; 0 or less means no limit.",
        ),
        key(
            "portal.screencopy.allow_token_by_default",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Remember sharing choices",
            "Whether a screen sharing session gets a restore token unless the application asks for none.",
        ),
        key(
            "portal.screencopy.custom_picker_binary",
            ValueType::Str,
            Value::Str(String::new()),
            live,
            "Custom share picker",
            "A program that replaces the default share picker; empty: the default.",
        ),
        key(
            "portal.screencopy.force_shm",
            ValueType::Bool,
            Value::Bool(false),
            live,
            "Force shared memory capture",
            "Capture through shared memory buffers instead of GPU buffers.",
        ),
        key(
            "portal.screencopy.cursor_mode",
            // Any integer is accepted, as the old reader did: values other
            // than 1 and 2 leave the portal's own choice.
            ValueType::Int {
                min: i64::MIN,
                max: i64::MAX,
            },
            Value::Int(0),
            live,
            "Default cursor mode",
            "The cursor mode of a screen sharing session that does not choose one: 1 hidden, 2 embedded, 0 and others leave the portal's own choice.",
        ),
    ]
}

/// The keys of the older session script: still accepted, named in the log.
fn moved_keys() -> Vec<KeyDesc> {
    MOVED_KEYS
        .iter()
        .map(|(name, place)| {
            let (ty, default) = if *name == "tablet_mode" {
                (tablet_modes(), Value::Str("auto".into()))
            } else {
                (ValueType::Any, Value::Nil)
            };
            key(
                name,
                ty,
                default,
                Apply::Live,
                "Moved setting (no effect)",
                &format!(
                    "Accepted so that an older file still starts the session, and ignored: {place}."
                ),
            )
        })
        .collect()
}

/// Every key of `hyperde.lua`, in catalogue order.
pub(crate) fn all_keys() -> Vec<KeyDesc> {
    let mut all = session_keys();
    all.extend(dev_keys());
    all.extend(app_keys());
    all.extend(portal_keys());
    all.extend(moved_keys());
    all
}
