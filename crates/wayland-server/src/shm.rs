// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-shm.c (shm_pool mapping, wl_shm_buffer_begin_access,
//                      wl_shm_buffer_end_access, the SIGBUS handler)
// See LICENSES/wayland-MIT.txt.
//
// PORT: the pool is a plain mapping without a resource; the compositor implements
// wl_shm itself, so `wl_display_init_shm`, the shm
// global, pools-as-resources and wl_shm_buffer are not ported.
// PORT: `end_access` returns true when the fallback mapping was used; the
// caller posts wl_shm.error INVALID_FD ("error accessing SHM buffer") on its
// buffer resource, which upstream does inside wl_shm_buffer_end_access.
// PORT: `resize` re-checks `sigbus_is_impossible` against the file size
// (upstream keeps the value computed at pool creation, so a sealed pool grown
// past its file would fault without the guard).
// PORT: the per-thread SIGBUS data is a `thread_local!` of plain `Cell`s
// instead of a pthread key (read from the signal handler, no allocation).

use std::cell::Cell;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Once, OnceLock};

/// A shared memory mapping of a client's fd (`struct wl_shm_pool` mapping).
pub struct ShmPool {
    fd: OwnedFd,
    data: *mut u8,
    size: usize,
    /// Port of `sigbus_is_impossible`: the fd is sealed against shrinking.
    sigbus_is_impossible: bool,
}

fn map(fd: &OwnedFd, size: usize) -> io::Result<*mut u8> {
    // SAFETY: mapping a caller-provided fd; the kernel validates everything.
    let data = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        )
    };
    if data == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    Ok(data.cast())
}

impl ShmPool {
    /// Maps `size` bytes of `fd` with `PROT_READ | PROT_WRITE`, `MAP_SHARED`.
    pub fn map(fd: OwnedFd, size: usize) -> io::Result<ShmPool> {
        if size == 0 || size > isize::MAX as usize {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        // SAFETY: plain fcntl; fails harmlessly on fds that do not support seals.
        let seals = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GET_SEALS) };
        let sigbus_is_impossible = if seals != -1 && seals & libc::F_SEAL_SHRINK != 0 {
            let st = rustix::fs::fstat(&fd)?;
            st.st_size >= 0 && st.st_size as u64 >= size as u64
        } else {
            false
        };
        let data = map(&fd, size)?;
        Ok(ShmPool {
            fd,
            data,
            size,
            sigbus_is_impossible,
        })
    }

    /// Port of `shm_pool_grow_mapping` (`mremap` with `MREMAP_MAYMOVE`).
    pub fn resize(&mut self, size: usize) -> io::Result<()> {
        if size == 0 || size > isize::MAX as usize {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        // SAFETY: `data`/`size` describe our live mapping.
        let data = unsafe { libc::mremap(self.data.cast(), self.size, size, libc::MREMAP_MAYMOVE) };
        if data == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        self.data = data.cast();
        self.size = size;
        if self.sigbus_is_impossible {
            let st = rustix::fs::fstat(&self.fd)?;
            self.sigbus_is_impossible = st.st_size >= 0 && st.st_size as u64 >= size as u64;
        }
        Ok(())
    }

    pub fn data(&self) -> *mut u8 {
        self.data
    }

    pub fn len(&self) -> usize {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }
}

impl Drop for ShmPool {
    fn drop(&mut self) {
        // SAFETY: unmapping our own mapping.
        unsafe { libc::munmap(self.data.cast(), self.size) };
    }
}

thread_local! {
    /// `struct wl_shm_sigbus_data`: the pool being accessed on this thread.
    static CURRENT_POOL_DATA: Cell<usize> = const { Cell::new(0) };
    static CURRENT_POOL_SIZE: Cell<usize> = const { Cell::new(0) };
    static ACCESS_COUNT: Cell<u32> = const { Cell::new(0) };
    static FALLBACK_MAPPING_USED: Cell<bool> = const { Cell::new(false) };
}

static INIT_SIGBUS: Once = Once::new();
/// The action replaced by ours; read from the handler (an atomic load).
static OLD_SIGBUS_ACTION: OnceLock<libc::sigaction> = OnceLock::new();

/// Port of `reraise_sigbus`.
fn reraise_sigbus() {
    // SAFETY: restores the action saved at installation and re-raises;
    // OLD_SIGBUS_ACTION is written once before the handler is installed.
    unsafe {
        match OLD_SIGBUS_ACTION.get() {
            Some(old) => {
                libc::sigaction(libc::SIGBUS, old, std::ptr::null_mut());
            }
            None => {
                libc::signal(libc::SIGBUS, libc::SIG_DFL);
            }
        }
        libc::raise(libc::SIGBUS);
    }
}

