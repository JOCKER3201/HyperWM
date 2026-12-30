// HyperWM: org.freedesktop.PowerManagement.Inhibit as
// HyperDE answers it (data/compat/org.freedesktop.PowerManagement.Inhibit.xml),
// from the interface's published method signatures.

//! `org.freedesktop.PowerManagement.Inhibit`, answered by HyperDE.
//!
//! `Inhibit` adds an inhibitor with [`crate::InhibitFlags::SUSPEND`].

use zbus::fdo;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;

/// The bus name.
pub const BUS_NAME: &str = "org.freedesktop.PowerManagement";
/// The object path.
pub const PATH: &str = "/org/freedesktop/PowerManagement/Inhibit";
/// The interface.
pub const INTERFACE: &str = "org.freedesktop.PowerManagement.Inhibit";

/// What HyperDE implements.
pub trait PowerManagementInhibitHandler: Send + Sync + 'static {
    /// Adds a suspend inhibitor for `caller`; returns its cookie (never 0).
    fn inhibit(
        &self,
        caller: Option<String>,
        application: String,
        reason: String,
    ) -> fdo::Result<u32>;
    /// Removes a suspend inhibitor of `caller`.
    fn uninhibit(&self, caller: Option<String>, cookie: u32) -> fdo::Result<()>;
    /// Whether any suspend inhibitor exists.
    fn has_inhibit(&self) -> fdo::Result<bool>;
}

/// The served object: forwards to a [`PowerManagementInhibitHandler`].
pub struct PowerManagementInhibitServer {
    handler: Box<dyn PowerManagementInhibitHandler>,
}

impl PowerManagementInhibitServer {
    /// Serves `handler`.
    pub fn new(handler: impl PowerManagementInhibitHandler) -> PowerManagementInhibitServer {
        PowerManagementInhibitServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.freedesktop.PowerManagement.Inhibit")]
impl PowerManagementInhibitServer {
    /// Adds a suspend inhibitor.
    #[zbus(out_args("cookie"))]
    fn inhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        application: String,
        reason: String,
    ) -> fdo::Result<u32> {
        self.handler
            .inhibit(crate::sender_of(&header), application, reason)
    }

    /// Removes a suspend inhibitor.
    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, #[zbus(header)] header: Header<'_>, cookie: u32) -> fdo::Result<()> {
        self.handler.uninhibit(crate::sender_of(&header), cookie)
    }

    /// Whether any suspend inhibitor exists.
    #[zbus(out_args("has_inhibit"))]
    fn has_inhibit(&self) -> fdo::Result<bool> {
        self.handler.has_inhibit()
    }

    /// Whether any suspend inhibitor exists changed.
    #[zbus(signal)]
    pub async fn has_inhibit_changed(
        emitter: &SignalEmitter<'_>,
        has_inhibit: bool,
    ) -> zbus::Result<()>;
}

/// The client side (as applications call it).
#[zbus::proxy(
    interface = "org.freedesktop.PowerManagement.Inhibit",
    default_service = "org.freedesktop.PowerManagement",
    default_path = "/org/freedesktop/PowerManagement/Inhibit",
    gen_blocking = true
)]
pub trait PowerManagementInhibit {
    /// Adds a suspend inhibitor.
    fn inhibit(&self, application: &str, reason: &str) -> zbus::Result<u32>;
    /// Removes a suspend inhibitor.
    #[zbus(name = "UnInhibit")]
    fn un_inhibit(&self, cookie: u32) -> zbus::Result<()>;
    /// Whether any suspend inhibitor exists.
    fn has_inhibit(&self) -> zbus::Result<bool>;
    /// Whether any suspend inhibitor exists changed.
    #[zbus(signal)]
    fn has_inhibit_changed(&self, has_inhibit: bool) -> zbus::Result<()>;
}

/// Emits `HasInhibitChanged` from a blocking connection.
pub fn emit_has_inhibit_changed(
    connection: &zbus::blocking::Connection,
    has_inhibit: bool,
) -> zbus::Result<()> {
    connection.emit_signal(
        None::<&str>,
        PATH,
        INTERFACE,
        "HasInhibitChanged",
        &(has_inhibit,),
    )
}
