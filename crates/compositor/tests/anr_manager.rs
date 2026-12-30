// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's tests of the application-not-responding manager. Expected values
// are the English texts of the i18n engine (`general:locale` is set to en_US)
// and the call of `hyperwm-dialog` by the async dialog box, played by the
// hyperwm-test-dialog helper in a private PATH (tests/session_dialog_support).
// The manager's timer is fired by hand (its callback) rather than waited for;
// windows are mapped on a recording backend whose pings and pongs the tests
// see and send.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

mod session_dialog_support;
mod window_support;

use std::os::unix::process::ExitStatusExt;
use std::time::{Duration, Instant};

use hyperwm_compositor::config::config_value::{ConfigData, flush_caches, set_populate_hook};
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::managers::anr_manager::{AnrData, AnrManager, G_ANR_MANAGER};
use hyperwm_utils::memory::{Pinned, Sp};
use session_dialog_support::{DialogBehaviour, HANG_ENV, child_runs, recorded_prompts, run_child};
use window_support::{Desktop, backend_of, map, unmap};

const SUITE: &str = "anr";

/// The desktop of a test with the ANR manager made as at startup and
/// `misc:anr_missed_pings` 1 (its minimum), so the dialog comes on the
/// second tick.
struct AnrTest {
    d: Option<Desktop>,
    windows: std::cell::RefCell<Vec<WindowSp>>,
}

impl AnrTest {
    fn new(overrides: &[(&'static str, ConfigData)]) -> AnrTest {
        let mut all = vec![
            ("misc:anr_missed_pings", ConfigData::Int(1)),
            ("general:locale", ConfigData::String("en_US".to_string())),
        ];
        all.extend_from_slice(overrides);
        let d = Desktop::new(&all);
        G_ANR_MANAGER.set(AnrManager::create());
        AnrTest {
            d: Some(d),
            windows: std::cell::RefCell::new(Vec::new()),
        }
    }

    fn d(&self) -> &Desktop {
        self.d.as_ref().expect("the desktop")
    }

    fn mgr(&self) -> Pinned<AnrManager> {
        G_ANR_MANAGER.pin()
    }

    /// A mapped window of `app_id` with `title` whose client's pid is `pid`.
    fn open(&self, app_id: &str, title: &str, pid: i32) -> WindowSp {
        let w = self.d().window_with(|b| {
            let mut m = b.metadata.borrow_mut();
            m.app_id = app_id.to_string();
            m.title = title.to_string();
            drop(m);
            b.pid.set(pid);
        });
        // the client's title and app id, as a toplevel sends them before it maps
        let metadata = backend_of(&w).metadata.borrow().clone();
        backend_of(&w).base.events.metadata_changed.emit(metadata);
        map(&w);
        self.windows.borrow_mut().push(w.clone());
        w
    }

    /// on_tick, as the timer calls it.
    fn tick(&self) {
        let timer = self.mgr().timer();
        timer.call(timer.clone());
    }

    /// The only client's data.
    fn data(&self) -> Sp<AnrData> {
        let data = self.mgr().data();
        assert_eq!(data.len(), 1, "one client");
        data[0].clone()
    }

    /// Runs the event loop until `done` holds (ten seconds at most).
    fn run_until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.d()
                .event_loop
                .event_loop
                .dispatch(50)
                .expect("dispatch");
        }
    }
}

impl Drop for AnrTest {
    fn drop(&mut self) {
        G_ANR_MANAGER.reset();
        self.windows.borrow_mut().clear();
        hyperwm_compositor::desktop::state::window_state::window_state().clear();
        let d = self.d.take();
        drop(d);
        set_populate_hook(None);
        flush_caches();
    }
}

#[test]
fn without_a_dialog_the_manager_does_not_start() {
    run_child(
        SUITE,
        "without_a_dialog_child",
        "absent",
        DialogBehaviour::default(),
    );
}

