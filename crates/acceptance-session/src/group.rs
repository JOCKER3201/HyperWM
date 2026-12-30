// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The group binary's main for the session group. It writes the runner's
// results format (`results.jsonl`, one log per test) as
// `hyperwm_acceptance::group_main` does, but starts no compositor of its own:
// each test starts a whole HyperDE session.

//! The group's main, the test context and the results.

use std::io::Write;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use hyperwm_acceptance::log::LogSink;
use hyperwm_acceptance::{Abort, TestResult, env, procs};

/// The group's name (`hyperwm-acceptance-group-session`).
pub const GROUP: &str = "session";

/// One test of the group.
pub struct SessionTest {
    /// The suite (`session:<suite>` selects it).
    pub suite: &'static str,
    /// The test (`session:<suite>:<test>` selects it).
    pub name: &'static str,
    /// The test function.
    pub run: fn(&mut Ctx) -> TestResult,
    /// After this long (scaled) every process of the test is killed and the
    /// test is marked timed out.
    pub timeout: Duration,
}

/// What a test reports: its log, its failed checks and a skip reason.
pub struct Ctx {
    log: LogSink,
    failures: Vec<String>,
    skip: Option<String>,
    /// The directory of the test's own logs (kept by the runner).
    pub log_dir: PathBuf,
}

impl Ctx {
    /// A context logging into `log` and keeping files in `log_dir`.
    pub fn new(log: LogSink, log_dir: PathBuf) -> Ctx {
        Ctx {
            log,
            failures: Vec::new(),
            skip: None,
            log_dir,
        }
    }

    /// The log, for helpers that run on other threads.
    pub fn sink(&self) -> LogSink {
        self.log.clone()
    }

    /// Writes a line to the test's log.
    pub fn log(&self, text: impl AsRef<str>) {
        self.log.line(text);
    }

    /// Records a check: logs `PASS`/`FAIL` with `what`; returns `ok`.
    pub fn check(&mut self, ok: bool, what: impl AsRef<str>) -> bool {
        let what = what.as_ref();
        if ok {
            self.log.line(format!("PASS {what}"));
        } else {
            self.log.line(format!("FAIL {what}"));
            self.failures.push(what.to_owned());
        }
        ok
    }

    /// A check the test cannot go on without.
    pub fn require(&mut self, ok: bool, what: impl AsRef<str>) -> TestResult {
        if self.check(ok, what) {
            Ok(())
        } else {
            Err(Abort)
        }
    }

    /// Fails the test with `what` and ends it.
    pub fn fail(&mut self, what: impl AsRef<str>) -> Abort {
        self.check(false, what);
        Abort
    }

    /// Skips the test with `reason` and ends it.
    pub fn skip(&mut self, reason: impl Into<String>) -> Abort {
        let reason = reason.into();
        self.log.line(format!("SKIP {reason}"));
        self.skip = Some(reason);
        Abort
    }
}

/// A test's outcome as the runner counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Pass,
    Fail,
    Skip,
    Timeout,
    Error,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Fail => "fail",
            Status::Skip => "skip",
            Status::Timeout => "timeout",
            Status::Error => "error",
        }
    }
}

/// Whether the selectors (`suite` or `suite:test`; none selects all) pick a
/// test.
fn selected(filters: &[String], suite: &str, test: &str) -> bool {
    filters.is_empty()
        || filters.iter().any(|f| match f.split_once(':') {
            None => f == suite,
            Some((s, t)) => s == suite && t == test,
        })
}

fn write_result(
    file: &mut std::fs::File,
    test: &SessionTest,
    status: Status,
    duration: Duration,
    reason: &str,
) {
    let value = serde_json::json!({
        "group": GROUP,
        "suite": test.suite,
        "test": test.name,
        "status": status.name(),
        "duration_ms": duration.as_millis() as u64,
        "reason": reason,
    });
    let _ = writeln!(file, "{value}");
    let _ = file.flush();
}

