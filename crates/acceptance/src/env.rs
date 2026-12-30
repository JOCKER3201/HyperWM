// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The harness's view of its environment: the workspace and binary
// directories, the timeout scale and the check that a group runs inside the
// private environment the runner builds.

//! Paths, timeouts and the private-environment check.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// The variable that says the process runs in the runner's private
/// environment.
pub const PRIVATE: &str = "HYPERWM_ACCEPTANCE_PRIVATE";
/// The directory of the harness's binaries (group binaries, compositors,
/// test clients).
pub const BIN_DIR: &str = "HYPERWM_ACCEPTANCE_BIN_DIR";
/// The hyperctl binary.
pub const HYPERCTL: &str = "HYPERWM_ACCEPTANCE_HYPERCTL";
/// The log directory of the group.
pub const LOG_DIR: &str = "HYPERWM_ACCEPTANCE_LOG_DIR";
/// The selectors of the run (`suite` or `suite:test`, comma separated).
pub const FILTER: &str = "HYPERWM_ACCEPTANCE_FILTER";
/// The factor every timeout is multiplied with.
pub const TIMEOUT_SCALE: &str = "HYPERWM_ACCEPTANCE_TIMEOUT_SCALE";
/// The per-instance scratch directory, exported to the compositor (binds
/// write flag files there).
pub const SCRATCH: &str = "HYPERWM_ACCEPTANCE_SCRATCH";

/// The variable that names the system bus. The runner points it at a socket
/// that does not exist (`NO_SYSTEM_BUS` in the group's runtime directory), so
/// nothing a group starts reaches the real system bus.
pub const DBUS_SYSTEM_BUS_ADDRESS: &str = "DBUS_SYSTEM_BUS_ADDRESS";
/// The name of the system bus socket that does not exist, in the group's
/// runtime directory.
pub const NO_SYSTEM_BUS: &str = "no-system-bus";

/// Makes the real compositor run on the headless backend alone.
pub const HEADLESS_ONLY: &str = "HYPERWM_HEADLESS_ONLY";
/// Set to `1` by a group that needs the real X server; only the launcher
/// compositors can start it.
pub const XWAYLAND: &str = "HYPERWM_ACCEPTANCE_XWAYLAND";
/// Set to `0` by the runner's `--no-render`; only the launcher compositors
/// can make headless outputs buffer-less.
pub const RENDER: &str = "HYPERWM_ACCEPTANCE_RENDER";

/// Whether [`CompositorKind::Plain`](crate::CompositorKind::Plain) is the
/// real `hyperwm` binary started with `HYPERWM_HEADLESS_ONLY=1`. It is, except
/// when the group needs the real X server (`HYPERWM_ACCEPTANCE_XWAYLAND=1`) or
/// declares rendering unavailable (`HYPERWM_ACCEPTANCE_RENDER=0`): those two
/// are features of the launcher, which stays the plain compositor then.
pub fn plain_uses_hyperwm() -> bool {
    std::env::var(XWAYLAND).as_deref() != Ok("1") && std::env::var(RENDER).as_deref() != Ok("0")
}

/// The acceptance workspace (the directory of the root Cargo.toml).
pub fn workspace_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|_| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// The directory of the private roots (`target/r`).
pub fn private_roots_dir() -> PathBuf {
    workspace_dir().join("target").join("r")
}

/// The directory of the harness's binaries: `HYPERWM_ACCEPTANCE_BIN_DIR`,
/// else the directory of the running executable.
pub fn bin_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(BIN_DIR).filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The hyperctl binary: `HYPERWM_ACCEPTANCE_HYPERCTL`, else the one next to
/// the runner (the runner's `build` builds it into the same target
/// directory), else the one in the workspace's `target/debug`.
pub fn hyperctl_path() -> PathBuf {
    if let Some(p) = std::env::var_os(HYPERCTL).filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    let beside = bin_dir().join("hyperctl");
    if beside.is_file() {
        return beside;
    }
    workspace_dir()
        .join("target")
        .join("debug")
        .join("hyperctl")
}

