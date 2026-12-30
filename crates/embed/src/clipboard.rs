// HyperWM: the clipboard and the primary selection
// as the shell sees them (the data device, primary selection and
// data control protocols keep the same state).

//! The clipboard and the primary selection.

use std::os::fd::OwnedFd;

/// Which selection.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SelectionKind {
    /// The clipboard (`wl_data_device`).
    #[default]
    Clipboard,
    /// The primary selection (`zwp_primary_selection_v1`).
    Primary,
}

/// Who owns a selection.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SelectionOwner {
    /// A client with this process id (0 when unknown).
    Client {
        /// Process id.
        pid: i32,
    },
    /// The shell.
    Shell,
}

/// The current content of a selection.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionInfo {
    /// Which selection.
    pub kind: SelectionKind,
    /// The MIME types it is offered in.
    pub mime_types: Vec<String>,
    /// Its owner.
    pub owner: SelectionOwner,
}

impl SelectionInfo {
    /// The content of `kind` in `mime_types`, owned by `owner`.
    pub fn new(
        kind: SelectionKind,
        mime_types: Vec<String>,
        owner: SelectionOwner,
    ) -> SelectionInfo {
        SelectionInfo {
            kind,
            mime_types,
            owner,
        }
    }
}

/// A selection the shell offers, set with [`crate::Host::set_selection`].
pub trait SelectionSource {
    /// The MIME types offered.
    fn mime_types(&self) -> Vec<String>;

    /// Writes the content in `mime_type` to `fd` and closes it (the reading
    /// client waits for end of file). Called on the compositor's thread; a
    /// large transfer should move the fd to a thread of the shell's own.
    fn send(&self, mime_type: &str, fd: OwnedFd);

    /// The selection was replaced; no further `send` follows.
    fn cancelled(&self) {}
}
