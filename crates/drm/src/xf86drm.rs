// The core of libdrm's API (xf86drm.c / xf86drm.h, MIT, see
// LICENSES/libdrm-MIT.txt) on the kernel uapi ioctls.
//
// Conventions of the Rust port: file descriptors are `impl AsFd`; a C function
// that returns a pointer or a negative errno returns `io::Result` here, the
// `drmFree*` functions disappear (owned values free themselves), and
// `void *user_data` parameters are `u64`.

use std::io;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};

use rustix::io::Errno;

use crate::ioctl::{drm_ioctl, drm_ioctl_noarg};
use crate::uapi::*;

pub use crate::device::{
    DRM_BUS_FAUX, DRM_BUS_HOST1X, DRM_BUS_PCI, DRM_BUS_PLATFORM, DRM_BUS_USB,
    DRM_DEVICE_GET_PCI_REVISION, DRM_NODE_CONTROL, DRM_NODE_MAX, DRM_NODE_PRIMARY, DRM_NODE_RENDER,
    DrmBusInfo, DrmDevice, DrmDeviceInfo, DrmPciBusInfo, DrmPciDeviceInfo, DrmUsbBusInfo,
    DrmUsbDeviceInfo, drm_devices_equal, drm_fd_rdev, drm_get_device, drm_get_device_from_dev_id,
    drm_get_device_name_from_fd2, drm_get_device2, drm_get_devices, drm_get_devices2,
    drm_get_node_type_from_dev_id, drm_get_node_type_from_fd, drm_get_primary_device_name_from_fd,
    drm_get_render_device_name_from_fd,
};

/// `drmVersion` (`drmGetVersion` result).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmVersionInfo {
    pub version_major: i32,
    pub version_minor: i32,
    pub version_patchlevel: i32,
    pub name: String,
    pub date: String,
    pub desc: String,
}

pub(crate) fn errno_error(errno: Errno) -> io::Error {
    io::Error::from_raw_os_error(errno.raw_os_error())
}

/// Pointer for a user buffer: null for an empty one, as libdrm passes NULL.
pub(crate) fn buf_ptr<T>(buf: &mut [T]) -> u64 {
    if buf.is_empty() {
        0
    } else {
        user_ptr(buf.as_mut_ptr())
    }
}

/// Decodes a NUL padded C string field.
pub(crate) fn c_str_lossy(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// `drmGetVersion`.
pub fn drm_get_version(fd: impl AsFd) -> io::Result<DrmVersionInfo> {
    let fd = fd.as_fd();
    let mut v = DrmVersion::default();
    // SAFETY: `DrmVersion` is the argument of DRM_IOCTL_VERSION; all buffer
    // lengths are zero, so the kernel only reports the lengths.
    unsafe { drm_ioctl(fd, DRM_IOCTL_VERSION, &mut v)? };

    let mut name = vec![0u8; v.name_len];
    let mut date = vec![0u8; v.date_len];
    let mut desc = vec![0u8; v.desc_len];
    v.name = if name.is_empty() {
        std::ptr::null_mut()
    } else {
        name.as_mut_ptr()
    };
    v.date = if date.is_empty() {
        std::ptr::null_mut()
    } else {
        date.as_mut_ptr()
    };
    v.desc = if desc.is_empty() {
        std::ptr::null_mut()
    } else {
        desc.as_mut_ptr()
    };
    // SAFETY: each pointer is valid for the length stored next to it.
    unsafe { drm_ioctl(fd, DRM_IOCTL_VERSION, &mut v)? };

    let cut =
        |buf: &[u8], len: usize| String::from_utf8_lossy(&buf[..len.min(buf.len())]).into_owned();
    Ok(DrmVersionInfo {
        version_major: v.version_major,
        version_minor: v.version_minor,
        version_patchlevel: v.version_patchlevel,
        name: cut(&name, v.name_len),
        date: cut(&date, v.date_len),
        desc: cut(&desc, v.desc_len),
    })
}

/// `drmGetCap`.
pub fn drm_get_cap(fd: impl AsFd, capability: u64) -> io::Result<u64> {
    let mut cap = DrmGetCap {
        capability,
        value: 0,
    };
    // SAFETY: `DrmGetCap` is the argument of DRM_IOCTL_GET_CAP.
    unsafe { drm_ioctl(fd, DRM_IOCTL_GET_CAP, &mut cap)? };
    Ok(cap.value)
}

/// `drmSetClientCap`.
pub fn drm_set_client_cap(fd: impl AsFd, capability: u64, value: u64) -> io::Result<()> {
    let mut cap = DrmSetClientCap { capability, value };
    // SAFETY: `DrmSetClientCap` is the argument of DRM_IOCTL_SET_CLIENT_CAP.
    unsafe { drm_ioctl(fd, DRM_IOCTL_SET_CLIENT_CAP, &mut cap) }
}

/// `drmSetMaster`.
pub fn drm_set_master(fd: impl AsFd) -> io::Result<()> {
    // SAFETY: DRM_IOCTL_SET_MASTER takes no argument.
    unsafe { drm_ioctl_noarg(fd, DRM_IOCTL_SET_MASTER) }
}

/// `drmDropMaster`.
pub fn drm_drop_master(fd: impl AsFd) -> io::Result<()> {
    // SAFETY: DRM_IOCTL_DROP_MASTER takes no argument.
    unsafe { drm_ioctl_noarg(fd, DRM_IOCTL_DROP_MASTER) }
}

/// `drmGetMagic`.
pub fn drm_get_magic(fd: impl AsFd) -> io::Result<u32> {
    let mut auth = DrmAuth::default();
    // SAFETY: `DrmAuth` is the argument of DRM_IOCTL_GET_MAGIC.
    unsafe { drm_ioctl(fd, DRM_IOCTL_GET_MAGIC, &mut auth)? };
    Ok(auth.magic)
}

/// `drmAuthMagic`.
pub fn drm_auth_magic(fd: impl AsFd, magic: u32) -> io::Result<()> {
    let mut auth = DrmAuth { magic };
    // SAFETY: `DrmAuth` is the argument of DRM_IOCTL_AUTH_MAGIC.
    unsafe { drm_ioctl(fd, DRM_IOCTL_AUTH_MAGIC, &mut auth) }
}

/// `drmIsMaster`: detects the master by attempting something that requires
/// it, authenticating the magic 0; only `EACCES` means "not master".
pub fn drm_is_master(fd: impl AsFd) -> bool {
    match drm_auth_magic(fd, 0) {
        Err(e) => e.raw_os_error() != Some(Errno::ACCESS.raw_os_error()),
        Ok(()) => true,
    }
}

/// `drmIsKMS`: whether the fd is a primary node with mode setting resources.
pub fn drm_is_kms(fd: impl AsFd) -> bool {
    let fd = fd.as_fd();
    if drm_get_node_type_from_fd(fd).ok() != Some(DRM_NODE_PRIMARY) {
        return false;
    }
    let mut res = DrmModeCardRes::default();
    // SAFETY: `DrmModeCardRes` is the argument of DRM_IOCTL_MODE_GETRESOURCES;
    // all counts are zero.
    if unsafe { drm_ioctl(fd, DRM_IOCTL_MODE_GETRESOURCES, &mut res) }.is_err() {
        return false;
    }
    res.count_crtcs > 0 && res.count_connectors > 0 && res.count_encoders > 0
}

/// `drmPrimeHandleToFD`: exports a GEM handle as a dma-buf fd.
pub fn drm_prime_handle_to_fd(fd: impl AsFd, handle: u32, flags: u32) -> io::Result<OwnedFd> {
    let mut args = DrmPrimeHandle {
        handle,
        flags,
        fd: -1,
    };
    // SAFETY: `DrmPrimeHandle` is the argument of DRM_IOCTL_PRIME_HANDLE_TO_FD.
    unsafe { drm_ioctl(fd, DRM_IOCTL_PRIME_HANDLE_TO_FD, &mut args)? };
    // SAFETY: on success the kernel returned a new fd that we own.
    Ok(unsafe { OwnedFd::from_raw_fd(args.fd) })
}

/// `drmPrimeFDToHandle`: imports a dma-buf fd as a GEM handle.
pub fn drm_prime_fd_to_handle(fd: impl AsFd, prime_fd: impl AsFd) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let mut args = DrmPrimeHandle {
        handle: 0,
        flags: 0,
        fd: prime_fd.as_fd().as_raw_fd(),
    };
    // SAFETY: `DrmPrimeHandle` is the argument of DRM_IOCTL_PRIME_FD_TO_HANDLE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_PRIME_FD_TO_HANDLE, &mut args)? };
    Ok(args.handle)
}

