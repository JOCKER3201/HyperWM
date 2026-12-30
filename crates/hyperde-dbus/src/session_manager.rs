// HyperWM: org.hyperde.SessionManager, served by
// HyperDE (data/org.hyperde.SessionManager.xml).

//! `org.hyperde.SessionManager`: ending the session and inhibitors.
//!
//! HyperDE implements [`SessionManagerHandler`] and serves
//! [`SessionManagerServer`] at [`crate::SESSION_MANAGER_PATH`]; callers use
//! [`SessionManagerProxy`] or [`SessionManagerProxyBlocking`].

use std::collections::HashMap;

use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

use crate::{InhibitFlags, LogoutMode, SESSION_MANAGER_INTERFACE, SESSION_MANAGER_PATH};

/// What HyperDE implements. Methods run on zbus's executor thread and must
/// not block for long; errors go back to the caller.
pub trait SessionManagerHandler: Send + Sync + 'static {
    /// Ends the session (through the shell's dialog unless `mode` says
    /// otherwise).
    fn logout(&self, mode: LogoutMode) -> fdo::Result<()>;
    /// Powers off (through the dialog).
    fn shutdown(&self) -> fdo::Result<()>;
    /// Reboots (through the dialog).
    fn reboot(&self) -> fdo::Result<()>;
    /// Suspends (through the dialog only when inhibited).
    fn suspend(&self) -> fdo::Result<()>;
    /// Whether powering off is possible.
    fn can_shutdown(&self) -> fdo::Result<bool>;
    /// Whether rebooting is possible.
    fn can_reboot(&self) -> fdo::Result<bool>;
    /// Whether suspending is possible.
    fn can_suspend(&self) -> fdo::Result<bool>;
    /// Adds an inhibitor for `caller` (its unique bus name; the inhibitor
    /// ends when it leaves the bus) and returns its cookie (never 0).
    fn inhibit(
        &self,
        caller: Option<String>,
        app_id: String,
        reason: String,
        flags: InhibitFlags,
    ) -> fdo::Result<u32>;
    /// Removes an inhibitor.
    fn uninhibit(&self, caller: Option<String>, cookie: u32) -> fdo::Result<()>;
    /// Whether any inhibitor holds back one of `flags`.
    fn is_inhibited(&self, flags: InhibitFlags) -> fdo::Result<bool>;
    /// The inhibitor objects.
    fn inhibitors(&self) -> fdo::Result<Vec<OwnedObjectPath>>;
    /// The union of the inhibitors' flags.
    fn inhibited_actions(&self) -> u32;
    /// Whether the session runs (the shell and the services are up).
    fn running(&self) -> bool;
}

/// The served object: forwards to a [`SessionManagerHandler`].
pub struct SessionManagerServer {
    handler: Box<dyn SessionManagerHandler>,
}

