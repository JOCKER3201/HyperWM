// HyperWM: `kiosk_exec` (docs/KIOSK.md section 4).
// BSD-3-Clause, as the rest of the compositor.
//
// Owner (fleet Picture and tools): unit kiosk; docs/PICTURE.md section
// "Kiosk".
//
// The compositor starts the program of a kiosk output's `kiosk_exec` on the
// output's socket when the output appears, restarts it with a growing delay
// after it exits and stops it when the output goes away.
//
// The program runs as `/bin/sh -c <command>` in a process group of its own
// (the group is what `stop` signals, so a program started through a wrapper
// script goes down with it). The compositor reaps its children automatically
// (SA_NOCLDWAIT, `main`), which leaves no exit status to wait for; a pidfd
// that becomes readable when the process exits says it is gone.
//
// Since the program is reaped the moment it exits, its number is free again
// at once: a SIGKILL sent to the group by that number after the grace period
// could reach a later, unrelated group that took it. The group is therefore
// signalled through the leader's pidfd (PIDFD_SIGNAL_PROCESS_GROUP, Linux
// 6.9), which names that group whatever happened to the number; an older
// kernel signals by the number only while the leader still runs, since a
// running leader keeps its number.
//
// The restart delay doubles after every run shorter than
// `KioskTiming::stable_after`, from `first_delay` up to `max_delay`; a run
// that lasted at least `stable_after` starts the sequence anew.

use std::cell::RefCell;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_utils::memory::{Mut, Wp};
use hyperwm_wayland_server::{EventSource, FdMask};

use crate::compositor::G_COMPOSITOR;
use crate::log;

use super::kiosk_manager::{G_KIOSK_MANAGER, KioskOutput};

/// The delays of `kiosk_exec`'s restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KioskTiming {
    /// The delay before the first restart.
    pub first_delay: Duration,
    /// The longest delay.
    pub max_delay: Duration,
    /// A run at least this long counts as stable: the next restart waits
    /// `first_delay` again.
    pub stable_after: Duration,
    /// How long a stopped program has to exit before it is killed.
    pub stop_grace: Duration,
}

impl Default for KioskTiming {
    fn default() -> Self {
        KioskTiming {
            first_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            stable_after: Duration::from_secs(60),
            stop_grace: Duration::from_secs(3),
        }
    }
}

impl KioskTiming {
    /// The delay after `previous` (`None`: the first), for a run of `ran`.
    pub fn next_delay(&self, previous: Option<Duration>, ran: Duration) -> Duration {
        match previous {
            Some(previous) if ran < self.stable_after => (previous * 2).min(self.max_delay),
            _ => self.first_delay,
        }
    }
}

/// A running program.
struct Child {
    pid: i32,
    started: Instant,
    /// Held so that the source's descriptor stays valid; the stop signals
    /// the program's group through it.
    pidfd: Rc<OwnedFd>,
    source: Option<EventSource>,
}

#[derive(Default)]
struct ExecInner {
    /// The command line; empty: nothing is kept running.
    command: String,
    child: Option<Child>,
    /// The delay the last restart waited.
    delay: Option<Duration>,
    /// Waits for the next start.
    restart_timer: Option<EventSource>,
    /// How many times the program was started (for `kiosk list` and tests).
    starts: u32,
}

/// The program of one kiosk output.
pub struct Exec {
    inner: Mut<ExecInner>,
}

impl Default for Exec {
    fn default() -> Self {
        Exec::new()
    }
}

impl Exec {
    pub fn new() -> Exec {
        Exec {
            inner: Mut::new(ExecInner::default()),
        }
    }

    /// The command line kept running (empty: none).
    pub fn command(&self) -> String {
        self.inner.borrow().command.clone()
    }

    /// The pid of the running program.
    pub fn pid(&self) -> Option<i32> {
        self.inner.borrow().child.as_ref().map(|c| c.pid)
    }

    /// How many times the program was started.
    pub fn starts(&self) -> u32 {
        self.inner.borrow().starts
    }

    /// The delay the last restart waited (`None` before the first restart).
    pub fn last_delay(&self) -> Option<Duration> {
        self.inner.borrow().delay
    }

    /// Sets the command line. A new one replaces the running program (which
    /// is stopped first); the same one changes nothing; an empty one stops
    /// the program for good.
    pub fn set_command(&self, output: &Wp<KioskOutput>, command: &str) {
        let command = command.trim();
        if self.inner.borrow().command == command {
            // a program that is not running and not waiting to be restarted
            // starts (the first call)
            let idle = {
                let inner = self.inner.borrow();
                inner.child.is_none() && inner.restart_timer.is_none() && inner.starts == 0
            };
            if idle && !command.is_empty() {
                self.start(output);
            }
            return;
        }

        self.stop();
        {
            let mut inner = self.inner.borrow_mut();
            inner.command = command.to_string();
            inner.delay = None;
            inner.starts = 0;
        }
        if !command.is_empty() {
            self.start(output);
        }
    }

