// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM (vulkan-interop): a DRM syncobj timeline on hyperwm-drm's
// drmSyncobj* functions, the primitive explicit synchronisation wraps. The
// sequences of export_sync_file, import_sync_file, transfer, check and signal
// are those of a sync timeline.

//! DRM syncobj timelines and sync_file interop.
//!
//! A timeline syncobj carries one fence per point. Clients of
//! `wp_linux_drm_syncobj_manager_v1` hand over syncobj fds
//! ([`DrmSyncobjTimeline::import`]); the compositor moves fences between
//! points and sync_files (KMS `IN_FENCE_FD`/`OUT_FENCE_PTR`, Vulkan binary
//! semaphores) and waits for points without blocking through an eventfd.
//!
//! Whether a device has syncobjs at all is its capability
//! ([`SyncobjSupport::query`], [`DrmSyncobjTimeline::supported`]), which
//! the DRM backend reads before it offers explicit sync.

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::time::Duration;

use hyperwm_drm::{
    DRM_CAP_SYNCOBJ, DRM_CAP_SYNCOBJ_TIMELINE, DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE,
    DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT, drm_get_cap, drm_syncobj_create, drm_syncobj_destroy,
    drm_syncobj_eventfd, drm_syncobj_export_sync_file, drm_syncobj_fd_to_handle,
    drm_syncobj_handle_to_fd, drm_syncobj_import_sync_file, drm_syncobj_query,
    drm_syncobj_timeline_signal, drm_syncobj_timeline_wait, drm_syncobj_transfer,
};
use rustix::io::Errno;

fn errno_is(e: &io::Error, errno: Errno) -> bool {
    e.raw_os_error() == Some(errno.raw_os_error())
}

/// An absolute CLOCK_MONOTONIC deadline in nanoseconds as syncobj waits
/// take it (`i64::MAX`: forever).
fn deadline_nsec(timeout: Option<Duration>) -> i64 {
    let Some(timeout) = timeout else {
        return i64::MAX;
    };
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let now_ns = now.tv_sec as i128 * 1_000_000_000 + now.tv_nsec as i128;
    (now_ns + timeout.as_nanos() as i128).min(i64::MAX as i128) as i64
}

/// A syncobj handle destroyed on drop (the temporaries of a timeline operation).
struct TempSyncobj<'a> {
    fd: BorrowedFd<'a>,
    handle: u32,
}

impl<'a> TempSyncobj<'a> {
    fn create(fd: BorrowedFd<'a>) -> io::Result<TempSyncobj<'a>> {
        Ok(TempSyncobj {
            fd,
            handle: drm_syncobj_create(fd, 0)?,
        })
    }
}

impl Drop for TempSyncobj<'_> {
    fn drop(&mut self) {
        let _ = drm_syncobj_destroy(self.fd, self.handle);
    }
}

/// The syncobjs a DRM device offers (`DRM_CAP_SYNCOBJ`,
/// `DRM_CAP_SYNCOBJ_TIMELINE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SyncobjSupport {
    /// Binary syncobjs (`DRM_CAP_SYNCOBJ`).
    pub binary: bool,
    /// Timeline syncobjs (`DRM_CAP_SYNCOBJ_TIMELINE`), which
    /// [`DrmSyncobjTimeline`] and `wp_linux_drm_syncobj_v1` need.
    pub timeline: bool,
}

impl SyncobjSupport {
    /// Asks the device behind `drm_fd` (`drmGetCap`, which render nodes
    /// answer too). A capability the device does not report, or an fd that
    /// is no DRM device, counts as missing.
    pub fn query(drm_fd: BorrowedFd<'_>) -> SyncobjSupport {
        let cap = |capability| drm_get_cap(drm_fd, capability).is_ok_and(|value| value != 0);
        SyncobjSupport {
            binary: cap(DRM_CAP_SYNCOBJ),
            timeline: cap(DRM_CAP_SYNCOBJ_TIMELINE),
        }
    }
}

