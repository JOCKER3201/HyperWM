// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The uapi structures below follow the kernel headers include/uapi/linux/dma-buf.h
// and include/uapi/linux/sync_file.h (MIT-licensed uapi, see NOTICE and
// LICENSES/); no kernel code is translated.
//
// `dev_t` is `u64`; the device queries are hyperwm-drm's `drm_get_device2` and `drm_devices_equal` (the device frees itself).
// `do_ioctl` takes a typed argument and an `Opcode` (rustix picks the request type for musl and glibc, docs/CONVENTIONS.md section 14) and returns the errno as an `io::Error`; it is hyperwm-drm's `drm_ioctl`, which has the same EINTR/EAGAIN loop and serves in-process devices.
// Linux is the only target.

use std::collections::BTreeMap;
use std::ffi::c_char;
use std::io;
use std::os::fd::{BorrowedFd, RawFd};
use std::sync::Mutex;

use hyperwm_utils::os::file_descriptor::FileDescriptor;
use rustix::fs::{FileType, fstat};
use rustix::ioctl::{Opcode, opcode};

type DrmNodePair = [u64; 2];

fn get_drm_node_pair(fd1: RawFd, fd2: RawFd) -> Option<DrmNodePair> {
    let deva = dev_id_from_fd(fd1);
    let devb = dev_id_from_fd(fd2);
    let (Some(deva), Some(devb)) = (deva, devb) else {
        return None;
    };

    let mut pair: DrmNodePair = [deva, devb];
    if pair[0] > pair[1] {
        pair.swap(0, 1);
    }

    Some(pair)
}

fn borrow_fd<'a>(fd: RawFd) -> BorrowedFd<'a> {
    // SAFETY: the callers pass descriptors that stay open for the call; a
    // closed number makes the syscall fail with EBADF, as in C.
    unsafe { BorrowedFd::borrow_raw(fd) }
}

pub fn dev_id_from_fd(fd: RawFd) -> Option<u64> {
    if fd < 0 {
        return None;
    }
    let stat = fstat(borrow_fd(fd)).ok()?;
    if FileType::from_raw_mode(stat.st_mode as _) != FileType::CharacterDevice {
        return None;
    }

    Some(stat.st_rdev as u64)
}

pub fn same_gpu(fd1: RawFd, fd2: RawFd) -> bool {
    if fd1 < 0 || fd2 < 0 || fd1 == fd2 {
        return true;
    }

    static SAME_GPU_CACHE: Mutex<BTreeMap<DrmNodePair, bool>> = Mutex::new(BTreeMap::new());

    let nodepair = get_drm_node_pair(fd1, fd2);
    if let Some(pair) = nodepair {
        let cache = SAME_GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(same) = cache.get(&pair) {
            return *same;
        }
    }

    let Ok(dev_a) = hyperwm_drm::drm_get_device2(borrow_fd(fd1), 0) else {
        return false;
    };
    let Ok(dev_b) = hyperwm_drm::drm_get_device2(borrow_fd(fd2), 0) else {
        return false;
    };

    let same = hyperwm_drm::drm_devices_equal(&dev_a, &dev_b);

    if let Some(pair) = nodepair {
        let mut cache = SAME_GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.insert(pair, same);
    }

    same
}

/// Repeats the request while it fails with EINTR or EAGAIN.
///
/// # Safety
///
/// `T` must be the structure `request` encodes, and every user pointer inside
/// `arg` must be valid for the kernel to read or write as the request defines.
pub unsafe fn do_ioctl<T>(fd: RawFd, request: Opcode, arg: &mut T) -> io::Result<()> {
    // SAFETY: forwarded from the caller.
    unsafe { hyperwm_drm::drm_ioctl(borrow_fd(fd), request, arg) }
}

/// `struct dma_buf_export_sync_file`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct DmaBufExportSyncFile {
    flags: u32,
    fd: i32,
}

const DMA_BUF_SYNC_READ: u32 = 1 << 0;
/// `_IOWR(DMA_BUF_BASE, 2, struct dma_buf_export_sync_file)`.
const DMA_BUF_IOCTL_EXPORT_SYNC_FILE: Opcode = opcode::read_write::<DmaBufExportSyncFile>(b'b', 2);

/// `struct sync_merge_data`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SyncMergeData {
    name: [c_char; 32],
    fd2: i32,
    fence: i32,
    flags: u32,
    pad: u32,
}

/// `_IOWR(SYNC_IOC_MAGIC, 3, struct sync_merge_data)`.
const SYNC_IOC_MERGE: Opcode = opcode::read_write::<SyncMergeData>(b'>', 3);

// https://www.kernel.org/doc/html/latest/driver-api/dma-buf.html#c.dma_buf_export_sync_file
// returns a sync file that will be signalled when dmabuf is ready to be read
/// Exports the fence.
pub fn export_fence(fd: RawFd) -> FileDescriptor {
    if fd < 0 {
        return FileDescriptor::new();
    }

    let mut fence = FileDescriptor::new();
    let mut request = DmaBufExportSyncFile {
        flags: DMA_BUF_SYNC_READ,
        fd: -1,
    };

    // SAFETY: DMA_BUF_IOCTL_EXPORT_SYNC_FILE takes a `struct dma_buf_export_sync_file`.
    if unsafe { do_ioctl(fd, DMA_BUF_IOCTL_EXPORT_SYNC_FILE, &mut request) }.is_ok() {
        // SAFETY: the kernel created this sync_file for the caller, who owns it now.
        fence = unsafe { FileDescriptor::from_raw(request.fd) };
    }

    fence
}

/// Merges the fence.
pub fn merge_fence(fd1: &FileDescriptor, fd2: &FileDescriptor) -> FileDescriptor {
    if !fd1.is_valid() || !fd2.is_valid() {
        return FileDescriptor::new();
    }

    let mut name = [0 as c_char; 32];
    for (dst, src) in name.iter_mut().zip(b"merged release fence".iter()) {
        *dst = *src as c_char;
    }
    let mut data = SyncMergeData {
        name,
        fd2: fd2.get(),
        fence: -1,
        flags: 0,
        pad: 0,
    };

    // SAFETY: SYNC_IOC_MERGE takes a `struct sync_merge_data`.
    if unsafe { do_ioctl(fd1.get(), SYNC_IOC_MERGE, &mut data) }.is_ok() {
        // SAFETY: the kernel created the merged sync_file for the caller.
        unsafe { FileDescriptor::from_raw(data.fence) }
    } else {
        FileDescriptor::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sizes and opcodes from include/uapi/linux/dma-buf.h and sync_file.h.
    #[test]
    // The integer type of `Opcode` differs between the libcs.
    #[allow(clippy::unnecessary_cast)]
    fn uapi_sizes_and_numbers() {
        assert_eq!(std::mem::size_of::<DmaBufExportSyncFile>(), 8);
        assert_eq!(std::mem::size_of::<SyncMergeData>(), 48);
        // _IOWR('b', 2, 8 bytes) and _IOWR('>', 3, 48 bytes).
        assert_eq!(DMA_BUF_IOCTL_EXPORT_SYNC_FILE as u64, 0xc008_6202);
        assert_eq!(SYNC_IOC_MERGE as u64, 0xc030_3e03);
    }
}
