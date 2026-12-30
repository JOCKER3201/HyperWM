// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The main function of a group binary. `--list` prints the tests; anything
// else runs them, but only inside the runner's private environment. Every
// suite gets a fresh compositor; before every test the instance is reset
// (a failed reset restarts it once); every test runs in a thread under a
// watchdog that kills the compositor at the test's timeout (blocking
// requests then return, the test is marked as timed out and the compositor
// is started again). The group is the reaper of its orphaned descendants
// and kills whatever is left of them after every suite.

//! `group_main`: running the suites of one group.

use std::io::Write;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::check::Test;
use crate::env;
use crate::instance::{self, CompositorKind, Instance};
use crate::log::LogSink;
use crate::{Need, Suite, TestCase};

/// The outcome of one test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    Skip,
    Timeout,
    Error,
}

impl Status {
    /// The name in results.jsonl.
    pub fn name(self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Fail => "fail",
            Status::Skip => "skip",
            Status::Timeout => "timeout",
            Status::Error => "error",
        }
    }
}

/// Whether `suite:test` is selected by `filters` (`suite` or `suite:test`;
/// empty selects everything).
fn selected(filters: &[String], suite: &str, test: Option<&str>) -> bool {
    if filters.is_empty() {
        return true;
    }
    filters.iter().any(|f| match f.split_once(':') {
        None => f == suite,
        Some((s, t)) => s == suite && test.is_none_or(|test| test == t),
    })
}

/// Writes one line of results.jsonl.
fn write_result(
    file: &mut std::fs::File,
    group: &str,
    suite: &str,
    test: &str,
    status: Status,
    duration: Duration,
    reason: &str,
) {
    let value = serde_json::json!({
        "group": group,
        "suite": suite,
        "test": test,
        "status": status.name(),
        "duration_ms": duration.as_millis() as u64,
        "reason": reason,
    });
    let _ = writeln!(file, "{value}");
    let _ = file.flush();
}

/// Why `case` cannot run on `instance`, if it cannot.
fn unmet_need(case: &TestCase, instance: &Instance) -> Option<String> {
    for need in &case.needs {
        match need {
            Need::Probe if !instance.has_probe() => {
                return Some("needs the probe compositor (probe ping did not answer ok)".into());
            }
            Need::Render if !instance.render_available() => {
                return Some(
                    "needs rendering: this run has rendering unavailable or switched off (render=0)".into(),
                );
            }
            Need::Shell if instance.kind() != CompositorKind::Shell => {
                return Some("needs the shell compositor".into());
            }
            _ => {}
        }
    }
    None
}

/// Copies the compositor's log and output of `instance` into `dir`.
fn keep_instance_logs(instance: &Instance, dir: &Path) {
    let n = instance.number();
    let _ = std::fs::copy(instance.log_path(), dir.join(format!("hyperwm-{n}.log")));
    let (out, err) = instance.output_paths();
    for p in [out, err] {
        if let Some(name) = p.file_name() {
            let target = dir.join(name);
            if p != target {
                let _ = std::fs::copy(&p, target);
            }
        }
    }
}

/// Stops an instance and keeps its logs.
fn retire(instance: Instance, dir: &Path) {
    keep_instance_logs(&instance, dir);
    let log = instance.log_path();
    let n = instance.number();
    instance.stop();
    if log.exists() {
        let _ = std::fs::copy(&log, dir.join(format!("hyperwm-{n}.log")));
    }
}

/// Runs one test under the watchdog; returns (status, reason).
fn run_case(instance: &mut Instance, case: &TestCase) -> (Status, String) {
    let timeout = env::scaled(case.timeout);
    let pid_cell = instance.pid_cell();
    let aborted = instance.abort_flag();
    let (done_tx, done_rx) = channel::<()>();
    let mut timed_out = false;
    let outcome = std::thread::scope(|scope| {
        let handle = scope.spawn(move || {
            let mut t = Test::new(instance);
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| (case.run)(&mut t)));
            let summary = (
                result.map_err(|p| {
                    p.downcast_ref::<String>()
                        .cloned()
                        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_else(|| "panic".into())
                }),
                t.failed(),
                t.first_failure().map(str::to_string),
            );
            if let Err(msg) = &summary.0 {
                t.log(format!("PANIC: {msg}"));
            }
            let _ = done_tx.send(());
            summary
        });
        match done_rx.recv_timeout(timeout) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
            Err(RecvTimeoutError::Timeout) => {
                timed_out = true;
                aborted.store(true, Ordering::SeqCst);
                let pid = pid_cell.load(Ordering::SeqCst);
                crate::procs::signal(pid, libc::SIGKILL);
            }
        }
        handle.join()
    });
    if timed_out {
        return (Status::Timeout, format!("no result within {timeout:?}"));
    }
    match outcome {
        Err(_) => (Status::Error, "the test thread panicked".into()),
        Ok((Err(msg), _, _)) => (Status::Error, format!("panic: {msg}")),
        Ok((Ok(result), failed, first)) => {
            if failed || result.is_err() {
                (
                    Status::Fail,
                    first.unwrap_or_else(|| "the test returned Err without a failed check".into()),
                )
            } else {
                (Status::Pass, String::new())
            }
        }
    }
}

/// Writes a test's log file.
fn write_test_log(path: &Path, lines: &[String], compositor_log: &str) {
    let mut text = lines.join("\n");
    text.push_str("\n\n===== compositor log during the test =====\n");
    text.push_str(compositor_log);
    let _ = std::fs::write(path, text);
}