/// A timeline syncobj on a DRM device fd.
pub struct DrmSyncobjTimeline {
    drm_fd: OwnedFd,
    /// The fd number the caller passed; `transfer` refuses timelines of other
    /// fds, as the timeline compares the DRM fd.
    source_fd: RawFd,
    handle: u32,
}

impl std::fmt::Debug for DrmSyncobjTimeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrmSyncobjTimeline")
            .field("source_fd", &self.source_fd)
            .field("handle", &self.handle)
            .finish()
    }
}

impl DrmSyncobjTimeline {
    /// Whether the device behind `drm_fd` has timeline syncobjs
    /// ([`SyncobjSupport::timeline`]).
    pub fn supported(drm_fd: BorrowedFd<'_>) -> bool {
        SyncobjSupport::query(drm_fd).timeline
    }

    /// A new timeline syncobj on `drm_fd` (the fd is duplicated).
    pub fn create(drm_fd: BorrowedFd<'_>) -> std::io::Result<DrmSyncobjTimeline> {
        let handle = drm_syncobj_create(drm_fd, 0)?;
        let owned = match drm_fd.try_clone_to_owned() {
            Ok(fd) => fd,
            Err(e) => {
                let _ = drm_syncobj_destroy(drm_fd, handle);
                return Err(e);
            }
        };
        Ok(DrmSyncobjTimeline {
            drm_fd: owned,
            source_fd: drm_fd.as_raw_fd(),
            handle,
        })
    }

    /// Imports a syncobj fd (from `wp_linux_drm_syncobj_manager_v1`, or a
    /// [`crate::TimelineSemaphore::export_syncobj`] fd); the syncobj fd is not kept.
    pub fn import(
        drm_fd: BorrowedFd<'_>,
        syncobj_fd: BorrowedFd<'_>,
    ) -> std::io::Result<DrmSyncobjTimeline> {
        let handle = drm_syncobj_fd_to_handle(drm_fd, syncobj_fd)?;
        let owned = match drm_fd.try_clone_to_owned() {
            Ok(fd) => fd,
            Err(e) => {
                let _ = drm_syncobj_destroy(drm_fd, handle);
                return Err(e);
            }
        };
        Ok(DrmSyncobjTimeline {
            drm_fd: owned,
            source_fd: drm_fd.as_raw_fd(),
            handle,
        })
    }

    /// The syncobj handle.
    pub fn handle(&self) -> u32 {
        self.handle
    }

