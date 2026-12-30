// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// `main` owns the `CompositorInstance` and passes the signal pipe to `run`. The SIGTERM and SIGINT handlers cannot ask the instance to quit directly (that joins a thread, which is not async-signal-safe); a handler writes a byte to a pipe instead and `run` watches the pipe's read end beside the other two descriptors, calls `force_quit` and returns `Outcome::Terminated`, which ends the program with status 0.
// The compositor is started with `std::process::Command` (it searches `PATH` as `execvp` does); `prctl(PR_SET_PDEATHSIG)` runs between fork and exec (`pre_exec`) on Linux and FreeBSD through rustix; a program that cannot be started is logged and counts as the child's `exit(1)`: the wake-up thread reports "exited with code 1".
// The thread that waits for the compositor cannot log (hyperwm-utils' loggers are `!Send`): it returns what it saw (`WaitReport`) and the main thread logs it when the thread has woken it, just before "HyperWM exit, breaking poll, checking state". The report is therefore logged after the wake-up, which can put it after an event line the main thread logs for the same wake-up.
// The wake-up pipe's write end belongs to that thread alone, so the read end is at its end when the thread is gone.
// The descriptors are `OwnedFd`s; a failed `pipe()` or `poll()` is `Outcome::Fatal`, which ends the program with status 1.
// `force_quit` does not send SIGTERM to a compositor that has been reaped (its pid may belong to another process by now) or was never started (the pid would be -1, which is every process).
// The logger flushes after every line (hyperwm-utils' logger does it).

//! `CompositorInstance`: one run of the compositor under the watchdog.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::FdFlags;
use rustix::pipe::PipeFlags;
use rustix::process::{Pid, Signal};

use crate::core::state::State;
use crate::helpers::logger::StartLogger;
use crate::helpers::nix::should_use_nix_gl;

/// How a run of the compositor ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The compositor ended cleanly (or never got to initialise), the
    /// watchdog ends too.
    Clean,
    /// The compositor died after it had initialised without announcing its
    /// end; restart it.
    Crashed,
    /// A SIGTERM or SIGINT arrived: the compositor was told to quit and has
    /// ended.
    Terminated,
    /// A pipe or `poll` failed: the watchdog ends with status 1.
    Fatal,
}

/// What the thread that waits for the compositor saw.
#[derive(Debug)]
enum WaitOutcome {
    /// The compositor exited with a status.
    Exited(i32),
    /// A signal terminated the compositor.
    Signaled(i32),
    /// Waiting for the compositor failed.
    WaitFailed(io::Error),
}

/// The thread's report to the main thread.
#[derive(Debug)]
struct WaitReport {
    outcome: WaitOutcome,
    /// The write to the wake-up pipe failed.
    wake_error: Option<io::Error>,
}

/// One run of the compositor under the watchdog.
pub struct CompositorInstance {
    /// The compositor's pid.
    pid: Option<i32>,
    /// What the compositor writes to the watchdog.
    from_compositor: Option<OwnedFd>,
    /// The end the compositor inherits (`--watchdog-fd`).
    to_compositor: Option<OwnedFd>,
    /// The read end of the wake-up pipe.
    wakeup_read: Option<OwnedFd>,
    /// The compositor announced that it initialised.
    compositor_initialized: bool,
    /// The compositor announced its end.
    compositor_exiting: bool,
    /// The session was locked when the compositor died.
    pub compositor_locked: bool,
    /// The thread that waits for the compositor.
    thread: Option<JoinHandle<WaitReport>>,
    /// Set by the thread once the compositor is reaped.
    reaped: Arc<AtomicBool>,
}

impl Default for CompositorInstance {
    fn default() -> Self {
        Self::new()
    }
}

