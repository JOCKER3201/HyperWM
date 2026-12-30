// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The session's side of zram
// (docs/BACKGROUND.md sections 3.9 and 4). HyperDE sets HyperWM's background
// state at session start and whenever zram goes up or down, through the
// socket1 request `background on|off` (never through dconf); while zram is
// missing it shows a notification that says why windows close as usual.

//! HyperDE's side of zram: the background switch and the notification.
//!
//! [`ZramSession`] holds the policy and is driven by [`ZramSession::update`]
//! (zram is up or down), [`ZramSession::resync`] (HyperWM started again and
//! forgot the state) and [`ZramSession::retry`] (a request failed because
//! HyperWM was not there yet). [`watch`] feeds it from `org.hyperde.Memory1`
//! on the system bus. The two outputs are traits: [`BackgroundSwitch`]
//! (implemented here over HyperWM's request socket, [`SocketSwitch`]) and
//! [`Notifier`] (implemented here over `org.freedesktop.Notifications`,
//! [`DbusNotifier`]).

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use hyperde_dbus::MEMORY_BUS_NAME;
use hyperde_dbus::memory::MemoryProxyBlocking;
use zbus::blocking::Connection;
use zbus::proxy::CacheProperties;
use zbus::zvariant::Value;

use super::log;

/// The notification's summary.
pub const NOTICE_SUMMARY: &str = "Background apps are off";
/// The notification's body.
pub const NOTICE_BODY: &str = "zram is not available, so closing a window in the overview closes it, as usual. \
The Memory page of the settings and \"hyperde-zram status\" tell why.";

/// HyperWM's background state.
pub trait BackgroundSwitch: Send + Sync {
    /// Turns the background state on or off (`background on|off`).
    fn set_background(&self, on: bool) -> io::Result<()>;
}

/// Notifications.
pub trait Notifier: Send + Sync {
    /// Shows a notification and returns its id.
    fn show(&self, summary: &str, body: &str) -> io::Result<u32>;
    /// Takes a notification down.
    fn close(&self, id: u32) -> io::Result<()>;
}

#[derive(Default)]
struct State {
    /// What zram's state last was.
    wanted: Option<bool>,
    /// What HyperWM was last told.
    applied: Option<bool>,
    /// The notification that is showing.
    notice: Option<u32>,
    /// A failure of the switch was logged and has not been followed by a
    /// success (a retry every half minute must not fill the log).
    switch_failure_logged: bool,
    /// The same for the notification.
    notice_failure_logged: bool,
}

/// The session's policy for zram.
pub struct ZramSession {
    switch: Arc<dyn BackgroundSwitch>,
    notifier: Arc<dyn Notifier>,
    state: Mutex<State>,
}

/// What a [`ZramSession`] knows, for the tests and the logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// zram's state as last reported.
    pub wanted: Option<bool>,
    /// The state HyperWM was last given.
    pub applied: Option<bool>,
    /// Whether the notification is showing.
    pub notice_shown: bool,
}

impl ZramSession {
    /// A session that switches through `switch` and notifies through
    /// `notifier`.
    pub fn new(switch: Arc<dyn BackgroundSwitch>, notifier: Arc<dyn Notifier>) -> ZramSession {
        ZramSession {
            switch,
            notifier,
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// zram is up (`true`) or missing (`false`): sets HyperWM's background
    /// state to match and shows or takes down the notification. Reporting
    /// the same state again changes nothing, but tries again what failed.
    pub fn update(&self, active: bool) {
        let mut s = self.state();
        s.wanted = Some(active);
        self.apply(&mut s);
        self.notify(&mut s, active);
    }

    /// HyperWM started again (its state is off): tells it the state again.
    pub fn resync(&self) {
        let mut s = self.state();
        s.applied = None;
        self.apply(&mut s);
    }

    /// Tells HyperWM the state again when the last attempt failed.
    pub fn retry(&self) {
        let mut s = self.state();
        self.apply(&mut s);
        if s.wanted == Some(false) && s.notice.is_none() {
            self.notify(&mut s, false);
        }
    }

    /// What the session knows.
    pub fn snapshot(&self) -> Snapshot {
        let s = self.state();
        Snapshot {
            wanted: s.wanted,
            applied: s.applied,
            notice_shown: s.notice.is_some(),
        }
    }

    fn apply(&self, s: &mut State) {
        let Some(wanted) = s.wanted else { return };
        if s.applied == Some(wanted) {
            return;
        }
        match self.switch.set_background(wanted) {
            Ok(()) => {
                s.applied = Some(wanted);
                s.switch_failure_logged = false;
            }
            Err(e) => {
                if !s.switch_failure_logged {
                    log::warn(&format!(
                        "HyperWM's background state could not be set to {}: {e}",
                        if wanted { "on" } else { "off" }
                    ));
                }
                s.switch_failure_logged = true;
            }
        }
    }

    fn notify(&self, s: &mut State, active: bool) {
        match (active, s.notice) {
            (false, None) => match self.notifier.show(NOTICE_SUMMARY, NOTICE_BODY) {
                Ok(id) => {
                    s.notice = Some(id);
                    s.notice_failure_logged = false;
                }
                Err(e) => {
                    if !s.notice_failure_logged {
                        log::warn(&format!("the notification could not be shown: {e}"));
                    }
                    s.notice_failure_logged = true;
                }
            },
            (true, Some(id)) => {
                if let Err(e) = self.notifier.close(id) {
                    log::warn(&format!("the notification could not be closed: {e}"));
                }
                s.notice = None;
            }
            _ => {}
        }
    }
}

/// HyperWM's request socket (`$XDG_RUNTIME_DIR/hyperwm/<signature>/.socket.sock`):
/// a request line, the reply until the peer closes.
#[derive(Clone, Debug)]
pub struct SocketSwitch {
    path: PathBuf,
}

/// How long a request waits for HyperWM.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

impl SocketSwitch {
    /// Talks to the socket at `path`.
    pub fn new(path: impl Into<PathBuf>) -> SocketSwitch {
        SocketSwitch { path: path.into() }
    }

    /// The socket of the instance `signature` below `runtime_dir`.
    pub fn for_instance(runtime_dir: &Path, signature: &str) -> SocketSwitch {
        SocketSwitch::new(
            runtime_dir
                .join("hyperwm")
                .join(signature)
                .join(".socket.sock"),
        )
    }

    /// Sends one request and returns the reply.
    pub fn request(&self, line: &str) -> io::Result<String> {
        let mut stream = UnixStream::connect(&self.path)?;
        stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
        stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
        stream.write_all(line.as_bytes())?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply)?;
        Ok(reply)
    }
}

impl BackgroundSwitch for SocketSwitch {
    fn set_background(&self, on: bool) -> io::Result<()> {
        let word = if on { "on" } else { "off" };
        self.request(&format!("background {word}"))?;
        // The reply to the request itself is not parsed; the state is read
        // back (`background` alone answers `on` or `off`).
        let state = self.request("background")?;
        if state.trim() == word {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "HyperWM answered `{}` after `background {word}`",
                state.trim()
            )))
        }
    }
}

