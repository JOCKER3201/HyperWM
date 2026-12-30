// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the watchdog: launching, crash detection, restarts and the safe
// mode, against the fake compositor.

mod common;

use std::collections::BTreeSet;
use std::time::Duration;

use common::{FAKE, Fake, Running, run_to_end, start_command, wait_until};

fn fake_args(fake: &Fake) -> Vec<String> {
    fake.args()
}

#[test]
fn the_compositor_gets_the_watchdog_descriptor_and_the_arguments_after_the_double_dash() {
    let fake = Fake::new("wd", &["init end"]);
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");

    let runs = fake.runs();
    assert_eq!(runs.len(), 1);
    let args = &runs[0];
    assert_eq!(args[0], "--watchdog-fd");
    let fd: i32 = args[1].parse().unwrap();
    assert!(fd > 2);
    // Then the arguments after `--`, in order, and no safe mode, no lock.
    assert_eq!(
        args[2..],
        [
            "--plan".to_string(),
            fake.plan.display().to_string(),
            "--log".into(),
            fake.log.display().to_string()
        ]
    );
    assert!(
        output.contains("Arguments after -- are passed to HyperWM"),
        "{output}"
    );
}

#[test]
fn only_the_watchdog_descriptor_is_inherited() {
    // The other descriptors of the watchdog (the compositor's pipe, the
    // wake-up pipe) are close-on-exec; the watchdog descriptor is not.
    let fake = Fake::new("wd", &["init end"]);
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");

    let fd: i32 = fake.runs()[0][1].parse().unwrap();
    let record = fake
        .records()
        .into_iter()
        .find_map(|l| l.strip_prefix("open fds ").map(str::to_string))
        .unwrap();
    let open: BTreeSet<i32> = record.split(',').map(|n| n.parse().unwrap()).collect();
    assert_eq!(open, BTreeSet::from([0, 1, 2, fd]));
}

#[cfg(target_os = "linux")]
#[test]
fn the_compositor_dies_with_the_watchdog() {
    let fake = Fake::new("wd", &["init end"]);
    let (_, output) = run_to_end(&fake_args(&fake));
    let record = fake
        .records()
        .into_iter()
        .find_map(|l| l.strip_prefix("pdeathsig ").map(str::to_string))
        .unwrap_or_else(|| panic!("no record\n{output}"));
    // PR_SET_PDEATHSIG with SIGKILL.
    assert_eq!(record, "9");
}

#[test]
fn a_compositor_that_ends_before_it_is_up_is_not_restarted() {
    // The run counts as clean when the compositor never initialised or announced its end.
    let fake = Fake::new("wd", &["exit=1"]);
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");
    assert_eq!(fake.runs().len(), 1);
    assert!(output.contains("HyperWM exited with code 1"), "{output}");
    assert!(output.contains("HyperWM exit cleanly."), "{output}");
}

#[test]
fn a_compositor_that_announces_its_end_is_not_restarted() {
    let fake = Fake::new("wd", &["init end exit=5"]);
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");
    assert_eq!(fake.runs().len(), 1);
    assert!(output.contains("HyperWM exited with code 5"), "{output}");
    assert!(!output.contains("restarting"), "{output}");
}

#[test]
fn a_compositor_that_dies_after_init_is_restarted_in_safe_mode() {
    for (plan, expected) in [
        ("init exit=1", "HyperWM exited with code 1"),
        ("init exit=0", "HyperWM exited with code 0"),
        ("init signal=6", "HyperWM terminated by signal 6"),
        ("init signal=9", "HyperWM terminated by signal 9"),
    ] {
        let fake = Fake::new("wd", &[plan, "init end"]);
        let (status, output) = run_to_end(&fake_args(&fake));
        assert_eq!(status.code(), Some(0), "{plan}\n{output}");
        assert!(output.contains(expected), "{plan}\n{output}");
        assert_eq!(
            output
                .matches("HyperWM exit not-cleanly, restarting")
                .count(),
            1,
            "{output}"
        );
        assert!(output.contains("HyperWM exit cleanly."), "{output}");

        let runs = fake.runs();
        assert_eq!(runs.len(), 2, "{plan}");
        assert!(!runs[0].contains(&"--safe-mode".to_string()), "{plan}");
        assert!(runs[1].contains(&"--safe-mode".to_string()), "{plan}");
        // `--safe-mode` comes right after the descriptor.
        assert_eq!(runs[1][2], "--safe-mode");
    }
}

