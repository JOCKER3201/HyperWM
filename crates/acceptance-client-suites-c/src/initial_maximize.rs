// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! A toplevel that asks to be maximized before it is mapped is not
//! maximized: the request is ignored, in both timings (before the initial
//! commit and while answering the first configure).

use hyperwm_acceptance::{
    InstanceOptions, Suite, Test, TestCase, TestResult, check_contains, require,
};

use crate::support::{STEP, start_client};

const CLIENT: &str = "hyperwm-test-initial-maximize";

pub fn suite() -> Suite {
    Suite {
        name: "initial_maximize",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new(
                "xdg_maximize_before_initial_commit_is_ignored",
                xdg_maximize_before_initial_commit_is_ignored,
            ),
            TestCase::new(
                "xdg_maximize_before_map_is_ignored",
                xdg_maximize_before_map_is_ignored,
            ),
        ],
    }
}

/// Starts the client in `timing` mode, waits until its window is mapped and
/// checks that it is neither maximized nor fullscreen.
fn initial_maximize_is_ignored(t: &mut Test, timing: &str) -> TestResult {
    let mut client = start_client(t, CLIENT, &[timing])?;
    let mapped = t.wait_for(STEP, || {
        t.window_count() == 1 && {
            let clients = t.request("clients");
            clients.contains("class: xdg-initial-maximize") && clients.contains("mapped: 1")
        }
    });
    require!(t, mapped, "the window of mode {timing} is mapped");
    require!(t, client.alive(), "the client {timing} is still running");

    let clients = t.request("clients");
    check_contains!(t, clients, "class: xdg-initial-maximize");
    check_contains!(t, clients, "mapped: 1");
    check_contains!(t, clients, "xwayland: 0");
    check_contains!(t, clients, "fullscreen: 0");
    check_contains!(t, clients, "fullscreenClient: 0");
    Ok(())
}

fn xdg_maximize_before_initial_commit_is_ignored(t: &mut Test) -> TestResult {
    initial_maximize_is_ignored(t, "before-initial-commit")
}

fn xdg_maximize_before_map_is_ignored(t: &mut Test) -> TestResult {
    initial_maximize_is_ignored(t, "before-map")
}
