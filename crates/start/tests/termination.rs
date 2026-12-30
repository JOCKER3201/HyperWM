// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the termination of the watchdog: the compositor exits with a code
// (0 and 23) or is ended by a signal (15 and 9).
//
// The compositor is the plan of tests/support/fake_compositor.rs, a compiled
// program; the watchdog runs in its own process group (`start_new_session`),
// which is killed when the test is done.

mod common;

use std::os::unix::process::ExitStatusExt;
use std::time::Duration;

use common::{Fake, Running, start_command};

/// One case: the plan the fake compositor follows and the line the watchdog logs.
fn case(plan: &str, expected: &str) {
    let fake = Fake::new("term", &[plan]);
    let (status, output) =
        Running::spawn(start_command(&fake.args())).finish(Duration::from_secs(10));

    assert_eq!(status.code(), Some(0), "{output}");
    assert_eq!(output.matches(expected).count(), 1, "{output}");
    assert!(!output.contains("Couldn't waitpid"), "{output}");
    assert!(!output.contains("ECHILD"), "{output}");
    assert!(output.contains("HyperWM exit cleanly."), "{output}");
    assert!(!output.contains("restarting"), "{output}");
    assert_eq!(status.signal(), None);
}

#[test]
fn exit_0() {
    case("exit=0", "HyperWM exited with code 0");
}

#[test]
fn exit_23() {
    case("exit=23", "HyperWM exited with code 23");
}

#[test]
fn sigterm() {
    case("signal=15", "HyperWM terminated by signal 15");
}

#[test]
fn sigkill() {
    case("signal=9", "HyperWM terminated by signal 9");
}
