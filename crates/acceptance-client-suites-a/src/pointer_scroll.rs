// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Axis events: the scroll delta a client sees follows the global scroll
//! factor, the per-device factor and the per-window `scroll_mouse` property.

use std::time::Duration;

use hyperwm_acceptance::{
    Client, InstanceOptions, Need, Suite, Test, TestCase, TestResult, check_eq, require_ok,
};

use crate::support::{STEP, apply, dispatch_ok, set_options, start_client};

const CLIENT: &str = "hyperwm-test-pointer-scroll";

pub fn suite() -> Suite {
    Suite {
        name: "pointer_scroll",
        options: InstanceOptions::default,
        tests: vec![TestCase::new("pointer_scroll", pointer_scroll).needs(Need::Probe)],
    }
}

/// Polls the client until its last axis delta equals `wanted` and returns the
/// last delta it returned (`get` prints `delta=<value>`, or `delta=none`).
fn last_delta(t: &mut Test, client: &mut Client, wanted: f64) -> Option<f64> {
    let mut last = None;
    t.wait_for(STEP, || {
        last = if client.send("get") {
            client
                .next_line(Duration::from_millis(1500))
                .and_then(|line| line.trim().strip_prefix("delta=")?.parse::<f64>().ok())
        } else {
            None
        };
        last.is_some_and(|delta| (delta - wanted).abs() < 0.005)
    });
    last
}

fn scroll(t: &mut Test, delta: i32) -> TestResult {
    let reply = t.probe(&format!("scroll {delta}"));
    require_ok!(t, reply);
    Ok(())
}

fn expect_scroll(t: &mut Test, client: &mut Client, sent: i32, expected: f64) -> TestResult {
    scroll(t, sent)?;
    let seen = last_delta(t, client, expected);
    check_eq!(t, seen, Some(expected));
    Ok(())
}

fn pointer_scroll(t: &mut Test) -> TestResult {
    let mut client = start_client(t, CLIENT, true)?;
    let pid = client.pid();
    dispatch_ok(t, &format!("setprop pid:{pid} no_anim 1"))?;
    dispatch_ok(t, &format!("focuswindow pid:{pid}"))?;

    set_options(t, &[("input:emulate_discrete_scroll", "0")])?;
    apply(t)?;
    expect_scroll(t, &mut client, 10, 10.0)?;

    set_options(t, &[("input:scroll_factor", "2")])?;
    apply(t)?;
    expect_scroll(t, &mut client, 10, 20.0)?;

    if let Err(error) = t.config().push_list(
        "devices",
        &[("name", "test-mouse-1"), ("scroll_factor", "3")],
    ) {
        return Err(t.fail(format!("cannot add the device entry: {error}")));
    }
    apply(t)?;
    expect_scroll(t, &mut client, 10, 30.0)?;

    dispatch_ok(t, "setprop active scroll_mouse 4")?;
    expect_scroll(t, &mut client, 10, 40.0)
}
