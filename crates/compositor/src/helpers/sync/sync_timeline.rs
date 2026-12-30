// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Contract (architect of the fleet Skeleton): the type and its signatures;
// owner: helpers, on hyperwm-drm's drmSyncobj API.
//
// The two constructors are `create` and `create_with_fd`; waiters are `Box<dyn FnOnce()>` (each is called once).
// libdrm's syncobj calls are hyperwm-drm's `drm_syncobj_*` (errors as `io::Error`); `ETIME` is the only "not signalled yet" error, as on Linux.
// The eventfd is rustix's `eventfd(0, EFD_CLOEXEC)`.
// A negative descriptor fails with EBADF before the call (`BorrowedFd` cannot hold -1); the kernel answers the same.

/*
    The synchronization timelines are based on the wlroots' ones, which
    are based on Vk timeline semaphores: https://www.khronos.org/blog/vulkan-timeline-semaphores
*/

use std::os::fd::{BorrowedFd, RawFd};

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use rustix::event::{EventfdFlags, eventfd};
use rustix::io::Errno;

use crate::compositor::G_COMPOSITOR;
use crate::log;
use crate::managers::event_loop::event_loop_manager::{G_EVENT_LOOP_MANAGER, ReadableWaiter};

/// A DRM syncobj timeline.
pub struct SyncTimeline {
    pub drm_fd: Mut<RawFd>,
    pub syncobj_fd: Mut<FileDescriptor>,
    pub handle: Mut<u32>,
    pub self_: Mut<Wp<SyncTimeline>>,
}

impl Object for SyncTimeline {
    fn destructor(&self) {
        if self.handle.get() == 0 {
            return;
        }

        let _ = borrow_fd(self.drm_fd.get())
            .and_then(|fd| hyperwm_drm::drm_syncobj_destroy(fd, self.handle.get()));
    }
}
hyperwm_utils::impl_castable!(SyncTimeline);

/// Borrows the raw descriptor handed to libdrm; a negative one fails as the
/// ioctl would, with EBADF.
fn borrow_fd<'a>(fd: RawFd) -> std::io::Result<BorrowedFd<'a>> {
    if fd < 0 {
        return Err(Errno::BADF.into());
    }
    // SAFETY: the DRM fd outlives the timelines made on it; a closed number
    // makes the ioctl fail with EBADF.
    Ok(unsafe { BorrowedFd::borrow_raw(fd) })
}

fn is_etime(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(Errno::TIME.raw_os_error())
}

impl SyncTimeline {
    /// Creates a new instance.
    fn new() -> SyncTimeline {
        SyncTimeline {
            drm_fd: Mut::new(-1),
            syncobj_fd: Mut::new(FileDescriptor::new()),
            handle: Mut::new(0),
            self_: Mut::new(Wp::null()),
        }
    }

    /// Creates a new instance.
    pub fn create(drm_fd: RawFd) -> Sp<SyncTimeline> {
        if !G_COMPOSITOR.pin().supports_drm_syncobj_timeline() {
            return Sp::null();
        }

        let timeline = make_shared(SyncTimeline::new());
        timeline.drm_fd.set(drm_fd);
        timeline.self_.set(timeline.downgrade());

        match borrow_fd(drm_fd).and_then(|fd| hyperwm_drm::drm_syncobj_create(fd, 0)) {
            Ok(handle) => timeline.handle.set(handle),
            Err(_) => {
                log!(Err, "SyncTimeline: failed to create a drm syncobj??");
                return Sp::null();
            }
        }

        timeline
    }

    /// Creates the with fd.
    pub fn create_with_fd(drm_fd: RawFd, drm_syncobj_fd: FileDescriptor) -> Sp<SyncTimeline> {
        if !G_COMPOSITOR.pin().supports_drm_syncobj_timeline() {
            return Sp::null();
        }

        let timeline = make_shared(SyncTimeline::new());
        timeline.drm_fd.set(drm_fd);
        timeline.syncobj_fd.set(drm_syncobj_fd);
        timeline.self_.set(timeline.downgrade());

        let syncobj_fd = timeline.syncobj_fd.with(|fd| fd.get());
        match borrow_fd(drm_fd)
            .and_then(|fd| hyperwm_drm::drm_syncobj_fd_to_handle(fd, borrow_fd(syncobj_fd)?))
        {
            Ok(handle) => timeline.handle.set(handle),
            Err(_) => {
                log!(
                    Err,
                    "SyncTimeline: failed to create a drm syncobj from fd??"
                );
                return Sp::null();
            }
        }

        timeline
    }

    /// `check`: whether the timeline point has been signaled; flags:
    /// DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT or
    /// DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE; `None` on failure.
    pub fn check(&self, point: u64, flags: u32) -> Option<bool> {
        let ret = borrow_fd(self.drm_fd.get()).and_then(|fd| {
            hyperwm_drm::drm_syncobj_timeline_wait(fd, &[self.handle.get()], &[point], 0, flags)
        });
        match ret {
            Ok(_) => Some(true),
            Err(e) if is_etime(&e) => Some(false),
            Err(_) => {
                log!(Err, "SyncTimeline::check: drmSyncobjTimelineWait failed");
                None
            }
        }
    }

