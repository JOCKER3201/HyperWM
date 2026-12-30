// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The private install of a test session: HyperDE's install root as a link
// farm of component prefixes, HyperDE's Lua settings (the user's files in a
// private configuration directory, the packaged defaults of both modes in a
// private defaults directory) and the session bus's configuration.

//! The session's private install root, settings and databases.

use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use hyperwm_acceptance::config::{lua_string, write_atomic};
use hyperwm_acceptance::env;

/// The embedded shell's binary in the runner's binary directory: the
/// harness's test shell, started as hyper-shell starts.
pub const TEST_SHELL_BINARY: &str = "hyperwm-acceptance-session-shell";

/// Names another shell binary to link as `hyper-shell` (an absolute path,
/// for example the real hyper-shell's embedded binary).
pub const SHELL_OVERRIDE: &str = "HYPERWM_ACCEPTANCE_SESSION_SHELL";

/// The test window client.
pub const TEST_WINDOW_BINARY: &str = "hyperwm-test-window";

/// The option the checks read: HyperDE's default (12, set by the mode
/// overlay of the packaged defaults), the standalone mode's default (4, the
/// built-in value) and a user's own value written during the session.
pub const DEFAULTS_PROBE_OPTION: &str = "decoration:shadow:range";

/// The Lua statement of a user's value for [`DEFAULTS_PROBE_OPTION`].
pub fn user_probe_statement(value: i64) -> String {
    format!("hyperwm.config{{ decoration = {{ shadow = {{ range = {value} }} }} }}")
}

/// The value a user writes over the session's default.
pub const USER_PROBE_VALUE: i64 = 20;

/// The session's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `hyperde`: hyper-shell embedded in HyperWM.
    HyperDe,
    /// `hyperde --standalone`: HyperWM on its own.
    Standalone,
}

impl Mode {
    /// The path `start-hyperwm` starts in this mode.
    pub fn compositor_program(self) -> &'static str {
        match self {
            Mode::HyperDe => "hyper-shell",
            Mode::Standalone => "hyperwm",
        }
    }

    /// The value of [`DEFAULTS_PROBE_OPTION`] the mode's packaged defaults
    /// give.
    pub fn default_probe_value(self) -> i64 {
        match self {
            Mode::HyperDe => 12,
            Mode::Standalone => 4,
        }
    }

    /// `HYPERDE_MODE` in the compositor's environment.
    pub fn name(self) -> &'static str {
        match self {
            Mode::HyperDe => "hyperde",
            Mode::Standalone => "standalone",
        }
    }
}

/// The programs a session needs.
#[derive(Clone, Debug)]
pub struct Binaries {
    /// `hyperde`.
    pub hyperde: PathBuf,
    /// `start-hyperwm`.
    pub start_hyperwm: PathBuf,
    /// `hyperwm`.
    pub hyperwm: PathBuf,
    /// `hyperctl`.
    pub hyperctl: PathBuf,
    /// The embedded shell, linked as `hyper-shell`.
    pub shell: PathBuf,
    /// Whether the shell is the harness's test shell (its journal and
    /// `testshell:*` dispatchers can be checked).
    pub test_shell: bool,
    /// `hyperwm-test-window`.
    pub test_window: PathBuf,
}

/// The shell binary the farm links as `hyper-shell`, and whether it is the
/// harness's test shell. This is the one path to change to run the group
/// with another shell.
pub fn shell_binary() -> (PathBuf, bool) {
    match std::env::var_os(SHELL_OVERRIDE).filter(|v| !v.is_empty()) {
        Some(path) => (PathBuf::from(path), false),
        None => (env::bin_dir().join(TEST_SHELL_BINARY), true),
    }
}