impl SessionManagerServer {
    /// Serves `handler`.
    pub fn new(handler: impl SessionManagerHandler) -> SessionManagerServer {
        SessionManagerServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.hyperde.SessionManager")]
impl SessionManagerServer {
    /// Ends the session.
    fn logout(&self, mode: u32) -> fdo::Result<()> {
        let mode = LogoutMode::from_u32(mode)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown logout mode {mode}")))?;
        self.handler.logout(mode)
    }

    /// Powers off.
    fn shutdown(&self) -> fdo::Result<()> {
        self.handler.shutdown()
    }

    /// Reboots.
    fn reboot(&self) -> fdo::Result<()> {
        self.handler.reboot()
    }

    /// Suspends.
    fn suspend(&self) -> fdo::Result<()> {
        self.handler.suspend()
    }

    /// Whether powering off is possible.
    #[zbus(out_args("can"))]
    fn can_shutdown(&self) -> fdo::Result<bool> {
        self.handler.can_shutdown()
    }

    /// Whether rebooting is possible.
    #[zbus(out_args("can"))]
    fn can_reboot(&self) -> fdo::Result<bool> {
        self.handler.can_reboot()
    }

    /// Whether suspending is possible.
    #[zbus(out_args("can"))]
    fn can_suspend(&self) -> fdo::Result<bool> {
        self.handler.can_suspend()
    }

    /// Adds an inhibitor.
    #[zbus(out_args("cookie"))]
    fn inhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        app_id: String,
        reason: String,
        flags: u32,
    ) -> fdo::Result<u32> {
        self.handler.inhibit(
            crate::sender_of(&header),
            app_id,
            reason,
            InhibitFlags(flags),
        )
    }

    /// Removes an inhibitor.
    fn uninhibit(&self, #[zbus(header)] header: Header<'_>, cookie: u32) -> fdo::Result<()> {
        self.handler.uninhibit(crate::sender_of(&header), cookie)
    }

    /// Whether one of `flags` is inhibited.
    #[zbus(out_args("inhibited"))]
    fn is_inhibited(&self, flags: u32) -> fdo::Result<bool> {
        self.handler.is_inhibited(InhibitFlags(flags))
    }

    /// The inhibitor objects.
    #[zbus(out_args("inhibitors"))]
    fn get_inhibitors(&self) -> fdo::Result<Vec<OwnedObjectPath>> {
        self.handler.inhibitors()
    }

    /// The union of the inhibitors' flags.
    #[zbus(property)]
    fn inhibited_actions(&self) -> u32 {
        self.handler.inhibited_actions()
    }

    /// Whether the session runs.
    #[zbus(property)]
    fn running(&self) -> bool {
        self.handler.running()
    }

    /// An inhibitor was added.
    #[zbus(signal)]
    pub async fn inhibitor_added(
        emitter: &SignalEmitter<'_>,
        inhibitor: ObjectPath<'_>,
    ) -> zbus::Result<()>;

    /// An inhibitor was removed.
    #[zbus(signal)]
    pub async fn inhibitor_removed(
        emitter: &SignalEmitter<'_>,
        inhibitor: ObjectPath<'_>,
    ) -> zbus::Result<()>;
}

/// The client side.
#[zbus::proxy(
    interface = "org.hyperde.SessionManager",
    default_service = "org.hyperde.SessionManager",
    default_path = "/org/hyperde/SessionManager",
    gen_blocking = true
)]
pub trait SessionManager {
    /// Ends the session (`mode`: a [`LogoutMode`] value).
    fn logout(&self, mode: u32) -> zbus::Result<()>;
    /// Powers off.
    fn shutdown(&self) -> zbus::Result<()>;
    /// Reboots.
    fn reboot(&self) -> zbus::Result<()>;
    /// Suspends.
    fn suspend(&self) -> zbus::Result<()>;
    /// Whether powering off is possible.
    fn can_shutdown(&self) -> zbus::Result<bool>;
    /// Whether rebooting is possible.
    fn can_reboot(&self) -> zbus::Result<bool>;
    /// Whether suspending is possible.
    fn can_suspend(&self) -> zbus::Result<bool>;
    /// Adds an inhibitor (`flags`: [`InhibitFlags`] bits); returns its cookie.
    fn inhibit(&self, app_id: &str, reason: &str, flags: u32) -> zbus::Result<u32>;
    /// Removes an inhibitor.
    fn uninhibit(&self, cookie: u32) -> zbus::Result<()>;
    /// Whether one of `flags` is inhibited.
    fn is_inhibited(&self, flags: u32) -> zbus::Result<bool>;
    /// The inhibitor objects.
    fn get_inhibitors(&self) -> zbus::Result<Vec<OwnedObjectPath>>;
    /// The union of the inhibitors' flags.
    #[zbus(property)]
    fn inhibited_actions(&self) -> zbus::Result<u32>;
    /// Whether the session runs.
    #[zbus(property)]
    fn running(&self) -> zbus::Result<bool>;
    /// An inhibitor was added.
    #[zbus(signal)]
    fn inhibitor_added(&self, inhibitor: ObjectPath<'_>) -> zbus::Result<()>;
    /// An inhibitor was removed.
    #[zbus(signal)]
    fn inhibitor_removed(&self, inhibitor: ObjectPath<'_>) -> zbus::Result<()>;
}

/// Emits `InhibitorAdded` from a blocking connection.
pub fn emit_inhibitor_added(
    connection: &zbus::blocking::Connection,
    inhibitor: &ObjectPath<'_>,
) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        SESSION_MANAGER_PATH,
        SESSION_MANAGER_INTERFACE,
        "InhibitorAdded",
        &(inhibitor,),
    )
}

/// Emits `InhibitorRemoved` from a blocking connection.
pub fn emit_inhibitor_removed(
    connection: &zbus::blocking::Connection,
    inhibitor: &ObjectPath<'_>,
) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        SESSION_MANAGER_PATH,
        SESSION_MANAGER_INTERFACE,
        "InhibitorRemoved",
        &(inhibitor,),
    )
}

/// Emits `PropertiesChanged` for `InhibitedActions` from a blocking
/// connection.
pub fn emit_inhibited_actions_changed(
    connection: &zbus::blocking::Connection,
    inhibited_actions: u32,
) -> zbus::Result<()> {
    emit_property_changed(
        connection,
        "InhibitedActions",
        Value::from(inhibited_actions),
    )
}

/// Emits `PropertiesChanged` for `Running` from a blocking connection (the
/// session finished starting, or began to end).
pub fn emit_running_changed(
    connection: &zbus::blocking::Connection,
    running: bool,
) -> zbus::Result<()> {
    emit_property_changed(connection, "Running", Value::from(running))
}

/// `org.freedesktop.DBus.Properties.PropertiesChanged` for one property of
/// the session manager.
fn emit_property_changed(
    connection: &zbus::blocking::Connection,
    property: &str,
    value: Value<'_>,
) -> zbus::Result<()> {
    let mut changed: HashMap<&str, Value<'_>> = HashMap::new();
    changed.insert(property, value);
    connection.emit_signal(
        None::<&str>,
        SESSION_MANAGER_PATH,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        &(SESSION_MANAGER_INTERFACE, changed, Vec::<&str>::new()),
    )
}
