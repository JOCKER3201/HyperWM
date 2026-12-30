// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The `home` suite: the `home` dispatcher through `hyperctl dispatch`, the
//! `home>>MONITOR,STATE` event on the event socket and the `home` field of
//! the `monitors` reply.

use std::time::{Duration, Instant};

use hyperwm_acceptance::{
    InstanceOptions, Suite, Test, TestCase, TestResult, check, check_contains, check_eq, check_ok,
    require, require_eq,
};

use crate::support::{ctl, spawn_window};

/// How long the test waits for the events of one transition (the windows go
/// under and come back with animations, which take a moment).
const TRANSITION_TIMEOUT: Duration = Duration::from_secs(10);

/// The suite's tests.
pub fn suite() -> Suite {
    Suite {
        name: "home",
        options: InstanceOptions::default,
        tests: vec![
            TestCase::new("home_toggle_events_and_monitors_field", toggle),
            TestCase::new("home_show_hide_and_empty_workspace", show_and_hide),
        ],
    }
}

/// The name of the first monitor.
fn monitor_name(t: &Test) -> String {
    let monitors = t.request_json("monitors");
    monitors[0]["name"].as_str().unwrap_or_default().to_string()
}

/// The `home` field of the first monitor in the JSON reply, `None` when the
/// field is missing or not a boolean.
fn json_home(t: &Test) -> Option<bool> {
    t.request_json("monitors")[0]["home"].as_bool()
}

/// The `home:` line of the first monitor in the plain-text reply.
fn text_home(t: &Test) -> String {
    let monitors = t.request("monitors");
    monitors
        .lines()
        .find_map(|line| line.trim().strip_prefix("home: "))
        .unwrap_or_default()
        .to_string()
}

/// What one read of the event socket gave.
enum Poll {
    /// An event: its name and data.
    Event(String, String),
    /// Nothing arrived within the read timeout.
    Idle,
    /// The socket closed or failed.
    Closed,
}

/// Reads the event socket for the test (`Duration`: the longest one read waits). The suite names
/// no type of the control library: this closure is the only place that touches the stream.
fn reader(t: &Test) -> Result<impl FnMut(Duration) -> Poll + use<>, String> {
    let mut events = t.events().map_err(|e| format!("events: {e}"))?;
    Ok(move |timeout: Duration| {
        let _ = events.set_read_timeout(Some(timeout));
        match events.read_event() {
            Ok(Some(event)) => Poll::Event(event.name, event.data),
            Ok(None) => Poll::Closed,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Poll::Idle
            }
            Err(_) => Poll::Closed,
        }
    })
}

/// Reads the event socket until the `home` event with the state `last`
/// arrives (or the timeout passes) and returns every `home` event read, as
/// `MONITOR,STATE`.
fn home_events_until(next: &mut dyn FnMut(Duration) -> Poll, last: &str) -> Vec<String> {
    let deadline = Instant::now() + TRANSITION_TIMEOUT;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        match next(Duration::from_millis(500)) {
            Poll::Event(name, data) if name == "home" => {
                let done = data.ends_with(&format!(",{last}"));
                seen.push(data);
                if done {
                    break;
                }
            }
            Poll::Event(..) | Poll::Idle => {}
            Poll::Closed => break,
        }
    }
    seen
}

/// The `home` events that arrive within `wait`, as `MONITOR,STATE`: used to
/// see that a request that changes nothing posts nothing.
fn home_events_for(next: &mut dyn FnMut(Duration) -> Poll, wait: Duration) -> Vec<String> {
    let deadline = Instant::now() + wait;
    let mut seen = Vec::new();
    while Instant::now() < deadline {
        match next(Duration::from_millis(100)) {
            Poll::Event(name, data) if name == "home" => seen.push(data),
            Poll::Event(..) | Poll::Idle => {}
            Poll::Closed => break,
        }
    }
    seen
}

/// `hyperctl dispatch home ARGUMENT` answers `ok`.
fn home_dispatch(t: &mut Test, argument: &str) -> TestResult {
    let output = t.hyperctl(&["dispatch", "home", argument]);
    check_eq!(t, output.status, 0);
    check_eq!(t, output.stdout.trim_end(), "ok");
    Ok(())
}

/// Toggling home through `hyperctl dispatch` posts `entering`, `entered`,
/// `leaving` and `left` on the event socket, in that order and with the
/// monitor's name, and `monitors` says whether the output is home.
fn toggle(t: &mut Test) -> TestResult {
    let _window = spawn_window(t, "a")?;
    let name = monitor_name(t);
    require!(t, !name.is_empty(), "the first monitor has a name");
    let mut events = match reader(t) {
        Ok(events) => events,
        Err(e) => return Err(t.fail(e)),
    };

    // not home: false in both forms of the reply
    check_eq!(t, json_home(t), Some(false));
    check_eq!(t, text_home(t), "no");

    home_dispatch(t, "toggle")?;
    let seen = home_events_until(&mut events, "entered");
    check_eq!(
        t,
        seen,
        vec![format!("{name},entering"), format!("{name},entered")]
    );
    check_eq!(t, json_home(t), Some(true));
    check_eq!(t, text_home(t), "yes");

    home_dispatch(t, "toggle")?;
    let seen = home_events_until(&mut events, "left");
    check_eq!(
        t,
        seen,
        vec![format!("{name},leaving"), format!("{name},left")]
    );
    check_eq!(t, json_home(t), Some(false));
    check_eq!(t, text_home(t), "no");
    Ok(())
}

/// `show` and `hide` post the same events, a request that changes nothing
/// posts none, and an output without windows changes state and posts the
/// events all the same.
fn show_and_hide(t: &mut Test) -> TestResult {
    let name = monitor_name(t);
    require!(t, !name.is_empty(), "the first monitor has a name");
    let mut events = match reader(t) {
        Ok(events) => events,
        Err(e) => return Err(t.fail(e)),
    };

    // hiding what is not home changes nothing
    home_dispatch(t, "hide")?;
    check_eq!(
        t,
        home_events_for(&mut events, Duration::from_secs(1)),
        Vec::<String>::new()
    );
    check_eq!(t, json_home(t), Some(false));

    home_dispatch(t, "show")?;
    let seen = home_events_until(&mut events, "entered");
    check_eq!(
        t,
        seen,
        vec![format!("{name},entering"), format!("{name},entered")]
    );
    check_eq!(t, json_home(t), Some(true));

    // showing again changes nothing
    home_dispatch(t, "show")?;
    check_eq!(
        t,
        home_events_for(&mut events, Duration::from_secs(1)),
        Vec::<String>::new()
    );
    check_eq!(t, json_home(t), Some(true));

    // the plain-text reply and the controller's own output agree
    let text = ctl(t, &["monitors"]);
    check_contains!(t, text, "\thome: yes\n");

    home_dispatch(t, "hide")?;
    let seen = home_events_until(&mut events, "left");
    require_eq!(
        t,
        seen,
        vec![format!("{name},leaving"), format!("{name},left")]
    );
    check_eq!(t, json_home(t), Some(false));

    // an unknown output is an error and posts nothing
    let reply = t.dispatch("home show NO-SUCH-OUTPUT");
    check!(
        t,
        reply != "ok",
        "home show on an unknown output: {reply:?}"
    );
    check_eq!(
        t,
        home_events_for(&mut events, Duration::from_secs(1)),
        Vec::<String>::new()
    );
    check_ok!(t, t.dispatch("home toggle"));
    let _ = home_events_until(&mut events, "entered");
    check_ok!(t, t.dispatch("home hide"));
    let _ = home_events_until(&mut events, "left");
    Ok(())
}
