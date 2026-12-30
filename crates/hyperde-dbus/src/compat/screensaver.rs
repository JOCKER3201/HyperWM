// HyperWM: org.freedesktop.ScreenSaver as HyperDE
// answers it (data/compat/org.freedesktop.ScreenSaver.xml), from the
// interface's published method signatures (freedesktop.org idle inhibition).

//! `org.freedesktop.ScreenSaver`, answered by HyperDE.
//!
//! Served at [`PATH`] and [`LEGACY_PATH`] under [`BUS_NAME`]. `Inhibit` adds
//! an inhibitor with [`crate::InhibitFlags::IDLE`]; `Lock`, `GetActive`,
//! `SetActive`, `GetActiveTime` and `ActiveChanged` relay to the shell's
//! [`crate::screen_shield`]; `GetSessionIdleTime` and `SimulateUserActivity`
//! go to the shell's idle policy through the same interface
//! ([`crate::screen_shield::ScreenShieldProxyBlocking::get_session_idle_time`],
//! [`crate::screen_shield::ScreenShieldProxyBlocking::simulate_user_activity`]).

use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;

/// The bus name.
pub const BUS_NAME: &str = "org.freedesktop.ScreenSaver";
/// The object path.
pub const PATH: &str = "/org/freedesktop/ScreenSaver";
/// The second path some applications use.
pub const LEGACY_PATH: &str = "/ScreenSaver";
/// The interface.
pub const INTERFACE: &str = "org.freedesktop.ScreenSaver";

/// What HyperDE implements.
pub trait ScreenSaverHandler: Send + Sync + 'static {
    /// Adds an idle inhibitor for `caller`; returns its cookie (never 0).
    fn inhibit(
        &self,
        caller: Option<String>,
        application_name: String,
        reason_for_inhibit: String,
    ) -> fdo::Result<u32>;
    /// Removes an idle inhibitor of `caller`.
    fn uninhibit(&self, caller: Option<String>, cookie: u32) -> fdo::Result<()>;
    /// Locks the session (through the shell).
    fn lock(&self) -> fdo::Result<()>;
    /// Whether the screen saver is active (from the shell).
    fn get_active(&self) -> fdo::Result<bool>;
    /// Activates or deactivates the screen saver (through the shell).
    fn set_active(&self, active: bool) -> fdo::Result<bool>;
    /// Seconds the screen saver has been active (from the shell).
    fn get_active_time(&self) -> fdo::Result<u32>;
    /// Seconds since the last user activity.
    fn get_session_idle_time(&self) -> fdo::Result<u32>;
    /// Counts as user activity.
    fn simulate_user_activity(&self) -> fdo::Result<()>;
}

/// The served object: forwards to a [`ScreenSaverHandler`]. Serve one at
/// [`PATH`] and one at [`LEGACY_PATH`] (they may share the handler state).
pub struct ScreenSaverServer {
    handler: Box<dyn ScreenSaverHandler>,
}

impl ScreenSaverServer {
    /// Serves `handler`.
    pub fn new(handler: impl ScreenSaverHandler) -> ScreenSaverServer {
        ScreenSaverServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaverServer {
    /// Adds an idle inhibitor.
    #[zbus(out_args("cookie"))]
    fn inhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        application_name: String,
        reason_for_inhibit: String,
    ) -> fdo::Result<u32> {
        self.handler.inhibit(
            crate::sender_of(&header),
            application_name,
            reason_for_inhibit,
        )
    }

    /// Removes an idle inhibitor.
    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, #[zbus(header)] header: Header<'_>, cookie: u32) -> fdo::Result<()> {
        self.handler.uninhibit(crate::sender_of(&header), cookie)
    }

    /// Locks the session.
    fn lock(&self) -> fdo::Result<()> {
        self.handler.lock()
    }

    /// Whether the screen saver is active.
    #[zbus(out_args("active"))]
    fn get_active(&self) -> fdo::Result<bool> {
        self.handler.get_active()
    }

    /// Activates or deactivates the screen saver.
    #[zbus(out_args("honoured"))]
    fn set_active(&self, active: bool) -> fdo::Result<bool> {
        self.handler.set_active(active)
    }

    /// Seconds the screen saver has been active.
    #[zbus(out_args("seconds"))]
    fn get_active_time(&self) -> fdo::Result<u32> {
        self.handler.get_active_time()
    }

    /// Seconds since the last user activity.
    #[zbus(out_args("seconds"))]
    fn get_session_idle_time(&self) -> fdo::Result<u32> {
        self.handler.get_session_idle_time()
    }

    /// Counts as user activity.
    fn simulate_user_activity(&self) -> fdo::Result<()> {
        self.handler.simulate_user_activity()
    }

    /// The screen saver turned on or off.
    #[zbus(signal)]
    pub async fn active_changed(emitter: &SignalEmitter<'_>, active: bool) -> zbus::Result<()>;
}

/// The client side (as applications call it).
#[zbus::proxy(
    interface = "org.freedesktop.ScreenSaver",
    default_service = "org.freedesktop.ScreenSaver",
    default_path = "/org/freedesktop/ScreenSaver",
    gen_blocking = true
)]
pub trait ScreenSaver {
    /// Adds an idle inhibitor.
    fn inhibit(&self, application_name: &str, reason_for_inhibit: &str) -> zbus::Result<u32>;
    /// Removes an idle inhibitor.
    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, cookie: u32) -> zbus::Result<()>;
    /// Locks the session.
    fn lock(&self) -> zbus::Result<()>;
    /// Whether the screen saver is active.
    fn get_active(&self) -> zbus::Result<bool>;
    /// Activates or deactivates the screen saver.
    fn set_active(&self, active: bool) -> zbus::Result<bool>;
    /// Seconds the screen saver has been active.
    fn get_active_time(&self) -> zbus::Result<u32>;
    /// Seconds since the last user activity.
    fn get_session_idle_time(&self) -> zbus::Result<u32>;
    /// Counts as user activity.
    fn simulate_user_activity(&self) -> zbus::Result<()>;
    /// The screen saver turned on or off.
    #[zbus(signal)]
    fn active_changed(&self, active: bool) -> zbus::Result<()>;
}

/// Emits `ActiveChanged` at `path` ([`PATH`] or [`LEGACY_PATH`]) from a
/// blocking connection.
pub fn emit_active_changed(
    connection: &zbus::blocking::Connection,
    path: &str,
    active: bool,
) -> zbus::Result<()> {
    connection.emit_signal(None::<&str>, path, INTERFACE, "ActiveChanged", &(active,))
}
