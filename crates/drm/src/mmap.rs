// libdrm's drm_mmap (libdrm_macros.h, MIT, see LICENSES/libdrm-MIT.txt): an
// mmap of a DRM node at the fake offset that DRM_IOCTL_MODE_MAP_DUMB returns.
//
// PORT: the mapping is an owned `DrmMapping` that unmaps itself on drop (`drm_munmap` disappears).
// PORT: on the fd of an in-process device (crate::hook) the hook names the file and offset to map instead.

//! Mapping dumb buffers into memory.

use std::ffi::c_void;
use std::io;
use std::os::fd::AsFd;
use std::ptr::NonNull;

use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

/// A shared, readable and writable mapping made by [`drm_mmap`]; unmapped on
/// drop.
#[derive(Debug)]
pub struct DrmMapping {
    ptr: NonNull<c_void>,
    len: usize,
}

impl DrmMapping {
    /// The first byte of the mapping.
    pub fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr().cast()
    }

    /// The length in bytes.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the mapping is empty (never true for a successful map).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The mapped bytes.
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: the mapping is valid for `len` bytes while `self` lives.
        unsafe { std::slice::from_raw_parts(self.as_ptr(), self.len) }
    }

    /// The mapped bytes, writable.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: the mapping is valid and writable for `len` bytes while
        // `self` lives, and `&mut self` makes this the only borrow.
        unsafe { std::slice::from_raw_parts_mut(self.as_ptr(), self.len) }
    }
}

impl Drop for DrmMapping {
    fn drop(&mut self) {
        // SAFETY: `ptr`/`len` describe a mapping made by `drm_mmap` that
        // nothing else unmaps.
        let _ = unsafe { munmap(self.ptr.as_ptr(), self.len) };
    }
}

/// `drm_mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, offset)`.
pub fn drm_mmap(fd: impl AsFd, len: usize, offset: u64) -> io::Result<DrmMapping> {
    let fd = fd.as_fd();
    let ptr = if let Some(hook) = crate::hook::drm_hook_lookup(fd) {
        let (file, file_offset) = hook.mmap_target(fd, offset, len)?;
        // SAFETY: a fresh shared mapping chosen by the kernel; no existing
        // memory is affected.
        unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                &file,
                file_offset,
            )?
        }
    } else {
        // SAFETY: as above.
        unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                ProtFlags::READ | ProtFlags::WRITE,
                MapFlags::SHARED,
                fd,
                offset,
            )?
        }
    };
    let ptr = NonNull::new(ptr)
        .ok_or_else(|| io::Error::from_raw_os_error(rustix::io::Errno::NOMEM.raw_os_error()))?;
    Ok(DrmMapping { ptr, len })
}
