// HyperWM: the inhibitor subset of
// org.gnome.SessionManager as HyperDE answers it
// (data/compat/org.gnome.SessionManager.xml), from the published method
// signatures GTK calls (gtk_application_inhibit) and xdg-desktop-portal's
// gtk and gnome backends call. No gnome-session code or XML is used.

//! The inhibitor methods of `org.gnome.SessionManager`, answered by HyperDE.
//!
//! Only `Inhibit`, `Uninhibit` and `IsInhibited` are served; the flags are
//! [`crate::InhibitFlags`] bits as GTK sends them. The rest of
//! gnome-session's interface (session registration, logout requests) is not
//! offered: applications that call it get `UnknownMethod` and fall back as
//! they do outside GNOME.

use zbus::fdo;
use zbus::message::Header;

use crate::InhibitFlags;

/// The bus name.
pub const BUS_NAME: &str = "org.gnome.SessionManager";
/// The object path.
pub const PATH: &str = "/org/gnome/SessionManager";
/// The interface.
pub const INTERFACE: &str = "org.gnome.SessionManager";

/// What HyperDE implements.
pub trait GnomeSessionInhibitHandler: Send + Sync + 'static {
    /// Adds an inhibitor for `caller`; returns its cookie (never 0).
    /// `toplevel_xid` is an X11 window id or 0 and is only recorded.
    fn inhibit(
        &self,
        caller: Option<String>,
        app_id: String,
        toplevel_xid: u32,
        reason: String,
        flags: InhibitFlags,
    ) -> fdo::Result<u32>;
    /// Removes an inhibitor of `caller`.
    fn uninhibit(&self, caller: Option<String>, inhibit_cookie: u32) -> fdo::Result<()>;
    /// Whether one of `flags` is inhibited.
    fn is_inhibited(&self, flags: InhibitFlags) -> fdo::Result<bool>;
}

/// The served object: forwards to a [`GnomeSessionInhibitHandler`].
pub struct GnomeSessionInhibitServer {
    handler: Box<dyn GnomeSessionInhibitHandler>,
}

impl GnomeSessionInhibitServer {
    /// Serves `handler`.
    pub fn new(handler: impl GnomeSessionInhibitHandler) -> GnomeSessionInhibitServer {
        GnomeSessionInhibitServer {
            handler: Box::new(handler),
        }
    }
}

#[zbus::interface(name = "org.gnome.SessionManager")]
impl GnomeSessionInhibitServer {
    /// Adds an inhibitor.
    #[zbus(out_args("inhibit_cookie"))]
    fn inhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        app_id: String,
        toplevel_xid: u32,
        reason: String,
        flags: u32,
    ) -> fdo::Result<u32> {
        self.handler.inhibit(
            crate::sender_of(&header),
            app_id,
            toplevel_xid,
            reason,
            InhibitFlags(flags),
        )
    }

    /// Removes an inhibitor.
    fn uninhibit(
        &self,
        #[zbus(header)] header: Header<'_>,
        inhibit_cookie: u32,
    ) -> fdo::Result<()> {
        self.handler
            .uninhibit(crate::sender_of(&header), inhibit_cookie)
    }

    /// Whether one of `flags` is inhibited.
    #[zbus(out_args("is_inhibited"))]
    fn is_inhibited(&self, flags: u32) -> fdo::Result<bool> {
        self.handler.is_inhibited(InhibitFlags(flags))
    }
}

/// The client side (as GTK calls it).
#[zbus::proxy(
    interface = "org.gnome.SessionManager",
    default_service = "org.gnome.SessionManager",
    default_path = "/org/gnome/SessionManager",
    gen_blocking = true
)]
pub trait GnomeSessionInhibit {
    /// Adds an inhibitor.
    fn inhibit(
        &self,
        app_id: &str,
        toplevel_xid: u32,
        reason: &str,
        flags: u32,
    ) -> zbus::Result<u32>;
    /// Removes an inhibitor.
    fn uninhibit(&self, inhibit_cookie: u32) -> zbus::Result<()>;
    /// Whether one of `flags` is inhibited.
    fn is_inhibited(&self, flags: u32) -> zbus::Result<bool>;
}