#[test]
fn the_safe_mode_stays_for_every_later_start() {
    let fake = Fake::new("wd", &["init exit=1", "init exit=1", "init end"]);
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");
    let runs = fake.runs();
    assert_eq!(runs.len(), 3);
    assert!(!runs[0].contains(&"--safe-mode".to_string()));
    assert!(runs[1].contains(&"--safe-mode".to_string()));
    assert!(runs[2].contains(&"--safe-mode".to_string()));
    assert_eq!(output.matches("restarting").count(), 2, "{output}");
}

#[test]
fn a_crash_while_the_session_is_locked_restarts_with_locked() {
    let fake = Fake::new("wd", &["init lock signal=9", "init signal=9", "init end"]);
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");
    let runs = fake.runs();
    assert_eq!(runs.len(), 3);
    assert!(!runs[0].contains(&"--locked".to_string()));
    // The lock was announced: run 1 starts locked and in safe mode, in this order.
    assert_eq!(runs[1][2..4], ["--safe-mode", "--locked"]);
    // Run 1 never said "unlock": the session is still locked for run 2.
    assert!(runs[2].contains(&"--locked".to_string()));
}

#[test]
fn an_unlock_before_the_crash_clears_the_locked_flag() {
    // Run 0 locks and unlocks; run 1 locks; run 2 starts locked and unlocks.
    let fake = Fake::new(
        "wd",
        &[
            "init lock unlock signal=9",
            "init lock signal=9",
            "init unlock signal=9",
            "init end",
        ],
    );
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");
    let runs = fake.runs();
    assert_eq!(runs.len(), 4);
    let locked = |run: usize| runs[run].contains(&"--locked".to_string());
    assert!(!locked(1), "run 0 unlocked before it crashed");
    assert!(locked(2), "run 1 crashed locked");
    assert!(!locked(3), "run 2 unlocked before it crashed");
}

#[test]
fn the_lock_state_follows_the_last_word() {
    // Run 0 locks; run 1 starts locked, unlocks and crashes: run 2 starts unlocked.
    let fake = Fake::new(
        "wd",
        &["init lock signal=9", "init unlock signal=9", "init end"],
    );
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");
    let runs = fake.runs();
    assert_eq!(runs.len(), 3);
    assert!(runs[1].contains(&"--locked".to_string()));
    assert!(!runs[2].contains(&"--locked".to_string()));
    assert!(runs[2].contains(&"--safe-mode".to_string()));
}

#[test]
fn unknown_words_and_partial_lines_do_not_change_the_state() {
    // Only the whole lines init, end, lock and unlock count.
    let fake = Fake::new(
        "wd",
        &["write=hello write=initx write=locked write=lock! exit=0"],
    );
    let (status, output) = run_to_end(&fake_args(&fake));
    assert_eq!(status.code(), Some(0), "{output}");
    // Never initialised: no restart.
    assert_eq!(fake.runs().len(), 1);
}

#[test]
fn several_words_in_one_write_are_all_taken() {
    // One read can hold several lines: "init\nlock\n" sets both.
    let fake = Fake::new("wd", &["init lock signal=9", "init end"]);
    let (_, output) = run_to_end(&fake_args(&fake));
    assert!(
        output.contains("got an event from the compositor"),
        "{output}"
    );
    assert!(fake.runs()[1].contains(&"--locked".to_string()));
}

#[test]
fn the_compositor_that_cannot_be_started_ends_the_watchdog_cleanly() {
    let dir = common::scratch("wd");
    let missing = dir.join("no-such-compositor");
    let args = vec![
        "--no-nixgl".to_string(),
        "--path".into(),
        missing.display().to_string(),
    ];
    let (status, output) = run_to_end(&args);
    // The start error is logged and counts as an exit with 1; a
    // compositor that never initialised counts a compositor that never initialised as a clean end.
    assert_eq!(status.code(), Some(0), "{output}");
    assert!(
        output.contains("fork(): execvp failed: No such file or directory"),
        "{output}"
    );
    assert!(output.contains("HyperWM exited with code 1"), "{output}");
    assert!(output.contains("HyperWM exit cleanly."), "{output}");
}

