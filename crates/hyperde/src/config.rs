// HyperDE's settings file, `hyperde.lua` (docs/CONFIG.md). The keys are the
// ones of HyperDE's session script where the script has the setting
// (`load_config`, `load_dev`, `DevConfig`, `ServiceSpec`, `dev_variables`;
// this project's code); the keys of the session manager's new parts (the two
// modes, the end of the session, autostart, portals, accessibility, the
// session bus, the background apps) are designed anew (docs/ARCHITECTURE.md
// section 5). The catalogue, the services list and the checks live in
// crates/hyperde-config; this module evaluates the files and reads the
// session's values from the snapshot.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.
// Moved from the TOML file to the Lua files by unit hyperde-on-lua (fleet 4).
//
// The script's compositor-side keys (`shell`, `auto_rotate`, `rotate_output`,
// `sensor`) have no meaning any more: HyperWM reads hyperwm.lua and does
// tablet mode and rotation itself (docs/DESKTOP.md section 4.10). They are
// accepted and named in the log as moved, so an older file still starts the
// session. Every mode runs hyper-shell in the compositor's process, so the
// shell is no service and the default service list is empty.

//! HyperDE's settings: `hyperde.lua`, its modules in `hyperde.lua.d/` and
//! the packaged defaults, evaluated by hypertk-luaconf.
//!
//! [`Source`] knows where the files are and evaluates one generation into a
//! [`Snapshot`]; [`Config::from_snapshot`] reads the session's values from
//! it; [`SharedSnapshot`] publishes the newest snapshot to the session's
//! other threads (the background apps read [`crate::apps::settings`] from
//! it).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use hypertk_luaconf::data::{Snapshot, evaluate};
use hypertk_luaconf::lua::Limits;
use hypertk_luaconf::paths::{Locations, Program, SessionMode};
use hypertk_luaconf::plan::Plan;
use hypertk_luaconf::stage::FileStatus;
use hypertk_luaconf::value::{KeyPath, Value};

pub use hyperde_config::{MOVED_KEYS, PHONE_MAX_DIAGONAL, TABLET_MODES};

/// HyperDE's version (every part of the project is 0.0.1).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The two modes of the session (docs/PICTURE.md section 4.17).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The full desktop: hyper-shell (the compositor with the shell in its
    /// process) is the required component.
    #[default]
    HyperDe,
    /// Standalone HyperWM: no shell.
    Standalone,
}

impl Mode {
    /// The name in logs, `--mode` and `HYPERDE_MODE`.
    pub fn name(self) -> &'static str {
        match self {
            Mode::HyperDe => "hyperde",
            Mode::Standalone => "standalone",
        }
    }

    /// The mode for a name.
    pub fn parse(name: &str) -> Option<Mode> {
        match name {
            "hyperde" => Some(Mode::HyperDe),
            "standalone" | "hyperwm" => Some(Mode::Standalone),
            _ => None,
        }
    }

    /// The mode as the settings files know it (HyperDE's packaged defaults
    /// apply in HyperDE mode only).
    pub fn session_mode(self) -> SessionMode {
        match self {
            Mode::HyperDe => SessionMode::HyperDe,
            Mode::Standalone => SessionMode::Standalone,
        }
    }
}

/// A settings error that stops a command: the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

/// One supervised service (`hyperde.service{}`), validated, with its
/// defaults filled.
pub type ServiceSpec = hyperde_config::ServiceDef;

/// The developer options (`dev`): none applies unless `enabled` is true.
#[derive(Clone, Debug, PartialEq)]
pub struct DevConfig {
    pub enabled: bool,
    /// Kept for older files and `hyperde dev`; tablet mode is HyperWM's
    /// setting `desktop:tablet_mode` now.
    pub tablet_mode: String,
    /// A phone played on a screen: hyper-shell lays `phone_output` out as a
    /// screen of `phone_diagonal` inches (`HYPER_SHELL_DISPLAYS`).
    pub phone: bool,
    pub phone_diagonal: f64,
    pub phone_output: String,
    /// hyper-shell's developer IPC (`HYPER_SHELL_DEV=1`).
    pub shell_dev: bool,
    /// hyper-shell's overlay of what it knows about each screen
    /// (`HYPER_SHELL_DEBUG=1`).
    pub shell_debug: bool,
    /// hyper-shell's touch layout whatever the devices are
    /// (`HYPER_SHELL_INPUT`).
    pub touch_first: bool,
    /// HyperDE's own log at the debug level.
    pub verbose: bool,
}

