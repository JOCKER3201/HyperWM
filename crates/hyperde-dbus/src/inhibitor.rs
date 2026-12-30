// HyperWM: org.hyperde.SessionManager.Inhibitor,
// one object per inhibitor, served by HyperDE
// (data/org.hyperde.SessionManager.Inhibitor.xml).

//! `org.hyperde.SessionManager.Inhibitor`: one inhibitor.

use zbus::zvariant::OwnedObjectPath;

use crate::{InhibitFlags, InhibitorSource};

/// An inhibitor, served at [`crate::inhibitor_path`] of its cookie. Its
/// properties never change; HyperDE removes the object when the inhibitor
/// ends.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InhibitorObject {
    /// The application's id (`firefox`, `org.gnome.Nautilus`).
    pub app_id: String,
    /// Why it inhibits, for the user.
    pub reason: String,
    /// What it holds back.
    pub flags: InhibitFlags,
    /// Which interface it came through.
    pub source: InhibitorSource,
    /// The caller's process id (0 when unknown).
    pub pid: u32,
}

#[zbus::interface(name = "org.hyperde.SessionManager.Inhibitor")]
impl InhibitorObject {
    /// The application's id.
    #[zbus(property)]
    fn app_id(&self) -> String {
        self.app_id.clone()
    }

    /// Why it inhibits.
    #[zbus(property)]
    fn reason(&self) -> String {
        self.reason.clone()
    }

    /// What it holds back ([`InhibitFlags`] bits).
    #[zbus(property)]
    fn flags(&self) -> u32 {
        self.flags.0
    }

    /// Which interface it came through ([`InhibitorSource::as_str`]).
    #[zbus(property)]
    fn source(&self) -> String {
        self.source.as_str().to_owned()
    }

    /// The caller's process id (0 when unknown).
    #[zbus(property)]
    fn pid(&self) -> u32 {
        self.pid
    }
}

/// The client side of an inhibitor object.
#[zbus::proxy(
    interface = "org.hyperde.SessionManager.Inhibitor",
    default_service = "org.hyperde.SessionManager",
    gen_blocking = true
)]
pub trait Inhibitor {
    /// The application's id.
    #[zbus(property)]
    fn app_id(&self) -> zbus::Result<String>;
    /// Why it inhibits.
    #[zbus(property)]
    fn reason(&self) -> zbus::Result<String>;
    /// What it holds back.
    #[zbus(property)]
    fn flags(&self) -> zbus::Result<u32>;
    /// Which interface it came through.
    #[zbus(property)]
    fn source(&self) -> zbus::Result<String>;
    /// The caller's process id.
    #[zbus(property)]
    fn pid(&self) -> zbus::Result<u32>;
}

/// The object path of an inhibitor as an owned path.
pub fn path(cookie: u32) -> OwnedObjectPath {
    OwnedObjectPath::try_from(crate::inhibitor_path(cookie))
        .expect("inhibitor paths are valid object paths")
}
