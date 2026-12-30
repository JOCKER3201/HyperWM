// libdrm's DRM syncobj API (xf86drm.c / xf86drm.h: drmSyncobjCreate and the
// other drmSyncobj* functions; MIT, see LICENSES/libdrm-MIT.txt) on the
// kernel uapi (include/uapi/drm/drm.h; MIT, see
// LICENSES/linux-drm-uapi-MIT.txt). Used by explicit synchronisation
// (the compositor's sync helpers and the Vulkan interop).
//
// PORT: output parameters become return values (`*handle` -> `u32`, `*obj_fd` -> `OwnedFd`, `*first_signaled` -> `u32`).
// PORT: the uapi structures and ioctl numbers live here instead of uapi.rs, so this addition stays in one file.

//! DRM synchronisation objects: binary and timeline syncobjs, sync_file
//! import and export, waits and eventfd notification.

use std::io;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};

use rustix::ioctl::{Opcode, opcode};

use crate::ioctl::drm_ioctl;
use crate::uapi::{DRM_IOCTL_BASE, user_ptr};

/// `DRM_SYNCOBJ_CREATE_SIGNALED`.
pub const DRM_SYNCOBJ_CREATE_SIGNALED: u32 = 1 << 0;
/// `DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_IMPORT_SYNC_FILE`.
pub const DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_IMPORT_SYNC_FILE: u32 = 1 << 0;
/// `DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_TIMELINE`.
pub const DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_TIMELINE: u32 = 1 << 1;
/// `DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE`.
pub const DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE: u32 = 1 << 0;
/// `DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_TIMELINE`.
pub const DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_TIMELINE: u32 = 1 << 1;
/// `DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL`.
pub const DRM_SYNCOBJ_WAIT_FLAGS_WAIT_ALL: u32 = 1 << 0;
/// `DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT`.
pub const DRM_SYNCOBJ_WAIT_FLAGS_WAIT_FOR_SUBMIT: u32 = 1 << 1;
/// `DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE`: wait for the time point to become available.
pub const DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE: u32 = 1 << 2;
/// `DRM_SYNCOBJ_WAIT_FLAGS_WAIT_DEADLINE`: set the fence deadline to `deadline_nsec`.
pub const DRM_SYNCOBJ_WAIT_FLAGS_WAIT_DEADLINE: u32 = 1 << 3;
/// `DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED`: the last available point on a timeline syncobj.
pub const DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED: u32 = 1 << 0;

/// `struct drm_syncobj_create`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjCreate {
    pub handle: u32,
    pub flags: u32,
}

/// `struct drm_syncobj_destroy`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjDestroy {
    pub handle: u32,
    pub pad: u32,
}

/// `struct drm_syncobj_handle`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjHandle {
    pub handle: u32,
    pub flags: u32,
    pub fd: i32,
    pub pad: u32,
    pub point: u64,
}

/// `struct drm_syncobj_transfer`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjTransfer {
    pub src_handle: u32,
    pub dst_handle: u32,
    pub src_point: u64,
    pub dst_point: u64,
    pub flags: u32,
    pub pad: u32,
}

/// `struct drm_syncobj_wait`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjWait {
    /// User pointer to `count_handles` `u32` handles.
    pub handles: u64,
    /// Absolute timeout (CLOCK_MONOTONIC).
    pub timeout_nsec: i64,
    pub count_handles: u32,
    pub flags: u32,
    /// Only valid when not waiting for all.
    pub first_signaled: u32,
    pub pad: u32,
    /// Fence deadline hint (absolute CLOCK_MONOTONIC).
    pub deadline_nsec: u64,
}

/// `struct drm_syncobj_timeline_wait`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjTimelineWait {
    /// User pointer to `count_handles` `u32` handles.
    pub handles: u64,
    /// User pointer to `count_handles` `u64` points.
    pub points: u64,
    /// Absolute timeout (CLOCK_MONOTONIC).
    pub timeout_nsec: i64,
    pub count_handles: u32,
    pub flags: u32,
    /// Only valid when not waiting for all.
    pub first_signaled: u32,
    pub pad: u32,
    /// Fence deadline hint (absolute CLOCK_MONOTONIC).
    pub deadline_nsec: u64,
}

/// `struct drm_syncobj_eventfd`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjEventfd {
    pub handle: u32,
    pub flags: u32,
    pub point: u64,
    pub fd: i32,
    pub pad: u32,
}

/// `struct drm_syncobj_array`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjArray {
    /// User pointer to `count_handles` `u32` handles.
    pub handles: u64,
    pub count_handles: u32,
    pub pad: u32,
}

