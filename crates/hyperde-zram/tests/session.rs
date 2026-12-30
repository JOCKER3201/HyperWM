// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The session's side of zram (hyperde_zram::session): HyperWM's background
// state follows zram, and a notification shows while zram is missing
// (docs/BACKGROUND.md sections 3.9 and 4: the switch is set at session start
// and whenever zram goes up or down, through the socket1 request `background
// on|off`; without zram there is no background state and a notification says
// why). The request socket is a unix socket of a fake HyperWM under the target
// directory; the buses are private dbus-daemons; the user's session is never
// contacted.

mod zram_support;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyperde_dbus::memory::{MemoryHandler, MemoryServer, emit_active_changed};
use hyperde_dbus::{MEMORY_BUS_NAME, MEMORY_PATH};
use hyperde_zram::session::{
    BackgroundSwitch, DbusNotifier, NOTICE_BODY, NOTICE_SUMMARY, Notifier, SocketSwitch,
    ZramSession, read_active, watch,
};
use zbus::fdo;
use zbus::zvariant::OwnedValue;
use zram_support::{Bus, wait_for};

#[derive(Default)]
struct FakeSwitch {
    calls: Mutex<Vec<bool>>,
    failing: AtomicBool,
}

impl BackgroundSwitch for FakeSwitch {
    fn set_background(&self, on: bool) -> io::Result<()> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(io::Error::other("HyperWM is not running"));
        }
        self.calls.lock().unwrap().push(on);
        Ok(())
    }
}

#[derive(Default)]
struct FakeNotifier {
    shown: Mutex<Vec<(String, String)>>,
    closed: Mutex<Vec<u32>>,
    next: AtomicU32,
    failing: AtomicBool,
}

impl Notifier for FakeNotifier {
    fn show(&self, summary: &str, body: &str) -> io::Result<u32> {
        if self.failing.load(Ordering::SeqCst) {
            return Err(io::Error::other("no notification daemon"));
        }
        self.shown
            .lock()
            .unwrap()
            .push((summary.to_owned(), body.to_owned()));
        Ok(self.next.fetch_add(1, Ordering::SeqCst) + 10)
    }
    fn close(&self, id: u32) -> io::Result<()> {
        self.closed.lock().unwrap().push(id);
        Ok(())
    }
}

fn session() -> (Arc<FakeSwitch>, Arc<FakeNotifier>, ZramSession) {
    let switch = Arc::new(FakeSwitch::default());
    let notifier = Arc::new(FakeNotifier::default());
    let session = ZramSession::new(switch.clone(), notifier.clone());
    (switch, notifier, session)
}

#[test]
fn nothing_is_done_before_zram_is_known() {
    let (switch, notifier, session) = session();
    session.resync();
    session.retry();
    assert!(switch.calls.lock().unwrap().is_empty());
    assert!(notifier.shown.lock().unwrap().is_empty());
}

#[test]
fn zram_up_turns_the_background_state_on_and_shows_no_notification() {
    let (switch, notifier, session) = session();
    session.update(true);
    assert_eq!(*switch.calls.lock().unwrap(), [true]);
    assert!(notifier.shown.lock().unwrap().is_empty());
    let s = session.snapshot();
    assert_eq!(
        (s.wanted, s.applied, s.notice_shown),
        (Some(true), Some(true), false)
    );
}

#[test]
fn zram_missing_sets_the_state_off_and_shows_one_notification() {
    let (switch, notifier, session) = session();
    session.update(false);
    session.update(false);
    session.update(false);
    assert_eq!(*switch.calls.lock().unwrap(), [false]);
    assert_eq!(
        *notifier.shown.lock().unwrap(),
        [(NOTICE_SUMMARY.to_owned(), NOTICE_BODY.to_owned())]
    );
    assert!(session.snapshot().notice_shown);
}

#[test]
fn the_notification_says_why_and_where_to_look() {
    assert!(NOTICE_SUMMARY.contains("Background apps are off"));
    assert!(NOTICE_BODY.contains("zram is not available"));
    assert!(NOTICE_BODY.contains("closes it"));
    assert!(NOTICE_BODY.contains("hyperde-zram status"));
}

