// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The renderer's sync fd interface. The unit outputs of fleet Desktop wrote
// the interface (the frame scheduler and direct scanout hold
// `Up<dyn ISyncFdManager>`); the implementation is render::vulkan's `VkSync`
// (fleet Picture and tools, unit render-vulkan). Every unit
// may add items with fixed names and signatures; never change or remove
// an existing item.
//
// The data members of a sync fd manager live in `SyncFdManagerBase` (docs/CONVENTIONS.md, section 6). The descriptor lives behind a `Mut`, so it is reached through `with_fd` (a borrow for a closure) and `duplicate_fd` (a duplicate of the descriptor, its one use); `take_fd` moves the descriptor out.

use hyperwm_utils::memory::{Castable, Mut};
use hyperwm_utils::os::FileDescriptor;

/// The data members of `ISyncFdManager`.
#[derive(Default)]
pub struct SyncFdManagerBase {
    /// The fd.
    pub fd: Mut<FileDescriptor>,
    /// The valid.
    pub valid: Mut<bool>,
}

/// The isync fd manager.
pub trait ISyncFdManager: Castable {
    /// The embedded data members.
    fn sync_fd_manager_base(&self) -> &SyncFdManagerBase;

    /// Runs `f` on the descriptor. Not meant to be overridden.
    fn with_fd(&self, f: &mut dyn FnMut(&FileDescriptor)) {
        self.sync_fd_manager_base().fd.with(|fd| f(fd));
    }

    /// Duplicates the descriptor. Not meant to be overridden.
    fn duplicate_fd(&self) -> FileDescriptor {
        self.sync_fd_manager_base()
            .fd
            .with(|fd| fd.duplicate(libc::F_DUPFD_CLOEXEC))
    }

    /// Moves the descriptor out. Not meant to be overridden.
    fn take_fd(&self) -> FileDescriptor {
        self.sync_fd_manager_base().fd.take()
    }

    /// Whether this is valid.
    fn is_valid(&self) -> bool {
        i_sync_fd_manager_is_valid_base(self)
    }
}

/// The shared default body of `ISyncFdManager::is_valid`.
pub fn i_sync_fd_manager_is_valid_base(this: &(impl ISyncFdManager + ?Sized)) -> bool {
    let base = this.sync_fd_manager_base();
    base.valid.get() && base.fd.with(|fd| fd.is_valid())
}