impl Default for DevConfig {
    fn default() -> DevConfig {
        DevConfig {
            enabled: false,
            tablet_mode: "auto".into(),
            phone: false,
            phone_diagonal: 6.5,
            phone_output: String::new(),
            shell_dev: false,
            shell_debug: false,
            touch_first: false,
            verbose: false,
        }
    }
}

impl DevConfig {
    /// The table as JSON (`hyperde dev`, the log).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "enabled": self.enabled,
            "tablet_mode": self.tablet_mode,
            "phone": self.phone,
            "phone_diagonal": self.phone_diagonal,
            "phone_output": self.phone_output,
            "shell_dev": self.shell_dev,
            "shell_debug": self.shell_debug,
            "touch_first": self.touch_first,
            "verbose": self.verbose,
        })
    }
}

/// The environment `dev` gives the desktop shell: nothing unless it is
/// enabled; `phone_output` is the output that plays the phone, empty when
/// there is none.
pub fn dev_variables(dev: &DevConfig, phone_output: &str) -> Vec<(String, String)> {
    if !dev.enabled {
        return Vec::new();
    }
    let mut env = Vec::new();
    if dev.shell_dev {
        env.push(("HYPER_SHELL_DEV".into(), "1".into()));
    }
    if dev.shell_debug {
        env.push(("HYPER_SHELL_DEBUG".into(), "1".into()));
    }
    if dev.touch_first {
        env.push((
            "HYPER_SHELL_INPUT".into(),
            r#"{"touch": true, "pointer": false, "keyboard": false}"#.into(),
        ));
    }
    if dev.phone && !phone_output.is_empty() {
        env.push((
            "HYPER_SHELL_DISPLAYS".into(),
            format!(
                "{{{}: {{\"diagonal\": {}}}}}",
                serde_json::Value::from(phone_output),
                python_float(dev.phone_diagonal)
            ),
        ));
    }
    env
}

/// A float as Python's `json.dumps` writes it (whole numbers keep `.0`).
pub fn python_float(value: f64) -> String {
    if value.fract() == 0.0 && value.is_finite() {
        format!("{value:.1}")
    } else {
        value.to_string()
    }
}

/// The session's settings, read from one snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// The compositor in the HyperDE mode: hyper-shell behind HyperWM's
    /// crash watchdog.
    pub compositor: Vec<String>,
    /// The compositor in the standalone mode: HyperWM behind its watchdog.
    pub standalone_compositor: Vec<String>,
    /// The services, started in this order once HyperWM answers and reports
    /// its environment.
    pub services: Vec<ServiceSpec>,
    /// How long a service gets to end after SIGTERM (seconds).
    pub stop_timeout: f64,
    /// How long the services wait for HyperWM's environment report.
    pub env_timeout: f64,
    /// How long apps get at the end of the session, once for their close
    /// requests and once after SIGTERM (docs/BACKGROUND.md section 3.3).
    pub end_grace: f64,
    /// The countdown of the shell's end-session dialog (seconds; 0: none).
    pub dialog_timeout: u32,
    /// Whether the XDG autostart entries start (`None`: the mode decides).
    pub autostart: Option<bool>,
    /// Whether HyperDE starts the portals (`None`: the mode decides).
    pub portals: Option<bool>,
    /// Whether HyperDE starts the accessibility bus and turns it on
    /// (`None`: the mode decides).
    pub accessibility: Option<bool>,
    /// The message bus started when the login session has none
    /// (HyperDE adds `--nofork --print-address=<fd>`).
    pub session_bus: Vec<String>,
    /// The command that hands the session's variables to the service manager
    /// that starts the session bus's activated services; HyperDE appends one
    /// `NAME=VALUE` argument per variable. Where the bus activates services
    /// through a user service manager (dinit under turnstile), they start with
    /// that manager's environment, which the bus's activation environment does
    /// not change. Empty: none.
    pub activation_env_command: Vec<String>,
    /// Tablet mode from an older file or `dev` (reported only).
    pub tablet_mode: String,
    pub dev: DevConfig,
    /// The background apps' settings (`apps`), as `(key, value text)` for
    /// hyperde-apps' `AppsConfig::set` (and the kernel roots
    /// `cgroup-mount`, `proc-root` and `sys-root`, which the session sets).
    pub apps: Vec<(String, String)>,
    /// Settings found where they used to be, with where they went (logged
    /// once the session runs).
    pub moved: Vec<(String, String)>,
}