#[test]
fn zram_coming_up_closes_the_notification_and_turns_the_state_on() {
    let (switch, notifier, session) = session();
    session.update(false);
    session.update(true);
    assert_eq!(*switch.calls.lock().unwrap(), [false, true]);
    assert_eq!(*notifier.closed.lock().unwrap(), [10]);
    assert!(!session.snapshot().notice_shown);
    // And it goes away again: a new notification.
    session.update(false);
    assert_eq!(notifier.shown.lock().unwrap().len(), 2);
    assert_eq!(*switch.calls.lock().unwrap(), [false, true, false]);
}

#[test]
fn the_same_state_is_not_sent_twice() {
    let (switch, _notifier, session) = session();
    session.update(true);
    session.update(true);
    session.retry();
    assert_eq!(*switch.calls.lock().unwrap(), [true]);
}

#[test]
fn a_switch_that_fails_is_tried_again() {
    let (switch, _notifier, session) = session();
    switch.failing.store(true, Ordering::SeqCst);
    session.update(true);
    assert!(switch.calls.lock().unwrap().is_empty());
    assert_eq!(session.snapshot().applied, None);
    session.retry();
    assert!(switch.calls.lock().unwrap().is_empty());
    switch.failing.store(false, Ordering::SeqCst);
    session.retry();
    assert_eq!(*switch.calls.lock().unwrap(), [true]);
    assert_eq!(session.snapshot().applied, Some(true));
}

#[test]
fn a_notification_that_could_not_be_shown_is_tried_again() {
    let (_switch, notifier, session) = session();
    notifier.failing.store(true, Ordering::SeqCst);
    session.update(false);
    assert!(!session.snapshot().notice_shown);
    notifier.failing.store(false, Ordering::SeqCst);
    session.retry();
    assert!(session.snapshot().notice_shown);
    assert_eq!(notifier.shown.lock().unwrap().len(), 1);
}

#[test]
fn a_restarted_compositor_gets_the_state_again() {
    let (switch, _notifier, session) = session();
    session.update(true);
    session.resync();
    session.resync();
    assert_eq!(*switch.calls.lock().unwrap(), [true, true, true]);
    session.update(false);
    session.resync();
    assert_eq!(switch.calls.lock().unwrap().last(), Some(&false));
}

// --- HyperWM's request socket ---------------------------------------------------------

/// A fake HyperWM: answers requests on a unix socket as the request socket's
/// protocol does (one request per connection, the reply, then the peer closes).
struct FakeHyperWm {
    path: PathBuf,
    requests: Arc<Mutex<Vec<String>>>,
    state: Arc<Mutex<String>>,
}