/// `struct drm_syncobj_timeline_array`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmSyncobjTimelineArray {
    /// User pointer to `count_handles` `u32` handles.
    pub handles: u64,
    /// User pointer to `count_handles` `u64` points.
    pub points: u64,
    pub count_handles: u32,
    pub flags: u32,
}

pub const DRM_IOCTL_SYNCOBJ_CREATE: Opcode =
    opcode::read_write::<DrmSyncobjCreate>(DRM_IOCTL_BASE, 0xBF);
pub const DRM_IOCTL_SYNCOBJ_DESTROY: Opcode =
    opcode::read_write::<DrmSyncobjDestroy>(DRM_IOCTL_BASE, 0xC0);
pub const DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD: Opcode =
    opcode::read_write::<DrmSyncobjHandle>(DRM_IOCTL_BASE, 0xC1);
pub const DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE: Opcode =
    opcode::read_write::<DrmSyncobjHandle>(DRM_IOCTL_BASE, 0xC2);
pub const DRM_IOCTL_SYNCOBJ_WAIT: Opcode =
    opcode::read_write::<DrmSyncobjWait>(DRM_IOCTL_BASE, 0xC3);
pub const DRM_IOCTL_SYNCOBJ_RESET: Opcode =
    opcode::read_write::<DrmSyncobjArray>(DRM_IOCTL_BASE, 0xC4);
pub const DRM_IOCTL_SYNCOBJ_SIGNAL: Opcode =
    opcode::read_write::<DrmSyncobjArray>(DRM_IOCTL_BASE, 0xC5);
pub const DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT: Opcode =
    opcode::read_write::<DrmSyncobjTimelineWait>(DRM_IOCTL_BASE, 0xCA);
pub const DRM_IOCTL_SYNCOBJ_QUERY: Opcode =
    opcode::read_write::<DrmSyncobjTimelineArray>(DRM_IOCTL_BASE, 0xCB);
pub const DRM_IOCTL_SYNCOBJ_TRANSFER: Opcode =
    opcode::read_write::<DrmSyncobjTransfer>(DRM_IOCTL_BASE, 0xCC);
pub const DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL: Opcode =
    opcode::read_write::<DrmSyncobjTimelineArray>(DRM_IOCTL_BASE, 0xCD);
pub const DRM_IOCTL_SYNCOBJ_EVENTFD: Opcode =
    opcode::read_write::<DrmSyncobjEventfd>(DRM_IOCTL_BASE, 0xCF);

fn einval() -> io::Error {
    io::Error::from_raw_os_error(rustix::io::Errno::INVAL.raw_os_error())
}

/// Takes ownership of an fd the kernel returned in an ioctl structure.
fn owned_fd(fd: i32) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(einval());
    }
    // SAFETY: the kernel (or an in-process device) created this descriptor
    // for the caller, who becomes its only owner.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `drmSyncobjCreate`: a new syncobj handle.
pub fn drm_syncobj_create(fd: impl AsFd, flags: u32) -> io::Result<u32> {
    let mut args = DrmSyncobjCreate { handle: 0, flags };
    // SAFETY: `DrmSyncobjCreate` is the argument of DRM_IOCTL_SYNCOBJ_CREATE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_CREATE, &mut args)? };
    Ok(args.handle)
}

/// `drmSyncobjDestroy`.
pub fn drm_syncobj_destroy(fd: impl AsFd, handle: u32) -> io::Result<()> {
    let mut args = DrmSyncobjDestroy { handle, pad: 0 };
    // SAFETY: `DrmSyncobjDestroy` is the argument of DRM_IOCTL_SYNCOBJ_DESTROY.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_DESTROY, &mut args) }
}

/// `drmSyncobjHandleToFD`: exports a syncobj as a syncobj fd.
pub fn drm_syncobj_handle_to_fd(fd: impl AsFd, handle: u32) -> io::Result<OwnedFd> {
    let mut args = DrmSyncobjHandle {
        handle,
        fd: -1,
        ..Default::default()
    };
    // SAFETY: `DrmSyncobjHandle` is the argument of DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD, &mut args)? };
    owned_fd(args.fd)
}

/// `drmSyncobjFDToHandle`: imports a syncobj fd.
pub fn drm_syncobj_fd_to_handle(fd: impl AsFd, obj_fd: impl AsFd) -> io::Result<u32> {
    let mut args = DrmSyncobjHandle {
        fd: obj_fd.as_fd().as_raw_fd(),
        ..Default::default()
    };
    // SAFETY: `DrmSyncobjHandle` is the argument of DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE, &mut args)? };
    Ok(args.handle)
}