impl Binaries {
    /// The programs in the runner's binary directory; `Err` lists the
    /// missing ones and how to build them.
    pub fn find() -> Result<Binaries, String> {
        let bin = env::bin_dir();
        let (shell, test_shell) = shell_binary();
        let binaries = Binaries {
            hyperde: bin.join("hyperde"),
            start_hyperwm: bin.join("start-hyperwm"),
            hyperwm: bin.join("hyperwm"),
            hyperctl: env::hyperctl_path(),
            shell,
            test_shell,
            test_window: bin.join(TEST_WINDOW_BINARY),
        };
        let missing: Vec<String> = [
            &binaries.hyperde,
            &binaries.start_hyperwm,
            &binaries.hyperwm,
            &binaries.hyperctl,
            &binaries.shell,
            &binaries.test_window,
        ]
        .into_iter()
        .filter(|p| !p.is_file())
        .map(|p| p.display().to_string())
        .collect();
        if missing.is_empty() {
            Ok(binaries)
        } else {
            Err(format!(
                "missing programs: {} (build the packages hyperde, hyperwm-start, hyperwm-compositor, hyperwm-ctl and hyperwm-acceptance-session into the runner's target directory)",
                missing.join(", ")
            ))
        }
    }
}

/// A session's private files, all below one directory of the runtime
/// directory.
#[derive(Clone, Debug)]
pub struct Farm {
    /// The mode the farm was made for.
    pub mode: Mode,
    /// The session's directory.
    pub dir: PathBuf,
    /// HyperDE's install root (`HYPERDE_ROOT`).
    pub root: PathBuf,
    /// The embedded shell's journal directory
    /// (`HYPERWM_ACCEPTANCE_SCRATCH`).
    pub scratch: PathBuf,
    /// `XDG_CONFIG_HOME`.
    pub config_home: PathBuf,
    /// `HYPERDE_CONFIG_DIR`: the user's Lua settings files.
    pub settings_dir: PathBuf,
    /// `HYPERDE_DEFAULTS_DIR`: the packaged defaults of both modes.
    pub defaults_dir: PathBuf,
    /// `HYPERDE_STATE_DIR`.
    pub settings_state: PathBuf,
    /// `XDG_STATE_HOME` (HyperDE's and the compositor's logs).
    pub state_home: PathBuf,
    /// `XDG_DATA_HOME`.
    pub data_home: PathBuf,
    /// `XDG_CONFIG_DIRS` (no system autostart entries).
    pub config_dirs: PathBuf,
    /// HyperDE's settings file (`hyperde --config`), `hyperde.lua` in the
    /// settings directory.
    pub config_path: PathBuf,
    /// The socket of the session bus HyperDE starts.
    pub bus_path: PathBuf,
    /// The bus's configuration file.
    pub bus_config: PathBuf,
    /// Where the service `probe` writes the environment it started with.
    pub service_report: PathBuf,
    /// The address a system bus client would use: a socket that does not
    /// exist, so no call reaches the system's bus.
    pub system_bus: String,
}

impl Farm {
    /// `hyperde` as the session entry runs it (from the install root).
    pub fn hyperde(&self) -> PathBuf {
        self.root.join("hyperde/bin/hyperde")
    }

    /// The session bus's address.
    pub fn bus_address(&self) -> String {
        format!("unix:path={}", self.bus_path.display())
    }

    /// HyperDE's log.
    pub fn hyperde_log(&self) -> PathBuf {
        self.state_home.join("hyperde/hyperde.log")
    }

    /// The compositor's output, as HyperDE keeps it.
    pub fn compositor_log(&self) -> PathBuf {
        self.state_home.join("hyperde/hyperwm.log")
    }