fn fake_hyperwm(honours: bool) -> Option<FakeHyperWm> {
    // A unix socket's path is short (108 bytes): a short directory name.
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "zh{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("hyperwm/abc")).unwrap();
    let path = dir.join("hyperwm/abc/.socket.sock");
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("skipped: the socket path is too long for a unix socket ({e})");
            return None;
        }
    };
    let requests: Arc<Mutex<Vec<String>>> = Arc::default();
    let state = Arc::new(Mutex::new("off".to_owned()));
    let (r, s) = (requests.clone(), state.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buffer = [0u8; 256];
            let n = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
            r.lock().unwrap().push(request.clone());
            let reply = match request.as_str() {
                "background on" if honours => {
                    *s.lock().unwrap() = "on".into();
                    "ok".to_owned()
                }
                "background off" if honours => {
                    *s.lock().unwrap() = "off".into();
                    "ok".to_owned()
                }
                "background on" | "background off" => "ok".to_owned(),
                "background" => s.lock().unwrap().clone(),
                _ => "unknown request".to_owned(),
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    Some(FakeHyperWm {
        path,
        requests,
        state,
    })
}

#[test]
fn the_socket_switch_sends_the_request_and_reads_the_state_back() {
    let Some(wm) = fake_hyperwm(true) else {
        return;
    };
    let switch = SocketSwitch::new(&wm.path);
    switch.set_background(true).unwrap();
    assert_eq!(
        *wm.requests.lock().unwrap(),
        ["background on", "background"]
    );
    assert_eq!(*wm.state.lock().unwrap(), "on");
    switch.set_background(false).unwrap();
    assert_eq!(*wm.state.lock().unwrap(), "off");
    assert_eq!(wm.requests.lock().unwrap()[2], "background off");
}

#[test]
fn the_socket_of_an_instance_is_below_the_runtime_directory() {
    let Some(wm) = fake_hyperwm(true) else {
        return;
    };
    let runtime = wm
        .path
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let switch = SocketSwitch::for_instance(runtime, "abc");
    switch.set_background(true).unwrap();
    assert_eq!(*wm.state.lock().unwrap(), "on");
}

#[test]
fn a_compositor_that_does_not_take_the_state_is_an_error() {
    let Some(wm) = fake_hyperwm(false) else {
        return;
    };
    let error = SocketSwitch::new(&wm.path)
        .set_background(true)
        .unwrap_err();
    assert!(error.to_string().contains("answered `off`"), "{error}");
}

#[test]
fn a_missing_socket_is_an_error_the_session_retries() {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("zram-no-such-socket");
    let switch = SocketSwitch::new(path);
    assert!(switch.set_background(true).is_err());
    let session = ZramSession::new(Arc::new(switch), Arc::new(FakeNotifier::default()));
    session.update(true);
    assert_eq!(session.snapshot().applied, None);
}

#[test]
fn the_session_drives_a_real_socket() {
    let Some(wm) = fake_hyperwm(true) else {
        return;
    };
    let notifier = Arc::new(FakeNotifier::default());
    let session = ZramSession::new(Arc::new(SocketSwitch::new(&wm.path)), notifier.clone());
    session.update(true);
    assert_eq!(*wm.state.lock().unwrap(), "on");
    session.update(false);
    assert_eq!(*wm.state.lock().unwrap(), "off");
    assert_eq!(notifier.shown.lock().unwrap().len(), 1);
}

// --- notifications over a private session bus ---------------------------------------------

/// What `Notify` was called with.
struct Notified {
    app_name: String,
    replaces_id: u32,
    summary: String,
    body: String,
}

#[derive(Clone, Default)]
struct FakeNotifications {
    notified: Arc<Mutex<Vec<Notified>>>,
    closed: Arc<Mutex<Vec<u32>>>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl FakeNotifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        _actions: Vec<String>,
        _hints: HashMap<String, OwnedValue>,
        _expire_timeout: i32,
    ) -> u32 {
        self.notified.lock().unwrap().push(Notified {
            app_name,
            replaces_id,
            summary,
            body,
        });
        77
    }

    fn close_notification(&self, id: u32) {
        self.closed.lock().unwrap().push(id);
    }
}

#[test]
fn the_notification_goes_through_org_freedesktop_notifications() {
    let Some(bus) = Bus::open_session("zram-notify") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let fake = FakeNotifications::default();
    let _server = bus
        .builder()
        .name("org.freedesktop.Notifications")
        .unwrap()
        .serve_at("/org/freedesktop/Notifications", fake.clone())
        .unwrap()
        .build()
        .unwrap();
    let notifier = DbusNotifier::new(bus.connect());
    let id = notifier.show(NOTICE_SUMMARY, NOTICE_BODY).unwrap();
    assert_eq!(id, 77);
    {
        let notified = fake.notified.lock().unwrap();
        assert_eq!(notified.len(), 1);
        assert_eq!(notified[0].app_name, "HyperDE");
        assert_eq!(notified[0].replaces_id, 0);
        assert_eq!(notified[0].summary, NOTICE_SUMMARY);
        assert_eq!(notified[0].body, NOTICE_BODY);
    }
    notifier.close(id).unwrap();
    assert_eq!(*fake.closed.lock().unwrap(), [77]);
}

#[test]
fn without_a_notification_daemon_showing_fails_and_the_session_goes_on() {
    let Some(bus) = Bus::open_session("zram-notify-none") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let notifier = DbusNotifier::new(bus.connect());
    assert!(notifier.show("a", "b").is_err());
    let switch = Arc::new(FakeSwitch::default());
    let session = ZramSession::new(switch.clone(), Arc::new(notifier));
    session.update(false);
    assert_eq!(*switch.calls.lock().unwrap(), [false]);
    assert!(!session.snapshot().notice_shown);
}

// --- following org.hyperde.Memory1 --------------------------------------------------------------

struct Memory {
    active: Arc<AtomicBool>,
}

