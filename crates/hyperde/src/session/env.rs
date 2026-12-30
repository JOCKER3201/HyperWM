// The session's environment. Translated
// from HyperDE's session script (`base_env`, `service_env`,
// `component_prefixes`, `prepend_path`, `valid_variable`,
// `original_environment`, `SHELL_ONLY_VARIABLES`, `ACCESSIBILITY_VARIABLES`;
// this project's code); the D-Bus activation environment (the job of
// `dbus-update-activation-environment`, without systemd) is designed anew
// (docs/ARCHITECTURE.md section 5).
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.
//
// The components' settings directories of the script (DMS's,
// mpvbackground's and hyper-shell's `*_CONFIG_DIR`, the DMS plugin
// directory, `HYPERWM_CONFIG`) and the tablet and rotation files are gone:
// HyperWM and the embedded shell read their Lua files in the one settings
// directory (docs/CONFIG.md), and HyperWM does tablet mode and rotation
// itself. The variables that move that directory, the packaged defaults and
// safe mode pass through to every child; which packaged defaults apply
// follows `HYPERDE_MODE`. The component prefixes stay (an install root with a
// prefix per component, `$HYPERDE_ROOT`), with HyperWM's components in front.

//! The session's environment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::Mode;

/// An environment, sorted by name.
pub type Env = BTreeMap<String, String>;

/// The packaged component root: a directory of links, one per component
/// prefix (docs/PACKAGING.md, section 4); `$HYPERDE_ROOT` overrides it.
pub const DEFAULT_ROOT: &str = "/usr/lib/hyperde/root";

/// HyperDE's own prefix and the session's main programs go first in PATH and
/// XDG_DATA_DIRS, the other prefixes after them by name.
pub const COMPONENT_ORDER: [&str; 3] = ["hyperde", "hyperwm", "hyper-shell"];

/// Set by the shell that ran `hyperde report-env`, not by HyperWM.
pub const SHELL_ONLY_VARIABLES: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

/// What a HyperDE session adds to the environment of the compositor and so of
/// every application, so that applications report their focused text field
/// on the accessibility bus, where hyper-shell's on-screen keyboard follows
/// it in X11 applications. The login session's own values win.
pub const ACCESSIBILITY_VARIABLES: [(&str, &str); 3] = [
    ("QT_LINUX_ACCESSIBILITY_ALWAYS_ON", "1"),
    ("GNOME_ACCESSIBILITY", "1"),
    ("ACCESSIBILITY_ENABLED", "1"),
];

/// The desktop name the session exports when the login manager sets none
/// (the session entries' `DesktopNames`): `HyperDE` for the full desktop and
/// `HyperWM` for the standalone mode.
pub fn desktop_name(mode: Mode) -> &'static str {
    match mode {
        Mode::HyperDe => "HyperDE",
        Mode::Standalone => "HyperWM",
    }
}

/// The variables of the settings files (docs/CONFIG.md) that the session
/// passes to the compositor and every other child as the login session set
/// them: the settings and state directories, the packaged defaults and safe
/// mode. Which packaged defaults apply (HyperDE's or HyperWM's own) follows
/// `HYPERDE_MODE`, which the session sets itself.
pub const SETTINGS_VARIABLES: [&str; 4] = [
    "HYPERDE_CONFIG_DIR",
    "HYPERDE_STATE_DIR",
    "HYPERDE_DEFAULTS_DIR",
    "HYPERDE_SAFE_MODE",
];

/// The install root.
pub fn install_root(env: &Env) -> PathBuf {
    PathBuf::from(
        env.get("HYPERDE_ROOT")
            .filter(|v| !v.is_empty())
            .map_or(DEFAULT_ROOT, String::as_str),
    )
}

/// The components' prefixes under `root`: [`COMPONENT_ORDER`] first, then the
/// rest by name; nothing when the root cannot be read.
pub fn component_prefixes(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    let mut ordered: Vec<String> = COMPONENT_ORDER
        .iter()
        .filter(|name| names.iter().any(|n| n == *name))
        .map(|name| (*name).to_owned())
        .collect();
    ordered.extend(
        names
            .into_iter()
            .filter(|n| !COMPONENT_ORDER.contains(&n.as_str())),
    );
    ordered.into_iter().map(|n| root.join(n)).collect()
}

