// HyperWM: the D-Bus interface between HyperDE, the
// session manager, and hyper-shell (docs/ARCHITECTURE.md, section 5). The
// roles follow GNOME's division (gnome-session offers logout, shutdown and
// inhibitors and asks gnome-shell's end-session dialog for confirmation);
// the interfaces, names and XML are written for HyperDE and no code or XML of
// gnome-session or gnome-shell (GPL) is used. The application-facing
// interfaces in `compat` are written from their published method signatures.

//! The D-Bus interface between HyperDE and the shell.
//!
//! # Who serves what
//!
//! | Bus name | Object | Interface | Served by | Called by |
//! |---|---|---|---|---|
//! | `org.hyperde.SessionManager` | `/org/hyperde/SessionManager` | [`session_manager`] `org.hyperde.SessionManager` | HyperDE | the shell (power menu), `hyperde ctl`, the settings application |
//! | `org.hyperde.SessionManager` | `/org/hyperde/SessionManager/Inhibitor<N>` | [`inhibitor`] `org.hyperde.SessionManager.Inhibitor` | HyperDE | the shell (lists inhibitors in its dialog) |
//! | `org.hyperde.Shell` | `/org/hyperde/Shell/EndSessionDialog` | [`end_session_dialog`] `org.hyperde.Shell.EndSessionDialog` | the shell | HyperDE |
//! | `org.hyperde.Shell` | `/org/hyperde/Shell/ScreenShield` | [`screen_shield`] `org.hyperde.Shell.ScreenShield` | the shell | HyperDE (to answer `org.freedesktop.ScreenSaver`) |
//! | `org.freedesktop.ScreenSaver` | `/org/freedesktop/ScreenSaver`, `/ScreenSaver` | [`compat::screensaver`] | HyperDE | browsers, video players, SDL, xdg-desktop-portal-gtk |
//! | `org.freedesktop.PowerManagement` | `/org/freedesktop/PowerManagement/Inhibit` | [`compat::power_management`] | HyperDE | older media players and KDE-era applications |
//! | `org.gnome.SessionManager` | `/org/gnome/SessionManager` | [`compat::gnome_session`] (inhibitor subset) | HyperDE | GTK 3 and 4 (`gtk_application_inhibit`), xdg-desktop-portal-gtk and -gnome |
//! | `org.hyperde.SessionManager` | `/org/hyperde/Apps` | [`apps`] `org.hyperde.Apps` | HyperDE | the shell's dock and app drawer, HyperWM's `exec`, the settings |
//! | `org.hyperde.SessionManager` | `/org/hyperde/AppState` | [`app_state`] `org.hyperde.AppState` | HyperDE | apps built with HyperTK |
//! | `org.hyperde.Shell` | `/org/hyperde/Shell/MemoryDialog` | [`memory_dialog`] `org.hyperde.Shell.MemoryDialog` | the shell | HyperDE |
//! | `org.hyperde.Memory1` (system bus) | `/org/hyperde/Memory1` | [`memory`] `org.hyperde.Memory1` | `hyperde-zram` (root) | HyperDE, the settings' Memory page |
//!
//! Not answered here: logind's own inhibitors (`org.freedesktop.login1`,
//! answered by logind or elogind; HyperDE and the shell read them), the
//! Wayland idle-inhibit protocol (answered by the compositor and reported to
//! the shell through hyperwm-embed), and `org.freedesktop.portal.Inhibit`
//! (answered by xdg-desktop-portal, whose gtk backend calls the interfaces
//! HyperDE answers above).
//!
//! # The end-session flow
//!
//! 1. Someone asks HyperDE to end the session
//!    ([`session_manager::SessionManagerProxyBlocking::logout`],
//!    `shutdown`, `reboot`, `suspend`).
//! 2. Unless the mode skips confirmation, HyperDE calls the shell's
//!    `EndSessionDialog.Open(action, seconds, inhibitors)`; the shell shows
//!    the dialog with the inhibitors (their objects' properties) and a
//!    countdown.
//! 3. The shell emits `ConfirmedLogout` / `ConfirmedShutdown` /
//!    `ConfirmedReboot` / `ConfirmedSuspend` when the user confirms or the
//!    countdown ends without inhibitors, `Canceled` when the user cancels,
//!    and `Closed` when the dialog goes away.
//! 4. On confirmation HyperDE ends the session (and asks logind to power
//!    off, reboot or suspend).
//!
//! Without a shell on the bus (no owner of [`SHELL_BUS_NAME`]: the
//! standalone HyperWM session entry, or a shell that is restarting), no
//! dialog can be shown: HyperDE ends the session right away when no
//! inhibitor holds the action back, and otherwise answers the request with
//! an error, as it does when the dialog is cancelled; [`LogoutMode::Force`]
//! ignores inhibitors as always. The relayed `org.freedesktop.ScreenSaver`
//! methods answer an error then (`GetActive` answers `false`).
//!
//! # Threads
//!
//! zbus calls every handler trait's methods on its executor thread, never on
//! the caller's own thread; that is why the traits are `Send + Sync`. The
//! embedded shell runs on the compositor's thread, so its handlers
//! ([`end_session_dialog::EndSessionDialogHandler`],
//! [`screen_shield::ScreenShieldHandler`]) pass the request to that thread
//! (and wait for the answer where the method returns one) instead of
//! touching the shell's state directly. No handler blocks for long: a method
//! call that waits for the user (the dialog) returns at once, and the answer
//! comes as a signal.
//!
//! # Inhibitors
//!
//! HyperDE keeps one list of inhibitors from every source: its own
//! `Inhibit` method, `org.freedesktop.ScreenSaver.Inhibit` (flag
//! [`InhibitFlags::IDLE`]), `org.freedesktop.PowerManagement.Inhibit.Inhibit`
//! ([`InhibitFlags::SUSPEND`]) and `org.gnome.SessionManager.Inhibit` (its
//! flags as given). An inhibitor ends with `Uninhibit` or when its caller
//! leaves the bus. The union of their flags is the `InhibitedActions`
//! property; the shell's idle policy reads [`InhibitFlags::IDLE`] from it.