    /// Stops the program and cancels a pending restart; the command stays.
    pub fn stop(&self) {
        let (child, restart) = {
            let mut inner = self.inner.borrow_mut();
            (inner.child.take(), inner.restart_timer.take())
        };
        if let Some(timer) = restart {
            timer.remove();
        }
        let Some(mut child) = child else {
            return;
        };
        if let Some(source) = child.source.take() {
            source.remove();
        }
        signal_group(&child.pidfd, child.pid, rustix::process::Signal::TERM);
        reap(child.pid);

        // a program that ignores SIGTERM is killed after the grace period
        let grace = G_KIOSK_MANAGER
            .try_pin()
            .map(|m| m.timing().stop_grace)
            .unwrap_or_default();
        let pid = child.pid;
        let pidfd = child.pidfd.clone();
        one_shot(grace, move || {
            signal_group(&pidfd, pid, rustix::process::Signal::KILL);
            reap(pid);
        });
    }

    /// Starts the program.
    fn start(&self, output: &Wp<KioskOutput>) {
        let Some(out) = output.try_pin() else {
            return;
        };
        let command = self.inner.borrow().command.clone();
        if command.is_empty() || self.inner.borrow().child.is_some() {
            return;
        }
        let Some(manager) = G_KIOSK_MANAGER.try_pin() else {
            return;
        };
        let socket_name = out.socket_name();
        if socket_name.is_empty() {
            log!(
                Err,
                "kiosk_exec for {}: the output has no socket, not starting {}",
                out.connector,
                command
            );
            return;
        }

        let runtime_dir = manager.runtime_dir();
        match spawn(&command, &socket_name, runtime_dir.as_deref()) {
            Ok(pid) => {
                log!(
                    Debug,
                    "kiosk_exec for {}: started {} (pid {})",
                    out.connector,
                    command,
                    pid
                );
                let pidfd = rustix::process::Pid::from_raw(pid).and_then(|p| {
                    rustix::process::pidfd_open(p, rustix::process::PidfdFlags::empty()).ok()
                });
                let Some(pidfd) = pidfd else {
                    // no pidfd (an old kernel): the program cannot be watched
                    log!(
                        Err,
                        "kiosk_exec for {}: no pidfd for pid {}, it is not restarted",
                        out.connector,
                        pid
                    );
                    self.inner.borrow_mut().starts += 1;
                    return;
                };
                let pidfd = Rc::new(pidfd);
                let weak = output.clone();
                let event_loop = G_COMPOSITOR.pin().event_loop();
                let source = event_loop
                    .add_fd(pidfd.as_fd(), FdMask::READABLE, move |_fd, _mask| {
                        if let Some(out) = weak.try_pin() {
                            out.exec.on_exit(&weak);
                        }
                        0
                    })
                    .ok();
                let mut inner = self.inner.borrow_mut();
                inner.starts += 1;
                inner.child = Some(Child {
                    pid,
                    started: Instant::now(),
                    pidfd,
                    source,
                });
            }
            Err(e) => {
                log!(
                    Err,
                    "kiosk_exec for {}: failed to start {}: {}",
                    out.connector,
                    command,
                    e
                );
                self.inner.borrow_mut().starts += 1;
                self.schedule_restart(output, Duration::ZERO);
            }
        }
    }

    /// The program exited.
    fn on_exit(&self, output: &Wp<KioskOutput>) {
        let child = self.inner.borrow_mut().child.take();
        let Some(mut child) = child else {
            return;
        };
        if let Some(source) = child.source.take() {
            source.remove();
        }
        reap(child.pid);
        let ran = child.started.elapsed();
        log!(
            Debug,
            "kiosk_exec: pid {} exited after {:?}",
            child.pid,
            ran
        );
        drop(child);

        if self.inner.borrow().command.is_empty() {
            return;
        }
        self.schedule_restart(output, ran);
    }

    /// Starts the program again after the next delay.
    fn schedule_restart(&self, output: &Wp<KioskOutput>, ran: Duration) {
        let timing = G_KIOSK_MANAGER
            .try_pin()
            .map(|m| m.timing())
            .unwrap_or_default();
        let delay = {
            let mut inner = self.inner.borrow_mut();
            let delay = timing.next_delay(inner.delay, ran);
            inner.delay = Some(delay);
            delay
        };
        log!(Debug, "kiosk_exec: restarting in {:?}", delay);

        let weak = output.clone();
        let timer = one_shot(delay, move || {
            if let Some(out) = weak.try_pin() {
                out.exec.inner.borrow_mut().restart_timer = None;
                out.exec.start(&weak);
            }
        });
        self.inner.borrow_mut().restart_timer = timer;
    }
}

