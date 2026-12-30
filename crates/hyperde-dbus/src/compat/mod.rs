// HyperWM: the inhibitor interfaces applications
// already call, which HyperDE answers (crate documentation, "Who serves
// what"). Each is written from its published method signatures; no code of
// the desktops that also implement them is used.

//! Interfaces applications already call, answered by HyperDE.
//!
//! - [`screensaver`] is `org.freedesktop.ScreenSaver` (idle inhibition and
//!   the screen saver state);
//! - [`power_management`] is `org.freedesktop.PowerManagement.Inhibit`
//!   (suspend inhibition);
//! - [`gnome_session`] holds the inhibitor methods of
//!   `org.gnome.SessionManager` (logout, user switch, suspend and idle
//!   inhibition from GTK).
//!
//! Every inhibitor from them joins HyperDE's one list
//! ([`crate::session_manager`]), with the source recorded in its object.

pub mod gnome_session;
pub mod power_management;
pub mod screensaver;
