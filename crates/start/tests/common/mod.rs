// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Test support of hyperwm-start: runs start-hyperwm against the fake
// compositor of tests/support/fake_compositor.rs in a private directory below
// the target directory.

#![allow(dead_code)]

use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The watchdog under test.
pub const START: &str = env!("CARGO_BIN_EXE_start-hyperwm");
/// The compositor the watchdog starts.
pub const FAKE: &str = env!("CARGO_BIN_EXE_hyperwm-fake-compositor");

/// A private directory.
pub fn scratch(name: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "{name}{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A plan file and a log file for the fake compositor.
pub struct Fake {
    pub dir: PathBuf,
    pub plan: PathBuf,
    pub log: PathBuf,
}

impl Fake {
    /// `plans[N]` is the plan of run N.
    pub fn new(name: &str, plans: &[&str]) -> Self {
        let dir = scratch(name);
        let plan = dir.join("plan");
        std::fs::write(&plan, plans.join("\n")).unwrap();
        Self {
            log: dir.join("log"),
            plan,
            dir,
        }
    }

    /// The arguments that make the watchdog start the fake with its plan:
    /// `--no-nixgl --path FAKE -- --plan PLAN --log LOG`.
    pub fn args(&self) -> Vec<String> {
        vec![
            "--no-nixgl".into(),
            "--path".into(),
            FAKE.into(),
            "--".into(),
            "--plan".into(),
            self.plan.display().to_string(),
            "--log".into(),
            self.log.display().to_string(),
        ]
    }

    /// The lines of the log.
    pub fn records(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// The arguments of the runs (the `run N:` records).
    pub fn runs(&self) -> Vec<Vec<String>> {
        self.records()
            .iter()
            .filter_map(|l| l.strip_prefix("run "))
            .map(|l| {
                l.split_once(": ")
                    .unwrap()
                    .1
                    .split(' ')
                    .map(str::to_string)
                    .collect()
            })
            .collect()
    }
}

/// The command for the watchdog with a clean environment.
pub fn start_command(args: &[String]) -> Command {
    let mut command = Command::new(START);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // A group of its own, so that nothing of it outlives the test.
        .process_group(0);
    command
}

/// A running watchdog whose output is collected by threads.
pub struct Running {
    pub child: Child,
    output: Arc<Mutex<Vec<u8>>>,
    readers: Vec<std::thread::JoinHandle<()>>,
}

impl Running {
    pub fn spawn(mut command: Command) -> Self {
        let mut child = command.spawn().expect("start the watchdog");
        let output = Arc::new(Mutex::new(Vec::new()));
        let mut readers = Vec::new();
        let out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        for mut stream in [Box::new(out) as Box<dyn Read + Send>, Box::new(err)] {
            let output = output.clone();
            readers.push(std::thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                while let Ok(n) = stream.read(&mut buffer) {
                    if n == 0 {
                        break;
                    }
                    output.lock().unwrap().extend_from_slice(&buffer[..n]);
                }
            }));
        }
        Self {
            child,
            output,
            readers,
        }
    }

    /// What the watchdog printed so far.
    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    /// Waits for the watchdog to end; kills its group and fails after
    /// `timeout`.
    pub fn finish(mut self, timeout: Duration) -> (ExitStatus, String) {
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if started.elapsed() > timeout {
                self.kill_group();
                let output = self.output();
                panic!("the watchdog did not end in {timeout:?}:\n{output}");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // The compositor may hold the pipes open for a moment longer.
        self.kill_group();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        let output = self.output();
        (status, output)
    }

    fn kill_group(&self) {
        // SAFETY: signalling the process group of a child this test
        // started (it is its own group leader).
        unsafe {
            libc::killpg(self.child.id() as i32, libc::SIGKILL);
        }
    }
}

/// Runs the watchdog to its end (20 s at most).
pub fn run_to_end(args: &[String]) -> (ExitStatus, String) {
    Running::spawn(start_command(args)).finish(Duration::from_secs(20))
}

/// Waits until `predicate` holds, at most 10 s.
pub fn wait_until(what: &str, mut predicate: impl FnMut() -> bool) {
    let started = Instant::now();
    while !predicate() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