impl Drop for Exec {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Runs `f` once after `delay` on the compositor's event loop; the source
/// (to cancel it with `remove`), `None` without an event loop.
fn one_shot(delay: Duration, f: impl FnOnce() + 'static) -> Option<EventSource> {
    let event_loop = G_COMPOSITOR.try_pin()?.event_loop();
    let slot: Rc<RefCell<Option<EventSource>>> = Rc::new(RefCell::new(None));
    let f = RefCell::new(Some(f));
    let own = slot.clone();
    let source = event_loop
        .add_timer(move || {
            if let Some(source) = own.borrow_mut().take() {
                source.remove();
            }
            if let Some(f) = f.borrow_mut().take() {
                f();
            }
            0
        })
        .ok()?;
    *slot.borrow_mut() = Some(source.clone());
    let ms = delay.as_millis().clamp(1, i32::MAX as u128) as i32;
    source.timer_update(ms).ok()?;
    Some(source)
}

/// Starts `command` with `WAYLAND_DISPLAY` set to `socket_name`; the pid.
fn spawn(
    command: &str,
    socket_name: &str,
    runtime_dir: Option<&std::path::Path>,
) -> std::io::Result<i32> {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(command);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.env("WAYLAND_DISPLAY", socket_name);
    cmd.env_remove("WAYLAND_SOCKET");
    if let Some(dir) = runtime_dir {
        cmd.env("XDG_RUNTIME_DIR", dir);
    }
    // a process group of its own, so that a stop reaches the program a
    // wrapper script started
    cmd.process_group(0);
    // SAFETY: the hook runs in the forked child before exec; it restores the
    // file limit through the compositor (as the executor's children do) and
    // clears the signal mask with sigprocmask, which is async-signal-safe.
    unsafe {
        cmd.pre_exec(move || {
            if let Some(compositor) = G_COMPOSITOR.try_pin() {
                compositor.restore_nofile();
            }
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    let pid = child.id() as i32;
    // the compositor reaps its children; the handle is not waited for
    drop(child);
    Ok(pid)
}

/// `PIDFD_SIGNAL_PROCESS_GROUP` of `pidfd_send_signal(2)` (Linux 6.9,
/// include/uapi/linux/pidfd.h): the signal goes to the process group of the
/// pidfd's process.
const PIDFD_SIGNAL_PROCESS_GROUP: libc::c_uint = 1 << 2;

/// How a group signal through a pidfd went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupSignal {
    /// The kernel signalled the group of the pidfd's process.
    Sent,
    /// No process of that group is left.
    NoneLeft,
    /// The kernel has no group signals through pidfds.
    Unsupported,
}

/// Sends `signal` to the process group of the pidfd's process, even after
/// that process exited, never to a later group with its number.
pub(crate) fn pidfd_signal_group(pidfd: &OwnedFd, signal: rustix::process::Signal) -> GroupSignal {
    use std::os::fd::AsRawFd;
    // SAFETY: pidfd_send_signal(2) with a pidfd this process owns, a signal
    // number, no siginfo and a flag; it touches no memory of the caller.
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            pidfd.as_raw_fd(),
            signal.as_raw(),
            std::ptr::null::<libc::siginfo_t>(),
            PIDFD_SIGNAL_PROCESS_GROUP,
        )
    };
    if result == 0 {
        return GroupSignal::Sent;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => GroupSignal::NoneLeft,
        _ => GroupSignal::Unsupported,
    }
}

/// Whether the pidfd's process still runs (its pidfd is not readable).
pub(crate) fn pidfd_alive(pidfd: &OwnedFd) -> bool {
    let mut fds = [rustix::event::PollFd::new(
        pidfd,
        rustix::event::PollFlags::IN,
    )];
    let zero = rustix::event::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    matches!(rustix::event::poll(&mut fds, Some(&zero)), Ok(0))
}

/// Sends `signal` to the process group `pid` led, through its pidfd; without
/// group signals through pidfds, by the number while the leader runs
/// (`by_number`), and to nobody once it is gone (the number may be another
/// group's by then). Returns whether a signal went out.
pub(crate) fn signal_group_with(
    pidfd: &OwnedFd,
    signal: rustix::process::Signal,
    by_number: impl FnOnce(rustix::process::Signal),
) -> bool {
    match pidfd_signal_group(pidfd, signal) {
        GroupSignal::Sent => true,
        GroupSignal::NoneLeft => false,
        GroupSignal::Unsupported if pidfd_alive(pidfd) => {
            by_number(signal);
            true
        }
        GroupSignal::Unsupported => false,
    }
}

/// Sends `signal` to the process group of the program `pid` (which led it).
fn signal_group(pidfd: &OwnedFd, pid: i32, signal: rustix::process::Signal) {
    signal_group_with(pidfd, signal, |signal| {
        if let Some(pid) = rustix::process::Pid::from_raw(pid) {
            let _ = rustix::process::kill_process_group(pid, signal);
        }
    });
}

/// Collects the exit status of `pid` if it is a zombie of ours (a no-op where
/// the compositor reaps its children automatically).
fn reap(pid: i32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::NOHANG);
    }
}

