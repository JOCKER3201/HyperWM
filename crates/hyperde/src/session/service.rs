// A supervised service. Translated from
// HyperDE's session script (class `Service`: `start`, `stop`, `reap`,
// `describe`; this project's code): states waiting, running, stopped, failed
// and unavailable; a crash starts the service again after its delay unless it
// crashed more than `max_restarts` times within `restart_window`; a clean exit
// leaves it stopped; a service runs in a session of its own and is stopped
// through its process group, SIGTERM and then SIGKILL.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.

//! A supervised service.

use std::collections::VecDeque;
use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::config::ServiceSpec;
use crate::session::env::Env;
use crate::{session_error, session_info, session_warn};

/// A service's state, as `ctl` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Wants to start (at first, and after a crash until its delay ends).
    Waiting,
    Running,
    /// Stopped by the user, or ended cleanly.
    Stopped,
    /// Could not start, or crashed too often.
    Failed,
    /// An optional service whose program is not installed.
    Unavailable,
}

impl State {
    /// The name `ctl` prints.
    pub fn name(self) -> &'static str {
        match self {
            State::Waiting => "waiting",
            State::Running => "running",
            State::Stopped => "stopped",
            State::Failed => "failed",
            State::Unavailable => "unavailable",
        }
    }
}

/// The status Python's `Popen.returncode` gives: the exit code, or minus the
/// signal that ended the process.
pub fn status_code(status: ExitStatus) -> i32 {
    match (status.code(), status.signal()) {
        (Some(code), _) => code,
        (None, Some(signal)) => -signal,
        (None, None) => 1,
    }
}

/// Looks a program up as the shell would, in `path` (a PATH value): a name
/// with a `/` is taken as it is.
pub fn which(program: &str, path: Option<&str>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |p: &Path| {
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if program.contains('/') {
        let p = PathBuf::from(program);
        return executable(&p).then_some(p);
    }
    path.unwrap_or("/usr/bin:/bin")
        .split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(program))
        .find(|p| executable(p))
}

/// Starts `argv` as a child in a session of its own, with `env` only,
/// stdin from /dev/null and stdout and stderr to `log` (when given). The
/// program is looked up in `env`'s PATH, as the script's Popen does with an
/// explicit environment.
pub fn spawn_in_own_session(
    argv: &[String],
    env: &Env,
    log: Option<std::fs::File>,
) -> std::io::Result<Child> {
    spawn_in_own_session_in(argv, env, log, None)
}

/// [`spawn_in_own_session`] in a working directory.
pub fn spawn_in_own_session_in(
    argv: &[String],
    env: &Env,
    log: Option<std::fs::File>,
    working_directory: Option<&Path>,
) -> std::io::Result<Child> {
    let program = which(&argv[0], env.get("PATH").map(String::as_str)).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("No such file or directory: '{}'", argv[0]),
        )
    })?;
    let mut command = Command::new(program);
    command
        .arg0(&argv[0])
        .args(&argv[1..])
        .env_clear()
        .envs(env);
    if let Some(dir) = working_directory {
        command.current_dir(dir);
    }
    command.stdin(Stdio::null());
    match log {
        Some(file) => {
            let err = file.try_clone()?;
            command.stdout(file).stderr(err);
        }
        None => {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    // SAFETY: setsid is async-signal-safe and touches no memory of the
    // parent; it runs in the child between fork and exec.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()
                .map(|_| ())
                .map_err(std::io::Error::from)
        });
    }
    command.spawn()
}

/// Ends a child's process group: SIGTERM, then SIGKILL after `timeout`.
/// Returns the status and whether it had to be killed.
pub fn stop_group(child: &mut Child, timeout: Duration) -> (Option<ExitStatus>, bool) {
    let pid = rustix::process::Pid::from_child(child);
    let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::TERM);
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (Some(status), false),
            Ok(None) => {}
            Err(_) => return (None, false),
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    (child.wait().ok(), true)
}

/// A supervised service.
pub struct Service {
    pub spec: ServiceSpec,
    log_path: PathBuf,
    child: Option<Child>,
    /// Whether it should run.
    pub wanted: bool,
    pub state: State,
    /// When (seconds on the session's clock) it may start next.
    pub next_start: f64,
    /// When it crashed lately (seconds on the session's clock).
    pub crashes: VecDeque<f64>,
    pub last_status: Option<i32>,
}

