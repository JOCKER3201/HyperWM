// HyperDE's session (docs/ARCHITECTURE.md
// section 5). Translated from HyperDE's session script where it has behaviour
// (the `Service` state machine, `ctl`, logs, the environment, the exit codes);
// designed anew for the D-Bus activation environment without systemd, the
// portals and the accessibility bus, XDG autostart, logind's power actions,
// org.hyperde.SessionManager with the inhibitors and the compatibility
// interfaces, the end-session dialog and the power-off sequence with
// hyperde-apps (docs/BACKGROUND.md section 3.3).
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.
//
// The script's compositor-side jobs (tablet mode, automatic rotation
// with the accelerometer, workspaces per monitor) and its compositor
// configuration handling (the components' settings directories, the Lua
// configuration's skeleton, the base configuration's link, `hyperde shell`,
// `hyperde tablet`, `hyperde rotation`) are not here: HyperWM does the first
// (docs/DESKTOP.md section 4.10) and reads its configuration from hyperwm.lua,
// with HyperDE's packaged defaults for it, which replace HyperWM's standalone
// defaults in a HyperDE session (data/defaults/hyperde/hyperwm.lua,
// docs/CONFIG.md).

//! The session.
//!
//! Two modes ([`crate::config::Mode`]): HyperDE, whose required component is
//! hyper-shell (the compositor with the shell in its process, behind
//! HyperWM's crash watchdog: a compositor crash restarts the compositor and
//! the services keep running), and standalone HyperWM (no shell, the
//! compositor on its own).
//!
//! - [`manager`]: the session's loop;
//! - [`service`]: a supervised service;
//! - [`control`]: the control socket (`hyperde ctl`, `report-env`);
//! - [`env`]: the environment and the activation environment;
//! - [`dbus`]: HyperDE on the session bus, the shell's dialog, logind;
//! - [`inhibitors`]: the one list of inhibitors;
//! - [`autostart`]: XDG autostart;
//! - [`log`]: HyperDE's log;
//! - [`wake`]: waking the loop, signals.

pub mod autostart;
pub mod control;
pub mod dbus;
pub mod env;
pub mod inhibitors;
pub mod log;
pub mod manager;
pub mod service;
pub mod wake;

/// The bus name HyperDE owns on the session bus: it serves
/// `org.hyperde.SessionManager`, `org.hyperde.Apps` and
/// `org.hyperde.AppState` under it (hyperde-dbus).
pub const BUS_NAME: &str = hyperde_dbus::SESSION_MANAGER_BUS_NAME;

/// A directory for unit tests inside the target directory (its root, found
/// by its `CACHEDIR.TAG`, so that socket paths below it stay short), never
/// the system's temporary directory.
#[cfg(test)]
pub(crate) fn test_dir() -> std::path::PathBuf {
    let exe = std::env::current_exe().expect("the test executable's path");
    let root = exe
        .ancestors()
        .find(|dir| dir.join("CACHEDIR.TAG").is_file())
        .or_else(|| exe.parent())
        .expect("the target directory")
        .to_path_buf();
    let dir = root.join("hut");
    std::fs::create_dir_all(&dir).expect("the unit tests' directory");
    dir
}
