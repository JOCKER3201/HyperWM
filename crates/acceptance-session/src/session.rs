// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A running test session: `hyperde` started as a login manager starts it,
// and what the checks ask of it (its processes, HyperWM's instance and
// sockets, hyperctl, HyperDE's ctl, the session bus).

//! A running HyperDE session.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use hyperwm_acceptance::{env, procs};

use crate::farm::{Binaries, Farm, Mode};
use crate::group::Ctx;

/// How often the waits poll.
const POLL: Duration = Duration::from_millis(100);

/// Waits until `f` holds, polling; false after `timeout` (scaled).
pub fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + env::scaled(timeout);
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

/// A command's exit code (-1 for a signal or a failed start) and its
/// standard output and error.
#[derive(Clone, Debug, Default)]
pub struct Output {
    /// The exit code.
    pub code: i32,
    /// Standard output.
    pub stdout: String,
    /// Standard error.
    pub stderr: String,
}

impl Output {
    fn of(result: std::io::Result<std::process::Output>) -> Output {
        match result {
            Ok(o) => Output {
                code: o.status.code().unwrap_or(-1),
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
            },
            Err(e) => Output {
                code: -1,
                stdout: String::new(),
                stderr: e.to_string(),
            },
        }
    }

    /// Both streams, for the log.
    pub fn text(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
            .trim_end()
            .to_owned()
    }
}

/// HyperWM's instance as its lock file describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyperWmInstance {
    /// The instance signature.
    pub signature: String,
    /// The compositor's process.
    pub pid: i32,
    /// The Wayland socket's name.
    pub wayland_socket: String,
}

impl HyperWmInstance {
    /// The instance directory.
    pub fn dir(&self) -> PathBuf {
        env::runtime_dir().join("hyperwm").join(&self.signature)
    }

    /// The request socket.
    pub fn request_socket(&self) -> PathBuf {
        self.dir().join(".socket.sock")
    }

    /// The event socket.
    pub fn event_socket(&self) -> PathBuf {
        self.dir().join(".socket2.sock")
    }

    /// The Wayland socket.
    pub fn wayland_path(&self) -> PathBuf {
        env::runtime_dir().join(&self.wayland_socket)
    }
}

/// The HyperWM instances under the runtime directory whose compositor
/// descends from `ancestor`.
pub fn instances_of(ancestor: i32) -> Vec<HyperWmInstance> {
    let Ok(entries) = std::fs::read_dir(env::runtime_dir().join("hyperwm")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let lock = std::fs::read_to_string(entry.path().join("hyperwm.lock")).ok()?;
            let mut lines = lock.lines();
            let pid: i32 = lines.next()?.trim().parse().ok()?;
            let wayland_socket = lines.next()?.trim().to_owned();
            (procs::alive(pid) && procs::has_ancestor(pid, ancestor)).then(|| HyperWmInstance {
                signature: entry.file_name().to_string_lossy().into_owned(),
                pid,
                wayland_socket,
            })
        })
        .collect()
}

/// The canonical path of a process's executable.
pub fn exe_of(pid: i32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// One variable of a process's environment.
pub fn environ_var(pid: i32, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    procs::environ_of(pid)
        .into_iter()
        .find_map(|e| e.strip_prefix(&prefix).map(str::to_owned))
}

/// Whether a bus address names the bus `address` (the bus prints its
/// address with a `,guid=...` part).
pub fn same_bus(got: &str, address: &str) -> bool {
    got == address || got.starts_with(&format!("{address},"))
}

/// The lines of an event socket, read on a thread of their own.
pub struct EventLines {
    lines: Receiver<String>,
    seen: Vec<String>,
}

impl EventLines {
    /// Connects to `socket`.
    pub fn connect(socket: &Path) -> std::io::Result<EventLines> {
        let stream = UnixStream::connect(socket)?;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(EventLines {
            lines: rx,
            seen: Vec::new(),
        })
    }

    /// Waits for a line starting with `prefix` (lines seen before count).
    pub fn wait_for(&mut self, prefix: &str, timeout: Duration) -> Option<String> {
        if let Some(line) = self.seen.iter().find(|l| l.starts_with(prefix)) {
            return Some(line.clone());
        }
        let deadline = Instant::now() + env::scaled(timeout);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match self.lines.recv_timeout(left) {
                Ok(line) => {
                    let hit = line.starts_with(prefix);
                    self.seen.push(line.clone());
                    if hit {
                        return Some(line);
                    }
                }
                Err(_) => return None,
            }
        }
    }

    /// Every line read so far.
    pub fn seen(&self) -> &[String] {
        &self.seen
    }
}

/// A running `hyperde`.
pub struct Session {
    /// The session's private files.
    pub farm: Farm,
    /// The programs.
    pub bins: Binaries,
    child: Child,
    /// `hyperde`'s process.
    pub pid: i32,
    exit: Option<i32>,
    /// The signature of the HyperWM instance the checks found.
    pub signature: Option<String>,
}