impl MemoryHandler for Memory {
    fn config(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        Ok(HashMap::new())
    }
    fn set_config(
        &self,
        _: Option<String>,
        _: HashMap<String, OwnedValue>,
    ) -> fdo::Result<HashMap<String, OwnedValue>> {
        Ok(HashMap::new())
    }
    fn stats(&self) -> fdo::Result<HashMap<String, OwnedValue>> {
        Ok(HashMap::new())
    }
    fn protect_processes(&self, _: Option<String>, _: Vec<u32>) -> fdo::Result<()> {
        Ok(())
    }
    fn active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }
}

fn serve_memory(bus: &Bus, active: bool) -> (zbus::blocking::Connection, Arc<AtomicBool>) {
    let flag = Arc::new(AtomicBool::new(active));
    let connection = bus
        .builder()
        .name(MEMORY_BUS_NAME)
        .unwrap()
        .serve_at(
            MEMORY_PATH,
            MemoryServer::new(Memory {
                active: flag.clone(),
            }),
        )
        .unwrap()
        .build()
        .unwrap();
    (connection, flag)
}

#[test]
fn reading_active_without_the_helper_means_zram_is_missing() {
    let Some(bus) = Bus::open_system("zram-read-none") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    assert!(!read_active(&bus.connect()));
}

#[test]
fn reading_active_asks_the_helper() {
    let Some(bus) = Bus::open_system("zram-read") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let (_helper, flag) = serve_memory(&bus, true);
    let client = bus.connect();
    assert!(read_active(&client));
    flag.store(false, Ordering::SeqCst);
    assert!(!read_active(&client));
}

#[test]
fn the_watcher_follows_the_helper_up_and_down() {
    let Some(bus) = Bus::open_system("zram-watch") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let (helper, flag) = serve_memory(&bus, true);
    let (switch, notifier, session) = session();
    let session = Arc::new(session);
    let watcher = watch(bus.connect(), session.clone()).unwrap();
    assert!(watcher.is_running());
    assert!(wait_for(5, || switch.calls.lock().unwrap().last() == Some(&true)));
    assert!(notifier.shown.lock().unwrap().is_empty());

    // zram goes away: the helper says so.
    flag.store(false, Ordering::SeqCst);
    emit_active_changed(&helper, false).unwrap();
    assert!(wait_for(5, || switch.calls.lock().unwrap().last() == Some(&false)));
    assert!(wait_for(5, || notifier.shown.lock().unwrap().len() == 1));

    // And back.
    flag.store(true, Ordering::SeqCst);
    emit_active_changed(&helper, true).unwrap();
    assert!(wait_for(5, || switch.calls.lock().unwrap().last() == Some(&true)));
    assert!(wait_for(5, || !notifier.closed.lock().unwrap().is_empty()));
    assert_eq!(*switch.calls.lock().unwrap(), [true, false, true]);
}

#[test]
fn the_watcher_treats_a_helper_that_leaves_the_bus_as_zram_missing() {
    let Some(bus) = Bus::open_system("zram-watch-leave") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let (helper, _flag) = serve_memory(&bus, true);
    let (switch, notifier, session) = session();
    let _watcher = watch(bus.connect(), Arc::new(session)).unwrap();
    assert!(wait_for(5, || switch.calls.lock().unwrap().last() == Some(&true)));
    drop(helper);
    assert!(wait_for(5, || switch.calls.lock().unwrap().last() == Some(&false)));
    assert!(wait_for(5, || notifier.shown.lock().unwrap().len() == 1));
}

#[test]
fn the_watcher_starts_with_no_helper_and_notices_it_appear() {
    let Some(bus) = Bus::open_system("zram-watch-late") else {
        eprintln!("skipped: no dbus-daemon");
        return;
    };
    let (switch, notifier, session) = session();
    let _watcher = watch(bus.connect(), Arc::new(session)).unwrap();
    // Zram is missing at the start: off, and a notification.
    assert!(wait_for(5, || switch.calls.lock().unwrap().last() == Some(&false)));
    assert!(wait_for(5, || notifier.shown.lock().unwrap().len() == 1));
    // The helper starts later.
    let (_helper, _flag) = serve_memory(&bus, true);
    assert!(wait_for(5, || switch.calls.lock().unwrap().last() == Some(&true)));
    assert!(wait_for(5, || !notifier.closed.lock().unwrap().is_empty()));
    std::thread::sleep(Duration::from_millis(50));
}