    /// The environment `hyperde` starts with: the runner's private
    /// environment as a login manager would hand it over (no session bus:
    /// HyperDE starts its own), with the session's private directories, the
    /// install root and the headless switch.
    pub fn login_environment(&self) -> BTreeMap<String, String> {
        let mut vars: BTreeMap<String, String> = std::env::vars().collect();
        for name in [
            "DBUS_SESSION_BUS_ADDRESS",
            "DBUS_STARTER_ADDRESS",
            "DBUS_STARTER_BUS_TYPE",
            "HYPERDE_SOCKET",
            "HYPERWM_INSTANCE_SIGNATURE",
        ] {
            vars.remove(name);
        }
        let path = |p: &Path| p.display().to_string();
        let set = [
            ("DBUS_SYSTEM_BUS_ADDRESS", self.system_bus.clone()),
            ("PIPEWIRE_REMOTE", path(&self.dir.join("no-pipewire"))),
            ("XDG_CONFIG_HOME", path(&self.config_home)),
            ("XDG_STATE_HOME", path(&self.state_home)),
            ("XDG_DATA_HOME", path(&self.data_home)),
            ("XDG_CONFIG_DIRS", path(&self.config_dirs)),
            ("HYPERDE_ROOT", path(&self.root)),
            ("HYPERWM_HEADLESS_ONLY", "1".to_owned()),
            ("HYPERDE_CONFIG_DIR", path(&self.settings_dir)),
            ("HYPERDE_DEFAULTS_DIR", path(&self.defaults_dir)),
            ("HYPERDE_STATE_DIR", path(&self.settings_state)),
            (env::SCRATCH, path(&self.scratch)),
        ];
        for (name, value) in set {
            vars.insert(name.to_owned(), value);
        }
        vars
    }

    /// The user's `hyperwm.lua` of this session: Xwayland off (it would open
    /// X sockets outside the private directories), then `extra` (Lua).
    pub fn write_user_hyperwm(&self, extra: &str) -> Result<(), String> {
        let text = format!("{USER_HYPERWM}{extra}\n");
        write_atomic(&self.settings_dir.join("hyperwm.lua"), &text)
    }
}

/// The user's `hyperwm.lua` the harness starts the session with: no Xwayland.
const USER_HYPERWM: &str = "hyperwm.config{ xwayland = { enabled = false } }\n";

/// A Lua list of strings.
fn lua_list(items: &[&str]) -> String {
    let items: Vec<String> = items.iter().map(|i| lua_string(i)).collect();
    format!("{{ {} }}", items.join(", "))
}

fn io(what: &str, path: &Path, error: std::io::Error) -> String {
    format!("{what} {}: {error}", path.display())
}

fn link(target: &Path, at: &Path) -> Result<(), String> {
    if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io("cannot create", parent, e))?;
    }
    symlink(target, at).map_err(|e| io("cannot link", at, e))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io("cannot create", parent, e))?;
    }
    std::fs::write(path, text).map_err(|e| io("cannot write", path, e))
}