impl Session {
    /// Starts `hyperde` (`--standalone` in that mode) from the install root
    /// with the farm's login environment; its output goes to the test's log
    /// directory.
    pub fn start(ctx: &Ctx, farm: Farm, bins: Binaries) -> Result<Session, String> {
        let out = std::fs::File::create(ctx.log_dir.join("hyperde.stdout"))
            .map_err(|e| format!("hyperde.stdout: {e}"))?;
        let err = std::fs::File::create(ctx.log_dir.join("hyperde.stderr"))
            .map_err(|e| format!("hyperde.stderr: {e}"))?;
        let mut command = Command::new(farm.hyperde());
        command.arg("--config").arg(&farm.config_path);
        if farm.mode == Mode::Standalone {
            command.arg("--standalone");
        }
        command
            .env_clear()
            .envs(farm.login_environment())
            .current_dir(&farm.dir)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        procs::child_setup(&mut command, false);
        let child = command.spawn().map_err(|e| format!("hyperde: {e}"))?;
        let pid = child.id() as i32;
        ctx.log(format!(
            "started {} (pid {pid}) with HYPERDE_ROOT={}",
            command_line(&command),
            farm.root.display()
        ));
        Ok(Session {
            farm,
            bins,
            child,
            pid,
            exit: None,
            signature: None,
        })
    }

    /// HyperDE's control socket.
    pub fn control_socket(&self) -> PathBuf {
        env::runtime_dir()
            .join("hyperde")
            .join(format!("{}.sock", self.pid))
    }

    /// Whether `hyperde` still runs (its exit status is kept once it ended).
    pub fn running(&mut self) -> bool {
        if self.exit.is_some() {
            return false;
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.exit = Some(status.code().unwrap_or(-1));
                false
            }
            Ok(None) => true,
            Err(_) => false,
        }
    }

    /// `hyperde`'s exit status, once it ended.
    pub fn exit_status(&mut self) -> Option<i32> {
        self.running();
        self.exit
    }

    /// Waits for `hyperde` to end; its exit status.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<i32> {
        wait_until(timeout, || !self.running());
        self.exit
    }

    /// HyperDE's log so far.
    pub fn hyperde_log(&self) -> String {
        std::fs::read_to_string(self.farm.hyperde_log()).unwrap_or_default()
    }

    /// The compositor's output so far.
    pub fn compositor_log(&self) -> String {
        std::fs::read_to_string(self.farm.compositor_log()).unwrap_or_default()
    }

    /// Runs `hyperde` from the install root with `args` (ctl, logout, ...):
    /// the session's control socket and bus.
    pub fn hyperde(&self, args: &[&str]) -> Output {
        Output::of(
            Command::new(self.farm.hyperde())
                .args(args)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("XDG_RUNTIME_DIR", env::runtime_dir())
                .env("HYPERDE_SOCKET", self.control_socket())
                .env("DBUS_SESSION_BUS_ADDRESS", self.farm.bus_address())
                .env("DBUS_SYSTEM_BUS_ADDRESS", &self.farm.system_bus)
                .stdin(Stdio::null())
                .output(),
        )
    }

    /// Runs `hyperctl` against `instance`.
    pub fn hyperctl(&self, instance: &HyperWmInstance, args: &[&str]) -> Output {
        Output::of(
            Command::new(&self.bins.hyperctl)
                .args(args)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("XDG_RUNTIME_DIR", env::runtime_dir())
                .env("HYPERWM_INSTANCE_SIGNATURE", &instance.signature)
                .stdin(Stdio::null())
                .output(),
        )
    }

    /// The session's processes now: every live descendant of `hyperde`.
    pub fn processes(&self) -> Vec<i32> {
        procs::descendants(self.pid)
            .into_iter()
            .filter(|p| procs::alive(*p))
            .collect()
    }

    /// The session bus's daemon (a child of `hyperde` with the farm's bus
    /// configuration).
    pub fn bus_daemon(&self) -> Option<i32> {
        let config = self.farm.bus_config.display().to_string();
        self.processes().into_iter().find(|p| {
            let cmd = procs::cmdline_of(*p);
            cmd.contains("dbus-daemon") && cmd.contains(&config)
        })
    }

    /// Processes the session bus activated (they carry the bus's address as
    /// `DBUS_STARTER_ADDRESS`), wherever they were reparented to.
    pub fn bus_activated(&self) -> Vec<i32> {
        let address = self.farm.bus_address();
        let marker = env::run_id();
        procs::all_pids()
            .into_iter()
            .filter(|p| procs::alive(*p) && procs::carries_run(*p, &marker))
            .filter(|p| {
                environ_var(*p, "DBUS_STARTER_ADDRESS").is_some_and(|a| same_bus(&a, &address))
            })
            .collect()
    }

    /// Kills the session and everything it started (the end of a failed
    /// test).
    pub fn kill(&mut self) {
        let mut pids = self.processes();
        pids.extend(self.bus_activated());
        if self.running() {
            pids.push(self.pid);
        }
        for pid in &pids {
            procs::signal(*pid, SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        for pid in &pids {
            procs::wait_gone(*pid, Duration::from_secs(2));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.running() {
            self.kill();
        }
    }
}

/// SIGKILL on Linux (the harness's process helpers take signal numbers).
const SIGKILL: i32 = 9;

/// A command line for the log.
fn command_line(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The processes that carry this run's marker but are not this group's own
/// (this process and its ancestors), nor in `allowed`. The runner starts the
/// group as a plain process with no session bus beside it, so every other
/// process with the marker is one the group left behind.
pub fn foreign_marked_processes(allowed: &[i32]) -> Vec<(i32, String)> {
    let me = std::process::id() as i32;
    let marker = env::run_id();
    procs::reap_children();
    procs::all_pids()
        .into_iter()
        .filter(|p| *p != me && !procs::has_ancestor(me, *p) && !allowed.contains(p))
        .filter(|p| procs::alive(*p) && procs::carries_run(*p, &marker))
        .map(|p| (p, procs::cmdline_of(p)))
        .collect()
}