impl Default for Config {
    /// The built-in values (the catalogue's defaults).
    fn default() -> Config {
        Config {
            compositor: strings(&["start-hyperwm", "--path", "hyper-shell"]),
            standalone_compositor: strings(&["start-hyperwm", "--path", "hyperwm"]),
            services: Vec::new(),
            stop_timeout: 5.0,
            env_timeout: 10.0,
            end_grace: 5.0,
            dialog_timeout: 60,
            autostart: None,
            portals: None,
            accessibility: None,
            session_bus: strings(&["dbus-daemon", "--session"]),
            activation_env_command: strings(&["dinitctl", "setenv"]),
            tablet_mode: "auto".into(),
            dev: DevConfig::default(),
            apps: Vec::new(),
            moved: Vec::new(),
        }
    }
}

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

impl Config {
    /// The session's values in `snapshot`. A value that fails a check the
    /// catalogue's types cannot make (an empty command, an `apps` value of
    /// the wrong type) keeps the built-in value; [`problems`] names it.
    pub fn from_snapshot(snapshot: &Snapshot) -> Config {
        let get = hyperde_config::lookup(snapshot);
        let defaults = Config::default();
        let command = |key: &str, fallback: &[String]| {
            get(key)
                .and_then(|v| hyperde_config::command_words(key, &v).ok())
                .unwrap_or_else(|| fallback.to_vec())
        };
        let seconds = |key: &str, fallback: f64| match get(key) {
            Some(Value::Float(f)) => f,
            Some(Value::Int(i)) => i as f64,
            _ => fallback,
        };
        let flag = |key: &str| match get(key) {
            Some(Value::Bool(b)) => b,
            _ => false,
        };
        let text = |key: &str| match get(key) {
            Some(Value::Str(s)) => s,
            _ => String::new(),
        };
        let set_by_a_file = |key: &str| snapshot.resolved(&KeyPath::parse_dotted(key)).is_some();
        let mode_dependent = |key: &str| set_by_a_file(key).then(|| flag(key));

        let services = snapshot
            .list("services")
            .iter()
            .filter_map(|assembled| hyperde_config::service_def(&assembled.entry.fields).ok())
            .collect();
        let dev = DevConfig {
            enabled: flag("dev.enabled"),
            tablet_mode: match get("dev.tablet_mode") {
                Some(Value::Str(mode)) => mode,
                _ => defaults.dev.tablet_mode.clone(),
            },
            phone: flag("dev.phone"),
            phone_diagonal: seconds("dev.phone_diagonal", defaults.dev.phone_diagonal),
            phone_output: text("dev.phone_output"),
            shell_dev: flag("dev.shell_dev"),
            shell_debug: flag("dev.shell_debug"),
            touch_first: flag("dev.touch_first"),
            verbose: flag("dev.verbose"),
        };
        Config {
            compositor: command("compositor", &defaults.compositor),
            standalone_compositor: command(
                "standalone_compositor",
                &defaults.standalone_compositor,
            ),
            services,
            stop_timeout: seconds("stop_timeout", defaults.stop_timeout),
            env_timeout: seconds("env_timeout", defaults.env_timeout),
            end_grace: seconds("end_grace", defaults.end_grace),
            dialog_timeout: match get("dialog_timeout") {
                Some(Value::Int(i)) => u32::try_from(i).unwrap_or(defaults.dialog_timeout),
                _ => defaults.dialog_timeout,
            },
            autostart: mode_dependent("autostart"),
            portals: mode_dependent("portals"),
            accessibility: mode_dependent("accessibility"),
            session_bus: command("session_bus", &defaults.session_bus),
            activation_env_command: get("activation_env_command")
                .and_then(|v| hyperde_config::string_list("activation_env_command", &v).ok())
                .unwrap_or_else(|| defaults.activation_env_command.clone()),
            tablet_mode: hyperde_config::effective_tablet_mode(&get),
            dev,
            apps: hyperde_config::apps_pairs(snapshot),
            moved: hyperde_config::moved_keys(&set_by_a_file),
        }
    }

    /// The compositor command of `mode`.
    pub fn compositor_for(&self, mode: Mode) -> &[String] {
        match mode {
            Mode::HyperDe => &self.compositor,
            Mode::Standalone => &self.standalone_compositor,
        }
    }

    /// Whether autostart runs in `mode` (HyperDE: yes; standalone: no).
    pub fn autostart_in(&self, mode: Mode) -> bool {
        self.autostart.unwrap_or(mode == Mode::HyperDe)
    }