/// `drmSyncobjImportSyncFile`: replaces the syncobj's fence with the one of
/// a sync_file.
pub fn drm_syncobj_import_sync_file(
    fd: impl AsFd,
    handle: u32,
    sync_file_fd: impl AsFd,
) -> io::Result<()> {
    let mut args = DrmSyncobjHandle {
        handle,
        flags: DRM_SYNCOBJ_FD_TO_HANDLE_FLAGS_IMPORT_SYNC_FILE,
        fd: sync_file_fd.as_fd().as_raw_fd(),
        ..Default::default()
    };
    // SAFETY: `DrmSyncobjHandle` is the argument of DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_FD_TO_HANDLE, &mut args) }
}

/// `drmSyncobjExportSyncFile`: the syncobj's current fence as a sync_file.
pub fn drm_syncobj_export_sync_file(fd: impl AsFd, handle: u32) -> io::Result<OwnedFd> {
    let mut args = DrmSyncobjHandle {
        handle,
        flags: DRM_SYNCOBJ_HANDLE_TO_FD_FLAGS_EXPORT_SYNC_FILE,
        fd: -1,
        ..Default::default()
    };
    // SAFETY: `DrmSyncobjHandle` is the argument of DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD, &mut args)? };
    owned_fd(args.fd)
}

/// `drmSyncobjWait`: waits for the binary syncobjs until the absolute
/// CLOCK_MONOTONIC `timeout_nsec`; returns `first_signaled`.
pub fn drm_syncobj_wait(
    fd: impl AsFd,
    handles: &[u32],
    timeout_nsec: i64,
    flags: u32,
) -> io::Result<u32> {
    let mut args = DrmSyncobjWait {
        handles: user_ptr(handles.as_ptr()),
        timeout_nsec,
        count_handles: handles.len() as u32,
        flags,
        ..Default::default()
    };
    // SAFETY: `DrmSyncobjWait` is the argument of DRM_IOCTL_SYNCOBJ_WAIT; the
    // handle array holds `count_handles` entries.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_WAIT, &mut args)? };
    Ok(args.first_signaled)
}

/// `drmSyncobjReset`.
pub fn drm_syncobj_reset(fd: impl AsFd, handles: &[u32]) -> io::Result<()> {
    let mut args = DrmSyncobjArray {
        handles: user_ptr(handles.as_ptr()),
        count_handles: handles.len() as u32,
        pad: 0,
    };
    // SAFETY: `DrmSyncobjArray` is the argument of DRM_IOCTL_SYNCOBJ_RESET.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_RESET, &mut args) }
}

/// `drmSyncobjSignal`.
pub fn drm_syncobj_signal(fd: impl AsFd, handles: &[u32]) -> io::Result<()> {
    let mut args = DrmSyncobjArray {
        handles: user_ptr(handles.as_ptr()),
        count_handles: handles.len() as u32,
        pad: 0,
    };
    // SAFETY: `DrmSyncobjArray` is the argument of DRM_IOCTL_SYNCOBJ_SIGNAL.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_SIGNAL, &mut args) }
}

/// `drmSyncobjTimelineSignal`: signals each handle at its point.
pub fn drm_syncobj_timeline_signal(
    fd: impl AsFd,
    handles: &[u32],
    points: &[u64],
) -> io::Result<()> {
    if handles.len() != points.len() {
        return Err(einval());
    }
    let mut args = DrmSyncobjTimelineArray {
        handles: user_ptr(handles.as_ptr()),
        points: user_ptr(points.as_ptr()),
        count_handles: handles.len() as u32,
        flags: 0,
    };
    // SAFETY: `DrmSyncobjTimelineArray` is the argument of
    // DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL; both arrays hold `count_handles` entries.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_TIMELINE_SIGNAL, &mut args) }
}

/// `drmSyncobjTimelineWait`: waits for each handle's point until the
/// absolute CLOCK_MONOTONIC `timeout_nsec`; returns `first_signaled`.
pub fn drm_syncobj_timeline_wait(
    fd: impl AsFd,
    handles: &[u32],
    points: &[u64],
    timeout_nsec: i64,
    flags: u32,
) -> io::Result<u32> {
    if handles.len() != points.len() {
        return Err(einval());
    }
    let mut args = DrmSyncobjTimelineWait {
        handles: user_ptr(handles.as_ptr()),
        points: user_ptr(points.as_ptr()),
        timeout_nsec,
        count_handles: handles.len() as u32,
        flags,
        ..Default::default()
    };
    // SAFETY: `DrmSyncobjTimelineWait` is the argument of
    // DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT; both arrays hold `count_handles` entries.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT, &mut args)? };
    Ok(args.first_signaled)
}