#[test]
fn without_a_dialog_child() {
    if !child_runs(SUITE, "absent") {
        return;
    }
    let t = AnrTest::new(&[]);
    // "hyperwm-dialog missing from PATH, cannot start ANRManager"
    assert!(!t.mgr().active());
    assert!(t.mgr().timer().is_null());
    let w = t.open("org.example.App", "App", 0);
    assert!(t.mgr().data().is_empty());
    assert!(!t.mgr().is_not_responding(&w));
    assert!(!w.is_not_responding());
}

#[test]
fn a_hung_client_gets_the_dialog_and_wait_holds_it_back() {
    run_child(
        SUITE,
        "wait_child",
        "wait",
        DialogBehaviour {
            present: true,
            button: Some(1),
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn wait_child() {
    if !child_runs(SUITE, "wait") {
        return;
    }
    let t = AnrTest::new(&[]);
    assert!(t.mgr().active());
    assert!(t.mgr().timer().valid());

    let a = t.open("org.example.Hang", "Hung", 0);
    // window.open: the client is followed
    let data = t.data();
    assert_eq!(data.windows.len(), 1);
    assert_eq!(data.missed_responses.get(), 0);
    assert!(!t.mgr().is_not_responding(&a));

    // first tick: below the threshold, one missed response counted, one ping
    t.tick();
    assert_eq!(data.missed_responses.get(), 1);
    assert_eq!(backend_of(&a).pings.get(), 1);
    assert!(!data.is_running());
    // is_not_responding needs more than anr_missed_pings
    assert!(!t.mgr().is_not_responding(&a));

    // second tick: the threshold is reached, the dialog runs
    t.tick();
    assert!(data.dialog_box.get().valid());
    assert_eq!(data.missed_responses.get(), 2);
    assert_eq!(backend_of(&a).pings.get(), 2);
    assert!(t.mgr().is_not_responding(&a));
    assert!(a.is_not_responding());

    // the user says "Wait"
    t.run_until("the answer", || data.dialog_said_wait.get());
    t.run_until("the dialog to end", || !data.is_running());

    // still missing pongs, but no new dialog after "Wait"
    t.tick();
    assert_eq!(data.missed_responses.get(), 3);
    assert_eq!(recorded_prompts(SUITE, "wait").len(), 1);

    // a pong: responding again
    backend_of(&a).base.events.pong.emit(());
    assert_eq!(data.missed_responses.get(), 0);
    assert!(!t.mgr().is_not_responding(&a));
    // the next tick forgets the "Wait"
    t.tick();
    assert!(!data.dialog_said_wait.get());
    assert_eq!(data.missed_responses.get(), 1);

    // the prompt
    let prompts = recorded_prompts(SUITE, "wait");
    assert_eq!(prompts[0].title, "Application Not Responding");
    assert_eq!(
        prompts[0].text,
        "An application Hung - org.example.Hang is not responding.\nWhat do you want to do with it?"
    );
    assert_eq!(prompts[0].buttons, "Terminate;Wait");
    // the window is on a workspace, so run_dialog sets the exec rule
    // "workspace 1 silent"; the window rule built from the exec string never marks its
    // rule as an exec rule, so its exec_token() is empty and AsyncDialogBox
    // passes no token to the dialog
    assert_eq!(prompts[0].exec_rule, "unset");

    // window.close: the client's last window goes, so does its data
    unmap(&a);
    assert!(t.mgr().data().is_empty());
    assert!(!t.mgr().is_not_responding(&a));
}

#[test]
fn unknown_title_and_class_are_named_unknown() {
    run_child(
        SUITE,
        "unknown_child",
        "unknown",
        DialogBehaviour {
            present: true,
            button: Some(1),
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn unknown_child() {
    if !child_runs(SUITE, "unknown") {
        return;
    }
    let t = AnrTest::new(&[]);
    let _a = t.open("", "", 0);
    let data = t.data();
    t.tick();
    t.tick();
    t.run_until("the answer", || data.dialog_said_wait.get());
    let prompts = recorded_prompts(SUITE, "unknown");
    assert_eq!(
        prompts[0].text,
        "An application (unknown) - (unknown) is not responding.\nWhat do you want to do with it?"
    );
}

#[test]
fn terminate_kills_the_client() {
    run_child(
        SUITE,
        "terminate_child",
        "terminate",
        DialogBehaviour {
            present: true,
            button: Some(0),
            ..DialogBehaviour::default()
        },
    );
}

/// A process this test starts and owns (the test dialog hanging), killed by
/// its pid if the test fails.
struct OwnChild(std::process::Child);

impl Drop for OwnChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn terminate_child() {
    if !child_runs(SUITE, "terminate") {
        return;
    }
    // the hung client: a process of this test's own (the test dialog, hanging)
    let mut client = OwnChild(
        std::process::Command::new(env!("CARGO_BIN_EXE_hyperwm-test-dialog"))
            .env(HANG_ENV, "1")
            .env_remove(session_dialog_support::BUTTON_ENV)
            .env_remove(session_dialog_support::RECORD_ENV)
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("start the hung client"),
    );
    let pid = client.0.id() as i32;

    let t = AnrTest::new(&[]);
    let _a = t.open("org.example.Hang", "Hung", pid);
    let data = t.data();
    assert_eq!(data.pid, pid);
    t.tick();
    t.tick();
    // "Terminate": ::kill(pid, SIGKILL)
    t.run_until("the dialog to end", || !data.is_running());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = client.0.try_wait().expect("wait for the client") {
            break status;
        }
        assert!(Instant::now() < deadline, "the client was not killed");
        t.d().event_loop.event_loop.dispatch(50).expect("dispatch");
    };
    assert_eq!(status.signal(), Some(9));
    // "Terminate" is not "Wait"
    assert!(!data.dialog_said_wait.get());
}

#[test]
fn the_dialogs_own_window_and_closing_windows() {
    run_child(
        SUITE,
        "dialog_window_child",
        "hang",
        DialogBehaviour {
            present: true,
            hang: true,
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn dialog_window_child() {
    if !child_runs(SUITE, "hang") {
        return;
    }
    let t = AnrTest::new(&[]);
    let a = t.open("org.example.Hang", "Hung", 0);
    let data = t.data();
    t.tick();
    t.tick();
    let dialog = data.dialog_box.get();
    t.run_until("the dialog to start", || dialog.get_pid() > 0);
    assert!(data.is_running());

    // the dialog's own window (its client's pid is the dialog's): not followed
    let _dialog_window = t.open(
        "hyperwm-dialog",
        "Application Not Responding",
        dialog.get_pid(),
    );
    assert_eq!(data.windows.len(), 1);

    // a pong kills the dialog (on_response)
    backend_of(&a).base.events.pong.emit(());
    assert!(!data.is_running());
    assert!(data.dialog_box.get().is_null());
    t.run_until("the killed dialog to end", || !dialog.is_running());

    // hung again: a new dialog; then the window closes: the dialog goes,
    // the counters start over, and with its last window the client's data
    t.tick();
    t.tick();
    let second = data.dialog_box.get();
    assert!(second.valid());
    t.run_until("the second dialog to start", || second.get_pid() > 0);
    unmap(&a);
    assert!(data.dialog_box.get().is_null());
    assert_eq!(data.missed_responses.get(), 0);
    assert!(!data.dialog_said_wait.get());
    assert!(t.mgr().data().is_empty());
    t.run_until("the second dialog to end", || !second.is_running());
}

#[test]
fn a_disabled_dialog_only_waits_longer() {
    run_child(
        SUITE,
        "disabled_child",
        "disabled",
        DialogBehaviour {
            present: true,
            button: Some(1),
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn disabled_child() {
    if !child_runs(SUITE, "disabled") {
        return;
    }
    let t = AnrTest::new(&[("misc:enable_anr_dialog", ConfigData::Bool(false))]);
    let a = t.open("org.example.Hang", "Hung", 0);
    let data = t.data();
    for _ in 0..3 {
        t.tick();
    }
    // misc:enable_anr_dialog off: nothing counted, no ping, no dialog; the
    // timer waits ten times as long (15 s)
    assert_eq!(data.missed_responses.get(), 0);
    assert_eq!(backend_of(&a).pings.get(), 0);
    assert!(data.dialog_box.get().is_null());
    let left = t.mgr().timer().left_us();
    assert!(left > 14_000_000.0 && left <= 15_000_000.0, "{left}");
}