/// The target directory the runner builds into: the parent of the binary
/// directory when that is a `debug` directory (so `build` fills the target
/// directory the runner itself was built in), else the workspace's `target`.
pub fn build_target_dir() -> PathBuf {
    let bin = bin_dir();
    match (bin.file_name(), bin.parent()) {
        (Some(name), Some(parent)) if name == "debug" => parent.to_path_buf(),
        _ => workspace_dir().join("target"),
    }
}

/// The timeout scale (default 1.0; values at or below 0 count as 1.0).
pub fn timeout_scale() -> f64 {
    std::env::var(TIMEOUT_SCALE)
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| *v > 0.0 && v.is_finite())
        .unwrap_or(1.0)
}

/// `d` multiplied by the timeout scale.
pub fn scaled(d: Duration) -> Duration {
    d.mul_f64(timeout_scale())
}

/// The IPC receive timeout (5 s, scaled).
pub fn ipc_timeout() -> Duration {
    scaled(Duration::from_secs(5))
}

/// The default wait (5 s, scaled).
pub fn wait_timeout() -> Duration {
    scaled(Duration::from_secs(5))
}

/// Whether the variable is set to a non-empty value.
pub fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// Checks that this process runs in the runner's private environment;
/// `Err` names what is missing.
pub fn check_private() -> Result<(), String> {
    if std::env::var(PRIVATE).as_deref() != Ok("1") {
        return Err(format!(
            "{PRIVATE}=1 is not set; run groups through `hyperwm-acceptance run`"
        ));
    }
    for name in ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"] {
        if is_set(name) {
            return Err(format!("{name} is set; tests never run inside a session"));
        }
    }
    if is_set("DBUS_SESSION_BUS_ADDRESS") {
        return Err("DBUS_SESSION_BUS_ADDRESS is set; groups run without a session bus".into());
    }
    for name in [
        crate::config::CONFIG_DIR,
        "HYPERDE_DEFAULTS_DIR",
        "HYPERDE_STATE_DIR",
    ] {
        if !is_set(name) {
            return Err(format!(
                "{name} is not set (the runner's private settings directories)"
            ));
        }
    }
    let no_system_bus = std::env::var_os("XDG_RUNTIME_DIR").map(|r| {
        format!(
            "unix:path={}",
            PathBuf::from(r).join(NO_SYSTEM_BUS).display()
        )
    });
    if std::env::var(DBUS_SYSTEM_BUS_ADDRESS).ok() != no_system_bus {
        return Err(format!(
            "{DBUS_SYSTEM_BUS_ADDRESS} is not the private, absent system bus ({})",
            std::env::var(DBUS_SYSTEM_BUS_ADDRESS).unwrap_or_else(|_| "unset".into())
        ));
    }
    let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) else {
        return Err("XDG_RUNTIME_DIR is not set".into());
    };
    let runtime = PathBuf::from(runtime);
    let roots = private_roots_dir();
    let runtime_real = runtime.canonicalize().unwrap_or(runtime.clone());
    let roots_real = roots.canonicalize().unwrap_or(roots.clone());
    if !runtime_real.starts_with(&roots_real) {
        return Err(format!(
            "XDG_RUNTIME_DIR ({}) is not below {}",
            runtime.display(),
            roots.display()
        ));
    }
    Ok(())
}

/// The runtime directory of this process.
pub fn runtime_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default())
}

/// The private root of this group (the parent of the runtime directory).
pub fn private_root() -> PathBuf {
    runtime_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(runtime_dir)
}

/// The run id of this process (`HYPERWM_ACCEPTANCE_RUN`).
pub fn run_id() -> String {
    std::env::var(crate::procs::RUN_MARKER).unwrap_or_default()
}