/// Port of `sigbus_handler`.
extern "C" fn sigbus_handler(
    _signum: libc::c_int,
    info: *mut libc::siginfo_t,
    _ctx: *mut libc::c_void,
) {
    let pool_data = CURRENT_POOL_DATA.with(|c| c.get());
    let pool_size = CURRENT_POOL_SIZE.with(|c| c.get());
    if pool_data == 0 {
        reraise_sigbus();
        return;
    }
    // SAFETY: the kernel passes a valid siginfo_t for SA_SIGINFO handlers.
    let addr = unsafe { (*info).si_addr() } as usize;
    // If the offending address is outside the mapped space for the pool then
    // the error is a real problem so we'll reraise the signal.
    if addr < pool_data || addr >= pool_data + pool_size {
        reraise_sigbus();
        return;
    }
    FALLBACK_MAPPING_USED.with(|c| c.set(true));
    // This should replace the previous mapping.
    // SAFETY: replaces exactly the pool's own mapping with zero pages.
    let r = unsafe {
        libc::mmap(
            pool_data as *mut libc::c_void,
            pool_size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_FIXED | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if r == libc::MAP_FAILED {
        reraise_sigbus();
    }
}

/// Port of `init_sigbus_data_key`.
fn init_sigbus() {
    INIT_SIGBUS.call_once(|| {
        // SAFETY: installs a process-wide SA_SIGINFO handler; `old` is saved
        // before the new handler can run.
        unsafe {
            let mut new_action: libc::sigaction = std::mem::zeroed();
            new_action.sa_sigaction = sigbus_handler as *const () as usize;
            new_action.sa_flags = libc::SA_SIGINFO | libc::SA_NODEFER;
            libc::sigemptyset(&mut new_action.sa_mask);
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGBUS, std::ptr::null(), &mut old);
            let _ = OLD_SIGBUS_ACTION.set(old);
            libc::sigaction(libc::SIGBUS, &new_action, std::ptr::null_mut());
        }
    });
}

/// Port of `wl_shm_buffer_begin_access`: until the matching `end_access`, a
/// SIGBUS inside the pool (the client truncated its file) replaces the pool
/// with zero pages instead of killing the process.
#[track_caller]
pub fn begin_access(pool: &ShmPool) {
    if pool.sigbus_is_impossible {
        return;
    }
    init_sigbus();
    let current = CURRENT_POOL_DATA.with(|c| c.get());
    assert!(
        current == 0 || current == pool.data as usize,
        "begin_access: another pool is being accessed on this thread"
    );
    CURRENT_POOL_SIZE.with(|c| c.set(pool.size));
    CURRENT_POOL_DATA.with(|c| c.set(pool.data as usize));
    ACCESS_COUNT.with(|c| c.set(c.get() + 1));
}

/// Port of `wl_shm_buffer_end_access`. Returns true when the access faulted
/// and the fallback mapping was used.
#[track_caller]
pub fn end_access(pool: &ShmPool) -> bool {
    if pool.sigbus_is_impossible {
        return false;
    }
    let count = ACCESS_COUNT.with(|c| c.get());
    assert!(count >= 1, "end_access without begin_access");
    ACCESS_COUNT.with(|c| c.set(count - 1));
    if count - 1 == 0 {
        let used = FALLBACK_MAPPING_USED.with(|c| c.replace(false));
        CURRENT_POOL_DATA.with(|c| c.set(0));
        CURRENT_POOL_SIZE.with(|c| c.set(0));
        return used;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::FromRawFd;

    fn memfd(size: i64, flags: libc::c_uint) -> OwnedFd {
        // SAFETY: plain syscalls on a fresh memfd.
        unsafe {
            let fd = libc::memfd_create(c"hyperwm-shm-test".as_ptr(), libc::MFD_CLOEXEC | flags);
            assert!(fd >= 0);
            assert_eq!(libc::ftruncate(fd, size), 0);
            OwnedFd::from_raw_fd(fd)
        }
    }

    #[test]
    fn map_read_write_resize() {
        let fd = memfd(8192, 0);
        let mut pool = ShmPool::map(fd, 4096).unwrap();
        // SAFETY: inside the mapping.
        unsafe { *pool.data().add(10) = 42 };
        pool.resize(8192).unwrap();
        assert_eq!(pool.len(), 8192);
        // SAFETY: inside the mapping.
        assert_eq!(unsafe { *pool.data().add(10) }, 42);
    }

    #[test]
    fn truncated_pool_does_not_kill_the_process() {
        let fd = memfd(8192, 0);
        let pool = ShmPool::map(fd.try_clone().unwrap(), 8192).unwrap();
        // SAFETY: the client shrinks its file under our mapping.
        assert_eq!(unsafe { libc::ftruncate(fd.as_raw_fd(), 0) }, 0);
        begin_access(&pool);
        // SAFETY: the read faults; the handler maps zero pages over the pool.
        let v = unsafe { std::ptr::read_volatile(pool.data().add(4096)) };
        assert_eq!(v, 0);
        assert!(end_access(&pool));
        // A clean access afterwards reports nothing.
        begin_access(&pool);
        assert!(!end_access(&pool));
    }

    #[test]
    fn sealed_pool_skips_the_guard() {
        let fd = memfd(4096, libc::MFD_ALLOW_SEALING);
        // SAFETY: plain fcntl.
        assert_eq!(
            unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_SHRINK) },
            0
        );
        let pool = ShmPool::map(fd, 4096).unwrap();
        assert!(pool.sigbus_is_impossible);
        begin_access(&pool);
        assert!(!end_access(&pool));
    }
}
