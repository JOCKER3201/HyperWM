// HyperWM: org.hyperde.Shell.EndSessionDialog,
// served by the shell (data/org.hyperde.Shell.EndSessionDialog.xml). The role
// is that of gnome-shell's end-session dialog; nothing of it is used.

//! `org.hyperde.Shell.EndSessionDialog`: the shell's confirmation dialog.
//!
//! The shell implements [`EndSessionDialogHandler`] and serves
//! [`EndSessionDialogServer`] at [`crate::END_SESSION_DIALOG_PATH`] under
//! [`crate::SHELL_BUS_NAME`]; it answers with the signals (the `emit_*`
//! functions here, or [`EndSessionDialogServer`]'s signal functions with an
//! async connection). HyperDE calls it with [`EndSessionDialogProxy`] or
//! [`EndSessionDialogProxyBlocking`].

use zbus::fdo;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedObjectPath;

use crate::{END_SESSION_DIALOG_INTERFACE, END_SESSION_DIALOG_PATH, EndSessionAction};

/// What the shell implements.
pub trait EndSessionDialogHandler: Send + Sync + 'static {
    /// Shows the dialog for `action`, counting down from
    /// `seconds_to_stay_open` (0: no countdown) and listing `inhibitors`
    /// (objects of [`crate::inhibitor`]). A second `open` replaces the
    /// dialog's content.
    fn open(
        &self,
        action: EndSessionAction,
        seconds_to_stay_open: u32,
        inhibitors: Vec<OwnedObjectPath>,
    ) -> fdo::Result<()>;

    /// Closes the dialog without an answer (`Closed` follows).
    fn close(&self) -> fdo::Result<()>;
}

/// The served object: forwards to an [`EndSessionDialogHandler`].
pub struct EndSessionDialogServer {
    handler: Box<dyn EndSessionDialogHandler>,
}

impl EndSessionDialogServer {
    /// Serves `handler`.
    pub fn new(handler: impl EndSessionDialogHandler) -> EndSessionDialogServer {
        EndSessionDialogServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.hyperde.Shell.EndSessionDialog")]
impl EndSessionDialogServer {
    /// Shows the dialog (`action`: an [`EndSessionAction`] value).
    fn open(
        &self,
        action: u32,
        seconds_to_stay_open: u32,
        inhibitors: Vec<OwnedObjectPath>,
    ) -> fdo::Result<()> {
        let action = EndSessionAction::from_u32(action)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown action {action}")))?;
        self.handler.open(action, seconds_to_stay_open, inhibitors)
    }

    /// Closes the dialog.
    fn close(&self) -> fdo::Result<()> {
        self.handler.close()
    }

    /// The user confirmed logging out.
    #[zbus(signal)]
    pub async fn confirmed_logout(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// The user confirmed powering off.
    #[zbus(signal)]
    pub async fn confirmed_shutdown(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// The user confirmed rebooting.
    #[zbus(signal)]
    pub async fn confirmed_reboot(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// The user confirmed suspending.
    #[zbus(signal)]
    pub async fn confirmed_suspend(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// The user cancelled.
    #[zbus(signal)]
    pub async fn canceled(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// The dialog went away.
    #[zbus(signal)]
    pub async fn closed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// The client side.
#[zbus::proxy(
    interface = "org.hyperde.Shell.EndSessionDialog",
    default_service = "org.hyperde.Shell",
    default_path = "/org/hyperde/Shell/EndSessionDialog",
    gen_blocking = true
)]
pub trait EndSessionDialog {
    /// Shows the dialog.
    fn open(
        &self,
        action: u32,
        seconds_to_stay_open: u32,
        inhibitors: &[OwnedObjectPath],
    ) -> zbus::Result<()>;
    /// Closes the dialog.
    fn close(&self) -> zbus::Result<()>;
    /// The user confirmed logging out.
    #[zbus(signal)]
    fn confirmed_logout(&self) -> zbus::Result<()>;
    /// The user confirmed powering off.
    #[zbus(signal)]
    fn confirmed_shutdown(&self) -> zbus::Result<()>;
    /// The user confirmed rebooting.
    #[zbus(signal)]
    fn confirmed_reboot(&self) -> zbus::Result<()>;
    /// The user confirmed suspending.
    #[zbus(signal)]
    fn confirmed_suspend(&self) -> zbus::Result<()>;
    /// The user cancelled.
    #[zbus(signal)]
    fn canceled(&self) -> zbus::Result<()>;
    /// The dialog went away.
    #[zbus(signal)]
    fn closed(&self) -> zbus::Result<()>;
}

/// The signals of the dialog, for [`emit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DialogSignal {
    /// `ConfirmedLogout`.
    ConfirmedLogout,
    /// `ConfirmedShutdown`.
    ConfirmedShutdown,
    /// `ConfirmedReboot`.
    ConfirmedReboot,
    /// `ConfirmedSuspend`.
    ConfirmedSuspend,
    /// `Canceled`.
    Canceled,
    /// `Closed`.
    Closed,
}

impl DialogSignal {
    /// The signal's member name.
    pub fn member(self) -> &'static str {
        match self {
            DialogSignal::ConfirmedLogout => "ConfirmedLogout",
            DialogSignal::ConfirmedShutdown => "ConfirmedShutdown",
            DialogSignal::ConfirmedReboot => "ConfirmedReboot",
            DialogSignal::ConfirmedSuspend => "ConfirmedSuspend",
            DialogSignal::Canceled => "Canceled",
            DialogSignal::Closed => "Closed",
        }
    }

    /// The confirmation signal of an action.
    pub fn confirmed(action: EndSessionAction) -> DialogSignal {
        match action {
            EndSessionAction::Logout => DialogSignal::ConfirmedLogout,
            EndSessionAction::Shutdown => DialogSignal::ConfirmedShutdown,
            EndSessionAction::Reboot => DialogSignal::ConfirmedReboot,
            EndSessionAction::Suspend => DialogSignal::ConfirmedSuspend,
        }
    }
}

/// Emits one of the dialog's signals from a blocking connection.
pub fn emit(connection: &zbus::blocking::Connection, signal: DialogSignal) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        END_SESSION_DIALOG_PATH,
        END_SESSION_DIALOG_INTERFACE,
        signal.member(),
        &(),
    )
}
