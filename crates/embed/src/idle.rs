// HyperWM: idle notifications and inhibitors for the
// shell's idle policy (the role of ext-idle-notify-v1 and
// zwp_idle_inhibit_manager_v1, which HyperWM implements, inside the
// process).

//! Idle notifications and inhibitors.
//!
//! The idle policy (dimming, locking, display power, suspend) belongs to the
//! shell. The compositor measures inactivity and reports the timeouts the
//! shell registered ([`crate::Event::IdleTimeout`]); inhibitors of clients
//! (idle-inhibit protocol, the `idle_inhibit` window rule) and the
//! shell's own are listed in [`IdleState`]. Inhibitors the session manager
//! receives over D-Bus (`org.freedesktop.ScreenSaver` and the like) reach the
//! shell through HyperDE's D-Bus interface, not through this crate.

use std::time::Duration;

use crate::ids::{IdleTimeoutId, InhibitorId, WindowId};

/// What an inhibitor belongs to.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum InhibitorKind {
    /// A client's idle inhibitor on a surface.
    Client {
        /// The client's process id (0 when unknown).
        pid: i32,
        /// The window the surface belongs to, if any.
        window: Option<WindowId>,
        /// Whether the surface is visible (inhibitors of hidden surfaces do
        /// not count).
        visible: bool,
    },
    /// An `idle_inhibit` window rule.
    Rule {
        /// The window.
        window: WindowId,
        /// The rule's mode (`always`, `focus`, `fullscreen`).
        mode: String,
    },
    /// The shell's own inhibitor.
    Shell {
        /// The reason the shell gave.
        reason: String,
    },
}

/// An active inhibitor.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Inhibitor {
    /// The inhibitor.
    pub id: InhibitorId,
    /// What it belongs to.
    pub kind: InhibitorKind,
    /// Whether it currently inhibits.
    pub active: bool,
}

impl Inhibitor {
    /// An active inhibitor.
    pub fn new(id: InhibitorId, kind: InhibitorKind) -> Inhibitor {
        Inhibitor {
            id,
            kind,
            active: true,
        }
    }
}

/// The idle state.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct IdleState {
    /// Whether any active inhibitor exists.
    pub inhibited: bool,
    /// All inhibitors.
    pub inhibitors: Vec<Inhibitor>,
}

/// An idle timeout to register.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IdleTimeoutOptions {
    /// Inactivity after which the timeout fires.
    pub timeout: Duration,
    /// Whether active inhibitors hold the timeout back (as
    /// `get_idle_notification` does; `false` as
    /// `get_input_idle_notification`).
    pub respect_inhibitors: bool,
}

impl IdleTimeoutOptions {
    /// A timeout that respects inhibitors.
    pub fn new(timeout: Duration) -> IdleTimeoutOptions {
        IdleTimeoutOptions {
            timeout,
            respect_inhibitors: true,
        }
    }
}

/// The state of a registered timeout, reported with
/// [`crate::Event::IdleTimeout`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IdleTimeoutState {
    /// The timeout.
    pub id: IdleTimeoutId,
    /// `true`: the timeout elapsed; `false`: activity resumed.
    pub idle: bool,
}

impl IdleTimeoutState {
    /// The state of timeout `id`.
    pub fn new(id: IdleTimeoutId, idle: bool) -> IdleTimeoutState {
        IdleTimeoutState { id, idle }
    }
}
