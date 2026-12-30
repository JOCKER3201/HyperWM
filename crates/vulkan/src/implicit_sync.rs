// HyperWM (vulkan-interop): implicit synchronisation on dmabufs through
// DMA_BUF_IOCTL_EXPORT_SYNC_FILE and DMA_BUF_IOCTL_IMPORT_SYNC_FILE of the
// kernel's uapi linux/dma-buf.h (Linux 6.0). A client buffer's fences are
// exported the same way by the compositor's buffer types.

//! Implicit synchronisation on dmabufs.
//!
//! The kernel keeps the fences of the GPU work that reads and writes a
//! dmabuf with the buffer. Drivers and clients that do not synchronise
//! explicitly rely on them: whoever uses the buffer next waits for those
//! fences. These functions move fences between a dmabuf and sync_files, so
//! that explicitly synchronised work (Vulkan semaphores, KMS fences, DRM
//! syncobjs) and implicitly synchronised work can meet:
//!
//! - [`export_sync_file`] takes the fences a reader ([`DmabufAccess::Read`]:
//!   the writes) or a writer ([`DmabufAccess::Write`]: every access) has to
//!   wait for;
//! - [`import_sync_file`] adds a fence that later users wait for: later
//!   writers only for a read fence ([`DmabufAccess::Read`]), every later user
//!   for a write fence ([`DmabufAccess::Write`]).
//!
//! [`crate::Dmabuf`] and [`crate::DmabufImport`] do the same for every plane
//! ([`crate::Dmabuf::export_sync_file`], [`crate::Dmabuf::import_sync_file`]).
//!
//! Both requests need Linux 6.0; an older kernel, and an fd that is no
//! dmabuf, answer `ENOTTY` ([`is_unsupported`]). A dmabuf without pending
//! work exports a sync_file that has already signalled.

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};

use rustix::io::Errno;
use rustix::ioctl::{Opcode, opcode};

use crate::sync::merge_sync_files;

/// Which access a fence belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DmabufAccess {
    /// Reading the buffer: exporting gives the fences of its writes, and an
    /// imported read fence holds back later writes only.
    Read,
    /// Writing the buffer: exporting gives the fences of every access, and
    /// an imported write fence holds back every later access.
    Write,
}

/// `DMA_BUF_SYNC_READ`.
const DMA_BUF_SYNC_READ: u32 = 1 << 0;
/// `DMA_BUF_SYNC_WRITE` (written `2 << 0` in the header).
const DMA_BUF_SYNC_WRITE: u32 = 2;

impl DmabufAccess {
    /// The `flags` of the requests. `DMA_BUF_SYNC_WRITE` alone means what
    /// `DMA_BUF_SYNC_RW` means: both requests treat a write as the wider
    /// access.
    fn flags(self) -> u32 {
        match self {
            DmabufAccess::Read => DMA_BUF_SYNC_READ,
            DmabufAccess::Write => DMA_BUF_SYNC_WRITE,
        }
    }
}

/// `struct dma_buf_export_sync_file` and `struct dma_buf_import_sync_file`,
/// which have the same layout.
#[repr(C)]
struct DmaBufSyncFile {
    /// `DMA_BUF_SYNC_READ` and/or `DMA_BUF_SYNC_WRITE`.
    flags: u32,
    /// Out for export: the new sync_file. In for import: the sync_file.
    fd: i32,
}

/// `DMA_BUF_BASE`.
const DMA_BUF_BASE: u8 = b'b';
/// `DMA_BUF_IOCTL_EXPORT_SYNC_FILE`: `_IOWR(DMA_BUF_BASE, 2, struct dma_buf_export_sync_file)`.
const DMA_BUF_IOCTL_EXPORT_SYNC_FILE: Opcode =
    opcode::read_write::<DmaBufSyncFile>(DMA_BUF_BASE, 2);
/// `DMA_BUF_IOCTL_IMPORT_SYNC_FILE`: `_IOW(DMA_BUF_BASE, 3, struct dma_buf_import_sync_file)`.
const DMA_BUF_IOCTL_IMPORT_SYNC_FILE: Opcode = opcode::write::<DmaBufSyncFile>(DMA_BUF_BASE, 3);

/// The fences of `dmabuf` that `access` has to wait for, as one sync_file
/// (`DMA_BUF_IOCTL_EXPORT_SYNC_FILE`).
pub fn export_sync_file(dmabuf: BorrowedFd<'_>, access: DmabufAccess) -> io::Result<OwnedFd> {
    let mut request = DmaBufSyncFile {
        flags: access.flags(),
        fd: -1,
    };
    // SAFETY: `DmaBufSyncFile` is the argument the request encodes; it holds
    // no pointers.
    unsafe { hyperwm_drm::drm_ioctl(dmabuf, DMA_BUF_IOCTL_EXPORT_SYNC_FILE, &mut request)? };
    if request.fd < 0 {
        return Err(io::Error::from_raw_os_error(Errno::INVAL.raw_os_error()));
    }
    // SAFETY: the kernel created this sync_file for the caller, who becomes
    // its only owner.
    Ok(unsafe { OwnedFd::from_raw_fd(request.fd) })
}