/// `drmSyncobjQuery`: the current point of each handle.
pub fn drm_syncobj_query(fd: impl AsFd, handles: &[u32]) -> io::Result<Vec<u64>> {
    drm_syncobj_query2(fd, handles, 0)
}

/// `drmSyncobjQuery2`: the current (or, with
/// `DRM_SYNCOBJ_QUERY_FLAGS_LAST_SUBMITTED`, last submitted) point of each
/// handle.
pub fn drm_syncobj_query2(fd: impl AsFd, handles: &[u32], flags: u32) -> io::Result<Vec<u64>> {
    let mut points = vec![0u64; handles.len()];
    let mut args = DrmSyncobjTimelineArray {
        handles: user_ptr(handles.as_ptr()),
        points: user_ptr(points.as_mut_ptr()),
        count_handles: handles.len() as u32,
        flags,
    };
    // SAFETY: `DrmSyncobjTimelineArray` is the argument of DRM_IOCTL_SYNCOBJ_QUERY;
    // both arrays hold `count_handles` entries and `points` is writable.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_QUERY, &mut args)? };
    Ok(points)
}

/// `drmSyncobjTransfer`: copies the fence at `src_point` of `src_handle` to
/// `dst_point` of `dst_handle`.
pub fn drm_syncobj_transfer(
    fd: impl AsFd,
    dst_handle: u32,
    dst_point: u64,
    src_handle: u32,
    src_point: u64,
    flags: u32,
) -> io::Result<()> {
    let mut args = DrmSyncobjTransfer {
        src_handle,
        dst_handle,
        src_point,
        dst_point,
        flags,
        pad: 0,
    };
    // SAFETY: `DrmSyncobjTransfer` is the argument of DRM_IOCTL_SYNCOBJ_TRANSFER.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_TRANSFER, &mut args) }
}

/// `drmSyncobjEventfd`: registers `ev_fd` (an eventfd) to be signalled when
/// `point` of `handle` signals (or, with
/// `DRM_SYNCOBJ_WAIT_FLAGS_WAIT_AVAILABLE`, becomes available).
pub fn drm_syncobj_eventfd(
    fd: impl AsFd,
    handle: u32,
    point: u64,
    ev_fd: impl AsFd,
    flags: u32,
) -> io::Result<()> {
    let mut args = DrmSyncobjEventfd {
        handle,
        flags,
        point,
        fd: ev_fd.as_fd().as_raw_fd(),
        pad: 0,
    };
    // SAFETY: `DrmSyncobjEventfd` is the argument of DRM_IOCTL_SYNCOBJ_EVENTFD.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SYNCOBJ_EVENTFD, &mut args) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sizes and opcodes from include/uapi/drm/drm.h (`DRM_IOWR('d', nr, struct ...)`).
    #[test]
    // The integer type of `Opcode` differs between the libcs.
    #[allow(clippy::unnecessary_cast)]
    fn uapi_sizes_and_numbers() {
        assert_eq!(std::mem::size_of::<DrmSyncobjCreate>(), 8);
        assert_eq!(std::mem::size_of::<DrmSyncobjDestroy>(), 8);
        assert_eq!(std::mem::size_of::<DrmSyncobjHandle>(), 24);
        assert_eq!(std::mem::size_of::<DrmSyncobjTransfer>(), 32);
        assert_eq!(std::mem::size_of::<DrmSyncobjWait>(), 40);
        assert_eq!(std::mem::size_of::<DrmSyncobjTimelineWait>(), 48);
        assert_eq!(std::mem::size_of::<DrmSyncobjEventfd>(), 24);
        assert_eq!(std::mem::size_of::<DrmSyncobjArray>(), 16);
        assert_eq!(std::mem::size_of::<DrmSyncobjTimelineArray>(), 24);
        // _IOWR: direction 3 in bits 30..31, size in bits 16..29, type 'd', number.
        let iowr = |nr: u32, size: u32| (3u32 << 30) | (size << 16) | ((b'd' as u32) << 8) | nr;
        assert_eq!(DRM_IOCTL_SYNCOBJ_CREATE as u32, iowr(0xBF, 8));
        assert_eq!(DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD as u32, iowr(0xC1, 24));
        assert_eq!(DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT as u32, iowr(0xCA, 48));
        assert_eq!(DRM_IOCTL_SYNCOBJ_EVENTFD as u32, iowr(0xCF, 24));
    }
}
