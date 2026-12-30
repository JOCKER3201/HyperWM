// HyperWM: org.hyperde.AppState, served by HyperDE
// for apps built with HyperTK (docs/BACKGROUND.md sections 3.4, 3.7, 3.10 and
// 4): saved state as on Android, the two counters of macOS (unsaved changes as
// disableSuddenTermination, work in progress as NSProcessInfo activities), and
// Freezing and Thawed of the optional freezer ("Freeze background apps").
//
// Owner (fleet Picture and tools): unit hyperde-apps; docs/PICTURE.md.
// The introspection XML is data/org.hyperde.AppState.xml;
// tests/apps_introspection.rs keeps it equal to what `AppStateServer` serves.

//! `org.hyperde.AppState`: the state store and the counters of HyperTK apps.
//!
//! Served by HyperDE at [`crate::APP_STATE_PATH`] under
//! [`crate::SESSION_MANAGER_BUS_NAME`]. An app instance registers with its
//! app id and the instance token HyperDE passed it at launch (empty for a
//! first start; HyperDE then makes one). Signals carry the instance token;
//! an app acts only on its own.
//!
//! Signals (emitted by HyperDE): `StateRequested(s instance)` when the app
//! leaves for the background; `Freezing(s instance, u serial)` before the
//! optional freezer ("Freeze background apps") freezes it (the app answers with `AcknowledgeFreezing`
//! within 2 s, or HyperDE leaves it napped); `Thawed(s instance)` after.
//!
//! `Thaw(s app_id, u pid)` is the shell's: it thaws a frozen app before the
//! shell opens its tray menu or runs one of its notification actions, and
//! returns once the app runs again (docs/BACKGROUND.md section 3.10). The
//! app is named by its id, or, with an empty id, by one of its processes.
//!
//! HyperDE passes the instance token of an app it restarts after stopping
//! it in the environment variable [`INSTANCE_ENV`]; the app registers with
//! it and fetches its state with `Restore`.

use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;

use crate::{APP_STATE_INTERFACE, APP_STATE_PATH};

/// The environment variable that carries the instance token to an app
/// HyperDE starts again after the system stopped it.
pub const INSTANCE_ENV: &str = "HYPERDE_APP_INSTANCE";

/// What HyperDE implements. Methods run on zbus's executor thread.
pub trait AppStateHandler: Send + Sync + 'static {
    /// Registers an instance of `app_id` for `caller` (its unique bus name;
    /// the registration ends when it leaves the bus). Returns the instance
    /// token (the given one, or a new one when `instance` is empty).
    fn register(
        &self,
        caller: Option<String>,
        app_id: String,
        instance: String,
    ) -> fdo::Result<String>;

    /// Stores the app's newest state; `persist` keeps it across reboots
    /// (`$XDG_STATE_HOME/hyperde/app-state/`).
    fn push_state(
        &self,
        caller: Option<String>,
        instance: String,
        state: Vec<u8>,
        persist: bool,
    ) -> fdo::Result<()>;

    /// The state stored for an instance (empty when none).
    fn restore(&self, caller: Option<String>, instance: String) -> fdo::Result<Vec<u8>>;

    /// One more unsaved change in progress (macOS's
    /// `disableSuddenTermination`).
    fn disable_sudden_termination(
        &self,
        caller: Option<String>,
        instance: String,
    ) -> fdo::Result<()>;

    /// One unsaved change fewer (`enableSuddenTermination`).
    fn enable_sudden_termination(
        &self,
        caller: Option<String>,
        instance: String,
    ) -> fdo::Result<()>;

    /// Declares work in progress; returns its id.
    fn begin_activity(
        &self,
        caller: Option<String>,
        instance: String,
        reason: String,
    ) -> fdo::Result<u32>;

    /// Ends work in progress.
    fn end_activity(
        &self,
        caller: Option<String>,
        instance: String,
        activity: u32,
    ) -> fdo::Result<()>;

    /// The app stopped its timers and handed over its state: HyperDE may
    /// freeze it.
    fn acknowledge_freezing(
        &self,
        caller: Option<String>,
        instance: String,
        serial: u32,
    ) -> fdo::Result<()>;

    /// Thaws a frozen app (by id, or by one of its processes when `app_id`
    /// is empty) and returns once it runs; a running app answers at once.
    /// The default answers `NotSupported`.
    fn thaw(&self, caller: Option<String>, app_id: String, pid: u32) -> fdo::Result<()> {
        let _ = (caller, app_id, pid);
        Err(fdo::Error::NotSupported("Thaw".into()))
    }
}

/// The served object: forwards to an [`AppStateHandler`].
pub struct AppStateServer {
    handler: Box<dyn AppStateHandler>,
}