/// `drmCloseBufferHandle`: releases a GEM handle (`DRM_IOCTL_GEM_CLOSE`).
pub fn drm_close_buffer_handle(fd: impl AsFd, handle: u32) -> io::Result<()> {
    let mut args = DrmGemClose { handle, pad: 0 };
    // SAFETY: `DrmGemClose` is the argument of DRM_IOCTL_GEM_CLOSE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_GEM_CLOSE, &mut args) }
}

/// `drmCrtcGetSequence`: the most recent vblank sequence of a CRTC and the
/// time of its first pixel out in nanoseconds (`CLOCK_MONOTONIC`).
pub fn drm_crtc_get_sequence(fd: impl AsFd, crtc_id: u32) -> io::Result<(u64, u64)> {
    let mut args = DrmCrtcGetSequence {
        crtc_id,
        ..Default::default()
    };
    // SAFETY: `DrmCrtcGetSequence` is the argument of DRM_IOCTL_CRTC_GET_SEQUENCE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_CRTC_GET_SEQUENCE, &mut args)? };
    Ok((args.sequence, args.sequence_ns as u64))
}

/// `drmCrtcQueueSequence`: queues a `DRM_EVENT_CRTC_SEQUENCE` event; returns
/// the sequence it was queued for.
pub fn drm_crtc_queue_sequence(
    fd: impl AsFd,
    crtc_id: u32,
    flags: u32,
    sequence: u64,
    user_data: u64,
) -> io::Result<u64> {
    let mut args = DrmCrtcQueueSequence {
        crtc_id,
        flags,
        sequence,
        user_data,
    };
    // SAFETY: `DrmCrtcQueueSequence` is the argument of DRM_IOCTL_CRTC_QUEUE_SEQUENCE.
    unsafe { drm_ioctl(fd, DRM_IOCTL_CRTC_QUEUE_SEQUENCE, &mut args)? };
    Ok(args.sequence)
}

/// `drmWaitVBlank`: waits for (or, with `DRM_VBLANK_EVENT`, queues an event
/// for) a vblank as `vbl` requests; on success `vbl` holds the reply.
/// PORT: libdrm's retry loop with a one second timeout on EINTR becomes drm_ioctl's EINTR retry.
pub fn drm_wait_vblank(fd: impl AsFd, vbl: &mut DrmWaitVblank) -> io::Result<()> {
    // SAFETY: `DrmWaitVblank` is the argument of DRM_IOCTL_WAIT_VBLANK.
    unsafe { drm_ioctl(fd, DRM_IOCTL_WAIT_VBLANK, vbl) }
}