/// Runs one test on a thread of its own; past the scaled timeout every
/// descendant of this process is killed (which ends the session and every
/// wait of the test).
fn run_test(test: &SessionTest, log: &LogSink, log_dir: &Path) -> (Status, String) {
    let timeout = env::scaled(test.timeout);
    let (done_tx, done_rx) = channel::<()>();
    let mut timed_out = false;
    let outcome = std::thread::scope(|scope| {
        let test_log = log.clone();
        let dir = log_dir.to_path_buf();
        let handle = scope.spawn(move || {
            let mut ctx = Ctx::new(test_log, dir);
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| (test.run)(&mut ctx)));
            let panic = result.as_ref().err().map(|p| {
                p.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_else(|| "panic".into())
            });
            if let Some(message) = &panic {
                ctx.log(format!("PANIC: {message}"));
            }
            let _ = done_tx.send(());
            (
                panic,
                result.ok().map(|r| r.is_err()),
                ctx.failures.first().cloned(),
                ctx.skip.take(),
            )
        });
        match done_rx.recv_timeout(timeout) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
            Err(RecvTimeoutError::Timeout) => {
                timed_out = true;
                log.line(format!(
                    "TIMEOUT after {timeout:?}: killing the test's processes"
                ));
                procs::kill_descendants();
            }
        }
        handle.join()
    });
    if timed_out {
        return (Status::Timeout, format!("no result within {timeout:?}"));
    }
    match outcome {
        Err(_) => (Status::Error, "the test thread panicked".into()),
        Ok((Some(message), _, _, _)) => (Status::Error, format!("panic: {message}")),
        Ok((None, aborted, first_failure, skip)) => match (first_failure, skip) {
            (Some(failure), _) => (Status::Fail, failure),
            (None, Some(reason)) => (Status::Skip, reason),
            (None, None) if aborted == Some(true) => (
                Status::Fail,
                "the test returned Err without a failed check".into(),
            ),
            (None, None) => (Status::Pass, String::new()),
        },
    }
}

/// Kills what a test left behind (its own checks already failed it when the
/// session did not end); returns the processes killed.
fn kill_leftovers(log: &LogSink) -> usize {
    let me = std::process::id() as i32;
    let left: Vec<i32> = procs::descendants(me)
        .into_iter()
        .filter(|pid| procs::alive(*pid))
        .collect();
    for pid in &left {
        log.line(format!(
            "after the test: killing leftover {pid}: {}",
            procs::cmdline_of(*pid)
        ));
    }
    let killed = if left.is_empty() {
        0
    } else {
        procs::kill_descendants()
    };
    procs::reap_children();
    killed
}

/// The group binary's main: `--list` lists the tests; otherwise every
/// selected test runs in order and its result goes to `results.jsonl`.
/// Returns 0 when every test passed or was skipped.
pub fn main() -> i32 {
    let tests = crate::suites::tests();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        for test in &tests {
            println!("{}:{}", test.suite, test.name);
        }
        return 0;
    }
    if let Err(e) = env::check_private() {
        eprintln!("{GROUP}: refusing to run: {e}");
        return 2;
    }
    procs::become_subreaper();

    let mut filters: Vec<String> = std::env::var(env::FILTER)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    filters.extend(args.into_iter().filter(|a| !a.starts_with('-')));

    let log_dir = std::env::var_os(env::LOG_DIR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::private_root().join("logs").join(GROUP));
    let _ = std::fs::create_dir_all(&log_dir);
    let mut results = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("results.jsonl"))
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{GROUP}: results.jsonl: {e}");
            return 2;
        }
    };

    let mut bad = 0usize;
    for test in &tests {
        if !selected(&filters, test.suite, test.name) {
            continue;
        }
        let test_dir = log_dir.join(test.suite).join(test.name);
        let _ = std::fs::create_dir_all(&test_dir);
        println!("== {GROUP}:{}:{}", test.suite, test.name);
        let log = LogSink::default();
        let started = Instant::now();
        let (status, reason) = run_test(test, &log, &test_dir);
        let killed = kill_leftovers(&log);
        if killed > 0 {
            log.line(format!("killed {killed} leftover processes after the test"));
        }
        let duration = started.elapsed();
        log.line(format!("RESULT {} {reason}", status.name()));
        let _ = std::fs::write(
            log_dir.join(test.suite).join(format!("{}.log", test.name)),
            log.take().join("\n") + "\n",
        );
        println!(
            "   {} {}:{} ({:.1} s){}",
            status.name(),
            test.suite,
            test.name,
            duration.as_secs_f64(),
            if reason.is_empty() {
                String::new()
            } else {
                format!(" - {reason}")
            }
        );
        if !matches!(status, Status::Pass | Status::Skip) {
            bad += 1;
        }
        write_result(&mut results, test, status, duration, &reason);
    }
    i32::from(bad > 0)
}