/// Adds the fence of `sync_file` to `dmabuf` as a fence of `access`
/// (`DMA_BUF_IOCTL_IMPORT_SYNC_FILE`); the sync_file stays the caller's.
/// Fails with `EINVAL` when `sync_file` is no sync_file.
pub fn import_sync_file(
    dmabuf: BorrowedFd<'_>,
    sync_file: BorrowedFd<'_>,
    access: DmabufAccess,
) -> io::Result<()> {
    let mut request = DmaBufSyncFile {
        flags: access.flags(),
        fd: sync_file.as_raw_fd(),
    };
    // SAFETY: `DmaBufSyncFile` is the argument the request encodes; it holds
    // no pointers.
    unsafe { hyperwm_drm::drm_ioctl(dmabuf, DMA_BUF_IOCTL_IMPORT_SYNC_FILE, &mut request) }
}

/// Whether an error of [`export_sync_file`] or [`import_sync_file`] means
/// that the kernel lacks the requests (older than Linux 6.0) or that the fd
/// is no dmabuf (`ENOTTY`), as opposed to a failure of the request itself.
pub fn is_unsupported(error: &io::Error) -> bool {
    error.raw_os_error() == Some(Errno::NOTTY.raw_os_error())
}

/// Whether `dmabuf` takes part in implicit synchronisation on this kernel:
/// an export for reading succeeds (it has no side effect).
pub fn supported(dmabuf: BorrowedFd<'_>) -> bool {
    export_sync_file(dmabuf, DmabufAccess::Read).is_ok()
}

/// Each fd of `planes` once, in order (planes often share one fd).
fn distinct_fds<'a>(planes: impl IntoIterator<Item = BorrowedFd<'a>>) -> Vec<BorrowedFd<'a>> {
    let mut seen: Vec<RawFd> = Vec::new();
    let mut fds = Vec::new();
    for fd in planes {
        if !seen.contains(&fd.as_raw_fd()) {
            seen.push(fd.as_raw_fd());
            fds.push(fd);
        }
    }
    fds
}

/// [`export_sync_file`] for every distinct plane fd, merged into one
/// sync_file; `Ok(None)` without planes.
pub(crate) fn export_planes<'a>(
    planes: impl IntoIterator<Item = BorrowedFd<'a>>,
    access: DmabufAccess,
) -> io::Result<Option<OwnedFd>> {
    let mut merged: Option<OwnedFd> = None;
    for fd in distinct_fds(planes) {
        let fence = export_sync_file(fd, access)?;
        merged = Some(match merged {
            None => fence,
            Some(previous) => merge_sync_files(previous.as_fd(), fence.as_fd())?,
        });
    }
    Ok(merged)
}

/// [`import_sync_file`] into every distinct plane fd.
pub(crate) fn import_planes<'a>(
    planes: impl IntoIterator<Item = BorrowedFd<'a>>,
    sync_file: BorrowedFd<'_>,
    access: DmabufAccess,
) -> io::Result<()> {
    for fd in distinct_fds(planes) {
        import_sync_file(fd, sync_file, access)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;

    #[test]
    fn the_requests_match_the_uapi() {
        // linux/dma-buf.h: both structures are 8 bytes; the requests are
        // _IOWR('b', 2, ...) = 0xc0086202 and _IOW('b', 3, ...) = 0x40086203.
        assert_eq!(std::mem::size_of::<DmaBufSyncFile>(), 8);
        assert_eq!(DMA_BUF_IOCTL_EXPORT_SYNC_FILE, 0xc008_6202);
        assert_eq!(DMA_BUF_IOCTL_IMPORT_SYNC_FILE, 0x4008_6203);
        assert_eq!(DmabufAccess::Read.flags(), 1);
        assert_eq!(DmabufAccess::Write.flags(), 2);
    }

    #[test]
    fn fds_that_are_no_dmabufs_are_unsupported() {
        let memfd =
            rustix::fs::memfd_create("hyperwm-implicit-sync", rustix::fs::MemfdFlags::CLOEXEC)
                .expect("memfd_create");
        let e = export_sync_file(memfd.as_fd(), DmabufAccess::Read).expect_err("a memfd");
        assert!(is_unsupported(&e), "{e}");
        assert!(!supported(memfd.as_fd()));
        let e = import_sync_file(memfd.as_fd(), memfd.as_fd(), DmabufAccess::Write)
            .expect_err("a memfd");
        assert!(is_unsupported(&e), "{e}");
    }

    #[test]
    fn planes_sharing_an_fd_are_visited_once() {
        let a = rustix::fs::memfd_create("a", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        let b = rustix::fs::memfd_create("b", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        let fds = distinct_fds([a.as_fd(), a.as_fd(), b.as_fd(), a.as_fd()]);
        let raw: Vec<RawFd> = fds.iter().map(|fd| fd.as_raw_fd()).collect();
        assert_eq!(raw, [a.as_raw_fd(), b.as_raw_fd()]);
        assert!(
            export_planes(std::iter::empty(), DmabufAccess::Read)
                .unwrap()
                .is_none()
        );
    }
}