    /// The device fd (a duplicate of the one given at creation).
    pub fn drm_fd(&self) -> BorrowedFd<'_> {
        self.drm_fd.as_fd()
    }

    /// The syncobj as an fd (`drmSyncobjHandleToFD`), for
    /// `wp_linux_drm_syncobj_manager_v1.import_timeline` or
    /// [`crate::TimelineSemaphore::import_syncobj`].
    pub fn export(&self) -> std::io::Result<OwnedFd> {
        drm_syncobj_handle_to_fd(&self.drm_fd, self.handle)
    }

    /// Whether `point` has signalled (or, with `wait_available`, has a fence)
    /// (a timeline wait with a zero timeout; `ETIME` is `false`, other errors
    /// are errors).
    pub fn check(&self, point: u64, wait_available: bool) -> std::io::Result<bool> {
        let flags = if wait_available {
            DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE
        } else {
            0
        };
        match drm_syncobj_timeline_wait(&self.drm_fd, &[self.handle], &[point], 0, flags) {
            Ok(_) => Ok(true),
            Err(e) if errno_is(&e, Errno::TIME) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Waits for `point` until `timeout` (`None`: forever); `false` on
    /// timeout. A point without a fence yet is waited for until one is
    /// submitted (`DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT`).
    pub fn wait(&self, point: u64, timeout: Option<Duration>) -> std::io::Result<bool> {
        let deadline = deadline_nsec(timeout);
        loop {
            match drm_syncobj_timeline_wait(
                &self.drm_fd,
                &[self.handle],
                &[point],
                deadline,
                DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT,
            ) {
                Ok(_) => return Ok(true),
                Err(e) if errno_is(&e, Errno::TIME) => return Ok(false),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// An eventfd that becomes readable when `point` signals (or has a fence).
    pub fn eventfd(&self, point: u64, wait_available: bool) -> std::io::Result<OwnedFd> {
        let event = rustix::event::eventfd(0, rustix::event::EventfdFlags::CLOEXEC)?;
        let flags = if wait_available {
            DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE
        } else {
            0
        };
        drm_syncobj_eventfd(&self.drm_fd, self.handle, point, &event, flags)?;
        Ok(event)
    }

    /// The fence at `point` as a sync_file (`exportAsSyncFileFD`: transfer to
    /// a temporary binary syncobj, export it).
    pub fn export_sync_file(&self, point: u64) -> std::io::Result<OwnedFd> {
        let fd = self.drm_fd.as_fd();
        let temp = TempSyncobj::create(fd)?;
        drm_syncobj_transfer(fd, temp.handle, 0, self.handle, point, 0)?;
        drm_syncobj_export_sync_file(fd, temp.handle)
    }

    /// Attaches a sync_file's fence at `point` (`importFromSyncFileFD`:
    /// import into a temporary binary syncobj, transfer to the point).
    pub fn import_sync_file(&self, point: u64, sync_file: BorrowedFd<'_>) -> std::io::Result<()> {
        let fd = self.drm_fd.as_fd();
        let temp = TempSyncobj::create(fd)?;
        drm_syncobj_import_sync_file(fd, temp.handle, sync_file)?;
        drm_syncobj_transfer(fd, self.handle, point, temp.handle, 0, 0)
    }

    /// Copies the fence at `from_point` of `from` to `to_point` of this
    /// timeline (both must live on the same fd).
    pub fn transfer(
        &self,
        from: &DrmSyncobjTimeline,
        from_point: u64,
        to_point: u64,
    ) -> std::io::Result<()> {
        if self.source_fd != from.source_fd {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "cannot transfer timelines between gpus, {} -> {}",
                    from.source_fd, self.source_fd
                ),
            ));
        }
        drm_syncobj_transfer(
            &self.drm_fd,
            self.handle,
            to_point,
            from.handle,
            from_point,
            0,
        )
    }

    /// Signals `point` from the CPU.
    pub fn signal(&self, point: u64) -> std::io::Result<()> {
        drm_syncobj_timeline_signal(&self.drm_fd, &[self.handle], &[point])
    }

    /// The last signalled point (`drmSyncobjQuery`).
    pub fn query(&self) -> std::io::Result<u64> {
        Ok(drm_syncobj_query(&self.drm_fd, &[self.handle])?
            .first()
            .copied()
            .unwrap_or(0))
    }
}

impl Drop for DrmSyncobjTimeline {
    fn drop(&mut self) {
        if self.handle == 0 {
            return;
        }
        let _ = drm_syncobj_destroy(&self.drm_fd, self.handle);
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;

    #[test]
    fn fds_that_are_no_drm_devices_have_no_syncobjs() {
        let memfd =
            rustix::fs::memfd_create("hyperwm-syncobj-test", rustix::fs::MemfdFlags::CLOEXEC)
                .expect("memfd_create");
        assert_eq!(
            SyncobjSupport::query(memfd.as_fd()),
            SyncobjSupport::default()
        );
        assert!(!DrmSyncobjTimeline::supported(memfd.as_fd()));
    }

    #[test]
    fn deadlines_are_absolute_monotonic() {
        assert_eq!(deadline_nsec(None), i64::MAX);
        let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        let now_ns = now.tv_sec as i64 * 1_000_000_000 + now.tv_nsec as i64;
        let deadline = deadline_nsec(Some(Duration::from_millis(500)));
        assert!(
            deadline >= now_ns + 500_000_000 && deadline < now_ns + 10_500_000_000,
            "{deadline} vs {now_ns}"
        );
        assert_eq!(deadline_nsec(Some(Duration::MAX)), i64::MAX);
    }
}
