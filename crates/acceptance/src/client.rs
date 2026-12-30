// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A test client process: commands go to its stdin one per line, its stdout
// is read one event per line by a reader thread, its stderr goes into the
// test log. The client receives SIGKILL when the thread that started it
// ends, and it is killed when the `Client` is dropped.

//! Test client processes.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::log::LogSink;

/// A running test client.
pub struct Client {
    child: Child,
    pid: i32,
    name: String,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    seen: Vec<String>,
    log: LogSink,
    exit: Option<i32>,
}

impl Client {
    /// Starts `binary` with `args` and the extra variables `env`, logging
    /// its stderr into `log`.
    pub fn spawn(
        binary: &Path,
        args: &[&str],
        env: &[(String, String)],
        log: LogSink,
    ) -> std::io::Result<Client> {
        let mut command = Command::new(binary);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            command.env(k, v);
        }
        crate::procs::child_setup(&mut command, false);
        let mut child = command.spawn()?;
        let pid = child.id() as i32;
        let name = binary
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        log.line(format!("client {name} started: pid {pid}, args {args:?}"));

        let (tx, rx) = channel();
        if let Some(stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let log = log.clone();
            let tag = format!("[{name} {pid} stderr]");
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    let Ok(line) = line else { break };
                    log.line(format!("{tag} {line}"));
                }
            });
        }
        let stdin = child.stdin.take();
        Ok(Client {
            child,
            pid,
            name,
            stdin,
            lines: rx,
            seen: Vec::new(),
            log,
            exit: None,
        })
    }

    /// The process id.
    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// The binary's file name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the process still runs.
    pub fn alive(&mut self) -> bool {
        if self.exit.is_some() {
            return false;
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                self.exit = Some(status.code().unwrap_or(-1));
                false
            }
            Ok(None) => true,
            // reaped elsewhere (the group reaps orphans)
            Err(_) => crate::procs::alive(self.pid),
        }
    }

    /// Sends one command line; false when the client's stdin is closed.
    pub fn send(&mut self, line: &str) -> bool {
        let Some(stdin) = self.stdin.as_mut() else {
            return false;
        };
        self.log
            .line(format!("[{} {}] <- {line}", self.name, self.pid));
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|_| stdin.flush())
            .is_ok()
    }

    /// The next stdout line within `timeout`.
    pub fn next_line(&mut self, timeout: Duration) -> Option<String> {
        match self.lines.recv_timeout(timeout) {
            Ok(line) => {
                self.log
                    .line(format!("[{} {}] -> {line}", self.name, self.pid));
                self.seen.push(line.clone());
                Some(line)
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    /// The next stdout line that starts with `prefix` within `timeout`; other
    /// lines are skipped (they stay in [`Client::lines_so_far`]).
    pub fn wait_line(&mut self, prefix: &str, timeout: Duration) -> Option<String> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.log.line(format!(
                    "[{} {}] no line starting with {prefix:?} within {timeout:?}",
                    self.name, self.pid
                ));
                return None;
            }
            match self.next_line(left) {
                Some(line) if line.starts_with(prefix) => return Some(line),
                Some(_) => continue,
                None => {
                    if !self.alive() && self.lines_pending() == 0 {
                        self.log.line(format!(
                            "[{} {}] exited while waiting for {prefix:?}",
                            self.name, self.pid
                        ));
                        return None;
                    }
                }
            }
        }
    }

    /// Reads every line that arrived so far without waiting.
    fn drain(&mut self) {
        while let Ok(line) = self.lines.try_recv() {
            self.log
                .line(format!("[{} {}] -> {line}", self.name, self.pid));
            self.seen.push(line);
        }
    }

    fn lines_pending(&mut self) -> usize {
        let before = self.seen.len();
        self.drain();
        self.seen.len() - before
    }

    /// Every line read so far (including lines that arrived but were not yet
    /// asked for).
    pub fn lines_so_far(&mut self) -> Vec<String> {
        self.drain();
        self.seen.clone()
    }

    /// Kills the process (SIGKILL) and waits for it.
    pub fn kill(&mut self) {
        if self.alive() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        self.stdin = None;
    }

    /// Waits up to `timeout` for the process to exit; its exit code (-1 for
    /// a signal) or `None` when it still runs.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<i32> {
        let deadline = Instant::now() + timeout;
        loop {
            if !self.alive() {
                return Some(self.exit.unwrap_or(-1));
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Closes the client's stdin (end of commands).
    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.kill();
    }
}
