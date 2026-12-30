// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// `run_main` takes the arguments, the state, the signal pipe and the logger as parameters, so the tests run the whole watchdog in process; `run_process` hands it the process's own and installs the signal handlers.
// The program is `start-hyperwm`, starts `hyperwm` by default (`--path` overrides it) and says so in its help.
// SIGTERM and SIGINT are handled with `SA_RESTART`; the handler writes the signal's number to a pipe and the watchdog's loop does the quitting (core/instance.rs).

//! start-hyperwm: the watchdog that keeps the compositor running.

pub mod core;
pub mod helpers;

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering};

use crate::core::instance::{CompositorInstance, Outcome};
use crate::core::state::State;
use crate::helpers::logger::StartLogger;
use crate::helpers::nix::{nix_environment_ok, should_use_nix_gl};

/// The text of `--help`.
pub const HELP_INFO: &str = r#"start-hyperwm - A binary to properly start HyperWM via a watchdog process.
Any arguments after -- are passed to HyperWM. For HyperWM help, run start-hyperwm -- --help or hyperwm --help

Additional arguments for start-hyperwm:
 --path [path]       -> Override HyperWM path
 --no-nixgl          -> Force disable nixGL
 --force-nixgl       -> Force enable nixGL
"#;

/// The write end of the signal pipe, for the handler (-1 before it exists).
static SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

/// The pipe the SIGTERM and SIGINT handlers write to.
pub struct SignalPipe {
    read: OwnedFd,
    // Keeps the write end open for the handler.
    _write: OwnedFd,
}

impl SignalPipe {
    /// The end `CompositorInstance::run` watches.
    pub fn read_fd(&self) -> BorrowedFd<'_> {
        self.read.as_fd()
    }
}

/// The signal handler: tells the loop (async-signal-safe: one `write`).
extern "C" fn on_signal(signal: libc::c_int) {
    let fd = SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd < 0 {
        return;
    }
    let byte = signal as u8;
    // SAFETY: `write` is async-signal-safe and reads one byte of `byte`;
    // errno is put back, as a handler must.
    unsafe {
        let errno = errno_location();
        let saved = *errno;
        libc::write(fd, (&raw const byte).cast(), 1);
        *errno = saved;
    }
}

/// The address of the thread's `errno`.
#[cfg(any(target_os = "linux", target_os = "emscripten", target_os = "l4re"))]
fn errno_location() -> *mut libc::c_int {
    // SAFETY: returns the calling thread's errno.
    unsafe { libc::__errno_location() }
}

/// The address of the thread's `errno`.
#[cfg(any(target_os = "freebsd", target_os = "dragonfly", target_os = "macos"))]
fn errno_location() -> *mut libc::c_int {
    // SAFETY: returns the calling thread's errno.
    unsafe { libc::__error() }
}

/// The address of the thread's `errno`.
#[cfg(any(target_os = "openbsd", target_os = "netbsd", target_os = "android"))]
fn errno_location() -> *mut libc::c_int {
    // SAFETY: returns the calling thread's errno.
    unsafe { libc::__errno() }
}

/// Handles `signal` with `on_signal`
/// (`SA_RESTART`); a failure is logged.
fn terminate_child_on_signal(signal: libc::c_int, log: &StartLogger) {
    // SAFETY: `sigaction` is plain data; the handler is async-signal-safe.
    let ret = unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = libc::SA_RESTART;
        libc::sigaction(signal, &sa, std::ptr::null_mut())
    };

    if ret != 0 {
        log.warn(format!(
            "Failed to set up handler for signal {}: {}",
            signal,
            std::io::Error::last_os_error()
        ));
    }
}

/// Makes the signal pipe and handles SIGTERM and SIGINT with it. `None`
/// where the pipe cannot be made (the signals then keep their default
/// action).
pub fn install_terminate_handlers(log: &StartLogger) -> Option<SignalPipe> {
    let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).ok()?;
    // The handler must never block: the write end is non-blocking.
    rustix::fs::fcntl_setfl(&write, rustix::fs::OFlags::NONBLOCK).ok()?;

    let raw = std::os::fd::AsRawFd::as_raw_fd(&write);
    SIGNAL_WRITE_FD.store(raw, Ordering::SeqCst);

    terminate_child_on_signal(libc::SIGTERM, log);
    terminate_child_on_signal(libc::SIGINT, log);

    Some(SignalPipe {
        read,
        _write: write,
    })
}

/// Parses the command line (the arguments after the program's name)
/// and runs the compositor under the watchdog until it ends cleanly.
/// Returns the exit status.
pub fn run_main(args: &[String], log: &StartLogger, signals: Option<&SignalPipe>) -> i32 {
    let mut state = State::default();

    let mut start_argv = None;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();

        if arg == "--" {
            start_argv = Some(i + 1);
            break;
        }
        if arg == "-h" || arg == "--help" {
            println!("{HELP_INFO}");
            return 0;
        }
        if arg == "--path" || arg == "-p" {
            if i + 1 >= args.len() {
                println!("{arg} requires a path");
                return 1;
            }

            i += 1;
            state.custom_path = Some(args[i].clone());
            i += 1;
            continue;
        }
        if arg == "--no-nixgl" {
            state.no_nix_gl = true;
            i += 1;
            continue;
        }
        if arg == "--force-nixgl" {
            state.force_nix_gl = true;
            i += 1;
            continue;
        }

        i += 1;
    }

    if let Some(start) = start_argv {
        state.raw_argv_no_bin_path = args[start..].to_vec();
    }

    if !state.raw_argv_no_bin_path.is_empty() {
        log.warn("Arguments after -- are passed to HyperWM");
    }

    // check if our environment is OK
    if let Err(error) = nix_environment_ok(&state, log) {
        log.err(format!("Nix environment check failed:\n{error}"));
        return 1;
    }

    if should_use_nix_gl(&state, log) {
        log.debug("HyperWM was compiled with Nix - will use nixGL");
    }

    let mut safe_mode = false;
    let mut locked_crash = false;

    loop {
        let mut instance = CompositorInstance::new();
        let outcome = instance.run(
            &state,
            log,
            safe_mode,
            locked_crash,
            signals.map(SignalPipe::read_fd),
        );
        locked_crash = instance.compositor_locked;
        drop(instance);

        match outcome {
            // A SIGTERM or SIGINT: the compositor was told to quit.
            Outcome::Terminated => return 0,
            Outcome::Fatal => return 1,
            Outcome::Crashed => {
                log.err("HyperWM exit not-cleanly, restarting");
                safe_mode = true;
                continue;
            }
            Outcome::Clean => {
                log.debug("HyperWM exit cleanly.");
                break;
            }
        }
    }

    0
}

/// Runs the watchdog for the process: the logger, the signal handlers and the process's
/// own arguments. Returns the exit status.
pub fn run_process() -> i32 {
    let log = StartLogger::new();
    let signals = install_terminate_handlers(&log);

    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    run_main(&args, &log, signals.as_ref())
}