/// Runs the suites of `group`; the exit code is 0 when nothing failed.
pub fn group_main(group: &'static str, suites: Vec<Suite>) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list") {
        for suite in &suites {
            for case in &suite.tests {
                match case.skip {
                    Some(reason) => println!("{}:{}\tskip: {reason}", suite.name, case.name),
                    None => println!("{}:{}", suite.name, case.name),
                }
            }
        }
        return 0;
    }
    if let Err(e) = env::check_private() {
        eprintln!("{group}: refusing to run: {e}");
        return 2;
    }
    crate::procs::become_subreaper();

    let mut filters: Vec<String> = std::env::var(env::FILTER)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    filters.extend(args.into_iter().filter(|a| !a.starts_with('-')));

    let log_dir = std::env::var_os(env::LOG_DIR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::private_root().join("logs").join(group));
    let _ = std::fs::create_dir_all(&log_dir);
    let mut results = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join("results.jsonl"))
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{group}: results.jsonl: {e}");
            return 2;
        }
    };

    let mut bad = 0usize;
    let group_start = Instant::now();
    for suite in &suites {
        if !selected(&filters, suite.name, None) {
            continue;
        }
        let cases: Vec<&TestCase> = suite
            .tests
            .iter()
            .filter(|c| selected(&filters, suite.name, Some(c.name)))
            .collect();
        if cases.is_empty() {
            continue;
        }
        let suite_dir = log_dir.join(suite.name);
        let _ = std::fs::create_dir_all(&suite_dir);
        instance::set_output_dir(Some(suite_dir.clone()));
        println!("== {group}:{}", suite.name);

        let log = LogSink::default();
        let mut current = match Instance::start_with_log((suite.options)(), log.clone()) {
            Ok(i) => Some(i),
            Err(e) => {
                log.line(format!("instance start failed: {e}"));
                write_test_log(&suite_dir.join("startup.log"), &log.take(), "");
                None
            }
        };

        for case in cases {
            let started = Instant::now();
            let test_log_path = suite_dir.join(format!("{}.log", case.name));
            let (status, reason) = 'case: {
                if let Some(reason) = case.skip {
                    break 'case (Status::Skip, reason.to_string());
                }
                let Some(instance) = current.as_mut() else {
                    break 'case (
                        Status::Error,
                        "the suite's compositor did not start (see startup.log)".into(),
                    );
                };
                if let Some(reason) = unmet_need(case, instance) {
                    break 'case (Status::Skip, reason);
                }
                if !instance.alive() || instance.aborted() {
                    log.line("the compositor is gone; starting a new one");
                    keep_instance_logs(instance, &suite_dir);
                    if let Err(e) = instance.restart() {
                        break 'case (Status::Error, format!("restart failed: {e}"));
                    }
                }
                if let Err(e) = instance.reset() {
                    log.line(format!("cleanup failed: {e}; restarting the compositor"));
                    keep_instance_logs(instance, &suite_dir);
                    if let Err(e2) = instance.restart() {
                        break 'case (
                            Status::Error,
                            format!("cleanup failed ({e}); restart failed: {e2}"),
                        );
                    }
                    if let Err(e3) = instance.reset() {
                        break 'case (
                            Status::Error,
                            format!("cleanup failed after a restart: {e3}"),
                        );
                    }
                }
                log.line(format!(
                    "----- test {}:{}:{} -----",
                    group, suite.name, case.name
                ));
                let offset = instance.log_offset();
                let (mut status, mut reason) = run_case(instance, case);
                if case.expect_timeout {
                    (status, reason) = match status {
                        Status::Timeout => {
                            (Status::Pass, format!("timed out as expected ({reason})"))
                        }
                        other => (
                            Status::Fail,
                            format!("expected a timeout, got {}", other.name()),
                        ),
                    };
                }
                let slice = instance.log_since(offset);
                write_test_log(&test_log_path, &log.take(), &slice);
                if status == Status::Timeout || (case.expect_timeout && instance.aborted()) {
                    keep_instance_logs(instance, &suite_dir);
                    if let Err(e) = instance.restart() {
                        log.line(format!("restart after the timeout failed: {e}"));
                        current = None;
                    }
                }
                (status, reason)
            };
            if status != Status::Pass && status != Status::Fail && status != Status::Timeout {
                // skips and errors before the run: keep what the log has
                let lines = log.take();
                if !lines.is_empty() || status == Status::Error {
                    write_test_log(&test_log_path, &lines, "");
                }
            }
            let elapsed = started.elapsed();
            if matches!(status, Status::Fail | Status::Timeout | Status::Error) {
                bad += 1;
            }
            println!(
                "{:7} {group}:{}:{} ({} ms){}",
                status.name().to_uppercase(),
                suite.name,
                case.name,
                elapsed.as_millis(),
                if reason.is_empty() {
                    String::new()
                } else {
                    format!(" - {reason}")
                }
            );
            let _ = std::io::stdout().flush();
            write_result(
                &mut results,
                group,
                suite.name,
                case.name,
                status,
                elapsed,
                &reason,
            );
        }

        if let Some(instance) = current.take() {
            retire(instance, &suite_dir);
        }
        let rest = log.take();
        if !rest.is_empty() {
            let _ = std::fs::write(suite_dir.join("suite.log"), rest.join("\n"));
        }
        let left = crate::procs::kill_descendants();
        if left > 0 {
            println!(
                "warning: killed {left} leftover process(es) after suite {}",
                suite.name
            );
        }
    }
    instance::set_output_dir(None);
    println!(
        "== {group}: done in {:.1} s, {bad} not passed",
        group_start.elapsed().as_secs_f64()
    );
    i32::from(bad > 0)
}
