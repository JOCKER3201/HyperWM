// HyperWM: org.hyperde.Apps, served by HyperDE
// (docs/BACKGROUND.md section 4, docs/PICTURE.md section "HyperDE").
// Android's and macOS's behaviour is the model; no code of
// AOSP, ksmserver, libSM or libICE is used.
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.
// The introspection XML is data/org.hyperde.Apps.xml; tests/apps_introspection.rs
// keeps it equal to what `AppsServer` serves.

//! `org.hyperde.Apps`: launching apps into cgroups of their own, the running
//! apps, force stop and the memory dialog's candidates.
//!
//! Served by HyperDE at [`crate::APPS_PATH`] under
//! [`crate::SESSION_MANAGER_BUS_NAME`]. Called by the shell's dock and app
//! drawer (`Launch`), HyperWM's `exec` while HyperDE runs
//! (`LaunchCommand`), and HyperTK's settings (the running apps and force
//! stop; the never-stop list itself is the `background.never_stop` setting of
//! `hyperde.lua`, which HyperDE reads).
//!
//! An app's entry is `(app_id, properties)`: `instance` (s), `pids` (au),
//! `background` (b: every window of it is in the background), `napped` (b),
//! `frozen` (b), `hypertk` (b: built with HyperTK, stopped and brought back
//! by the system), `never_stop` (b), `memory` (t: bytes charged to its
//! cgroup), `unsaved_changes` (b), `work_in_progress` (b), `last_used` (t:
//! `CLOCK_MONOTONIC` microseconds of its last window activity). New keys may
//! be added; readers ignore keys they do not know. HyperDE also sets
//! `spared` (b: spared from the processor cap, docs/BACKGROUND.md section
//! 3.5) and `stopped_by_system` (b: no process runs; the system stopped the
//! app and keeps its state, so starting it again restores it).
//!
//! # Launch options
//!
//! `Launch(desktop_id, activation_token, options)`: `action` (s: a desktop
//! action id, empty for the main Exec line), `uris` (as: files or URLs for
//! the field codes `%f %F %u %U`), `new_window` (b: always start a new
//! instance, the dock's "New window"; a desktop action always does),
//! `environment` (as: `KEY=VALUE` entries added to the child's
//! environment), `working_directory` (s).
//!
//! `LaunchCommand(command, activation_token, options)`: `environment` (as),
//! `working_directory` (s), `app_id` (s: the app the command starts, when
//! the caller knows it).
//!
//! The activation token reaches the child as `XDG_ACTIVATION_TOKEN` (and
//! `DESKTOP_STARTUP_ID`); an instance token of a HyperTK app stopped by the
//! system as [`crate::app_state::INSTANCE_ENV`].
//!
//! # Signals
//!
//! `AppsChanged()`: the running apps changed (an app started or ended, or
//! one of its properties changed); readers call `GetRunningApps` again.
//! `BackgroundEnabled` announces its changes with `PropertiesChanged`.

use std::collections::HashMap;

use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};

use crate::{APPS_INTERFACE, APPS_PATH};

/// One running app: its id and its properties (module documentation).
pub type AppEntry = (String, HashMap<String, OwnedValue>);