/// The runtime directory the kiosk sockets live in, for callers that need it
/// outside the manager.
pub fn default_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pidfd of a child process this test started.
    fn pidfd_of(child: &std::process::Child) -> OwnedFd {
        let pid = rustix::process::Pid::from_raw(child.id() as i32).unwrap();
        rustix::process::pidfd_open(pid, rustix::process::PidfdFlags::empty()).unwrap()
    }

    // The review of the session's security: the stop's delayed SIGKILL went
    // to the program's process group by number. The compositor reaps its
    // children at once, so once the program and its group are gone that
    // number may be another group's; through the pidfd nothing is sent, and
    // nothing by number either.
    #[test]
    fn a_group_that_is_gone_gets_no_signal_by_number() {
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg("exit 0")
            .process_group(0)
            .spawn()
            .unwrap();
        let pidfd = pidfd_of(&child);
        child.wait().unwrap();
        assert!(!pidfd_alive(&pidfd));
        let sent = signal_group_with(&pidfd, rustix::process::Signal::KILL, |_| {
            panic!("a signal by number to a group that may be another's now")
        });
        assert!(!sent);
    }

    // While the leader runs, its number is its own: the group gets the
    // signal (through the pidfd, or by number on a kernel without group
    // signals through pidfds).
    #[test]
    fn a_running_group_gets_the_signal() {
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg("trap 'exit 0' TERM; while :; do sleep 0.05; done")
            .process_group(0)
            .spawn()
            .unwrap();
        let pidfd = pidfd_of(&child);
        let pid = child.id() as i32;
        let sent = signal_group_with(&pidfd, rustix::process::Signal::KILL, |signal| {
            let _ = rustix::process::kill_process_group(
                rustix::process::Pid::from_raw(pid).unwrap(),
                signal,
            );
        });
        assert!(sent);
        let status = child.wait().unwrap();
        assert!(!status.success(), "killed");
    }

    // docs/KIOSK.md section 7: a stopped program gets SIGKILL after the grace
    // period, its group with it, also when the wrapper that led the group has
    // exited and only a member that ignores SIGTERM is left (Linux 6.9 and
    // later, where the group is named through the pidfd).
    #[test]
    fn the_members_of_a_group_whose_leader_exited_get_the_signal() {
        use std::io::BufRead;
        let mut leader = Command::new("/bin/sh")
            .arg("-c")
            .arg("trap '' TERM; sleep 30 & echo $!; exit 0")
            .process_group(0)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pidfd = pidfd_of(&leader);
        let mut line = String::new();
        std::io::BufReader::new(leader.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let member: i32 = line.trim().parse().unwrap();
        let member_fd = rustix::process::pidfd_open(
            rustix::process::Pid::from_raw(member).unwrap(),
            rustix::process::PidfdFlags::empty(),
        )
        .unwrap();
        leader.wait().unwrap();
        let sent = signal_group_with(&pidfd, rustix::process::Signal::KILL, |_| {
            panic!("the leader is gone: nothing by number")
        });
        if !sent {
            // No group signals through pidfds on this kernel: the member is
            // ended here, through its own pidfd.
            let _ = rustix::process::pidfd_send_signal(&member_fd, rustix::process::Signal::KILL);
            println!("skipped: the kernel has no PIDFD_SIGNAL_PROCESS_GROUP");
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while pidfd_alive(&member_fd) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!pidfd_alive(&member_fd), "the member got SIGKILL");
    }

    #[test]
    fn delays_double_up_to_the_maximum_and_restart_after_a_stable_run() {
        let t = KioskTiming {
            first_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(8),
            stable_after: Duration::from_secs(60),
            stop_grace: Duration::from_secs(3),
        };
        let short = Duration::from_millis(100);
        let mut d = t.next_delay(None, short);
        assert_eq!(d, Duration::from_secs(1));
        d = t.next_delay(Some(d), short);
        assert_eq!(d, Duration::from_secs(2));
        d = t.next_delay(Some(d), short);
        assert_eq!(d, Duration::from_secs(4));
        d = t.next_delay(Some(d), short);
        assert_eq!(d, Duration::from_secs(8));
        d = t.next_delay(Some(d), short);
        assert_eq!(d, Duration::from_secs(8));
        // a run that lasted long enough starts the sequence anew
        assert_eq!(
            t.next_delay(Some(d), Duration::from_secs(60)),
            Duration::from_secs(1)
        );
    }
}