impl AppStateServer {
    /// Serves `handler`.
    pub fn new(handler: impl AppStateHandler) -> AppStateServer {
        AppStateServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.hyperde.AppState")]
impl AppStateServer {
    /// Registers an app instance.
    #[zbus(out_args("instance"))]
    fn register(
        &self,
        #[zbus(header)] header: Header<'_>,
        app_id: String,
        instance: String,
    ) -> fdo::Result<String> {
        self.handler
            .register(crate::sender_of(&header), app_id, instance)
    }

    /// Stores the app's newest state.
    fn push_state(
        &self,
        #[zbus(header)] header: Header<'_>,
        instance: String,
        state: Vec<u8>,
        persist: bool,
    ) -> fdo::Result<()> {
        self.handler
            .push_state(crate::sender_of(&header), instance, state, persist)
    }

    /// The stored state.
    #[zbus(out_args("state"))]
    fn restore(
        &self,
        #[zbus(header)] header: Header<'_>,
        instance: String,
    ) -> fdo::Result<Vec<u8>> {
        self.handler.restore(crate::sender_of(&header), instance)
    }

    /// One more unsaved change.
    fn disable_sudden_termination(
        &self,
        #[zbus(header)] header: Header<'_>,
        instance: String,
    ) -> fdo::Result<()> {
        self.handler
            .disable_sudden_termination(crate::sender_of(&header), instance)
    }

    /// One unsaved change fewer.
    fn enable_sudden_termination(
        &self,
        #[zbus(header)] header: Header<'_>,
        instance: String,
    ) -> fdo::Result<()> {
        self.handler
            .enable_sudden_termination(crate::sender_of(&header), instance)
    }

    /// Declares work in progress.
    #[zbus(out_args("activity"))]
    fn begin_activity(
        &self,
        #[zbus(header)] header: Header<'_>,
        instance: String,
        reason: String,
    ) -> fdo::Result<u32> {
        self.handler
            .begin_activity(crate::sender_of(&header), instance, reason)
    }

    /// Ends work in progress.
    fn end_activity(
        &self,
        #[zbus(header)] header: Header<'_>,
        instance: String,
        activity: u32,
    ) -> fdo::Result<()> {
        self.handler
            .end_activity(crate::sender_of(&header), instance, activity)
    }

    /// The app is ready to be frozen.
    fn acknowledge_freezing(
        &self,
        #[zbus(header)] header: Header<'_>,
        instance: String,
        serial: u32,
    ) -> fdo::Result<()> {
        self.handler
            .acknowledge_freezing(crate::sender_of(&header), instance, serial)
    }

    /// Thaws a frozen app.
    fn thaw(
        &self,
        #[zbus(header)] header: Header<'_>,
        app_id: String,
        pid: u32,
    ) -> fdo::Result<()> {
        self.handler.thaw(crate::sender_of(&header), app_id, pid)
    }

    /// HyperDE asks the app for its state.
    #[zbus(signal)]
    pub async fn state_requested(emitter: &SignalEmitter<'_>, instance: &str) -> zbus::Result<()>;

    /// HyperDE is about to freeze the app.
    #[zbus(signal)]
    pub async fn freezing(
        emitter: &SignalEmitter<'_>,
        instance: &str,
        serial: u32,
    ) -> zbus::Result<()>;

    /// The app was thawed.
    #[zbus(signal)]
    pub async fn thawed(emitter: &SignalEmitter<'_>, instance: &str) -> zbus::Result<()>;
}

/// The client side (the toolkit's state API, the shell's `Thaw`).
#[zbus::proxy(
    interface = "org.hyperde.AppState",
    default_service = "org.hyperde.SessionManager",
    default_path = "/org/hyperde/AppState",
    gen_blocking = true
)]
pub trait AppState {
    /// Registers an app instance; returns its token.
    fn register(&self, app_id: &str, instance: &str) -> zbus::Result<String>;
    /// Stores the app's newest state.
    fn push_state(&self, instance: &str, state: &[u8], persist: bool) -> zbus::Result<()>;
    /// The stored state (empty when none).
    fn restore(&self, instance: &str) -> zbus::Result<Vec<u8>>;
    /// One more unsaved change.
    fn disable_sudden_termination(&self, instance: &str) -> zbus::Result<()>;
    /// One unsaved change fewer.
    fn enable_sudden_termination(&self, instance: &str) -> zbus::Result<()>;
    /// Declares work in progress; returns its id.
    fn begin_activity(&self, instance: &str, reason: &str) -> zbus::Result<u32>;
    /// Ends work in progress.
    fn end_activity(&self, instance: &str, activity: u32) -> zbus::Result<()>;
    /// The app is ready to be frozen.
    fn acknowledge_freezing(&self, instance: &str, serial: u32) -> zbus::Result<()>;
    /// Thaws a frozen app.
    fn thaw(&self, app_id: &str, pid: u32) -> zbus::Result<()>;
    /// HyperDE asks the app for its state.
    #[zbus(signal)]
    fn state_requested(&self, instance: &str) -> zbus::Result<()>;
    /// HyperDE is about to freeze the app.
    #[zbus(signal)]
    fn freezing(&self, instance: &str, serial: u32) -> zbus::Result<()>;
    /// The app was thawed.
    #[zbus(signal)]
    fn thawed(&self, instance: &str) -> zbus::Result<()>;
}

/// Emits `StateRequested` from a blocking connection.
pub fn emit_state_requested(
    connection: &zbus::blocking::Connection,
    instance: &str,
) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        APP_STATE_PATH,
        APP_STATE_INTERFACE,
        "StateRequested",
        &(instance,),
    )
}

/// Emits `Freezing` from a blocking connection.
pub fn emit_freezing(
    connection: &zbus::blocking::Connection,
    instance: &str,
    serial: u32,
) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        APP_STATE_PATH,
        APP_STATE_INTERFACE,
        "Freezing",
        &(instance, serial),
    )
}

/// Emits `Thawed` from a blocking connection.
pub fn emit_thawed(connection: &zbus::blocking::Connection, instance: &str) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        APP_STATE_PATH,
        APP_STATE_INTERFACE,
        "Thawed",
        &(instance,),
    )
}