pub mod app_state;
pub mod apps;
pub mod compat;
pub mod end_session_dialog;
pub mod inhibitor;
pub mod memory;
pub mod memory_dialog;
pub mod screen_shield;
pub mod session_manager;
pub mod xml;

pub use zbus;

/// HyperDE's bus name.
pub const SESSION_MANAGER_BUS_NAME: &str = "org.hyperde.SessionManager";
/// HyperDE's session manager object.
pub const SESSION_MANAGER_PATH: &str = "/org/hyperde/SessionManager";
/// HyperDE's session manager interface.
pub const SESSION_MANAGER_INTERFACE: &str = "org.hyperde.SessionManager";
/// Prefix of inhibitor objects (`/org/hyperde/SessionManager/Inhibitor7`).
pub const INHIBITOR_PATH_PREFIX: &str = "/org/hyperde/SessionManager/Inhibitor";
/// The inhibitor interface.
pub const INHIBITOR_INTERFACE: &str = "org.hyperde.SessionManager.Inhibitor";

/// The shell's bus name.
pub const SHELL_BUS_NAME: &str = "org.hyperde.Shell";
/// The shell's end-session dialog object.
pub const END_SESSION_DIALOG_PATH: &str = "/org/hyperde/Shell/EndSessionDialog";
/// The end-session dialog interface.
pub const END_SESSION_DIALOG_INTERFACE: &str = "org.hyperde.Shell.EndSessionDialog";
/// The shell's screen shield object.
pub const SCREEN_SHIELD_PATH: &str = "/org/hyperde/Shell/ScreenShield";
/// The screen shield interface.
pub const SCREEN_SHIELD_INTERFACE: &str = "org.hyperde.Shell.ScreenShield";

// Added by fleet Picture and tools' architect (docs/PICTURE.md, sections
// "HyperDE" and "Contract 1.5, hyperwm-vulkan and hyperde-dbus additions"):
// the interfaces of background apps and zram.

/// HyperDE's apps object (under [`SESSION_MANAGER_BUS_NAME`]).
pub const APPS_PATH: &str = "/org/hyperde/Apps";
/// The apps interface ([`apps`]).
pub const APPS_INTERFACE: &str = "org.hyperde.Apps";
/// HyperDE's app state object (under [`SESSION_MANAGER_BUS_NAME`]).
pub const APP_STATE_PATH: &str = "/org/hyperde/AppState";
/// The app state interface ([`app_state`]).
pub const APP_STATE_INTERFACE: &str = "org.hyperde.AppState";
/// The zram helper's bus name, on the system bus ([`memory`]).
pub const MEMORY_BUS_NAME: &str = "org.hyperde.Memory1";
/// The zram helper's object.
pub const MEMORY_PATH: &str = "/org/hyperde/Memory1";
/// The zram helper's interface.
pub const MEMORY_INTERFACE: &str = "org.hyperde.Memory1";
/// The polkit action that authorises the zram helper's writes.
pub const MEMORY_POLKIT_ACTION: &str = "org.hyperde.memory.configure";
/// The shell's memory dialog object (under [`SHELL_BUS_NAME`]).
pub const MEMORY_DIALOG_PATH: &str = "/org/hyperde/Shell/MemoryDialog";
/// The memory dialog interface ([`memory_dialog`]).
pub const MEMORY_DIALOG_INTERFACE: &str = "org.hyperde.Shell.MemoryDialog";

