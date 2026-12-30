// HyperWM: the session lock in process (the role of
// ext-session-lock-v1, for the shell).

//! The session lock.
//!
//! The shell locks with [`crate::Host::lock`] and draws its lock screen as
//! elements with [`crate::scene::Element::lock_screen`] set. While locked,
//! only those elements are drawn and receive input. The lock belongs to the
//! compositor, not to the shell object: a shell that panics while the session
//! is locked leaves it locked, the compositor draws its own locked screen
//! until the restarted shell (which finds [`LockState::Locked`] in its
//! snapshot) draws the lock screen again. Clients can still lock the session
//! through ext-session-lock-v1 when no shell holds the lock.
//!
//! A session started locked (`--locked`, `--locked-cmd`) with a shell that
//! has a lock screen ([`crate::ShellFeatures::lock_screen`]) is reported the
//! same way, as [`LockState::Locked`] by [`LockOwner::Shell`] with
//! `owner_gone` set: the compositor's own locked screen stands in until the
//! shell takes the lock with [`crate::Host::lock`].

/// Who holds the lock.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LockOwner {
    /// The shell.
    Shell,
    /// A client through ext-session-lock-v1.
    Client {
        /// The client's process id (0 when unknown).
        pid: i32,
    },
}

/// The state of the session lock.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LockState {
    /// Not locked.
    #[default]
    Unlocked,
    /// Locked.
    Locked {
        /// The holder.
        owner: LockOwner,
        /// Whether the holder's lock screen is gone (a crashed client or a
        /// shell being restarted) and the compositor draws its own locked
        /// screen.
        owner_gone: bool,
    },
}

impl LockState {
    /// Whether the session is locked.
    pub fn is_locked(self) -> bool {
        matches!(self, LockState::Locked { .. })
    }
}