    /// Adds the waiter.
    pub fn add_waiter(
        &self,
        waiter: Box<dyn FnOnce()>,
        point: u64,
        flags: u32,
    ) -> Wp<ReadableWaiter> {
        // any failure (incl. -EINVAL on an unmaterialized point) means "not signaled"
        let try_check = || {
            borrow_fd(self.drm_fd.get())
                .and_then(|fd| {
                    hyperwm_drm::drm_syncobj_timeline_wait(
                        fd,
                        &[self.handle.get()],
                        &[point],
                        0,
                        flags,
                    )
                })
                .is_ok()
        };

        // skip the eventfd + ioctl + poll + close dance if the point is already there
        if try_check() {
            waiter();
            return Wp::null();
        }

        let event_fd = match eventfd(0, EventfdFlags::CLOEXEC) {
            Ok(fd) => FileDescriptor::from(fd),
            Err(_) => FileDescriptor::new(),
        };

        if !event_fd.is_valid() {
            log!(
                Err,
                "SyncTimeline::add_waiter: failed to acquire an eventfd"
            );
            return Wp::null();
        }

        if borrow_fd(self.drm_fd.get())
            .and_then(|fd| {
                hyperwm_drm::drm_syncobj_eventfd(
                    fd,
                    self.handle.get(),
                    point,
                    borrow_fd(event_fd.get())?,
                    flags,
                )
            })
            .is_err()
        {
            log!(Err, "SyncTimeline::add_waiter: drmSyncobjEventfd failed");
            return Wp::null();
        }

        G_EVENT_LOOP_MANAGER.pin().do_on_readable(event_fd, waiter)
    }

    /// Exports the as sync file fd.
    pub fn export_as_sync_file_fd(&self, src: u64) -> FileDescriptor {
        let created = borrow_fd(self.drm_fd.get())
            .and_then(|fd| Ok((fd, hyperwm_drm::drm_syncobj_create(fd, 0)?)));
        let (drm_fd, sync_handle) = match created {
            Ok(h) => h,
            Err(_) => {
                log!(Err, "export_as_sync_file_fd: drmSyncobjCreate failed");
                return FileDescriptor::new();
            }
        };

        if hyperwm_drm::drm_syncobj_transfer(drm_fd, sync_handle, 0, self.handle.get(), src, 0)
            .is_err()
        {
            log!(Err, "export_as_sync_file_fd: drmSyncobjTransfer failed");
            let _ = hyperwm_drm::drm_syncobj_destroy(drm_fd, sync_handle);
            return FileDescriptor::new();
        }

        let sync = match hyperwm_drm::drm_syncobj_export_sync_file(drm_fd, sync_handle) {
            Ok(fd) => fd,
            Err(_) => {
                log!(
                    Err,
                    "export_as_sync_file_fd: drmSyncobjExportSyncFile failed"
                );
                let _ = hyperwm_drm::drm_syncobj_destroy(drm_fd, sync_handle);
                return FileDescriptor::new();
            }
        };

        let _ = hyperwm_drm::drm_syncobj_destroy(drm_fd, sync_handle);
        FileDescriptor::from(sync)
    }

    /// Imports the from sync file fd.
    pub fn import_from_sync_file_fd(&self, dst: u64, fd: &FileDescriptor) -> bool {
        let created = borrow_fd(self.drm_fd.get())
            .and_then(|fd| Ok((fd, hyperwm_drm::drm_syncobj_create(fd, 0)?)));
        let (drm_fd, sync_handle) = match created {
            Ok(h) => h,
            Err(_) => {
                log!(Err, "import_from_sync_file_fd: drmSyncobjCreate failed");
                return false;
            }
        };

        if borrow_fd(fd.get())
            .and_then(|sync_fd| {
                hyperwm_drm::drm_syncobj_import_sync_file(drm_fd, sync_handle, sync_fd)
            })
            .is_err()
        {
            log!(
                Err,
                "import_from_sync_file_fd: drmSyncobjImportSyncFile failed"
            );
            let _ = hyperwm_drm::drm_syncobj_destroy(drm_fd, sync_handle);
            return false;
        }

        if hyperwm_drm::drm_syncobj_transfer(drm_fd, self.handle.get(), dst, sync_handle, 0, 0)
            .is_err()
        {
            log!(Err, "import_from_sync_file_fd: drmSyncobjTransfer failed");
            let _ = hyperwm_drm::drm_syncobj_destroy(drm_fd, sync_handle);
            return false;
        }

        let _ = hyperwm_drm::drm_syncobj_destroy(drm_fd, sync_handle);
        true
    }

    /// `transfer`.
    pub fn transfer(&self, from: Sp<SyncTimeline>, from_point: u64, to_point: u64) -> bool {
        if self.drm_fd.get() != from.drm_fd.get() {
            log!(
                Err,
                "SyncTimeline::transfer: cannot transfer timelines between gpus, {} -> {}",
                from.drm_fd.get(),
                self.drm_fd.get()
            );
            return false;
        }

        if borrow_fd(self.drm_fd.get())
            .and_then(|fd| {
                hyperwm_drm::drm_syncobj_transfer(
                    fd,
                    self.handle.get(),
                    to_point,
                    from.handle.get(),
                    from_point,
                    0,
                )
            })
            .is_err()
        {
            log!(Err, "SyncTimeline::transfer: drmSyncobjTransfer failed");
            return false;
        }

        true
    }

    /// `signal`.
    pub fn signal(&self, point: u64) {
        if borrow_fd(self.drm_fd.get())
            .and_then(|fd| {
                hyperwm_drm::drm_syncobj_timeline_signal(fd, &[self.handle.get()], &[point])
            })
            .is_err()
        {
            log!(Err, "SyncTimeline::signal: drmSyncobjTimelineSignal failed");
        }
    }
}