    /// Whether the portals start in `mode`.
    pub fn portals_in(&self, mode: Mode) -> bool {
        self.portals.unwrap_or(mode == Mode::HyperDe)
    }

    /// Whether the accessibility bus starts in `mode`.
    pub fn accessibility_in(&self, mode: Mode) -> bool {
        self.accessibility.unwrap_or(mode == Mode::HyperDe)
    }
}

/// Everything wrong in a snapshot, as `file:line: message` lines: the
/// evaluation's errors (a failing file, an unknown key, a value of the wrong
/// type or out of range, a bad service entry), then the checks the types
/// cannot make. A wrong value never stops the session: it is skipped and the
/// value below it applies.
pub fn problems(snapshot: &Snapshot) -> Vec<String> {
    let mut lines: Vec<String> = snapshot.errors().iter().map(ToString::to_string).collect();
    lines.extend(hyperde_config::validate_snapshot(snapshot));
    lines
}

/// The files of a snapshot that failed and kept their last good settings
/// (on a reload) or were skipped (at the start), with why.
pub fn failed_files(snapshot: &Snapshot) -> Vec<String> {
    snapshot
        .generation()
        .files
        .iter()
        .filter_map(|(file, status)| match status {
            FileStatus::Ok => None,
            FileStatus::ReusedLastGood { error, .. } => Some(format!(
                "{} failed: last good settings kept ({error})",
                file.path.display()
            )),
            FileStatus::Skipped { error } => Some(format!(
                "{} failed and is skipped ({error})",
                file.path.display()
            )),
            FileStatus::Refused { error } => Some(format!(
                "{} is refused and not read ({error})",
                file.path.display()
            )),
        })
        .collect()
}

/// Where HyperDE's settings come from: the locations (`$CFG`, `$DEFAULTS`,
/// the mode and safe mode) and an explicit main file (`--config FILE`, whose
/// modules are `FILE.d`).
#[derive(Clone, Debug)]
pub struct Source {
    /// The resolved locations, with the session's mode.
    pub locations: Locations,
    /// `--config FILE`.
    pub main_override: Option<PathBuf>,
}

impl Source {
    /// The locations from `lookup` (the login environment), with `mode` as
    /// the session's mode whatever `HYPERDE_MODE` says.
    pub fn new(
        lookup: &dyn Fn(&str) -> Option<OsString>,
        mode: Mode,
        main_override: Option<&Path>,
    ) -> Result<Source, ConfigError> {
        let with_mode = |name: &str| {
            if name == "HYPERDE_MODE" {
                Some(OsString::from(mode.name()))
            } else {
                lookup(name)
            }
        };
        let locations = Locations::from_vars(&with_mode)
            .map_err(|e| ConfigError(format!("the settings directories: {e}")))?;
        Ok(Source {
            locations,
            main_override: main_override.map(Path::to_path_buf),
        })
    }

    /// The main file the user edits (`--config FILE`, else
    /// `$CFG/hyperde.lua`).
    pub fn main_file(&self) -> PathBuf {
        self.main_override
            .clone()
            .unwrap_or_else(|| self.locations.main_file(Program::HyperDe))
    }

    /// The files of one generation.
    pub fn plan(&self) -> Plan {
        Plan::build(
            Program::HyperDe,
            &self.locations,
            self.main_override.as_deref(),
        )
    }

    /// Evaluates one generation (`previous`: the generation it replaces, so
    /// that a failing file keeps its last good settings).
    pub fn evaluate(&self, previous: Option<&Snapshot>) -> Snapshot {
        evaluate(
            &hyperde_config::data_api(),
            &self.plan(),
            previous,
            &Limits::DATA,
        )
    }
}

/// The comments-only main file HyperDE writes when the user has none
/// (spec 1.5): what the file is, the priority, the module directory, the
/// documentation and the packaged defaults. It has no statement, so it pins
/// no default.
pub fn skeleton_text(defaults_dir: &Path) -> String {
    format!(
        "-- hyperde.lua: your settings for HyperDE, the session manager (the compositor\n\
         -- command, services, timeouts, autostart, portals, the background apps and the\n\
         -- portal's screen sharing).\n\
         --\n\
         -- Settings written here win over every other file. The priority, highest first:\n\
         --   1. this file;\n\
         --   2. the modules in hyperde.lua.d/, where an earlier name wins\n\
         --      (00-x.lua beats 10-y.lua beats 99-z.lua);\n\
         --   3. the packaged defaults in {}.\n\
         --\n\
         -- For example:\n\
         --   hyperde.config{{ stop_timeout = 10, background = {{ freeze = true }} }}\n\
         --   hyperde.service{{ name = \"x\", command = {{ \"x\", \"--flag\" }} }}\n\
         -- docs/CONFIG.md lists every key.\n",
        defaults_dir.display()
    )
}

