// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `misc` suite: special workspaces that close when they empty, and
//! processes that end at once being reaped.

use std::time::Duration;

use hyperwm_acceptance::{
    InstanceOptions, Suite, Test, TestCase, TestResult, check, check_not_contains, check_ok,
    require, require_contains,
};

use crate::support::{apply, process_state, set_option, spawn_window};

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "misc",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("misc", misc),
            TestCase::new(
                "processes_that_die_early_are_reaped",
                early_deaths_are_reaped,
            ),
        ],
    }
}

/// How the `monitors` reply names the open special workspace of the test.
const SPECIAL_LINE: &str = "special workspace: special:test (special:test)";

/// `misc:close_special_on_empty`: a special workspace stays open after its
/// last window closed while the option is off, and closes when it is on.
fn misc(t: &mut Test) -> TestResult {
    set_option(t, "misc:close_special_on_empty", "false")?;
    apply(t)?;
    let reply = t.dispatch("workspace special:test");
    check_ok!(t, reply);

    let first = spawn_window(t, "a")?;
    let monitors = t.request("monitors");
    require_contains!(t, monitors, SPECIAL_LINE);

    check!(t, t.kill_all_windows(), "the window did not close");
    drop(first);
    let monitors = t.request("monitors");
    require_contains!(t, monitors, SPECIAL_LINE);

    let second = spawn_window(t, "a")?;
    set_option(t, "misc:close_special_on_empty", "true")?;
    apply(t)?;

    check!(t, t.kill_all_windows(), "the window did not close");
    drop(second);
    let monitors = t.request("monitors");
    check_not_contains!(t, monitors, SPECIAL_LINE);
    Ok(())
}

/// A process the compositor starts that ends at once does not stay behind as
/// a zombie. The process records its id in the instance's scratch directory;
/// the system-wide process list is not searched.
fn early_deaths_are_reaped(t: &mut Test) -> TestResult {
    let file = t.scratch_dir().join("early-death-pid");
    let command = format!("exec /bin/sh -c 'echo $$ > {}'", file.display());
    let reply = t.dispatch(&command);
    check_ok!(t, reply);

    let mut text = String::new();
    let written = t.wait_for(Duration::from_secs(5), || {
        text = std::fs::read_to_string(&file).unwrap_or_default();
        text.ends_with('\n')
    });
    require!(
        t,
        written,
        "the spawned shell did not write {}",
        file.display()
    );
    let Ok(pid) = text.trim().parse::<i64>() else {
        return Err(t.fail(format!("not a process id: {text:?}")));
    };

    let gone = t.wait_for(Duration::from_secs(5), || process_state(pid).is_none());
    check!(
        t,
        gone,
        "process {pid} was not reaped (state {:?})",
        process_state(pid)
    );
    Ok(())
}
