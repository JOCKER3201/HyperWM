// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! `zwlr_foreign_toplevel_manager_v1`: a task bar's minimize and restore
//! requests reach the compositor, which announces each one on the event
//! socket as `minimized>>[address],[1|0]`.

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use hyperwm_acceptance::{
    Client, InstanceOptions, Suite, Test, TestCase, TestResult, check_eq, require, require_eq,
};
use hyperwm_ctl::events::EventStream;

use crate::support::{STEP, window_address};

const HELPER: &str = "hyperwm-test-foreign-toplevel";
const APP_ID: &str = "hyperwm-test-minimize";

pub fn suite() -> Suite {
    Suite {
        name: "foreign_toplevel",
        options: InstanceOptions::default,
        tests: vec![TestCase::new(
            "wlr_foreign_toplevel_minimize_events",
            wlr_foreign_toplevel_minimize_events,
        )],
    }
}

/// Runs the helper once (`minimize` or `restore` for `APP_ID`) and returns its
/// exit code.
fn send_request(t: &mut Test, action: &str) -> Option<i32> {
    let mut helper: Client = match t.spawn_client(HELPER, &[APP_ID, action]) {
        Ok(helper) => helper,
        Err(error) => {
            t.mark_failed(format!("cannot start {HELPER}: {error}"));
            return None;
        }
    };
    helper.wait_exit(STEP)
}

/// Every `minimized` event that arrives until the stream stays quiet for
/// `quiet`, as the `data` text of each.
fn minimized_events(events: &mut EventStream, quiet: Duration) -> Vec<String> {
    let mut found = Vec::new();
    let _ = events.set_read_timeout(Some(quiet));
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match events.read_event() {
            Ok(Some(event)) => {
                if event.name == "minimized" {
                    found.push(event.data);
                }
            }
            Ok(None) => break,
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                break;
            }
            Err(_) => break,
        }
    }
    found
}

fn wlr_foreign_toplevel_minimize_events(t: &mut Test) -> TestResult {
    let mut events = match t.events() {
        Ok(stream) => stream,
        Err(error) => return Err(t.fail(format!("cannot open the event socket: {error}"))),
    };

    let Some(window) = t.spawn_window(APP_ID, &[]) else {
        return Err(t.fail(format!("cannot open a window with class {APP_ID}")));
    };
    let address = window_address(t, window.pid());
    require!(
        t,
        address.is_some(),
        "the window with class {APP_ID} is listed in clients"
    );
    // The event names the window by its address without the 0x prefix.
    let address = address.unwrap_or_default();
    let address = address.trim_start_matches("0x").to_owned();

    // Nothing was minimized so far.
    let before = minimized_events(&mut events, Duration::from_millis(300));
    require_eq!(t, before, Vec::<String>::new());

    let code = send_request(t, "minimize");
    require_eq!(t, code, Some(0));
    let after_minimize = minimized_events(&mut events, Duration::from_millis(500));
    require_eq!(t, after_minimize, vec![format!("{address},1")]);

    let code = send_request(t, "restore");
    require_eq!(t, code, Some(0));
    let after_restore = minimized_events(&mut events, Duration::from_millis(500));
    check_eq!(t, after_restore, vec![format!("{address},0")]);
    Ok(())
}