/// `org.freedesktop.Notifications` on the session bus.
pub struct DbusNotifier {
    connection: Connection,
}

impl DbusNotifier {
    /// Notifies over `connection` (the session bus).
    pub fn new(connection: Connection) -> DbusNotifier {
        DbusNotifier { connection }
    }
}

impl Notifier for DbusNotifier {
    fn show(&self, summary: &str, body: &str) -> io::Result<u32> {
        let hints: HashMap<&str, Value<'_>> = HashMap::new();
        let actions: Vec<&str> = Vec::new();
        let reply = self
            .connection
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                // app_name, replaces_id, app_icon, summary, body, actions,
                // hints, expire_timeout (-1: the server's default)
                &(
                    "HyperDE",
                    0u32,
                    "dialog-warning",
                    summary,
                    body,
                    actions,
                    hints,
                    -1i32,
                ),
            )
            .map_err(io::Error::other)?;
        reply.body().deserialize::<u32>().map_err(io::Error::other)
    }

    fn close(&self, id: u32) -> io::Result<()> {
        self.connection
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "CloseNotification",
                &(id,),
            )
            .map(|_| ())
            .map_err(io::Error::other)
    }
}

/// How long the watcher waits for a change before it looks again (and
/// retries what failed).
pub const WATCH_INTERVAL: Duration = Duration::from_secs(30);

/// Follows `org.hyperde.Memory1` on the system bus and feeds the session.
pub struct ZramWatcher {
    thread: Option<JoinHandle<()>>,
}

impl ZramWatcher {
    /// Whether the watcher thread still runs.
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for ZramWatcher {
    fn drop(&mut self) {
        // The thread ends with the process; it is not joined because it
        // waits on the bus.
        drop(self.thread.take());
    }
}

/// Reads `Active`; a helper that is not on the bus, or does not answer, is
/// zram missing.
pub fn read_active(connection: &Connection) -> bool {
    let proxy = match MemoryProxyBlocking::builder(connection)
        .cache_properties(CacheProperties::No)
        .build()
    {
        Ok(p) => p,
        Err(e) => {
            log::warn(&format!("org.hyperde.Memory1 cannot be reached: {e}"));
            return false;
        }
    };
    match proxy.active() {
        Ok(active) => active,
        Err(e) => {
            log::warn(&format!("zram's state cannot be read: {e}"));
            false
        }
    }
}

/// Starts following zram: reads its state now and again whenever
/// `ActiveChanged` is sent or the helper appears or disappears on the bus,
/// and every [`WATCH_INTERVAL`].
pub fn watch(system_bus: Connection, session: Arc<ZramSession>) -> io::Result<ZramWatcher> {
    let (tx, rx) = mpsc::channel::<()>();
    // The subscriptions exist before the first read, so that no change falls
    // between the two.
    let proxy = MemoryProxyBlocking::builder(&system_bus)
        .cache_properties(CacheProperties::No)
        .build()
        .map_err(io::Error::other)?;
    let changes = proxy.receive_active_changed().map_err(io::Error::other)?;
    let bus = zbus::blocking::fdo::DBusProxy::new(&system_bus).map_err(io::Error::other)?;
    let owners = bus
        .receive_name_owner_changed_with_args(&[(0, MEMORY_BUS_NAME)])
        .map_err(io::Error::other)?;
    let on_signal = tx.clone();
    std::thread::Builder::new()
        .name("hyperde-zram-signals".into())
        .spawn(move || {
            let _proxy = proxy;
            for _ in changes {
                if on_signal.send(()).is_err() {
                    return;
                }
            }
        })?;
    std::thread::Builder::new()
        .name("hyperde-zram-owner".into())
        .spawn(move || {
            let _bus = bus;
            for _ in owners {
                if tx.send(()).is_err() {
                    return;
                }
            }
        })?;
    let thread = std::thread::Builder::new()
        .name("hyperde-zram-watch".into())
        .spawn(move || {
            loop {
                session.update(read_active(&system_bus));
                session.retry();
                match rx.recv_timeout(WATCH_INTERVAL) {
                    Ok(()) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })?;
    Ok(ZramWatcher {
        thread: Some(thread),
    })
}
