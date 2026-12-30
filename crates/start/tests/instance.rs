// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of CompositorInstance as a library: `run` against the fake
// compositor in this process, without signal handlers.

mod common;

use common::{FAKE, Fake, wait_until};
use hyperwm_start::core::instance::{CompositorInstance, Outcome};
use hyperwm_start::core::state::State;
use hyperwm_start::helpers::logger::StartLogger;
use std::os::fd::AsFd;

fn state(fake: &Fake) -> State {
    State {
        custom_path: Some(FAKE.to_string()),
        no_nix_gl: true,
        raw_argv_no_bin_path: vec![
            "--plan".into(),
            fake.plan.display().to_string(),
            "--log".into(),
            fake.log.display().to_string(),
        ],
        ..State::default()
    }
}

#[test]
fn run_returns_clean_for_a_compositor_that_never_initialised() {
    let fake = Fake::new("in", &["exit=3"]);
    let mut instance = CompositorInstance::new();
    let outcome = instance.run(&state(&fake), &StartLogger::new(), false, false, None);
    assert_eq!(outcome, Outcome::Clean);
    assert!(!instance.compositor_locked);
}

#[test]
fn run_returns_crashed_for_a_compositor_that_died_after_init() {
    let fake = Fake::new("in", &["init signal=9"]);
    let mut instance = CompositorInstance::new();
    let outcome = instance.run(&state(&fake), &StartLogger::new(), false, false, None);
    assert_eq!(outcome, Outcome::Crashed);
}

#[test]
fn run_returns_clean_after_end_even_with_a_failing_exit() {
    let fake = Fake::new("in", &["init end signal=9"]);
    let mut instance = CompositorInstance::new();
    let outcome = instance.run(&state(&fake), &StartLogger::new(), false, false, None);
    assert_eq!(outcome, Outcome::Clean);
}

#[test]
fn the_lock_state_is_kept_for_the_next_run() {
    let fake = Fake::new("in", &["init lock signal=9"]);
    let mut instance = CompositorInstance::new();
    let outcome = instance.run(&state(&fake), &StartLogger::new(), false, false, None);
    assert_eq!(outcome, Outcome::Crashed);
    assert!(instance.compositor_locked);
}

#[test]
fn a_locked_crash_starts_with_the_locked_state() {
    // The state is that of the previous
    // run until the compositor says otherwise, here until it ends.
    let fake = Fake::new("in", &["init signal=9"]);
    let mut instance = CompositorInstance::new();
    let outcome = instance.run(&state(&fake), &StartLogger::new(), true, true, None);
    assert_eq!(outcome, Outcome::Crashed);
    assert!(instance.compositor_locked);
    let run = &fake.runs()[0];
    assert_eq!(run[2..4], ["--safe-mode", "--locked"]);
}

#[test]
fn a_byte_on_the_signal_pipe_makes_the_compositor_quit_and_ends_the_run() {
    let fake = Fake::new("in", &["init wait-term"]);
    let (read, write) = rustix::pipe::pipe().unwrap();

    let fake_for_thread = fake.log.clone();
    let writer = std::thread::spawn(move || {
        wait_until("the compositor", || {
            std::fs::read_to_string(&fake_for_thread)
                .unwrap_or_default()
                .lines()
                .any(|l| l == "waiting")
        });
        rustix::io::write(&write, &[15]).unwrap();
    });

    let mut instance = CompositorInstance::new();
    let outcome = instance.run(
        &state(&fake),
        &StartLogger::new(),
        false,
        false,
        Some(read.as_fd()),
    );
    writer.join().unwrap();
    assert_eq!(outcome, Outcome::Terminated);
    assert!(fake.records().iter().any(|l| l == "term"));
}

#[test]
fn force_quit_without_a_run_does_nothing() {
    // No thread to join and no pid to signal (a SIGTERM to pid -1 would reach
    // every process).
    let mut instance = CompositorInstance::new();
    instance.force_quit();
    let fake = Fake::new("in", &["exit=0"]);
    assert_eq!(
        instance.run(&state(&fake), &StartLogger::new(), false, false, None),
        Outcome::Clean
    );
}

#[test]
fn an_instance_can_run_again_after_it_ended() {
    // `main` makes a new instance per run, but the pipes and the thread of one are reusable.
    let fake = Fake::new("in", &["exit=0", "exit=0"]);
    let mut instance = CompositorInstance::new();
    let log = StartLogger::new();
    assert_eq!(
        instance.run(&state(&fake), &log, false, false, None),
        Outcome::Clean
    );
    assert_eq!(
        instance.run(&state(&fake), &log, false, false, None),
        Outcome::Clean
    );
    assert_eq!(fake.runs().len(), 2);
}
