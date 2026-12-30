//! The in-process device hook (HyperWM idiom): calls
//! on a registered socket fd reach the hook, never the kernel; other fds are
//! not affected.

use std::ffi::c_void;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use hyperwm_drm::*;
use rustix::io::Errno;
use rustix::ioctl::Opcode;

struct TestHook {
    calls: AtomicU32,
    roots: DrmRoots,
    /// What `mmap_target` hands out: a file and its offset for one fake offset.
    mapping: Option<(std::fs::File, u64, u64)>,
}

impl DrmDeviceHook for TestHook {
    unsafe fn ioctl(
        &self,
        _fd: BorrowedFd<'_>,
        request: Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if request == DRM_IOCTL_GET_CAP {
            // SAFETY: the caller passes the request's structure.
            let cap = unsafe { &mut *arg.cast::<DrmGetCap>() };
            cap.value = if cap.capability == DRM_CAP_DUMB_BUFFER {
                1
            } else {
                0
            };
            return Ok(());
        }
        if request == DRM_IOCTL_SET_MASTER {
            assert!(arg.is_null());
            return Ok(());
        }
        Err(Errno::INVAL)
    }

    fn rdev(&self, _fd: BorrowedFd<'_>) -> u64 {
        rustix::fs::makedev(DRM_MAJOR, 0)
    }

    fn roots(&self) -> DrmRoots {
        self.roots.clone()
    }

    fn mmap_target(
        &self,
        _fd: BorrowedFd<'_>,
        offset: u64,
        _len: usize,
    ) -> Result<(OwnedFd, u64), Errno> {
        match &self.mapping {
            Some((file, fake, real)) if *fake == offset => {
                Ok((file.try_clone().map_err(|_| Errno::NOMEM)?.into(), *real))
            }
            _ => Err(Errno::NODEV),
        }
    }

    fn is_open(&self, _fd: BorrowedFd<'_>) -> bool {
        true
    }
}

#[test]
fn hooked_fd_is_served_by_the_hook() {
    let (client, _peer) = UnixStream::pair().unwrap();
    let hook = Arc::new(TestHook {
        calls: AtomicU32::new(0),
        roots: DrmRoots::default(),
        mapping: None,
    });
    let dyn_hook: Arc<dyn DrmDeviceHook> = hook.clone();
    let registration = drm_hook_register(client.as_fd(), &dyn_hook).unwrap();

    assert_eq!(drm_get_cap(client.as_fd(), DRM_CAP_DUMB_BUFFER).unwrap(), 1);
    assert_eq!(drm_get_cap(client.as_fd(), DRM_CAP_PRIME).unwrap(), 0);
    drm_set_master(client.as_fd()).unwrap();
    assert!(drm_mode_get_resources(client.as_fd()).is_err());
    assert!(drm_hook_lookup(client.as_fd()).is_some());
    // A duplicate shares the inode and the hook.
    let dup = client.try_clone().unwrap();
    assert_eq!(drm_get_cap(dup.as_fd(), DRM_CAP_DUMB_BUFFER).unwrap(), 1);
    assert_eq!(hook.calls.load(Ordering::Relaxed), 5);

    drop(registration);
    assert!(drm_hook_lookup(client.as_fd()).is_none());
    // Without the hook the socket goes to the kernel, which rejects a DRM ioctl.
    assert!(drm_get_cap(client.as_fd(), DRM_CAP_DUMB_BUFFER).is_err());
}

#[test]
fn other_sockets_are_not_hooked() {
    let (client, _peer) = UnixStream::pair().unwrap();
    let (other, _other_peer) = UnixStream::pair().unwrap();
    let hook: Arc<dyn DrmDeviceHook> = Arc::new(TestHook {
        calls: AtomicU32::new(0),
        roots: DrmRoots::default(),
        mapping: None,
    });
    let _registration = drm_hook_register(client.as_fd(), &hook).unwrap();
    assert!(drm_hook_lookup(other.as_fd()).is_none());
    assert!(drm_get_cap(other.as_fd(), DRM_CAP_DUMB_BUFFER).is_err());
}

#[test]
fn rdev_and_roots_come_from_the_hook() {
    let (client, _peer) = UnixStream::pair().unwrap();
    let base = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("drm-hook-tests");
    let hook: Arc<dyn DrmDeviceHook> = Arc::new(TestHook {
        calls: AtomicU32::new(0),
        roots: DrmRoots {
            sysfs: base.join("sys-that-does-not-exist"),
            dev_dri: base.join("dev-dri"),
        },
        mapping: None,
    });
    let _registration = drm_hook_register(client.as_fd(), &hook).unwrap();
    // The fixture tree is missing, so the lookup fails on the hook's roots
    // (never on the real /sys, where 226:0 may exist).
    assert!(drm_get_node_type_from_fd(client.as_fd()).is_err());
    assert!(drm_get_device2(client.as_fd(), 0).is_err());
}

#[test]
fn registering_a_non_socket_fails() {
    let file = std::fs::File::open(env!("CARGO_MANIFEST_DIR")).unwrap();
    let hook: Arc<dyn DrmDeviceHook> = Arc::new(TestHook {
        calls: AtomicU32::new(0),
        roots: DrmRoots::default(),
        mapping: None,
    });
    assert!(drm_hook_register(file.as_fd(), &hook).is_err());
}

#[test]
fn mmap_maps_the_file_the_hook_names() {
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("drm-hook-mmap");
    std::fs::write(&path, [0u8; 8192]).unwrap();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    let (client, _peer) = UnixStream::pair().unwrap();
    let hook: Arc<dyn DrmDeviceHook> = Arc::new(TestHook {
        calls: AtomicU32::new(0),
        roots: DrmRoots::default(),
        mapping: Some((file, 0x1_0000_0000, 4096)),
    });
    let _registration = drm_hook_register(client.as_fd(), &hook).unwrap();
    // The fake offset resolves to the second page of the file.
    let mut map = drm_mmap(client.as_fd(), 4096, 0x1_0000_0000).unwrap();
    assert_eq!(map.len(), 4096);
    map.as_mut_slice()[..3].copy_from_slice(b"abc");
    drop(map);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[4096..4099], b"abc");
    assert_eq!(&bytes[..3], &[0, 0, 0]);
    // Unknown offsets are the hook's error.
    assert_eq!(
        drm_mmap(client.as_fd(), 4096, 0x2000)
            .unwrap_err()
            .raw_os_error(),
        Some(Errno::NODEV.raw_os_error())
    );
}