/// What HyperDE implements. Methods run on zbus's executor thread and must
/// not block for long.
pub trait AppsHandler: Send + Sync + 'static {
    /// Starts the app of a desktop entry in a leaf cgroup of its own, or
    /// brings its background windows back when it runs and its desktop entry
    /// does not ask for a new window (docs/BACKGROUND.md section 3.2).
    /// `activation_token` is an xdg-activation token or empty. Returns the
    /// process id (0 when an existing instance was brought back).
    fn launch(
        &self,
        caller: Option<String>,
        desktop_id: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32>;

    /// Runs a command line as HyperWM's `exec` does (`/bin/sh -c`), in a
    /// leaf cgroup of its own, with the activation token in its
    /// environment. Returns the process id.
    fn launch_command(
        &self,
        caller: Option<String>,
        command: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32>;

    /// The running apps.
    fn running_apps(&self) -> fdo::Result<Vec<AppEntry>>;

    /// Stops an app: thaws it, SIGTERM to its processes, `cgroup.kill`
    /// after the grace period (docs/BACKGROUND.md section 3.3).
    fn force_stop(&self, app_id: String) -> fdo::Result<()>;

    /// The apps the memory dialog offers, the one HyperDE would close first
    /// at the top (docs/BACKGROUND.md section 3.6, layer 4).
    fn memory_candidates(&self) -> fdo::Result<Vec<AppEntry>>;

    /// Whether the background state is on (zram is up;
    /// docs/BACKGROUND.md section 3.9).
    fn background_enabled(&self) -> bool;
}

/// The served object: forwards to an [`AppsHandler`].
pub struct AppsServer {
    handler: Box<dyn AppsHandler>,
}

impl AppsServer {
    /// Serves `handler`.
    pub fn new(handler: impl AppsHandler) -> AppsServer {
        AppsServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.hyperde.Apps")]
impl AppsServer {
    /// Starts the app of a desktop entry (or brings it back).
    #[zbus(out_args("pid"))]
    fn launch(
        &self,
        #[zbus(header)] header: Header<'_>,
        desktop_id: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        self.handler.launch(
            crate::sender_of(&header),
            desktop_id,
            activation_token,
            options,
        )
    }

    /// Runs a command line in a cgroup of its own.
    #[zbus(out_args("pid"))]
    fn launch_command(
        &self,
        #[zbus(header)] header: Header<'_>,
        command: String,
        activation_token: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<u32> {
        self.handler.launch_command(
            crate::sender_of(&header),
            command,
            activation_token,
            options,
        )
    }

    /// The running apps.
    #[zbus(out_args("apps"))]
    fn get_running_apps(&self) -> fdo::Result<Vec<AppEntry>> {
        self.handler.running_apps()
    }

    /// Stops an app (by app id, or by its `instance`).
    fn force_stop(&self, app_id: String) -> fdo::Result<()> {
        self.handler.force_stop(app_id)
    }

    /// The memory dialog's candidates, the first one at the top.
    #[zbus(out_args("apps"))]
    fn get_memory_candidates(&self) -> fdo::Result<Vec<AppEntry>> {
        self.handler.memory_candidates()
    }

    /// Whether the background state is on.
    #[zbus(property)]
    fn background_enabled(&self) -> bool {
        self.handler.background_enabled()
    }

    /// The running apps changed.
    #[zbus(signal)]
    pub async fn apps_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// The client side.
#[zbus::proxy(
    interface = "org.hyperde.Apps",
    default_service = "org.hyperde.SessionManager",
    default_path = "/org/hyperde/Apps",
    gen_blocking = true
)]
pub trait Apps {
    /// Starts the app of a desktop entry (module documentation for
    /// `options`); returns its process id, 0 when a running instance was
    /// brought back.
    fn launch(
        &self,
        desktop_id: &str,
        activation_token: &str,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<u32>;
    /// Runs a command line as HyperWM's `exec` does; returns its process id.
    fn launch_command(
        &self,
        command: &str,
        activation_token: &str,
        options: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<u32>;
    /// The running apps.
    fn get_running_apps(&self) -> zbus::Result<Vec<AppEntry>>;
    /// Stops an app.
    fn force_stop(&self, app_id: &str) -> zbus::Result<()>;
    /// The memory dialog's candidates.
    fn get_memory_candidates(&self) -> zbus::Result<Vec<AppEntry>>;
    /// Whether the background state is on.
    #[zbus(property)]
    fn background_enabled(&self) -> zbus::Result<bool>;
    /// The running apps changed.
    #[zbus(signal)]
    fn apps_changed(&self) -> zbus::Result<()>;
}

/// Emits `AppsChanged` from a blocking connection.
pub fn emit_apps_changed(connection: &zbus::blocking::Connection) -> zbus::Result<()> {
    connection.emit_signal(None::<&str>, APPS_PATH, APPS_INTERFACE, "AppsChanged", &())
}

/// Emits `PropertiesChanged` for `BackgroundEnabled` from a blocking
/// connection.
pub fn emit_background_enabled_changed(
    connection: &zbus::blocking::Connection,
    enabled: bool,
) -> zbus::Result<()> {
    let mut changed: HashMap<&str, Value<'_>> = HashMap::new();
    changed.insert("BackgroundEnabled", Value::from(enabled));
    connection.emit_signal(
        None::<&str>,
        APPS_PATH,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        &(APPS_INTERFACE, changed, Vec::<&str>::new()),
    )
}

/// The value of a string option (`None` when absent or of another type).
pub fn option_str(options: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    options
        .get(key)
        .and_then(|v| <&str>::try_from(&**v).ok().map(str::to_owned))
}

/// The value of a string-array option (empty when absent or of another
/// type).
pub fn option_strs(options: &HashMap<String, OwnedValue>, key: &str) -> Vec<String> {
    options
        .get(key)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Vec::<String>::try_from(v).ok())
        .unwrap_or_default()
}

/// The value of a boolean option (`false` when absent or of another type).
pub fn option_bool(options: &HashMap<String, OwnedValue>, key: &str) -> bool {
    options
        .get(key)
        .and_then(|v| bool::try_from(&**v).ok())
        .unwrap_or(false)
}