/// A PATH-like list with `entry` first and no second copy of it (empty parts
/// dropped).
pub fn prepend_path(entry: &str, value: &str) -> String {
    std::iter::once(entry)
        .chain(value.split(':').filter(|p| !p.is_empty() && *p != entry))
        .collect::<Vec<_>>()
        .join(":")
}

/// Whether `name=value` can go into a process environment.
pub fn valid_variable(name: &str, value: &str) -> bool {
    !name.is_empty() && !name.contains('=') && !name.contains('\0') && !value.contains('\0')
}

/// The environment this process started with (variables that are not UTF-8
/// are left out).
pub fn original_environment() -> Env {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// What the session puts into the compositor's environment.
#[derive(Clone, Debug, Default)]
pub struct SessionVariables {
    /// The session's mode.
    pub mode: Mode,
    /// The control socket (`HYPERDE_SOCKET`).
    pub socket: PathBuf,
    /// The address of the bus HyperDE started (`None`: the login session's).
    pub session_bus: Option<String>,
    /// Whether the accessibility variables go in (HyperDE mode, unless the
    /// configuration turns accessibility off).
    pub accessibility: bool,
    /// `dev`'s variables for the shell (HyperDE mode).
    pub dev: Vec<(String, String)>,
}

/// The environment the compositor starts with: the login session's, with the
/// components' prefixes in front and the session's own variables.
pub fn base_env(login: &Env, vars: &SessionVariables) -> Env {
    let mut env = login.clone();
    let root = install_root(login);
    let mut path = login
        .get("PATH")
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| "/usr/bin:/bin".into());
    let mut data_dirs = login
        .get("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for prefix in component_prefixes(&root).iter().rev() {
        if prefix.join("bin").is_dir() {
            path = prepend_path(&prefix.join("bin").to_string_lossy(), &path);
        }
        if prefix.join("share").is_dir() {
            data_dirs = prepend_path(&prefix.join("share").to_string_lossy(), &data_dirs);
        }
    }
    env.insert("PATH".into(), path);
    env.insert("XDG_DATA_DIRS".into(), data_dirs);
    env.insert("HYPERDE_ROOT".into(), root.to_string_lossy().into_owned());
    env.insert("HYPERDE_MODE".into(), vars.mode.name().into());
    if vars.mode == Mode::HyperDe {
        // Which desktop shell runs, for whatever follows it.
        env.insert("HYPERDE_SHELL".into(), "hyper-shell".into());
    } else {
        env.remove("HYPERDE_SHELL");
    }
    if vars.accessibility {
        for (name, value) in ACCESSIBILITY_VARIABLES {
            env.entry(name.into()).or_insert_with(|| value.into());
        }
    }
    env.entry("XDG_CURRENT_DESKTOP".into())
        .or_insert_with(|| desktop_name(vars.mode).into());
    env.entry("XDG_SESSION_DESKTOP".into())
        .or_insert_with(|| desktop_name(vars.mode).into());
    env.insert("XDG_SESSION_TYPE".into(), "wayland".into());
    if let Some(address) = &vars.session_bus {
        env.insert("DBUS_SESSION_BUS_ADDRESS".into(), address.clone());
    }
    env.insert(
        "HYPERDE_SOCKET".into(),
        vars.socket.to_string_lossy().into_owned(),
    );
    for (name, value) in &vars.dev {
        env.insert(name.clone(), value.clone());
    }
    env
}