/// Writes the comments-only main file (spec 1.5) when neither the main file
/// nor its module directory exists, outside safe mode, without
/// `HYPERDE_CONFIG_DIR` or `--config`. Returns the file it wrote, `None` when
/// it wrote none.
pub fn write_skeleton(source: &Source) -> Result<Option<PathBuf>, String> {
    let loc = &source.locations;
    if loc.safe_mode || loc.config_dir_overridden || source.main_override.is_some() {
        return Ok(None);
    }
    let main = loc.main_file(Program::HyperDe);
    let modules = loc.config_dir.join(Program::HyperDe.module_dir_name());
    if main.symlink_metadata().is_ok() || modules.symlink_metadata().is_ok() {
        return Ok(None);
    }
    let text = skeleton_text(&loc.defaults_dir);
    match hypertk_luaconf::write::create_exclusive(&main, text.as_bytes()) {
        Ok(true) => Ok(Some(main)),
        Ok(false) => Ok(None),
        Err(error) => Err(format!("{}: {error}", main.display())),
    }
}

/// The newest snapshot, shared between the session's threads: the session's
/// loop evaluates and publishes, the background apps' worker reads.
#[derive(Clone, Debug)]
pub struct SharedSnapshot(Arc<RwLock<Arc<Snapshot>>>);

impl SharedSnapshot {
    /// Shares `snapshot`.
    pub fn new(snapshot: Snapshot) -> SharedSnapshot {
        SharedSnapshot(Arc::new(RwLock::new(Arc::new(snapshot))))
    }

    /// The newest snapshot.
    pub fn get(&self) -> Arc<Snapshot> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Publishes a new snapshot.
    pub fn set(&self, snapshot: Arc<Snapshot>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = snapshot;
    }
}

/// A directory of the XDG base directory specification: `$variable`, or
/// `$HOME/<fallback>` when it is unset or empty.
pub fn xdg_dir(lookup: &dyn Fn(&str) -> Option<String>, variable: &str, fallback: &str) -> PathBuf {
    match lookup(variable).filter(|v| !v.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => PathBuf::from(lookup("HOME").unwrap_or_default()).join(fallback),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_have_names() {
        assert_eq!(Mode::parse("hyperde"), Some(Mode::HyperDe));
        assert_eq!(Mode::parse("standalone"), Some(Mode::Standalone));
        assert_eq!(Mode::parse("hyperwm"), Some(Mode::Standalone));
        assert_eq!(Mode::parse("kde"), None);
        assert_eq!(Mode::HyperDe.session_mode(), SessionMode::HyperDe);
        assert_eq!(Mode::Standalone.session_mode(), SessionMode::Standalone);
    }

    // DevTests.test_options_apply_only_when_enabled, the variables part.
    #[test]
    fn dev_variables_apply_only_when_enabled() {
        let mut dev = DevConfig {
            phone: true,
            shell_dev: true,
            ..DevConfig::default()
        };
        assert!(dev_variables(&dev, "eDP-1").is_empty());
        dev.enabled = true;
        dev.shell_debug = true;
        dev.touch_first = true;
        dev.phone_diagonal = 6.0;
        let env: std::collections::HashMap<String, String> =
            dev_variables(&dev, "DSI-1").into_iter().collect();
        assert_eq!(env["HYPER_SHELL_DEV"], "1");
        assert_eq!(env["HYPER_SHELL_DEBUG"], "1");
        assert_eq!(
            env["HYPER_SHELL_INPUT"],
            r#"{"touch": true, "pointer": false, "keyboard": false}"#
        );
        assert_eq!(
            env["HYPER_SHELL_DISPLAYS"],
            r#"{"DSI-1": {"diagonal": 6.0}}"#
        );
        // No output to play the phone on: the shell gets no diagonal.
        assert!(
            !dev_variables(&dev, "")
                .iter()
                .any(|(k, _)| k == "HYPER_SHELL_DISPLAYS")
        );
    }

    #[test]
    fn floats_are_written_as_python_writes_them() {
        assert_eq!(python_float(6.0), "6.0");
        assert_eq!(python_float(6.5), "6.5");
    }
}
