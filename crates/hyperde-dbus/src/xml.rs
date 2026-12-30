// HyperWM: the introspection XML of every interface
// of this crate, as committed in data/ (the reference for implementations in
// other languages and for D-Bus tooling; a test keeps it equal to what the
// zbus definitions serve).

//! The introspection XML of every interface.

/// `org.hyperde.SessionManager`.
pub const SESSION_MANAGER: &str = include_str!("../data/org.hyperde.SessionManager.xml");
/// `org.hyperde.SessionManager.Inhibitor`.
pub const INHIBITOR: &str = include_str!("../data/org.hyperde.SessionManager.Inhibitor.xml");
/// `org.hyperde.Shell.EndSessionDialog`.
pub const END_SESSION_DIALOG: &str = include_str!("../data/org.hyperde.Shell.EndSessionDialog.xml");
/// `org.hyperde.Shell.ScreenShield`.
pub const SCREEN_SHIELD: &str = include_str!("../data/org.hyperde.Shell.ScreenShield.xml");
/// `org.freedesktop.ScreenSaver` (as HyperDE answers it).
pub const COMPAT_SCREENSAVER: &str = include_str!("../data/compat/org.freedesktop.ScreenSaver.xml");
/// `org.freedesktop.PowerManagement.Inhibit` (as HyperDE answers it).
pub const COMPAT_POWER_MANAGEMENT: &str =
    include_str!("../data/compat/org.freedesktop.PowerManagement.Inhibit.xml");
/// The inhibitor subset of `org.gnome.SessionManager` HyperDE answers.
pub const COMPAT_GNOME_SESSION: &str = include_str!("../data/compat/org.gnome.SessionManager.xml");

/// `org.hyperde.Memory1` (served by `hyperde-zram` on the system bus).
pub const MEMORY: &str = include_str!("../data/org.hyperde.Memory1.xml");

/// `org.hyperde.Apps` (served by HyperDE).
pub const APPS: &str = include_str!("../data/org.hyperde.Apps.xml");
/// `org.hyperde.AppState` (served by HyperDE).
pub const APP_STATE: &str = include_str!("../data/org.hyperde.AppState.xml");
/// `org.hyperde.Shell.MemoryDialog` (served by the shell).
pub const MEMORY_DIALOG: &str = include_str!("../data/org.hyperde.Shell.MemoryDialog.xml");

/// Every interface: (interface name, XML).
pub const ALL: &[(&str, &str)] = &[
    ("org.hyperde.SessionManager", SESSION_MANAGER),
    ("org.hyperde.SessionManager.Inhibitor", INHIBITOR),
    ("org.hyperde.Shell.EndSessionDialog", END_SESSION_DIALOG),
    ("org.hyperde.Shell.ScreenShield", SCREEN_SHIELD),
    ("org.freedesktop.ScreenSaver", COMPAT_SCREENSAVER),
    (
        "org.freedesktop.PowerManagement.Inhibit",
        COMPAT_POWER_MANAGEMENT,
    ),
    ("org.gnome.SessionManager", COMPAT_GNOME_SESSION),
    ("org.hyperde.Memory1", MEMORY),
    ("org.hyperde.Apps", APPS),
    ("org.hyperde.AppState", APP_STATE),
    ("org.hyperde.Shell.MemoryDialog", MEMORY_DIALOG),
];
