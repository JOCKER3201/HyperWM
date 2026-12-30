// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Contract (architect of the fleet Skeleton): the type and its signatures;
// owner: helpers.
//
// `drop_()` releases the sync point; it is not called `drop` because that is the prelude's function.

/*
    A helper (inspired by KDE's KWin) that will release the timeline point in the dtor
*/

use hyperwm_utils::memory::{Mut, Object, Sp};
use hyperwm_utils::os::file_descriptor::FileDescriptor;

use crate::helpers::drm;
use crate::helpers::sync::sync_timeline::SyncTimeline;
use crate::log;

/// Signals the timeline point in its destructor.
pub struct SyncReleaser {
    pub(crate) timeline: Mut<Sp<SyncTimeline>>,
    pub(crate) point: Mut<u64>,
    pub(crate) fd: Mut<FileDescriptor>,
}

impl Object for SyncReleaser {
    fn destructor(&self) {
        let timeline = self.timeline.get();
        if !timeline.valid() {
            log!(Err, "SyncReleaser destructing without a timeline");
            return;
        }

        if self.fd.with(|fd| fd.is_valid()) {
            let point = self.point.get();
            self.fd
                .with(|fd| timeline.import_from_sync_file_fd(point, fd));
        } else {
            timeline.signal(self.point.get());
        }
    }
}
hyperwm_utils::impl_castable!(SyncReleaser);

impl SyncReleaser {
    /// Creates a new instance.
    pub fn new(timeline: Sp<SyncTimeline>, point: u64) -> SyncReleaser {
        SyncReleaser {
            timeline: Mut::new(timeline),
            point: Mut::new(point),
            fd: Mut::new(FileDescriptor::new()),
        }
    }

    /// `drop`: drops the releaser, will never signal anymore.
    pub fn drop_(&self) {
        self.timeline.reset();
    }

    /// Wait for this sync_fd to signal before releasing.
    /// Returns false on failure, preserving the previous fence.
    pub fn add_sync_file_fd(&self, sync_fd: &FileDescriptor) -> bool {
        let fd = if self.fd.with(|fd| fd.is_valid()) {
            self.fd.with(|fd| drm::merge_fence(fd, sync_fd))
        } else {
            sync_fd.duplicate(libc::F_DUPFD_CLOEXEC)
        };
        if !fd.is_valid() {
            return false;
        }

        self.fd.set(fd);
        true
    }
}
