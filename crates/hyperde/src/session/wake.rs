// How the session's loop wakes up. The
// script's loop woke on a socketpair that `signal.set_wakeup_fd` wrote to
// (`Session.run`; this project's code); here a pipe does it for the signals
// and for the bus threads.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.

//! Waking the session's loop: from other threads and from signal handlers.

use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

/// The read end the loop polls, and a [`Waker`] for its write end.
pub struct WakePipe {
    read: OwnedFd,
    write: Arc<OwnedFd>,
}

/// Wakes the loop (cheap to clone, usable from any thread).
#[derive(Clone)]
pub struct Waker {
    write: Arc<OwnedFd>,
}

impl WakePipe {
    /// A non-blocking, close-on-exec pipe.
    pub fn new() -> std::io::Result<WakePipe> {
        let (read, write) = rustix::pipe::pipe_with(
            rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK,
        )?;
        Ok(WakePipe {
            read,
            write: Arc::new(write),
        })
    }

    /// A waker for this pipe.
    pub fn waker(&self) -> Waker {
        Waker {
            write: self.write.clone(),
        }
    }

    /// The read end, for polling.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.read.as_fd()
    }

    /// Reads what is there: the signal numbers written by the handlers
    /// (other wake-ups write 0).
    pub fn drain(&self) -> Vec<i32> {
        let mut signals = Vec::new();
        let mut buffer = [0u8; 64];
        while let Ok(n) = rustix::io::read(&self.read, &mut buffer) {
            if n == 0 {
                break;
            }
            signals.extend(
                buffer[..n]
                    .iter()
                    .filter(|&&b| b != 0)
                    .map(|&b| i32::from(b)),
            );
        }
        signals
    }
}

impl Waker {
    /// Wakes the loop.
    pub fn wake(&self) {
        let _ = rustix::io::write(&*self.write, &[0]);
    }
}

/// The pipe the signal handler writes to (-1: none).
static SIGNAL_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn on_signal(signal: libc::c_int) {
    let fd = SIGNAL_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = signal as u8;
        // SAFETY: write(2) is async-signal-safe; the fd stays open for the
        // life of the process once installed (the pipe is never closed while
        // the handlers are in place).
        unsafe {
            libc::write(fd, (&byte as *const u8).cast(), 1);
        }
    }
}

/// Makes SIGTERM, SIGINT and SIGHUP write their number into `pipe` instead
/// of ending the process (the script's `on_signal`). SIGPIPE is already
/// ignored by Rust's runtime (and reset in children by `Command`).
pub fn install_signal_handlers(pipe: &WakePipe) -> std::io::Result<()> {
    SIGNAL_FD.store(pipe.write.as_raw_fd(), Ordering::SeqCst);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: an all-zero sigaction is valid; the handler only calls
        // async-signal-safe functions.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

/// Puts SIGTERM, SIGINT and SIGHUP back to their default dispositions (in a
/// child before exec the kernel does this for handled signals; this is for
/// the end of the session).
pub fn restore_signal_handlers() {
    SIGNAL_FD.store(-1, Ordering::SeqCst);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: restoring a default disposition.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakers_wake_and_carry_no_signal() {
        let pipe = WakePipe::new().unwrap();
        let waker = pipe.waker();
        std::thread::spawn(move || waker.wake()).join().unwrap();
        assert_eq!(pipe.drain(), Vec::<i32>::new());
        let fd = pipe.fd();
        let mut fds = [rustix::event::PollFd::new(
            &fd,
            rustix::event::PollFlags::IN,
        )];
        let zero = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        assert_eq!(
            rustix::event::poll(&mut fds, Some(&zero)).unwrap(),
            0,
            "drained"
        );
    }
}
