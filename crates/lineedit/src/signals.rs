// HyperWM (lineedit). Replaces the
// signal handling of GNU readline (GPL, never read): while a line is edited
// in raw mode, a fatal signal that arrives from outside (SIGHUP, SIGINT,
// SIGQUIT, SIGTERM) first puts the terminal back and then takes its normal
// course. Written from POSIX `signal(2)` and `termios`.

//! Restoring the terminal when a fatal signal arrives during editing.
//!
//! A terminal in raw mode has no signal keys, so Ctrl-C is a key the editor
//! reads; but a signal sent by another process (`kill`, a closing terminal
//! emulator, a service manager) is not a key and would end the process with
//! the terminal still raw. [`FatalSignalGuard`] installs, for the duration of
//! the editing, a handler for those signals that restores the saved terminal
//! attributes, sets the signal back to the default action and raises it
//! again, so the process still dies of the signal.
//!
//! `sigaction` and `signal` are not exposed by `rustix` without its
//! libc-implementer `runtime` module (and an architecture-specific
//! `sa_restorer` there), so the C library's own `signal` is looked up at run
//! time in the running program with `libloading` (`dlopen(NULL)`), the way
//! the rest of the workspace reaches libraries. Where that is not possible
//! (a static executable without a dynamic loader) no handler is installed and
//! the guard does nothing.

use std::ffi::c_int;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, TryLockError};

use rustix::process::{Signal, getpid, kill_process};
use rustix::termios::{OptionalActions, Termios, tcsetattr};

/// The signals whose default action ends the process and that can reach a
/// program from outside while it reads a line.
pub const FATAL_SIGNALS: [Signal; 4] = [Signal::HUP, Signal::INT, Signal::QUIT, Signal::TERM];

/// `signal(2)`: the handler and the result are a function address, `SIG_DFL`
/// (0), `SIG_IGN` (1) or `SIG_ERR` (-1).
type SignalFn = unsafe extern "C" fn(c_int, usize) -> usize;

const SIG_DFL: usize = 0;
const SIG_ERR: usize = usize::MAX;

/// The terminal state the handler restores.
static SAVED: Mutex<Option<(OwnedFd, Termios)>> = Mutex::new(None);

/// The dispositions found when the guard was installed, per entry of
/// [`FATAL_SIGNALS`]; `SIG_DFL` for a signal the guard does not handle.
static PREVIOUS: [AtomicUsize; FATAL_SIGNALS.len()] =
    [const { AtomicUsize::new(SIG_DFL) }; FATAL_SIGNALS.len()];

/// The C library's `signal`, looked up once.
static FOUND: OnceLock<Option<SignalFn>> = OnceLock::new();

/// Looks `signal` up in the running program once.
fn signal_fn() -> Option<SignalFn> {
    *FOUND.get_or_init(|| {
        // SAFETY: opening the running program's own handle runs no
        // initialisation code, and the symbol is the C library's `signal`
        // with the signature given in `SignalFn`; the library handle is
        // leaked, so the address stays valid for the process's lifetime.
        unsafe {
            // `Library::this` would panic where `dlopen(NULL)` fails.
            let library =
                libloading::os::unix::Library::open(None::<&str>, libloading::os::unix::RTLD_LAZY)
                    .ok()?;
            let symbol = library.get::<SignalFn>(b"signal\0").ok().map(|s| *s);
            std::mem::forget(library);
            symbol
        }
    })
}

fn index_of(signal: c_int) -> Option<usize> {
    FATAL_SIGNALS.iter().position(|s| s.as_raw() == signal)
}

/// Calls `signal(number, handler)` and returns the previous disposition.
fn set_disposition(function: SignalFn, number: c_int, handler: usize) -> usize {
    // SAFETY: `signal` is called with a valid signal number and either a
    // disposition constant or the address of an `extern "C" fn(c_int)`.
    unsafe { function(number, handler) }
}

/// The handler. Only async-signal-safe operations: atomics, `try_lock` (never
/// blocks), the `tcsetattr` system call, `signal` and `kill`.
extern "C" fn on_fatal_signal(number: c_int) {
    let Some(index) = index_of(number) else {
        return;
    };
    let Some(Some(function)) = FOUND.get().copied() else {
        return;
    };
    // A signal that arrives in the instant between the guard installing this
    // handler and putting back a disposition it does not replace (ignored or
    // handled by the program itself) is swallowed: that disposition is not
    // ours to run.
    if PREVIOUS[index].load(Ordering::SeqCst) != SIG_DFL {
        return;
    }
    let saved = match SAVED.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        // The guard is being installed or removed: the terminal is not (or no
        // longer) in the raw mode of the editor.
        Err(TryLockError::WouldBlock) => None,
    };
    if let Some(saved) = saved
        && let Some((fd, termios)) = saved.as_ref()
    {
        let _ = tcsetattr(fd, OptionalActions::Now, termios);
    }
    set_disposition(function, number, SIG_DFL);
    // The signal is blocked while its handler runs: it is delivered, with the
    // default action, when the handler returns.
    if let Some(signal) = FATAL_SIGNALS.get(index) {
        let _ = kill_process(getpid(), *signal);
    }
}

/// Keeps the terminal-restoring handlers installed while it is alive.
#[derive(Debug)]
pub struct FatalSignalGuard {
    /// The signals this guard replaced the default action of.
    installed: Vec<usize>,
}

impl FatalSignalGuard {
    /// Installs the handlers for the signals that still have their default
    /// action; `fd` (a duplicate of the terminal) and `original` are what the
    /// handler restores. Signals that are ignored or handled by the program
    /// are left alone. Returns a guard that does nothing when `signal` cannot
    /// be found.
    pub fn install(fd: OwnedFd, original: Termios) -> Self {
        let Some(function) = signal_fn() else {
            return Self {
                installed: Vec::new(),
            };
        };
        *SAVED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((fd, original));
        let mut installed = Vec::new();
        for (index, signal) in FATAL_SIGNALS.iter().enumerate() {
            PREVIOUS[index].store(SIG_DFL, Ordering::SeqCst);
            let previous = set_disposition(
                function,
                signal.as_raw(),
                on_fatal_signal as extern "C" fn(c_int) as usize,
            );
            if previous == SIG_DFL {
                installed.push(index);
            } else {
                // Ignored or handled by the program (or an error): put it back.
                PREVIOUS[index].store(previous, Ordering::SeqCst);
                if previous != SIG_ERR {
                    set_disposition(function, signal.as_raw(), previous);
                }
            }
        }
        Self { installed }
    }

    /// The signals this guard handles.
    pub fn signals(&self) -> Vec<Signal> {
        self.installed.iter().map(|&i| FATAL_SIGNALS[i]).collect()
    }
}

impl Drop for FatalSignalGuard {
    fn drop(&mut self) {
        if let Some(function) = signal_fn() {
            for &index in &self.installed {
                set_disposition(function, FATAL_SIGNALS[index].as_raw(), SIG_DFL);
            }
        }
        *SAVED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
}
