// HyperWM: in-process DRM devices.
//
// A simulated device (the mock in `hyperwm-drm-mock`) hands out file
// descriptors that are one end of a Unix socket pair and registers a
// [`DrmDeviceHook`] for each of them. Every call of this crate that would
// reach the kernel through such an fd (`drm_ioctl`, `drm_ioctl_noarg`,
// `drm_mmap`, the `st_rdev` and sysfs lookups of the device functions) is
// served by the hook instead. Reads (`drm_handle_event`) and polling go to the
// socket itself, where the device writes its events. Real DRM nodes are
// character devices and never match, so production code pays one relaxed
// atomic load per call while no hook is registered.
//
// The registry is process-global (not thread-local) because the backend's
// commit thread issues atomic commits from a second thread.

//! Hooks that serve the DRM calls made on the fds of an in-process device.

use std::ffi::c_void;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use rustix::fs::{FileType, fstat};
use rustix::io::Errno;
use rustix::ioctl::Opcode;

use crate::device::DrmRoots;

/// The kernel side of an in-process DRM device, for the fds it registered
/// with [`drm_hook_register`].
pub trait DrmDeviceHook: Send + Sync {
    /// Serves one DRM ioctl issued on `fd`, as the kernel's `drm_ioctl` would.
    ///
    /// # Safety
    ///
    /// The caller passes what [`crate::drm_ioctl`] received: `arg` points to a
    /// valid, exclusively borrowed value of the structure that `request`
    /// encodes (null for requests without an argument), and every user
    /// pointer inside that structure is valid for the reads and writes the
    /// request defines.
    unsafe fn ioctl(
        &self,
        fd: BorrowedFd<'_>,
        request: Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno>;

    /// The `st_rdev` of the node `fd` stands for (`makedev(226, minor)`).
    fn rdev(&self, fd: BorrowedFd<'_>) -> u64;

    /// The sysfs and `/dev/dri` roots that describe this device, used by the
    /// fd based device lookups ([`crate::drm_get_device2`] and friends)
    /// instead of the real `/sys` and `/dev/dri`.
    fn roots(&self) -> DrmRoots;

    /// Resolves an mmap of `len` bytes at the fake offset `offset` (from
    /// `DRM_IOCTL_MODE_MAP_DUMB`) to a mappable file and the offset inside it.
    fn mmap_target(
        &self,
        fd: BorrowedFd<'_>,
        offset: u64,
        len: usize,
    ) -> Result<(OwnedFd, u64), Errno>;

    /// Whether `fd` is still an open file of this device. A closed client
    /// end frees its socket inode, which a later socket may reuse; the
    /// registry asks before it serves a call.
    fn is_open(&self, fd: BorrowedFd<'_>) -> bool;
}

type Key = (u64, u64);

struct Entry {
    key: Key,
    id: u64,
    hook: Weak<dyn DrmDeviceHook>,
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static REGISTRY: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Keeps a hook registered for one fd; dropping it unregisters the hook.
#[derive(Debug)]
#[must_use = "the hook is unregistered when the registration is dropped"]
pub struct DrmHookRegistration {
    id: u64,
}

impl Drop for DrmHookRegistration {
    fn drop(&mut self) {
        let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        let before = registry.len();
        registry.retain(|e| e.id != self.id);
        let removed = before - registry.len();
        drop(registry);
        ACTIVE.fetch_sub(removed, Ordering::Release);
    }
}

/// The identity of a socket fd: (`st_dev`, `st_ino`). `None` for anything
/// that is not a socket (real DRM nodes are character devices).
fn socket_key(fd: BorrowedFd<'_>) -> Option<Key> {
    let st = fstat(fd).ok()?;
    if FileType::from_raw_mode(st.st_mode) != FileType::Socket {
        return None;
    }
    Some((st.st_dev as u64, st.st_ino as u64))
}

/// Registers `hook` for `fd`, which must be a socket (one end of the
/// device's socket pair). Duplicates of `fd` share its inode and are served
/// by the same hook.
pub fn drm_hook_register(
    fd: impl AsFd,
    hook: &Arc<dyn DrmDeviceHook>,
) -> io::Result<DrmHookRegistration> {
    let key = socket_key(fd.as_fd())
        .ok_or_else(|| io::Error::from_raw_os_error(Errno::NOTSOCK.raw_os_error()))?;
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry.push(Entry {
        key,
        id,
        hook: Arc::downgrade(hook),
    });
    drop(registry);
    ACTIVE.fetch_add(1, Ordering::Release);
    Ok(DrmHookRegistration { id })
}

/// The hook serving `fd`, if `fd` belongs to an in-process device.
pub fn drm_hook_lookup(fd: BorrowedFd<'_>) -> Option<Arc<dyn DrmDeviceHook>> {
    if ACTIVE.load(Ordering::Acquire) == 0 {
        return None;
    }
    let key = socket_key(fd)?;
    let candidates: Vec<Arc<dyn DrmDeviceHook>> = {
        let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        registry
            .iter()
            .filter(|e| e.key == key)
            .filter_map(|e| e.hook.upgrade())
            .collect()
    };
    // The newest registration wins; an inode reused after a close is
    // recognised by the device itself.
    candidates.into_iter().rev().find(|hook| hook.is_open(fd))
}

/// The roots to describe the device behind `fd`: the hook's for an
/// in-process device, the real `/sys` and `/dev/dri` otherwise.
pub(crate) fn roots_for(fd: BorrowedFd<'_>) -> DrmRoots {
    drm_hook_lookup(fd)
        .map(|hook| hook.roots())
        .unwrap_or_default()
}
