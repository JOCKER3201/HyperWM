// HyperWM: org.hyperde.Shell.MemoryDialog, served by
// the shell (HyperTK's fleet 4) and called by HyperDE before it closes an app
// that is not built with HyperTK (docs/BACKGROUND.md section 3.6, layer 4).
//
// Owner (fleet Picture and tools): unit hyperde-apps (the definitions, the
// proxy HyperDE calls and the XML); the shell's side is HyperTK's.
// The introspection XML is data/org.hyperde.Shell.MemoryDialog.xml;
// tests/apps_introspection.rs keeps it equal to what `MemoryDialogServer`
// serves.

//! `org.hyperde.Shell.MemoryDialog`: the dialog that asks before an app is
//! closed for memory.
//!
//! `Open(a(sa{sv}) candidates, u serial)` shows the dialog with the app
//! HyperDE would close first (the first candidate, with its memory use) and
//! the buttons Close, Not now and Choose another (which lists the
//! candidates); `Close()` takes it down. Signals: `Chosen(u serial, s
//! app_id)` (the user agreed to close that app), `NotNow(u serial)`,
//! `Closed(u serial)`.
//!
//! The shell implements [`MemoryDialogHandler`] and serves
//! [`MemoryDialogServer`] at [`crate::MEMORY_DIALOG_PATH`] under
//! [`crate::SHELL_BUS_NAME`]; it answers with the signals ([`emit`]).
//! HyperDE calls it with [`MemoryDialogProxy`] or
//! [`MemoryDialogProxyBlocking`]. A second `Open` replaces the dialog's
//! content and serial. `Closed` follows every dialog that went away, after
//! `Chosen` or `NotNow` when the user answered; a `Closed` without an
//! answer counts as Not now. Without a shell on the bus nothing is closed:
//! HyperDE never closes such an app without the user's yes.

use zbus::fdo;
use zbus::object_server::SignalEmitter;

use crate::apps::AppEntry;
use crate::{MEMORY_DIALOG_INTERFACE, MEMORY_DIALOG_PATH};

/// What the shell implements (on zbus's executor thread; it passes the
/// request to the compositor's thread, as the end-session dialog does).
pub trait MemoryDialogHandler: Send + Sync + 'static {
    /// Shows the dialog.
    fn open(&self, candidates: Vec<AppEntry>, serial: u32) -> fdo::Result<()>;
    /// Takes the dialog down.
    fn close(&self) -> fdo::Result<()>;
}

/// The served object: forwards to a [`MemoryDialogHandler`].
pub struct MemoryDialogServer {
    handler: Box<dyn MemoryDialogHandler>,
}

impl MemoryDialogServer {
    /// Serves `handler`.
    pub fn new(handler: impl MemoryDialogHandler) -> MemoryDialogServer {
        MemoryDialogServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.hyperde.Shell.MemoryDialog")]
impl MemoryDialogServer {
    /// Shows the dialog.
    fn open(&self, candidates: Vec<AppEntry>, serial: u32) -> fdo::Result<()> {
        self.handler.open(candidates, serial)
    }

    /// Takes the dialog down.
    fn close(&self) -> fdo::Result<()> {
        self.handler.close()
    }

    /// The user agreed to close `app_id`.
    #[zbus(signal)]
    pub async fn chosen(emitter: &SignalEmitter<'_>, serial: u32, app_id: &str)
    -> zbus::Result<()>;

    /// The user chose Not now.
    #[zbus(signal)]
    pub async fn not_now(emitter: &SignalEmitter<'_>, serial: u32) -> zbus::Result<()>;

    /// The dialog went away.
    #[zbus(signal)]
    pub async fn closed(emitter: &SignalEmitter<'_>, serial: u32) -> zbus::Result<()>;
}

/// The client side.
#[zbus::proxy(
    interface = "org.hyperde.Shell.MemoryDialog",
    default_service = "org.hyperde.Shell",
    default_path = "/org/hyperde/Shell/MemoryDialog",
    gen_blocking = true
)]
pub trait MemoryDialog {
    /// Shows the dialog.
    fn open(&self, candidates: &[AppEntry], serial: u32) -> zbus::Result<()>;
    /// Takes the dialog down.
    fn close(&self) -> zbus::Result<()>;
    /// The user agreed to close `app_id`.
    #[zbus(signal)]
    fn chosen(&self, serial: u32, app_id: &str) -> zbus::Result<()>;
    /// The user chose Not now.
    #[zbus(signal)]
    fn not_now(&self, serial: u32) -> zbus::Result<()>;
    /// The dialog went away.
    #[zbus(signal)]
    fn closed(&self, serial: u32) -> zbus::Result<()>;
}

/// The answers of the dialog, for [`emit`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MemoryDialogSignal {
    /// `Chosen(serial, app_id)`.
    Chosen(u32, String),
    /// `NotNow(serial)`.
    NotNow(u32),
    /// `Closed(serial)`.
    Closed(u32),
}

/// Emits one of the dialog's signals from a blocking connection.
pub fn emit(
    connection: &zbus::blocking::Connection,
    signal: &MemoryDialogSignal,
) -> zbus::Result<()> {
    match signal {
        MemoryDialogSignal::Chosen(serial, app_id) => connection.emit_signal(
            None::<&str>,
            MEMORY_DIALOG_PATH,
            MEMORY_DIALOG_INTERFACE,
            "Chosen",
            &(*serial, app_id.as_str()),
        ),
        MemoryDialogSignal::NotNow(serial) => connection.emit_signal(
            None::<&str>,
            MEMORY_DIALOG_PATH,
            MEMORY_DIALOG_INTERFACE,
            "NotNow",
            &(*serial,),
        ),
        MemoryDialogSignal::Closed(serial) => connection.emit_signal(
            None::<&str>,
            MEMORY_DIALOG_PATH,
            MEMORY_DIALOG_INTERFACE,
            "Closed",
            &(*serial,),
        ),
    }
}