impl CompositorInstance {
    /// A new instance that has not started the compositor.
    pub fn new() -> Self {
        Self {
            pid: None,
            from_compositor: None,
            to_compositor: None,
            wakeup_read: None,
            compositor_initialized: false,
            compositor_exiting: false,
            compositor_locked: false,
            thread: None,
            reaped: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Starts the compositor and the thread that waits for it.
    fn run_compositor_thread(
        &mut self,
        state: &State,
        log: &StartLogger,
        safe_mode: bool,
        locked_crash: bool,
        wakeup_write: OwnedFd,
    ) {
        let to_compositor = self
            .to_compositor
            .as_ref()
            .map_or(-1, std::os::fd::AsRawFd::as_raw_fd);

        let mut args_std = vec!["--watchdog-fd".to_string(), to_compositor.to_string()];
        if safe_mode {
            args_std.push("--safe-mode".to_string());
        }

        if locked_crash {
            args_std.push("--locked".to_string());
        }

        args_std.extend(state.raw_argv_no_bin_path.iter().cloned());

        let path = state.compositor_path();

        let mut command;
        if should_use_nix_gl(state, log) {
            command = Command::new("nixGL");
            command.arg0(path).arg(path);
        } else {
            command = Command::new(path);
        }
        command.args(&args_std);

        // Make the compositor die on our SIGKILL
        #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
        // SAFETY: the closure only calls `prctl`/`procctl`, which are
        // async-signal-safe, between fork and exec.
        unsafe {
            command.pre_exec(|| {
                let _ = rustix::process::set_parent_process_death_signal(Some(Signal::KILL));
                Ok(())
            });
        }

        let child = match command.spawn() {
            Ok(child) => {
                self.pid = i32::try_from(child.id()).ok();
                Some(child)
            }
            Err(error) => {
                log.err(format!("fork(): execvp failed: {}", strerror(&error)));
                // The compositor never ran: the same as a child that exited with 1.
                None
            }
        };

        self.reaped.store(false, Ordering::SeqCst);
        let reaped = Arc::clone(&self.reaped);

        self.thread = Some(std::thread::spawn(move || {
            let outcome = match child {
                Some(child) => wait_for(child),
                None => WaitOutcome::Exited(1),
            };

            reaped.store(true, Ordering::SeqCst);

            let wake_error = rustix::io::write(&wakeup_write, b"init")
                .err()
                .map(io::Error::from);

            WaitReport {
                outcome,
                wake_error,
            }
        }));
    }

    /// Asks the compositor to quit and waits for it.
    pub fn force_quit(&mut self) {
        self.compositor_exiting = true;

        if let Some(pid) = self.pid
            && !self.reaped.load(Ordering::SeqCst)
            && let Some(pid) = Pid::from_raw(pid)
        {
            // gracefully, can get stuck but it's unlikely
            let _ = rustix::process::kill_process(pid, Signal::TERM);
        }

        if let Some(thread) = self.thread.take() {
            // needs this otherwise can crash
            let _ = thread.join();
        }
    }

    /// Reads what is in the descriptor.
    fn clear_fd(&self, fd: BorrowedFd<'_>, log: &StartLogger) {
        let mut buf = [0u8; 1023];
        if let Err(error) = rustix::io::read(fd, &mut buf) {
            log.err(format!(
                "Failed clearing fd {}: {}",
                std::os::fd::AsRawFd::as_raw_fd(&fd),
                strerror(&io::Error::from(error))
            ));
        }
    }

    /// Reads what the compositor wrote to the
    /// watchdog descriptor and acts on its words.
    fn dispatch_compositor_event(&mut self, log: &StartLogger) {
        let mut buf = [0u8; 4096];
        let Some(from_compositor) = &self.from_compositor else {
            return;
        };
        let n = match rustix::io::read(from_compositor, &mut buf) {
            Ok(n) => n,
            Err(_) => {
                log.err("Failed dispatching compositor events");
                return;
            }
        };

        let recvd = &buf[..n];

        if recvd.is_empty() {
            return;
        }

        for sv in recvd.split(|&b| b == b'\n') {
            match sv {
                // init passed
                b"init" => self.compositor_initialized = true,
                // exiting
                b"end" => self.compositor_exiting = true,
                // session locked
                b"lock" => self.compositor_locked = true,
                // session unlocked
                b"unlock" => self.compositor_locked = false,
                _ => {}
            }
        }
    }

    /// Logs what the thread's report says.
    fn log_report(&mut self, log: &StartLogger) {
        let Some(thread) = self.thread.take() else {
            return;
        };

        let Ok(report) = thread.join() else {
            return;
        };

        match report.outcome {
            WaitOutcome::Exited(code) => log.debug(format!("HyperWM exited with code {code}")),
            WaitOutcome::Signaled(signal) => {
                log.debug(format!("HyperWM terminated by signal {signal}"));
            }
            WaitOutcome::WaitFailed(error) => {
                log.err(format!(
                    "Couldn't waitpid for HyperWM: {}",
                    strerror(&error)
                ));
            }
        }

        if let Some(error) = report.wake_error {
            log.err(format!(
                "Failed to write to wakeup fd: {}",
                strerror(&error)
            ));
        }
    }

    /// Starts the compositor and watches it
    /// until it ends. `signals` is the read end of the pipe the SIGTERM and
    /// SIGINT handlers write to.
    pub fn run(
        &mut self,
        state: &State,
        log: &StartLogger,
        safe_mode: bool,
        locked_crash: bool,
        signals: Option<BorrowedFd<'_>>,
    ) -> Outcome {
        let Ok((from_compositor, to_compositor)) = rustix::pipe::pipe_with(PipeFlags::CLOEXEC)
        else {
            log.err("pipe() failed, exiting");
            return Outcome::Fatal;
        };

        let Ok((wakeup_read, wakeup_write)) = rustix::pipe::pipe_with(PipeFlags::CLOEXEC) else {
            log.err("pipe() failed, exiting");
            return Outcome::Fatal;
        };

        // The compositor inherits `to_compositor`: the one descriptor that is
        // not close-on-exec.
        if rustix::io::fcntl_setfd(&to_compositor, FdFlags::empty()).is_err() {
            log.err("pipe() failed, exiting");
            return Outcome::Fatal;
        }

        self.from_compositor = Some(from_compositor);
        self.to_compositor = Some(to_compositor);
        self.wakeup_read = Some(wakeup_read);

        self.compositor_locked = locked_crash;

        self.run_compositor_thread(state, log, safe_mode, locked_crash, wakeup_write);

        loop {
            let ready = {
                let (Some(wakeup), Some(from_compositor)) =
                    (&self.wakeup_read, &self.from_compositor)
                else {
                    return Outcome::Fatal;
                };

                let mut pollfds = vec![
                    PollFd::new(wakeup, PollFlags::IN),
                    PollFd::new(from_compositor, PollFlags::IN),
                ];
                if let Some(signals) = &signals {
                    pollfds.push(PollFd::new(signals, PollFlags::IN));
                }

                match poll(&mut pollfds, None) {
                    Ok(_) => {}
                    Err(rustix::io::Errno::INTR) => continue,
                    Err(_) => {
                        log.err("poll() failed, exiting");
                        return Outcome::Fatal;
                    }
                }

                (
                    pollfds[0].revents().contains(PollFlags::IN),
                    pollfds[1].revents().contains(PollFlags::IN),
                    pollfds
                        .get(2)
                        .is_some_and(|fd| fd.revents().contains(PollFlags::IN)),
                )
            };
            let (wake, event, signal) = ready;

            if signal {
                // A SIGTERM or SIGINT: quit the compositor, then the program ends.
                if let Some(signals) = &signals {
                    self.clear_fd(*signals, log);
                }
                self.force_quit();
                return Outcome::Terminated;
            }

            if event {
                log.debug("got an event from the compositor");
                self.dispatch_compositor_event(log);
                continue;
            }

            if wake {
                self.log_report(log);
                log.debug("HyperWM exit, breaking poll, checking state");
                if let Some(wakeup) = &self.wakeup_read {
                    self.clear_fd(wakeup.as_fd(), log);
                }
                break;
            }
        }

        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }

        if !self.compositor_initialized || self.compositor_exiting {
            Outcome::Clean
        } else {
            Outcome::Crashed
        }
    }
}

/// The thread's wait loop: a status that is neither an exit nor a
/// signal cannot be returned by `wait` (no `WUNTRACED`).
fn wait_for(mut child: Child) -> WaitOutcome {
    loop {
        match child.wait() {
            Ok(status) => {
                if let Some(code) = status.code() {
                    return WaitOutcome::Exited(code);
                }
                if let Some(signal) = status.signal() {
                    return WaitOutcome::Signaled(signal);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return WaitOutcome::WaitFailed(error),
        }
    }
}

/// The `strerror` text of an error without Rust's " (os error N)".
fn strerror(error: &io::Error) -> String {
    let text = error.to_string();
    match (error.raw_os_error(), text.rfind(" (os error ")) {
        (Some(_), Some(at)) => text[..at].to_string(),
        _ => text,
    }
}