/// The path of the inhibitor with `cookie`.
pub fn inhibitor_path(cookie: u32) -> String {
    format!("{INHIBITOR_PATH_PREFIX}{cookie}")
}

/// What an inhibitor holds back (a bit set; the values are the ones GTK's
/// `GtkApplicationInhibitFlags` uses, so the GNOME compatibility interface
/// passes them through unchanged).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct InhibitFlags(pub u32);

impl InhibitFlags {
    /// Nothing.
    pub const NONE: InhibitFlags = InhibitFlags(0);
    /// Logging out (and shutting down, rebooting).
    pub const LOGOUT: InhibitFlags = InhibitFlags(1);
    /// Switching the user.
    pub const SWITCH_USER: InhibitFlags = InhibitFlags(2);
    /// Suspending.
    pub const SUSPEND: InhibitFlags = InhibitFlags(4);
    /// Going idle (screen saver, dimming, locking, display power off).
    pub const IDLE: InhibitFlags = InhibitFlags(8);
    /// Every flag.
    pub const ALL: InhibitFlags = InhibitFlags(15);

    /// Whether any flag of `other` is set.
    pub fn intersects(self, other: InhibitFlags) -> bool {
        self.0 & other.0 != 0
    }

    /// Whether every flag of `other` is set.
    pub fn contains(self, other: InhibitFlags) -> bool {
        self.0 & other.0 == other.0
    }

    /// The union.
    pub fn union(self, other: InhibitFlags) -> InhibitFlags {
        InhibitFlags(self.0 | other.0)
    }
}

/// How `Logout` proceeds.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LogoutMode {
    /// Ask the shell's end-session dialog first.
    #[default]
    Normal = 0,
    /// No dialog, unless inhibitors exist.
    NoConfirmation = 1,
    /// No dialog, inhibitors are ignored.
    Force = 2,
}

impl LogoutMode {
    /// The mode for a wire value (`None` for unknown values).
    pub fn from_u32(value: u32) -> Option<LogoutMode> {
        match value {
            0 => Some(LogoutMode::Normal),
            1 => Some(LogoutMode::NoConfirmation),
            2 => Some(LogoutMode::Force),
            _ => None,
        }
    }
}

/// What the end-session dialog asks to confirm.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EndSessionAction {
    /// Log out.
    #[default]
    Logout = 0,
    /// Power off.
    Shutdown = 1,
    /// Reboot.
    Reboot = 2,
    /// Suspend.
    Suspend = 3,
}

impl EndSessionAction {
    /// The action for a wire value (`None` for unknown values).
    pub fn from_u32(value: u32) -> Option<EndSessionAction> {
        match value {
            0 => Some(EndSessionAction::Logout),
            1 => Some(EndSessionAction::Shutdown),
            2 => Some(EndSessionAction::Reboot),
            3 => Some(EndSessionAction::Suspend),
            _ => None,
        }
    }
}

/// Where an inhibitor came from (the `Source` property of an inhibitor).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InhibitorSource {
    /// `org.hyperde.SessionManager.Inhibit`.
    #[default]
    SessionManager,
    /// `org.freedesktop.ScreenSaver.Inhibit`.
    ScreenSaver,
    /// `org.freedesktop.PowerManagement.Inhibit.Inhibit`.
    PowerManagement,
    /// `org.gnome.SessionManager.Inhibit`.
    GnomeSession,
}

impl InhibitorSource {
    /// The value of the `Source` property.
    pub fn as_str(self) -> &'static str {
        match self {
            InhibitorSource::SessionManager => "session-manager",
            InhibitorSource::ScreenSaver => "screensaver",
            InhibitorSource::PowerManagement => "power-management",
            InhibitorSource::GnomeSession => "gnome-session",
        }
    }

    /// The source for a property value.
    pub fn parse(value: &str) -> Option<InhibitorSource> {
        match value {
            "session-manager" => Some(InhibitorSource::SessionManager),
            "screensaver" => Some(InhibitorSource::ScreenSaver),
            "power-management" => Some(InhibitorSource::PowerManagement),
            "gnome-session" => Some(InhibitorSource::GnomeSession),
            _ => None,
        }
    }
}

/// The unique bus name of a method call's sender, if any.
pub(crate) fn sender_of(header: &zbus::message::Header<'_>) -> Option<String> {
    header.sender().map(|s| s.as_str().to_owned())
}