/// The environment of the services and autostart entries: what HyperWM
/// reported (it gives its children DISPLAY and the configuration's `env`
/// values) or the base one, with the instance's variables.
pub fn service_env(
    reported: Option<&Env>,
    base: &Env,
    vars: &SessionVariables,
    signature: &str,
    wayland_socket: &str,
    dev: &[(String, String)],
) -> Env {
    let mut env = match reported {
        Some(reported) => reported
            .iter()
            .filter(|(k, _)| !SHELL_ONLY_VARIABLES.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        None => base.clone(),
    };
    // The settings files' variables as the session has them (a report from
    // a compositor started with other values does not move them).
    for name in SETTINGS_VARIABLES {
        match base.get(name) {
            Some(value) => env.insert(name.into(), value.clone()),
            None => env.remove(name),
        };
    }
    env.insert("WAYLAND_DISPLAY".into(), wayland_socket.into());
    env.insert("HYPERWM_INSTANCE_SIGNATURE".into(), signature.into());
    env.insert(
        "HYPERDE_SOCKET".into(),
        vars.socket.to_string_lossy().into_owned(),
    );
    env.insert("HYPERDE_MODE".into(), vars.mode.name().into());
    if vars.mode == Mode::HyperDe {
        env.insert("HYPERDE_SHELL".into(), "hyper-shell".into());
    }
    if let Some(address) = &vars.session_bus {
        env.insert("DBUS_SESSION_BUS_ADDRESS".into(), address.clone());
    }
    // The shell's dev variables as the settings have them now (HyperWM's
    // children inherit the ones the session started with).
    for name in DEV_VARIABLES {
        env.remove(name);
    }
    for (name, value) in dev {
        env.insert(name.clone(), value.clone());
    }
    env
}

/// The variables `dev` sets for the shell.
pub const DEV_VARIABLES: [&str; 4] = [
    "HYPER_SHELL_DEV",
    "HYPER_SHELL_DEBUG",
    "HYPER_SHELL_INPUT",
    "HYPER_SHELL_DISPLAYS",
];

/// The variables of an environment that can go to the bus's activation
/// environment (`org.freedesktop.DBus.UpdateActivationEnvironment`, which
/// `dbus-update-activation-environment --all` calls): every valid one but
/// the shell's own.
pub fn activation_environment(env: &Env) -> std::collections::HashMap<String, String> {
    env.iter()
        .filter(|(k, v)| valid_variable(k, v) && !SHELL_ONLY_VARIABLES.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `NAME=VALUE` arguments of `variables`, sorted by name (the form
/// `dinitctl setenv` and `env` take).
pub fn assignments(variables: &std::collections::HashMap<String, String>) -> Vec<String> {
    let mut pairs: Vec<String> = variables.iter().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    pairs
}

/// The value of `name` in a process's environment block (`/proc/<pid>/environ`:
/// `NAME=VALUE` entries separated by NUL bytes).
pub fn environ_value(environ: &[u8], name: &str) -> Option<String> {
    environ.split(|b| *b == 0).find_map(|entry| {
        let entry = std::str::from_utf8(entry).ok()?;
        let (key, value) = entry.split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}

/// The connector names of built-in panels.
pub const BUILTIN_OUTPUT_PREFIXES: [&str; 3] = ["eDP", "LVDS", "DSI"];

/// The first built-in panel of `j/monitors`' reply (the phone's output when
/// `dev` names none); empty when there is none.
pub fn built_in_panel(monitors_json: &str) -> String {
    let Ok(serde_json::Value::Array(monitors)) = serde_json::from_str(monitors_json) else {
        return String::new();
    };
    monitors
        .iter()
        .filter_map(|m| m.get("name").and_then(serde_json::Value::as_str))
        .find(|name| BUILTIN_OUTPUT_PREFIXES.iter().any(|p| name.starts_with(p)))
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The service manager gets NAME=VALUE arguments sorted by name.
    #[test]
    fn assignments_are_sorted_name_value_pairs() {
        let variables: std::collections::HashMap<String, String> = [
            ("XDG_CURRENT_DESKTOP", "HyperDE"),
            ("DISPLAY", ":1"),
            ("A", "b=c"),
        ]
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
        assert_eq!(
            assignments(&variables),
            vec!["A=b=c", "DISPLAY=:1", "XDG_CURRENT_DESKTOP=HyperDE"]
        );
    }

    // A value of a process's environment block (NUL-separated NAME=VALUE).
    #[test]
    fn environ_value_reads_one_variable() {
        let environ = b"PATH=/usr/bin\0XDG_CURRENT_DESKTOP=HyperDE\0EMPTY=\0BROKEN\0";
        assert_eq!(
            environ_value(environ, "XDG_CURRENT_DESKTOP").as_deref(),
            Some("HyperDE")
        );
        assert_eq!(environ_value(environ, "EMPTY").as_deref(), Some(""));
        assert_eq!(environ_value(environ, "MISSING"), None);
        assert_eq!(environ_value(b"", "PATH"), None);
    }

    // test_hyperde.py PrefixTests.test_prepend_path_keeps_one_copy.
    #[test]
    fn test_prepend_path_keeps_one_copy() {
        assert_eq!(
            prepend_path("/p/bin", "/usr/bin:/p/bin::/bin"),
            "/p/bin:/usr/bin:/bin"
        );
    }

    fn temp(tag: &str) -> PathBuf {
        let d =
            crate::session::test_dir().join(format!("hyperde-env-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn vars(mode: Mode) -> SessionVariables {
        SessionVariables {
            mode,
            socket: PathBuf::from("/run/test/hyperde/1.sock"),
            session_bus: None,
            accessibility: mode == Mode::HyperDe,
            dev: Vec::new(),
        }
    }

    // PrefixTests.test_session_environment_puts_the_component_prefixes_first,
    // with HyperWM's components.
    #[test]
    fn test_session_environment_puts_the_component_prefixes_first() {
        let root = temp("prefixes");
        for d in [
            "hyper-shell/bin",
            "hyper-shell/share",
            "hyperde/bin",
            "hyperwm/bin",
            "hyperwm/share",
            "other/bin",
            "zlib/lib",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let r = root.to_string_lossy().into_owned();
        let login: Env = [
            ("HYPERDE_ROOT", r.as_str()),
            ("PATH", "/usr/bin:/bin"),
            ("XDG_DATA_DIRS", ""),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let env = base_env(&login, &vars(Mode::HyperDe));
        let bins: Vec<String> = ["hyperde", "hyperwm", "hyper-shell", "other"]
            .iter()
            .map(|n| format!("{r}/{n}/bin"))
            .collect();
        assert_eq!(env["PATH"], format!("{}:/usr/bin:/bin", bins.join(":")));
        assert_eq!(
            env["XDG_DATA_DIRS"],
            format!("{r}/hyperwm/share:{r}/hyper-shell/share:/usr/local/share:/usr/share")
        );
        assert_eq!(env["HYPERDE_ROOT"], r);
        assert_eq!(env["HYPERDE_SHELL"], "hyper-shell");
        assert_eq!(env["HYPERDE_MODE"], "hyperde");
        assert!(!env.contains_key("DCONF_PROFILE"));
        assert_eq!(env["XDG_SESSION_TYPE"], "wayland");
        assert_eq!(env["XDG_CURRENT_DESKTOP"], "HyperDE");
        assert_eq!(env["HYPERDE_SOCKET"], "/run/test/hyperde/1.sock");
        let standalone = base_env(&login, &vars(Mode::Standalone));
        assert!(!standalone.contains_key("HYPERDE_SHELL"));
        assert!(!standalone.contains_key("DCONF_PROFILE"));
        assert_eq!(standalone["HYPERDE_MODE"], "standalone");
        assert_eq!(standalone["XDG_CURRENT_DESKTOP"], "HyperWM");
        let _ = std::fs::remove_dir_all(&root);
    }

    // PrefixTests.test_hyper_shell_session_turns_accessibility_on: the
    // HyperDE mode runs hyper-shell; the standalone mode is the script's
    // DMS case (none); the login session's values win.
    #[test]
    fn test_hyper_shell_session_turns_accessibility_on() {
        let names = [
            "QT_LINUX_ACCESSIBILITY_ALWAYS_ON",
            "GNOME_ACCESSIBILITY",
            "ACCESSIBILITY_ENABLED",
        ];
        let login: Env = [("HYPERDE_ROOT".to_owned(), "/nonexistent".to_owned())].into();
        let env = base_env(&login, &vars(Mode::HyperDe));
        assert_eq!(
            names.map(|n| env.get(n).cloned()),
            names.map(|_| Some("1".to_owned()))
        );
        let env = base_env(&login, &vars(Mode::Standalone));
        assert_eq!(names.map(|n| env.get(n).cloned()), [None, None, None]);
        let mut login = login;
        login.insert("QT_LINUX_ACCESSIBILITY_ALWAYS_ON".into(), "0".into());
        login.insert("XDG_CURRENT_DESKTOP".into(), "Mine".into());
        let env = base_env(&login, &vars(Mode::HyperDe));
        assert_eq!(env["QT_LINUX_ACCESSIBILITY_ALWAYS_ON"], "0");
        assert_eq!(env["GNOME_ACCESSIBILITY"], "1");
        assert_eq!(env["XDG_CURRENT_DESKTOP"], "Mine");
    }

    #[test]
    fn the_report_replaces_the_base_environment() {
        let base: Env = [("OUT".to_owned(), "x".to_owned())].into();
        let reported: Env = [
            ("DISPLAY".to_owned(), ":1".to_owned()),
            ("PWD".to_owned(), "/".to_owned()),
        ]
        .into();
        let dev = vec![("HYPER_SHELL_DEV".to_owned(), "1".to_owned())];
        let env = service_env(
            Some(&reported),
            &base,
            &vars(Mode::HyperDe),
            "sig",
            "wayland-1",
            &dev,
        );
        assert!(!env.contains_key("OUT"));
        assert!(!env.contains_key("PWD"));
        assert_eq!(env["DISPLAY"], ":1");
        assert_eq!(env["WAYLAND_DISPLAY"], "wayland-1");
        assert_eq!(env["HYPERWM_INSTANCE_SIGNATURE"], "sig");
        assert_eq!(env["HYPER_SHELL_DEV"], "1");
        let env = service_env(None, &base, &vars(Mode::HyperDe), "sig", "wayland-1", &[]);
        assert_eq!(env["OUT"], "x");
    }

    // The settings files' variables reach the compositor and the services
    // (the packaged defaults' directory and safe mode); the session sets no
    // dconf profile any more.
    #[test]
    fn the_settings_variables_pass_through() {
        let login: Env = [
            ("HYPERDE_ROOT", "/nonexistent"),
            ("HYPERDE_DEFAULTS_DIR", "/test/defaults"),
            ("HYPERDE_SAFE_MODE", "1"),
            ("HYPERDE_CONFIG_DIR", "/test/config"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        for mode in [Mode::HyperDe, Mode::Standalone] {
            let base = base_env(&login, &vars(mode));
            assert_eq!(base["HYPERDE_DEFAULTS_DIR"], "/test/defaults");
            assert_eq!(base["HYPERDE_SAFE_MODE"], "1");
            assert_eq!(base["HYPERDE_CONFIG_DIR"], "/test/config");
            assert_eq!(base["HYPERDE_MODE"], mode.name());
            assert!(!base.contains_key("DCONF_PROFILE"));
            let reported: Env = [
                ("DISPLAY".to_owned(), ":1".to_owned()),
                ("HYPERDE_SAFE_MODE".to_owned(), "0".to_owned()),
                ("HYPERDE_STATE_DIR".to_owned(), "/elsewhere".to_owned()),
            ]
            .into();
            let env = service_env(Some(&reported), &base, &vars(mode), "sig", "wayland-1", &[]);
            assert_eq!(env["HYPERDE_DEFAULTS_DIR"], "/test/defaults");
            assert_eq!(env["HYPERDE_SAFE_MODE"], "1");
            assert!(!env.contains_key("HYPERDE_STATE_DIR"));
            assert_eq!(env["HYPERDE_MODE"], mode.name());
        }
    }

    #[test]
    fn variables_are_checked() {
        assert!(valid_variable("A", "b"));
        assert!(!valid_variable("", "b"));
        assert!(!valid_variable("A=B", "c"));
        assert!(!valid_variable("A", "b\0c"));
        let env: Env = [
            ("A".to_owned(), "1".to_owned()),
            ("SHLVL".to_owned(), "2".to_owned()),
        ]
        .into();
        let activation = activation_environment(&env);
        assert_eq!(activation.len(), 1);
        assert_eq!(activation["A"], "1");
    }

    // DevTests.test_phone_output_is_the_built_in_panel_unless_named: the
    // panel is the first eDP, LVDS or DSI output HyperWM lists.
    #[test]
    fn the_built_in_panel_is_found() {
        assert_eq!(
            built_in_panel(r#"[{"name": "DP-1"}, {"name": "eDP-1"}]"#),
            "eDP-1"
        );
        assert_eq!(built_in_panel(r#"[{"name": "DP-1"}]"#), "");
        assert_eq!(built_in_panel("not json"), "");
    }
}