/// The session bus's configuration: a session bus on a private socket that
/// activates nothing.
fn bus_config(socket: &Path) -> String {
    format!(
        r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <keep_umask/>
  <listen>unix:path={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
        socket.display()
    )
}

/// Makes the private install of a session in `<runtime dir>/<name>`:
///
/// - `root/`: the component prefixes HyperDE expects, `hyperde/bin/hyperde`,
///   `hyperwm/bin/{hyperwm,start-hyperwm,hyperctl}` and
///   `hyper-shell/bin/hyper-shell` (the embedded shell), as links to the
///   built programs;
/// - `defaults/`: the packaged Lua defaults of both modes in their installed
///   layout (`hyperwm.lua`, `hyperde.lua` and the HyperDE mode's overlay
///   `hyperde/hyperwm.lua`), copied from the workspace;
/// - `hcfg/`: the user's files (`HYPERDE_CONFIG_DIR`): `hyperwm.lua` with
///   Xwayland off and `hyperde.lua`, HyperDE's settings: a session bus on a
///   private socket, one service (`probe`, which records the environment it
///   got), short stop timeouts, and the background apps' cgroup mount inside
///   the directory with a configured cgroup root that does not exist there,
///   so the session runs its apps without cgroups and never writes to the
///   system's cgroups (procfs and sysfs are only read);
/// - `bus.conf`: the session bus HyperDE starts (it activates nothing).
pub fn prepare(mode: Mode, bins: &Binaries, name: &str) -> Result<Farm, String> {
    let dir = env::runtime_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| io("cannot create", &dir, e))?;
    let settings_dir = dir.join("hcfg");
    let farm = Farm {
        mode,
        root: dir.join("root"),
        scratch: dir.join("scratch"),
        config_home: dir.join("config"),
        settings_dir: settings_dir.clone(),
        defaults_dir: dir.join("defaults"),
        settings_state: dir.join("hstate"),
        state_home: dir.join("state"),
        data_home: dir.join("data"),
        config_dirs: dir.join("xdg"),
        config_path: settings_dir.join("hyperde.lua"),
        bus_path: dir.join("bus"),
        bus_config: dir.join("bus.conf"),
        service_report: dir.join("probe-service.env"),
        system_bus: format!("unix:path={}", dir.join("no-system-bus").display()),
        dir,
    };
    for d in [
        &farm.scratch,
        &farm.config_home,
        &farm.settings_dir,
        &farm.defaults_dir,
        &farm.settings_state,
        &farm.state_home,
        &farm.data_home,
        &farm.config_dirs,
    ] {
        std::fs::create_dir_all(d).map_err(|e| io("cannot create", d, e))?;
    }
    let cg = farm.dir.join("cg");
    std::fs::create_dir_all(&cg).map_err(|e| io("cannot create", &cg, e))?;

    // The install root.
    let root = &farm.root;
    link(&bins.hyperde, &root.join("hyperde/bin/hyperde"))?;
    link(&bins.hyperwm, &root.join("hyperwm/bin/hyperwm"))?;
    link(&bins.start_hyperwm, &root.join("hyperwm/bin/start-hyperwm"))?;
    link(&bins.hyperctl, &root.join("hyperwm/bin/hyperctl"))?;
    link(&bins.shell, &root.join("hyper-shell/bin/hyper-shell"))?;

    // The packaged defaults of both modes, in their installed layout.
    let workspace = env::workspace_dir();
    for (source, target) in [
        ("crates/config/data/defaults/hyperwm.lua", "hyperwm.lua"),
        ("crates/hyperde/data/defaults/hyperde.lua", "hyperde.lua"),
        (
            "crates/hyperde/data/defaults/hyperde/hyperwm.lua",
            "hyperde/hyperwm.lua",
        ),
    ] {
        let text = std::fs::read_to_string(workspace.join(source)).map_err(|e| {
            io(
                "cannot read the packaged defaults",
                &workspace.join(source),
                e,
            )
        })?;
        write(&farm.defaults_dir.join(target), &text)?;
    }

    // The session bus.
    write(&farm.bus_config, &bus_config(&farm.bus_path))?;

    // The user's files: HyperWM's, then HyperDE's settings.
    farm.write_user_hyperwm("")?;
    let report = farm.service_report.display().to_string();
    let probe = format!(
        "printf '%s %s %s\\n' \"$WAYLAND_DISPLAY\" \"$HYPERWM_INSTANCE_SIGNATURE\" \"$HYPERDE_MODE\" > '{report}'; exec sleep 3600"
    );
    let bus_arg = format!("--config-file={}", farm.bus_config.display());
    let path = |p: &Path| lua_string(&p.display().to_string());
    let config = [
        format!(
            "hyperde.config{{ session_bus = {}, stop_timeout = 3, end_grace = 1, apps = {{ [\"cgroup-mount\"] = {}, [\"cgroup-root\"] = \"/hyperde\" }} }}",
            lua_list(&["dbus-daemon", &bus_arg]),
            path(&farm.dir.join("cg")),
        ),
        format!(
            "hyperde.service{{ name = \"probe\", command = {} }}",
            lua_list(&["sh", "-c", &probe])
        ),
    ];
    write(&farm.config_path, &(config.join("\n") + "\n"))?;
    Ok(farm)
}
