// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `exec` suite: processes the compositor starts are its children and
//! are reaped when they end.

use std::time::Duration;

use hyperwm_acceptance::{
    InstanceOptions, Suite, Test, TestCase, TestResult, check, check_eq, check_ok, require,
};

use crate::support::{descends_from, process_parent, process_state};

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "exec",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("process_spawning", process_spawning)],
    }
}

/// Starts a shell through the `exec` dispatcher that writes its own and its
/// parent's id into a file of the instance's scratch directory and then
/// sleeps for a second. The process must descend from the compositor while
/// it runs, and must be gone, not a zombie, after it ends.
fn process_spawning(t: &mut Test) -> TestResult {
    let file = t.scratch_dir().join("exec-pids");
    let command = format!(
        "exec /bin/sh -c 'echo \"$$ $PPID\" > {} && sleep 1'",
        file.display()
    );
    let reply = t.dispatch(&command);
    check_ok!(t, reply);

    // wait for the process to write its ids
    let mut ids = String::new();
    let written = t.wait_for(Duration::from_secs(5), || {
        ids = std::fs::read_to_string(&file).unwrap_or_default();
        ids.ends_with('\n')
    });
    require!(
        t,
        written,
        "the spawned shell did not write {}",
        file.display()
    );

    let numbers: Vec<i64> = ids
        .split_whitespace()
        .filter_map(|word| word.parse().ok())
        .collect();
    require!(t, numbers.len() == 2, "unexpected ids written: {ids:?}");
    let (pid, reported_parent) = (numbers[0], numbers[1]);

    // while it runs, the process descends from the compositor
    let compositor = t.pid() as i64;
    let parent = process_parent(pid);
    check_eq!(t, parent, Some(reported_parent));
    check!(
        t,
        descends_from(pid, compositor, 8),
        "process {pid} does not descend from the compositor {compositor}"
    );

    // after it ends, it is gone: a zombie would still have a state
    let gone = t.wait_for(Duration::from_secs(6), || process_state(pid).is_none());
    check!(
        t,
        gone,
        "process {pid} is still there after it ended (state {:?})",
        process_state(pid)
    );
    Ok(())
}