impl Service {
    /// A service whose log goes to `<log_dir>/<name>.log`.
    pub fn new(spec: ServiceSpec, log_dir: &Path) -> Service {
        let log_path = log_dir.join(format!("{}.log", spec.name));
        Service {
            spec,
            log_path,
            child: None,
            wanted: true,
            state: State::Waiting,
            next_start: 0.0,
            crashes: VecDeque::new(),
            last_status: None,
        }
    }

    /// Whether its process runs.
    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    /// Its process id while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    /// Starts it with `env`.
    pub fn start(&mut self, env: &Env) -> bool {
        let name = &self.spec.name;
        let program = &self.spec.command[0];
        if self.spec.optional && which(program, env.get("PATH").map(String::as_str)).is_none() {
            session_info!("{name}: {program} is not installed; leaving the optional service out");
            self.state = State::Unavailable;
            self.wanted = false;
            return false;
        }
        let started = (|| {
            let mut log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.log_path)?;
            log.write_all(
                format!(
                    "--- {} starting: {}\n",
                    crate::session::log::now_seconds_text(),
                    self.spec.command.join(" ")
                )
                .as_bytes(),
            )?;
            spawn_in_own_session(&self.spec.command, env, Some(log))
        })();
        match started {
            Ok(child) => {
                session_info!("{name}: started (pid {})", child.id());
                self.child = Some(child);
                self.state = State::Running;
                true
            }
            Err(error) => {
                session_error!("{name}: cannot start {program}: {error}");
                self.child = None;
                self.state = State::Failed;
                self.wanted = false;
                false
            }
        }
    }

    /// Ends its process group: SIGTERM, then SIGKILL after `timeout`. The
    /// processes it started in sessions of their own keep running.
    pub fn stop(&mut self, timeout: Duration) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let (status, killed) = stop_group(&mut child, timeout);
        if killed {
            session_warn!(
                "{}: did not stop within {:.0} s, killing it",
                self.spec.name,
                timeout.as_secs_f64()
            );
        }
        self.last_status = status.map(status_code);
        session_info!("{}: stopped", self.spec.name);
    }

    /// Notices that the process ended and decides whether it comes back
    /// (`now`: seconds on the session's clock).
    pub fn reap(&mut self, now: f64) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        let status = match child.try_wait() {
            Ok(Some(status)) => status_code(status),
            Ok(None) => return,
            Err(_) => 1,
        };
        self.child = None;
        self.last_status = Some(status);
        let name = &self.spec.name;
        if !self.wanted {
            self.state = State::Stopped;
            return;
        }
        if status == 0 {
            session_info!("{name}: exited cleanly, leaving it stopped");
            self.wanted = false;
            self.state = State::Stopped;
            return;
        }
        let window = self.spec.restart_window;
        while self.crashes.front().is_some_and(|&t| now - t > window) {
            self.crashes.pop_front();
        }
        self.crashes.push_back(now);
        if self.crashes.len() > self.spec.max_restarts as usize {
            session_error!(
                "{name}: crashed {} times within {window:.0} s (last status {status}); giving up",
                self.crashes.len()
            );
            self.wanted = false;
            self.state = State::Failed;
            return;
        }
        session_warn!(
            "{name}: exited with status {status}; starting it again in {:.1} s",
            self.spec.restart_delay
        );
        self.state = State::Waiting;
        self.next_start = now + self.spec.restart_delay;
    }

    /// `{"name", "state"}`, with `"pid"` while it runs and `"last_status"`
    /// once known.
    pub fn describe(&self) -> serde_json::Value {
        let mut info = serde_json::Map::new();
        info.insert("name".into(), self.spec.name.clone().into());
        info.insert("state".into(), self.state.name().into());
        if let Some(pid) = self.pid() {
            info.insert("pid".into(), pid.into());
        }
        if let Some(status) = self.last_status {
            info.insert("last_status".into(), status.into());
        }
        serde_json::Value::Object(info)
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // A service never outlives the session's own bookkeeping unnoticed.
        if self.child.is_some() {
            self.stop(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = crate::session::test_dir()
            .join(format!("hyperde-service-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn env() -> Env {
        [("PATH".to_owned(), "/usr/bin:/bin".to_owned())].into()
    }

    fn wait_reaped(service: &mut Service, now: f64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while service.running() && Instant::now() < deadline {
            service.reap(now);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // test_hyperde.py SessionTests.test_supervision_and_control (the
    // restart policy): max_restarts = 2 gives three starts, then failed; a
    // clean exit stays stopped.
    #[test]
    fn crashes_are_retried_to_the_limit() {
        let dir = temp("crashy");
        let mut spec = ServiceSpec::new("crashy", vec!["sh".into(), "-c".into(), "exit 3".into()]);
        spec.max_restarts = 2;
        spec.restart_delay = 0.0;
        let mut service = Service::new(spec, &dir);
        let mut starts = 0;
        for round in 0..10 {
            if service.state != State::Waiting {
                break;
            }
            assert!(service.start(&env()));
            starts += 1;
            wait_reaped(&mut service, f64::from(round));
        }
        assert_eq!(starts, 3);
        assert_eq!(service.state, State::Failed);
        assert_eq!(service.last_status, Some(3));
        let log = std::fs::read_to_string(dir.join("crashy.log")).unwrap();
        assert_eq!(log.matches("starting: sh -c exit 3").count(), 3);

        let spec = ServiceSpec::new("clean", vec!["sh".into(), "-c".into(), "exit 0".into()]);
        let mut service = Service::new(spec, &dir);
        assert!(service.start(&env()));
        wait_reaped(&mut service, 0.0);
        assert_eq!(service.state, State::Stopped);
        assert!(!service.wanted);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Crashes older than the window no longer count.
    #[test]
    fn the_window_forgets_old_crashes() {
        let dir = temp("window");
        let mut spec = ServiceSpec::new("w", vec!["sh".into(), "-c".into(), "exit 1".into()]);
        spec.max_restarts = 1;
        spec.restart_window = 10.0;
        spec.restart_delay = 0.0;
        let mut service = Service::new(spec, &dir);
        for now in [0.0, 20.0, 40.0] {
            assert!(service.start(&env()));
            wait_reaped(&mut service, now);
            assert_eq!(service.state, State::Waiting, "at {now}");
        }
        assert!(service.start(&env()));
        wait_reaped(&mut service, 45.0);
        assert_eq!(service.state, State::Failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // SessionTests.test_a_missing_optional_program_is_left_out.
    #[test]
    fn missing_programs() {
        let dir = temp("missing");
        let mut spec = ServiceSpec::new("sensor", vec!["hyperde-test-no-such-program".into()]);
        spec.optional = true;
        let mut optional = Service::new(spec, &dir);
        assert!(!optional.start(&env()));
        assert_eq!(optional.state, State::Unavailable);
        let spec = ServiceSpec::new("needed", vec!["hyperde-test-no-such-program".into()]);
        let mut needed = Service::new(spec, &dir);
        assert!(!needed.start(&env()));
        assert_eq!(needed.state, State::Failed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // A service that ignores SIGTERM is killed after the timeout.
    #[test]
    fn stubborn_services_are_killed() {
        let dir = temp("stubborn");
        let spec = ServiceSpec::new(
            "stubborn",
            vec![
                "sh".into(),
                "-c".into(),
                "trap '' TERM; while :; do sleep 0.05; done".into(),
            ],
        );
        let mut service = Service::new(spec, &dir);
        assert!(service.start(&env()));
        std::thread::sleep(Duration::from_millis(200));
        let started = Instant::now();
        service.stop(Duration::from_millis(300));
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert_eq!(service.last_status, Some(-9));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn describe_reports_pid_and_status() {
        let dir = temp("describe");
        let spec = ServiceSpec::new("d", vec!["sleep".into(), "100".into()]);
        let mut service = Service::new(spec, &dir);
        assert_eq!(service.describe()["state"], "waiting");
        assert!(service.start(&env()));
        let info = service.describe();
        assert_eq!(info["state"], "running");
        assert_eq!(info["pid"], service.pid().unwrap());
        service.stop(Duration::from_secs(2));
        service.state = State::Stopped;
        let info = service.describe();
        assert!(info.get("pid").is_none());
        assert_eq!(info["last_status"], -15);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