#[test]
fn the_default_compositor_is_found_in_the_path() {
    // Without --path the program is `hyperwm`, looked up as execvp does.
    let dir = common::scratch("wd");
    std::os::unix::fs::symlink(FAKE, dir.join("hyperwm")).unwrap();
    let mut command = start_command(&["--no-nixgl".to_string()]);
    command.env("PATH", format!("{}:/usr/bin:/bin", dir.display()));
    let (status, output) = Running::spawn(command).finish(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{output}");
    assert!(output.contains("HyperWM exited with code 0"), "{output}");
}

#[test]
fn the_output_of_the_compositor_goes_to_the_watchdogs_output() {
    let fake = Fake::new("wd", &["print=hello-from-the-compositor"]);
    let (_, output) = run_to_end(&fake_args(&fake));
    assert!(output.contains("hello-from-the-compositor"), "{output}");
}

#[test]
fn the_log_lines_name_the_program() {
    let fake = Fake::new("wd", &["exit=0"]);
    let (_, output) = run_to_end(&fake_args(&fake));
    assert!(
        output.contains("from start-hyperwm ]: HyperWM exit cleanly."),
        "{output}"
    );
    assert!(output.contains("DEBUG "), "{output}");
    assert!(output.contains("WARN "), "{output}");
    assert!(
        output.contains("ERR ") || !output.contains("restarting"),
        "{output}"
    );
}

#[test]
fn restarts_are_logged_as_errors() {
    let fake = Fake::new("wd", &["init exit=1", "init end"]);
    let (_, output) = run_to_end(&fake_args(&fake));
    let line = output
        .lines()
        .find(|l| l.contains("HyperWM exit not-cleanly, restarting"))
        .unwrap();
    assert!(line.contains("ERR "), "{line}");
}

fn terminate_while_running(signal: i32) {
    let fake = Fake::new("wd", &["init wait-term"]);
    let running = Running::spawn(start_command(&fake_args(&fake)));
    wait_until("the compositor", || {
        fake.records().iter().any(|l| l == "waiting")
    });

    // SAFETY: signalling the watchdog this test started.
    unsafe {
        libc::kill(running.pid(), signal);
    }

    let (status, output) = running.finish(Duration::from_secs(10));
    // The compositor gets a SIGTERM and is joined, then the watchdog exits with 0.
    assert_eq!(status.code(), Some(0), "{output}");
    assert!(
        fake.records().iter().any(|l| l == "term"),
        "the compositor got SIGTERM"
    );
    assert_eq!(fake.runs().len(), 1, "no restart");
    assert!(!output.contains("restarting"), "{output}");
}

#[test]
fn sigterm_to_the_watchdog_terminates_the_compositor_and_exits_with_0() {
    terminate_while_running(libc::SIGTERM);
}

#[test]
fn sigint_to_the_watchdog_terminates_the_compositor_and_exits_with_0() {
    terminate_while_running(libc::SIGINT);
}

#[test]
fn a_signal_does_not_restart_a_compositor_that_dies_of_it() {
    // The compositor was initialised and dies of the SIGTERM the watchdog
    // forwards: not a crash.
    let fake = Fake::new("wd", &["init sleep=60000"]);
    let running = Running::spawn(start_command(&fake_args(&fake)));
    wait_until("the compositor", || {
        fake.records().iter().any(|l| l.starts_with("open fds"))
    });
    std::thread::sleep(Duration::from_millis(300));
    // SAFETY: signalling the watchdog this test started.
    unsafe {
        libc::kill(running.pid(), libc::SIGTERM);
    }
    let (status, output) = running.finish(Duration::from_secs(10));
    assert_eq!(status.code(), Some(0), "{output}");
    assert_eq!(fake.runs().len(), 1);
    assert!(!output.contains("restarting"), "{output}");
}
