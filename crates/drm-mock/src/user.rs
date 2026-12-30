// HyperWM (mock-drm): access to the
// "user" memory an ioctl argument points to (the caller lives in the same
// process), and the socket, poll and clock helpers of the mock device.

//! User pointers, sockets and clocks.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use rustix::event::{PollFd, PollFlags, poll};
use rustix::fs::{FileType, fstat};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
use rustix::time::{ClockId, Timespec, clock_gettime};

/// The identity of an open file: (`st_dev`, `st_ino`).
pub type FileKey = (u64, u64);

/// The identity of `fd`.
pub fn file_key(fd: BorrowedFd<'_>) -> Result<FileKey, Errno> {
    let st = fstat(fd)?;
    Ok((st.st_dev as u64, st.st_ino as u64))
}

/// The identity of `fd` if it is a socket.
pub fn socket_key(fd: BorrowedFd<'_>) -> Option<FileKey> {
    let st = fstat(fd).ok()?;
    (FileType::from_raw_mode(st.st_mode) == FileType::Socket)
        .then_some((st.st_dev as u64, st.st_ino as u64))
}

/// A connected `SOCK_SEQPACKET` pair: (client end, device end). Each
/// message written to the device end is read whole from the client end.
pub fn seqpacket_pair() -> Result<(OwnedFd, OwnedFd), Errno> {
    let (client, device) = socketpair(
        AddressFamily::UNIX,
        SocketType::SEQPACKET,
        SocketFlags::CLOEXEC,
        None,
    )?;
    set_nonblocking(&device)?;
    Ok((client, device))
}

/// Writes one message to a socket without raising `SIGPIPE` when the peer
/// has gone (the error is returned instead).
pub fn send_packet(fd: impl AsFd, bytes: &[u8]) -> Result<usize, Errno> {
    rustix::net::send(
        fd,
        bytes,
        rustix::net::SendFlags::NOSIGNAL | rustix::net::SendFlags::DONTWAIT,
    )
}

/// Puts `fd` in non-blocking mode.
pub fn set_nonblocking(fd: impl AsFd) -> Result<(), Errno> {
    let flags = rustix::fs::fcntl_getfl(&fd)?;
    rustix::fs::fcntl_setfl(&fd, flags | rustix::fs::OFlags::NONBLOCK)
}

/// Whether the peer of the socket `device_end` has closed its end (every
/// duplicate of it).
pub fn peer_closed(device_end: BorrowedFd<'_>) -> bool {
    let mut fds = [PollFd::new(&device_end, PollFlags::IN | PollFlags::RDHUP)];
    let zero = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    match poll(&mut fds, Some(&zero)) {
        Ok(_) => fds[0]
            .revents()
            .intersects(PollFlags::HUP | PollFlags::RDHUP | PollFlags::ERR),
        Err(_) => true,
    }
}

/// Whether `fd` polls readable right now.
pub fn readable(fd: BorrowedFd<'_>) -> bool {
    let mut fds = [PollFd::new(&fd, PollFlags::IN)];
    let zero = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    matches!(poll(&mut fds, Some(&zero)), Ok(n) if n > 0 && fds[0].revents().contains(PollFlags::IN))
}

/// `CLOCK_MONOTONIC` in nanoseconds.
pub fn monotonic_ns() -> i64 {
    let ts = clock_gettime(ClockId::Monotonic);
    ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64
}

/// `CLOCK_REALTIME` in nanoseconds.
pub fn realtime_ns() -> i64 {
    let ts = clock_gettime(ClockId::Realtime);
    ts.tv_sec as i64 * 1_000_000_000 + ts.tv_nsec as i64
}

/// Reads `count` values of `T` from the user pointer `ptr`. A null pointer
/// is accepted only for `count == 0`.
///
/// # Safety
///
/// `ptr` must be valid for reading `count` values of `T` (the ioctl contract
/// of [`hyperwm_drm::DrmDeviceHook::ioctl`]).
pub unsafe fn read_array<T: Copy>(ptr: u64, count: usize) -> Result<Vec<T>, Errno> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr == 0 {
        return Err(Errno::FAULT);
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: the caller guarantees `count` readable values; unaligned
        // reads because user buffers carry no alignment promise.
        out.push(unsafe { std::ptr::read_unaligned((ptr as usize as *const T).add(i)) });
    }
    Ok(out)
}

/// Writes `values` to the user pointer `ptr`.
///
/// # Safety
///
/// `ptr` must be valid for writing `values.len()` values of `T`.
pub unsafe fn write_array<T: Copy>(ptr: u64, values: &[T]) -> Result<(), Errno> {
    if values.is_empty() {
        return Ok(());
    }
    if ptr == 0 {
        return Err(Errno::FAULT);
    }
    for (i, v) in values.iter().enumerate() {
        // SAFETY: the caller guarantees room for `values.len()` values.
        unsafe { std::ptr::write_unaligned((ptr as usize as *mut T).add(i), *v) };
    }
    Ok(())
}

/// Copies at most `capacity` of `values` to `ptr` (the "copy what fits"
/// rule of the list ioctls).
///
/// # Safety
///
/// `ptr` must be valid for writing `capacity` values of `T`.
pub unsafe fn write_up_to<T: Copy>(ptr: u64, capacity: u32, values: &[T]) -> Result<(), Errno> {
    let n = values.len().min(capacity as usize);
    // SAFETY: forwarded; `n <= capacity`.
    unsafe { write_array(ptr, &values[..n]) }
}

/// The argument structure behind an ioctl's `arg` pointer.
///
/// # Safety
///
/// `arg` must point to a valid, exclusively borrowed `T` (the ioctl
/// contract).
pub unsafe fn arg_mut<'a, T>(arg: *mut std::ffi::c_void) -> Result<&'a mut T, Errno> {
    if arg.is_null() {
        return Err(Errno::FAULT);
    }
    // SAFETY: forwarded from the caller.
    Ok(unsafe { &mut *arg.cast::<T>() })
}
