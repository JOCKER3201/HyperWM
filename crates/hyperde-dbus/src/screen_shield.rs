// HyperWM: org.hyperde.Shell.ScreenShield, served by
// the shell (data/org.hyperde.Shell.ScreenShield.xml). HyperDE answers
// org.freedesktop.ScreenSaver's Lock, GetActive, SetActive, GetActiveTime,
// GetSessionIdleTime, SimulateUserActivity and ActiveChanged by relaying to
// it, since the lock screen, the screen saver and the idle policy belong to
// the shell (which learns the idle time from the compositor through
// hyperwm-embed).

//! `org.hyperde.Shell.ScreenShield`: the shell's lock screen and screen saver.

use zbus::fdo;
use zbus::object_server::SignalEmitter;

use crate::{SCREEN_SHIELD_INTERFACE, SCREEN_SHIELD_PATH};

/// What the shell implements.
pub trait ScreenShieldHandler: Send + Sync + 'static {
    /// Locks the session now.
    fn lock(&self) -> fdo::Result<()>;
    /// Whether the screen saver (or the lock screen) is active.
    fn get_active(&self) -> fdo::Result<bool>;
    /// Activates or deactivates the screen saver; returns whether the
    /// request was honoured.
    fn set_active(&self, active: bool) -> fdo::Result<bool>;
    /// Seconds the screen saver has been active (0 when inactive).
    fn get_active_time(&self) -> fdo::Result<u32>;
    /// Seconds since the last user activity (the idle time the shell's idle
    /// policy measures). The default answers `NotSupported`.
    fn get_session_idle_time(&self) -> fdo::Result<u32> {
        Err(fdo::Error::NotSupported("GetSessionIdleTime".into()))
    }
    /// Counts as user activity: the idle policy starts over and an active
    /// screen saver (not the lock) goes away. The default answers
    /// `NotSupported`.
    fn simulate_user_activity(&self) -> fdo::Result<()> {
        Err(fdo::Error::NotSupported("SimulateUserActivity".into()))
    }
}

/// The served object: forwards to a [`ScreenShieldHandler`].
pub struct ScreenShieldServer {
    handler: Box<dyn ScreenShieldHandler>,
}

impl ScreenShieldServer {
    /// Serves `handler`.
    pub fn new(handler: impl ScreenShieldHandler) -> ScreenShieldServer {
        ScreenShieldServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.hyperde.Shell.ScreenShield")]
impl ScreenShieldServer {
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

/// The client side.
#[zbus::proxy(
    interface = "org.hyperde.Shell.ScreenShield",
    default_service = "org.hyperde.Shell",
    default_path = "/org/hyperde/Shell/ScreenShield",
    gen_blocking = true
)]
pub trait ScreenShield {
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

/// Emits `ActiveChanged` from a blocking connection.
pub fn emit_active_changed(
    connection: &zbus::blocking::Connection,
    active: bool,
) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        SCREEN_SHIELD_PATH,
        SCREEN_SHIELD_INTERFACE,
        "ActiveChanged",
        &(active,),
    )
}
